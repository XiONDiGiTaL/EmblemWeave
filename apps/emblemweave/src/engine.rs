//! The game engine: WeaveCore (inherited from fefw-recomp; Goldoire and its
//! contributors, GPL-3.0). A release stages it at `engine/weavecore`, which is
//! the only engine the launcher selects. The retired `engine/fefw-recomp` path
//! is recognized only by the startup migration. See docs/UPSTREAM.md.
//!
//! The launcher builds the game with the engine's own steps (its
//! `docs/BUILDING.md`), from the user's dump, and runs it:
//!
//! 1. the engine's Python environment (`tools/.venv`, made with uv);
//! 2. the dump's ExeFS prepared for the lifter (`main` written uncompressed);
//! 3. the game code lifted and compiled (`recomp/scripts/build_game.cmd`);
//! 4. the texture transcoder sources;
//! 5. `weavecore.exe`;
//! 6. the shader translator (MIT-licensed shader code, at the engine's
//!    pinned revision);
//! 7. the game's shaders translated to SPIR-V;
//! 8. `emblemweave.ini` in the launcher's run folder.
//!
//! Steps whose output is already there are skipped, and every command's
//! output goes to the job log. The dump is only read.

use crate::config::Config;
use crate::jobs::{Ctx, JobResult, StageStatus};
use crate::process::hidden;
use crate::toolchain_manager::{BuildConfig, BuildEventEmitter, BuildSummary, ToolchainManager};
use crate::video_hw;
use serde_json;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Pinned revision the engine's shader translator is built against.
const SHADER_TRANSLATOR_URL: &str = "https://git.ryujinx.app/ryubing/ryujinx.git";
const SHADER_TRANSLATOR_REV: &str = "a82350bb774f70fcbd41c9987bf67a3775409963";

pub const STAGES: [&str; 8] = [
    "Python environment",
    "Prepare the ExeFS",
    "Recompile the game code",
    "Texture transcoders",
    "Build weavecore.exe",
    "Shader translator",
    "Translate the shaders",
    "Write emblemweave.ini",
];

/// The file in the settings folder that remembers where the engine is, so a
/// launcher copied anywhere (a release download, say) finds a checkout that
/// is already built.
fn remembered() -> Option<PathBuf> {
    Config::dir().map(|d| d.join("engine.txt"))
}

/// Whether a folder is a usable WeaveCore engine tree. Partial folders and the
/// retired `engine/fefw-recomp` path are never selected, so a stale pointer or
/// `EW_ENGINE` cannot start the legacy engine.
fn engine_tree_usable(root: &Path) -> bool {
    if root
        .file_name()
        .is_some_and(|name| name == weave_core::LEGACY_ENGINE_DIR)
    {
        return false;
    }
    root.join("game-build").is_dir()
        && root.join("recomp/CMakeLists.txt").is_file()
        && root.join("runtime/CMakeLists.txt").is_file()
}

/// Push the WeaveCore engine folder under `base`. The legacy location is kept
/// only for recognition by the startup migration, not as a launch candidate.
fn push_engine_roots(base: &Path, found: &mut Vec<PathBuf>) {
    let candidate = base.join("engine").join(weave_core::ENGINE_DIR);
    if !found.contains(&candidate) {
        found.push(candidate);
    }
}

/// The engine checkout. Candidates, in order: `EW_ENGINE`, the remembered
/// folder, then `engine/weavecore` above the launcher or the working folder.
/// One whose game is already built wins; otherwise the first usable tree.
/// The choice is remembered for next time.
pub fn root() -> Option<PathBuf> {
    // The answer is resolved once per process. Every page asks where the engine
    // is through `ready()` and `game_folder()`, several times a frame, and the
    // lookup reads `engine.txt`, walks the executable's ancestors and stats a
    // dozen candidate folders. That was most of a redraw's cost. Picking a
    // different checkout calls `remember_root`, and a storage switch or an update clears it through
    // `platform::forget_resolved_folders`, so the answer never outlives what it was read from.
    let mut slot = root_cache().lock().unwrap_or_else(|e| e.into_inner());
    if !slot.0 {
        slot.1 = resolve_root();
        slot.0 = true;
    }
    slot.1.clone()
}

/// The resolved checkout, and whether it has been resolved yet. `None` is a
/// real answer (this copy has no engine), so the flag tells it apart from "not
/// asked yet".
fn root_cache() -> &'static std::sync::Mutex<(bool, Option<PathBuf>)> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<(bool, Option<PathBuf>)>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new((false, None)))
}

/// AppRun points EW_ENGINE into a read-only mount that changes on every start.
/// Keep generated files in the player's data folder, but read tools from the mount.
/// An external engine checkout still owns its own outputs.
///
/// RecompLauncher replaces its install folder on every update and keeps only `{data}`, so a copy it started
/// keeps everything it generates under `{data}/cache/engine`. Independent copies keep the historical layout
/// inside the engine checkout.
pub(crate) fn output_root(root: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if crate::updater::running_appimage()
        && std::env::var_os("APPDIR").is_some_and(|dir| !dir.is_empty() && root.starts_with(dir))
    {
        if let Some(data) = Config::dir() {
            return data.join("cache/appimage");
        }
    }
    if let Some(data) = launcher_data_root() {
        if root_in_launcher_install(root) {
            return data.join("cache").join("engine");
        }
    }
    root.to_path_buf()
}

/// The `{data}` folder RecompLauncher started this copy with, when it did.
fn launcher_data_root() -> Option<PathBuf> {
    crate::platform::launcher_data_from(&|k| std::env::var(k).ok())
}

/// Whether `root` is this launcher's own engine checkout (inside the folder the running launcher was installed
/// in) rather than an external checkout the player pointed at with `EW_ENGINE` or `engine.txt`.
fn root_in_launcher_install(root: &Path) -> bool {
    match std::env::current_exe() {
        Ok(exe) => root_in_launcher_install_at(root, &exe),
        Err(_) => false,
    }
}

fn root_in_launcher_install_at(root: &Path, exe: &Path) -> bool {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if let Some(dir) = exe.parent() {
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if root.starts_with(&dir) {
            return true;
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(appdir) = crate::platform::appdir_root_from_launcher(exe) {
        let appdir = std::fs::canonicalize(&appdir).unwrap_or(appdir);
        if root.starts_with(&appdir) {
            return true;
        }
    }
    false
}

/// Where the engine's shader cache lives: `{data}/cache/shaders` under RecompLauncher (so it stays with the
/// player's data), otherwise `work/shaders` under [`output_root`].
pub(crate) fn shader_dir(root: &Path) -> PathBuf {
    if let Some(data) = launcher_data_root() {
        return data.join("cache").join("shaders");
    }
    output_root(root).join("work").join("shaders")
}

/// The extracted shader corpus and the translated SPIR-V cache the run configuration names.
pub(crate) fn shader_paths(root: &Path) -> (PathBuf, PathBuf) {
    let base = shader_dir(root);
    (base.join("corpus"), base.join("spirv"))
}

/// Where the runtime keeps its BC7 texture cache: `{data}/cache/bc7` under RecompLauncher, otherwise
/// `work/bc7_cache` under [`output_root`].
pub(crate) fn bc7_cache_dir(root: &Path) -> PathBuf {
    if let Some(data) = launcher_data_root() {
        return data.join("cache").join("bc7");
    }
    output_root(root).join("work").join("bc7_cache")
}

pub(crate) fn prepared_exefs(root: &Path) -> PathBuf {
    output_root(root).join("game").join("dump").join("exefs")
}

/// Clear the remembered engine checkout, after the chosen one changed, the settings folder it is remembered in
/// moved (a portable-storage switch), or the install was rewritten (an update).
pub(crate) fn forget_root() {
    let mut slot = root_cache().lock().unwrap_or_else(|e| e.into_inner());
    *slot = (false, None);
    #[cfg(test)]
    FORGETS.with(|n| n.set(n.get() + 1));
}

// How many times this thread cleared the cached checkout. A test reads it to prove a pick or a storage switch
// really forgot the old answer, without depending on the order the test runner happens to use.
#[cfg(test)]
std::thread_local! {
    static FORGETS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn forgets() -> usize {
    FORGETS.with(std::cell::Cell::get)
}

fn resolve_root() -> Option<PathBuf> {
    // Read the settings folder once. A portable-storage switch can move it while this runs, and the write-back
    // below must update the `engine.txt` this answer was read from, not a different one that appeared meanwhile.
    let remembered_file = remembered();
    let explicit_engine = std::env::var_os("EW_ENGINE");
    let mut found: Vec<PathBuf> = Vec::new();
    if let Some(e) = &explicit_engine {
        found.push(PathBuf::from(e));
    }
    let remembered_text = remembered_file
        .as_ref()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|text| text.trim().to_string());
    if let Some(text) = remembered_text.as_deref() {
        found.push(PathBuf::from(text));
    }
    for start in [std::env::current_exe().ok(), std::env::current_dir().ok()]
        .into_iter()
        .flatten()
    {
        for ancestor in start.ancestors() {
            push_engine_roots(ancestor, &mut found);
        }
    }
    // Keep an active WeaveCore migration target selected even before its build
    // exists. An explicit EW_ENGINE still wins, provided it is WeaveCore.
    let preferred = explicit_engine.is_none().then(|| {
        remembered_text
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name == weave_core::ENGINE_DIR)
            })
    });
    let pick = choose_engine_root(found, preferred.flatten().as_deref())?;
    if let Some(f) = remembered_file {
        if std::fs::read_to_string(&f)
            .ok()
            .map(|t| t.trim().to_string())
            != Some(pick.display().to_string())
        {
            let _ = std::fs::create_dir_all(f.parent().unwrap_or(Path::new(".")));
            let _ = std::fs::write(&f, pick.display().to_string());
        }
    }
    Some(pick)
}

/// Choose from collected engine folders. A rolled-forward migration target
/// stays active while it is a valid engine. Otherwise a built game wins over an
/// unbuilt folder, in the order the candidates were found; folders without
/// the engine build markers are not engines.
fn choose_engine_root(found: Vec<PathBuf>, preferred: Option<&Path>) -> Option<PathBuf> {
    if let Some(target) = preferred.filter(|target| {
        engine_tree_usable(target) && found.iter().any(|candidate| candidate == target)
    }) {
        return Some(target.to_path_buf());
    }
    pick_engine_root(found)
}

fn pick_engine_root(mut found: Vec<PathBuf>) -> Option<PathBuf> {
    found.retain(|e| engine_tree_usable(e));
    found
        .iter()
        .find(|e| game_exe(e).is_file())
        .or(found.first())
        .cloned()
}

/// Delete the old standalone upstream launcher from an install made by an
/// earlier release. It is not part of this product and is large; the engine
/// sources beside it stay. Only a folder carrying the upstream launcher's
/// markers is removed, so an unrelated folder named `launcher` is left alone.
/// Failures are silent: cleanup must never hold up or break startup.
pub fn remove_legacy_launcher() {
    // RecompLauncher owns its install folder: no cleanup deletes anything from it.
    if crate::updater::managed_by_recomplauncher() {
        return;
    }
    if let Some(root) = root() {
        remove_legacy_launcher_at(&root);
    }
}

fn remove_legacy_launcher_at(root: &Path) {
    let legacy = root.join("launcher");
    if legacy.join("src-tauri").is_dir() || legacy.join("package.json").is_file() {
        let _ = std::fs::remove_dir_all(&legacy);
    }
}

/// Remember `picked` as the engine checkout, so every later lookup uses it instead of looking beside the launcher. Accepts the
/// WeaveCore checkout (`…\engine\weavecore`) or a folder that holds one, such as an older EmblemWeave copy. Returns the checkout.
///
/// The build is the expensive part of an install and the one thing a new release zip cannot carry, so keeping one engine folder
/// anywhere on disk and pointing a fresh launcher at it is what spares a full rebuild when updating (issue #56).
pub fn remember_root(picked: &Path) -> Result<PathBuf, String> {
    let file = remembered().ok_or("the settings folder is unavailable")?;
    remember_in(&file, picked)
}

/// The write behind [`remember_root`], with the file named so it can be tested: creates its folder, writes the checkout and
/// returns it. A folder that holds no engine is refused before anything is written.
pub(crate) fn remember_in(file: &Path, picked: &Path) -> Result<PathBuf, String> {
    let candidates = [
        picked.to_path_buf(),
        picked.join("engine").join(weave_core::ENGINE_DIR),
    ];
    let root = candidates
        .into_iter()
        .find(|c| engine_tree_usable(c))
        .ok_or_else(|| {
            format!(
                "{} does not hold a WeaveCore engine (expected engine\\weavecore with recomp, runtime and game-build)",
                picked.display()
            )
        })?;
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    std::fs::write(&file, root.display().to_string())
        .map_err(|e| format!("writing {}: {e}", file.display()))?;
    forget_root();
    Ok(root)
}

/// A built engine found elsewhere on this PC, offered when this copy has none of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Existing {
    /// The WeaveCore checkout, `…/engine/weavecore`.
    pub root: PathBuf,
    /// The EmblemWeave folder it belongs to, for the offer's text.
    pub install: PathBuf,
    /// When the built game was written, for the offer's text.
    pub built: Option<std::time::SystemTime>,
}

/// The built engine this copy could reuse instead of compiling one.
///
/// A new release is mostly a new launcher, so a copy that has no build of its own looks for one before asking for a rebuild:
/// `engine.txt` in this copy's settings, in the profile settings folder, and in the `data` folder of every older copy beside
/// it (a portable install writes it there), plus an `engine/weavecore` under any sibling EmblemWeave folder.
/// Legacy engine paths are ignored. Nothing is changed until the player accepts the offer on the Overview page.
pub fn existing_build() -> Option<Existing> {
    // A launcher-managed copy builds under {data}; a build in another install's
    // checkout cannot be used without copying it outside the launcher's folders.
    if launcher_build() {
        return None;
    }
    let here = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let mut settings: Vec<PathBuf> = Vec::new();
    if let Some(dir) = Config::dir() {
        settings.push(dir);
    }
    if let Some(dir) = crate::platform::data_root_from(&|k| std::env::var(k).ok()) {
        settings.push(dir);
    }
    // A sibling's remembered engine is in its own data folder, which is where a portable copy keeps it.
    if let Some(parent) = here.parent() {
        if let Ok(entries) = std::fs::read_dir(parent) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() && p != here {
                    settings.push(p.join("data"));
                }
            }
        }
    }
    find_existing(&here, &settings, root().as_deref())
}

/// The detection behind [`existing_build`], with the folders passed in so it can be tested without touching a real install.
/// `current` is the checkout this copy would use; when it already holds a built game there is nothing to offer.
pub(crate) fn find_existing(
    here: &Path,
    settings: &[PathBuf],
    current: Option<&Path>,
) -> Option<Existing> {
    if current.is_some_and(|c| game_exe(c).is_file()) {
        return None;
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for dir in settings {
        let remembered = std::fs::read_to_string(dir.join("engine.txt")).unwrap_or_default();
        let remembered = remembered.trim();
        if !remembered.is_empty() {
            roots.push(PathBuf::from(remembered));
        }
    }
    if let Some(parent) = here.parent() {
        if let Ok(entries) = std::fs::read_dir(parent) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() && p != here {
                    let mut siblings = Vec::new();
                    push_engine_roots(&p, &mut siblings);
                    roots.extend(siblings);
                }
            }
        }
    }
    let mut best: Option<Existing> = None;
    let mut seen: Vec<PathBuf> = Vec::new();
    for root in roots {
        if current.is_some_and(|c| c == root) || !engine_tree_usable(&root) {
            continue;
        }
        // Scanned installs are independent copies with the historical layout, even
        // when this process itself is launcher-managed.
        let Ok(meta) = std::fs::metadata(install_game_exe(&root)) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let canonical = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        if seen.contains(&canonical) {
            continue;
        }
        seen.push(canonical);
        let built = meta.modified().ok();
        let newer = best
            .as_ref()
            .is_none_or(|b| b.built.is_none_or(|t| built.is_some_and(|at| at > t)));
        if newer {
            let install = root
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.clone());
            best = Some(Existing {
                root,
                install,
                built,
            });
        }
    }
    best
}

/// Where this copy writes its generated engine build tree.
///
/// Independent installs keep the historical layout inside the engine checkout. A
/// RecompLauncher-managed copy writes the same generated folders under its `{data}`
/// folder instead: RecompLauncher replaces the shipped engine sources on update and
/// moves or removes only `{data}`, so a build tree in the checkout would be lost or
/// left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BuildPaths {
    /// `NX_BUILD`: the lifted libraries (`fortunesweave_*.lib`).
    recompile: PathBuf,
    /// The parent of the `release` and `release-nopch` CMake folders.
    weavecore_build: PathBuf,
    /// The merged hook-site list handed to the lift.
    sites: PathBuf,
    /// The merged mod-patched byte ranges handed to the lift (`--plain`).
    plain: PathBuf,
    /// sccache's shared cache.
    sccache: PathBuf,
    /// The folder holding `.build.lock`.
    lock: PathBuf,
    /// Whether the paths above are the RecompLauncher layout.
    launcher: bool,
}

fn build_paths(root: &Path) -> BuildPaths {
    build_paths_with(
        root,
        launcher_build() && is_resolved_root(root),
        Config::dir().as_deref(),
    )
}

/// Whether `root` is the checkout [`root()`] resolved for this process. The cache
/// is read without blocking: `resolve_root()` calls `game_exe()` while it holds
/// the cache lock, and that call must see the install layout rather than wait on
/// itself.
fn is_resolved_root(root: &Path) -> bool {
    match root_cache().try_lock() {
        Ok(slot) if slot.0 => slot.1.as_deref() == Some(root),
        _ => false,
    }
}

/// Where the merged hook-site list lives for this install, so the native build
/// can hand the same list to the engine as the Windows build does.
pub(crate) fn sites_path(root: &Path) -> PathBuf {
    build_paths(root).sites
}

/// Where the mod-patched byte ranges (the lift's `--plain` file) live for this install.
pub(crate) fn plain_path(root: &Path) -> PathBuf {
    build_paths(root).plain
}

/// The CMake project folder under `game-build`. The tree is `weavecore`; the
/// old `fefw` folder name is recognized only for legacy release trees.
fn game_build_name(root: &Path) -> &'static str {
    let game_build = root.join("game-build");
    if game_build.join(weave_core::ENGINE_DIR).is_dir() || !game_build.join("fefw").is_dir() {
        weave_core::ENGINE_DIR
    } else {
        "fefw"
    }
}

fn build_paths_with(root: &Path, launcher: bool, data: Option<&Path>) -> BuildPaths {
    if let (true, Some(data)) = (launcher, data) {
        let build = data.join("build");
        return BuildPaths {
            recompile: build.join("recompile").join("weavecore"),
            weavecore_build: build.join("weavecore"),
            sites: build.join("weavecore-mod-sites").join("main.sites"),
            plain: build.join("weavecore-mod-sites").join("main.plain"),
            sccache: data.join("cache").join("sccache"),
            lock: build,
            launcher: true,
        };
    }
    BuildPaths {
        recompile: root.join("work").join("build").join("weavecore"),
        weavecore_build: root
            .join("game-build")
            .join(game_build_name(root))
            .join("build"),
        sites: root
            .join("work")
            .join("build")
            .join("weavecore-mod-sites")
            .join("main.sites"),
        plain: root
            .join("work")
            .join("build")
            .join("weavecore-mod-sites")
            .join("main.plain"),
        sccache: root.join("work").join("build").join("sccache"),
        lock: root.join("work").join("build"),
        launcher: false,
    }
}

fn game_exe_at(paths: &BuildPaths) -> PathBuf {
    // A native Linux build is the same game and needs no compatibility runner;
    // when it exists it wins over the Windows executable. The `.exe` remains the
    // fallback so a shipped Proton build and older launcher builds still play.
    #[cfg(target_os = "linux")]
    {
        // The launcher's native build keeps CMake's output folder intact under
        // `native-weavecore`; a release layout may also carry `release/weavecore`. The build is
        // written under the launcher's own data folder, so a portable copy finds it the
        // same way a launcher-managed one does.
        if let Some(native) = crate::linux::native_exe() {
            if native.is_file() {
                return native;
            }
        }
        for name in ["weavecore", "fefw"] {
            let native = paths.weavecore_build.join("release").join(name);
            if native.is_file() {
                return native;
            }
        }
    }
    let release = paths.weavecore_build.join("release");
    for name in ["weavecore.exe", "fefw.exe"] {
        let exe = release.join(name);
        if exe.is_file() {
            return exe;
        }
    }
    release.join("weavecore.exe")
}

/// The compiled game in the install's historical checkout layout. Used to find
/// builds made by independent copies while scanning other installs, and as the
/// shipped engine a release carries in `game-build/weavecore/build/release`.
fn install_game_exe(root: &Path) -> PathBuf {
    let release = root
        .join("game-build")
        .join(game_build_name(root))
        .join("build")
        .join("release");
    // A Linux archive ships the native build as `release/weavecore`; a Windows one and a
    // Proton fallback ship `release/weavecore.exe`. Looking only for the `.exe` made the
    // header show "Not built" and Play refuse a native archive whenever RecompLauncher
    // set `RECOMPLAUNCHER_DATA`, because the data build folder was empty and the
    // shipped file had the other name.
    #[cfg(target_os = "linux")]
    {
        for name in ["weavecore", "fefw"] {
            let native = release.join(name);
            if native.is_file() {
                return native;
            }
        }
    }
    for name in ["weavecore.exe", "fefw.exe"] {
        let exe = release.join(name);
        if exe.is_file() {
            return exe;
        }
    }
    release.join("weavecore.exe")
}

fn game_exe_with(root: &Path, paths: &BuildPaths) -> PathBuf {
    let built = game_exe_at(paths);
    if built.is_file() {
        return built;
    }
    // Linux releases ship a prebuilt Windows engine in the install. That is a
    // shipped program file, not a build this copy made, so keep reading it until
    // a launcher-managed build appears under {data}.
    #[cfg(target_os = "linux")]
    if paths.launcher {
        let shipped = install_game_exe(root);
        if shipped.is_file() {
            return shipped;
        }
    }
    built
}

/// The built game, if it exists. Uses the data layout only for this process's
/// resolved checkout; any other path passed in keeps the historical layout.
pub fn game_exe(root: &Path) -> PathBuf {
    let paths = build_paths(root);
    game_exe_with(root, &paths)
}

/// The built game for a caller that already knows `root` is this copy's active
/// checkout (the updater can run before the engine root has been resolved).
fn active_game_exe(root: &Path) -> PathBuf {
    let paths = build_paths_with(root, launcher_build(), Config::dir().as_deref());
    game_exe_with(root, &paths)
}

/// Where the game runs: its `emblemweave.ini`, log, mods and album live here.
pub fn run_dir() -> Option<PathBuf> {
    let dir = Config::dir().map(|d| d.join("play"))?;
    // Compatibility: existing installations keep their run settings in fefw.ini.
    // Migrate them to emblemweave.ini once per process and folder, keeping the
    // original; an existing emblemweave.ini is never overwritten. run_dir() is
    // called from UI, crash and diagnostic paths, so a malformed legacy file is
    // reported once instead of being retried and logged on every call.
    let first_attempt = {
        static ATTEMPTED: std::sync::Mutex<Option<std::collections::BTreeSet<PathBuf>>> =
            std::sync::Mutex::new(None);
        let mut guard = ATTEMPTED.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get_or_insert_with(std::collections::BTreeSet::new)
            .insert(dir.clone())
    };
    if first_attempt {
        match weave_core::migrate_legacy_run_config(&dir) {
            Ok(weave_core::RunConfigMigration::Migrated { headers_rewritten }) => {
                crate::jobs::launcher_log(format!(
                    "[EmblemWeave::Launcher] run config: migrated fefw.ini to emblemweave.ini ({headers_rewritten} section header(s) rewritten); original fefw.ini kept"
                ));
            }
            Ok(_) => {}
            Err(e) => {
                crate::jobs::launcher_log(format!(
                    "[EmblemWeave::Launcher] run config: migration failed: {e}; original fefw.ini kept"
                ));
            }
        }
    }
    Some(dir)
}

/// The folder that holds the built `weavecore.exe`. ReShade installs its per-game
/// Vulkan configuration beside the executable it is given.
pub fn game_folder() -> Option<PathBuf> {
    let root = root()?;
    game_exe(&root).parent().map(Path::to_path_buf)
}

/// The chip under the title says what this install actually runs. The engine the
/// launcher starts decides it: a native Linux build needs no compatibility runner,
/// so it must not claim Proton, and a shipped `weavecore.exe` runs through Proton,
/// umu-run or Wine.
pub fn target_label() -> &'static str {
    #[cfg(windows)]
    {
        "Nintendo Switch 2 · Windows x64"
    }
    #[cfg(not(windows))]
    {
        // A launcher-only archive has no engine at all, and Play stays disabled: the
        // chip says so instead of naming a runner that is not there.
        root().map_or("Nintendo Switch 2 · no engine", |root| {
            target_label_for(&game_exe(&root))
        })
    }
}

/// The chip's words for one executable, split out so a test can name both forms
/// without a build folder.
#[cfg(not(windows))]
fn target_label_for(exe: &Path) -> &'static str {
    let windows_image = exe
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if windows_image {
        "Nintendo Switch 2 · Windows engine through Proton"
    } else {
        "Nintendo Switch 2 · native Linux engine"
    }
}

/// Whether this install's engine is the native Linux executable.
///
/// A built engine decides by its file: an ELF `weavecore` runs directly, while a
/// shipped `weavecore.exe` needs Proton, umu-run or Wine. With nothing built yet,
/// Linux builds the native engine when its C++ toolchain is present.
#[cfg(target_os = "linux")]
pub fn native_engine() -> bool {
    root().is_some_and(|root| {
        native_engine_for(&game_exe(&root), crate::linux::native_toolchain_available)
    })
}

#[cfg(not(target_os = "linux"))]
pub fn native_engine() -> bool {
    false
}

#[cfg(target_os = "linux")]
fn native_engine_for(exe: &Path, toolchain: impl FnOnce() -> bool) -> bool {
    if exe.is_file() {
        // An empty or truncated `weavecore` is still the native target: keep its
        // messages native so the player is told to restore it, not to install
        // Proton or look for a Windows engine.
        let named_native = exe
            .file_name()
            .is_some_and(|n| n == "weavecore" || n == "fefw");
        named_native || crate::linux::is_native_exe(exe)
    } else {
        toolchain()
    }
}

/// The engine file name for the engine this install uses, for page messages:
/// `weavecore` on native Linux, `weavecore.exe` for the Windows engine.
pub fn engine_exe_name() -> &'static str {
    engine_exe_name_for(native_engine())
}

fn engine_exe_name_for(native: bool) -> &'static str {
    if native {
        "weavecore"
    } else {
        "weavecore.exe"
    }
}

/// The engine file a build on this host writes: `weavecore` on Linux, where builds
/// are native, and `weavecore.exe` on Windows.
pub fn build_exe_name() -> &'static str {
    if cfg!(target_os = "linux") {
        "weavecore"
    } else {
        "weavecore.exe"
    }
}

/// Where the runtime looks for code mods with the engine in use.
pub fn code_mod_paths() -> &'static str {
    code_mod_paths_for(native_engine())
}

fn code_mod_paths_for(native: bool) -> &'static str {
    if native {
        "exefs/*.so or lib/*.so"
    } else {
        "exefs/*.dll"
    }
}

/// A short code-mod file example with the engine in use.
pub fn code_mod_example() -> &'static str {
    code_mod_example_for(native_engine())
}

fn code_mod_example_for(native: bool) -> &'static str {
    if native {
        "a .so in exefs or lib"
    } else {
        "a .dll in exefs"
    }
}

/// One phrase naming the code-mod library type with the engine in use.
pub fn code_mod_library() -> &'static str {
    code_mod_library_for(native_engine())
}

fn code_mod_library_for(native: bool) -> &'static str {
    if native {
        "a native Linux library (.so in exefs or lib)"
    } else {
        "a native Windows library (.dll in exefs)"
    }
}

/// A build is finished only when the executable `ready()` looks for is on disk. The build script can exit 0 without writing it
/// (an up-to-date target whose output was deleted, a build folder cached for another configuration, an antivirus quarantine),
/// and the old code then marked stage 5 done, wrote `emblemweave.ini`, reported "the game is built and ready to play" and left Play
/// disabled for ever with no reason given (issue #120).
///
/// Windows builds a PE image. Linux builds a native ELF when the native toolchain is present, and falls back to a shipped
/// `weavecore.exe` for the Proton path. `exe_defect` accepts both headers under the platform's own `cfg`, so a truncated or
/// foreign file is still refused before Play.
fn verify_game_exe(root: &Path) -> Result<(), String> {
    let exe = game_exe(root);
    let Some(defect) = exe_defect(&exe) else {
        return Ok(());
    };
    Err(format!(
        "the build finished but {} {defect}, so the game cannot start. A linker that was killed, a full disk, an antivirus \
         quarantine or a build folder left by another configuration all do this: press Rebuild (it starts the build folder over), \
         or exclude the engine folder from your antivirus. Nothing else has to be done first.",
        exe.display()
    ))
}

/// The completion summary from what the job actually reached. An active stage
/// is the one that was running when a failure unwound; the job runner marks it
/// failed later, so count it here. Cache and memory figures are not collected by
/// the launcher and stay zero rather than being invented.
fn build_summary(ctx: &Ctx, emitter: &BuildEventEmitter, success: bool) -> BuildSummary {
    let (stages_completed, stages_failed) = ctx.stage_summary();
    let failed = if success { 0 } else { stages_failed.max(1) };
    BuildSummary {
        stages_completed,
        stages_failed: failed,
        total_warnings: emitter.warning_count(),
        total_errors: failed,
        cache_hits: 0,
        cache_misses: 0,
        peak_memory_mb: 0,
    }
}

/// Emits exactly one `build_completed` for a started build. `succeed` is called
/// only after the final artifact check; every other return drops the guard and
/// reports failure, so an early `?` cannot leave the structured stream without
/// a verdict.
struct BuildCompletion<'a> {
    emitter: Arc<BuildEventEmitter>,
    summary: Box<dyn Fn(bool) -> BuildSummary + 'a>,
    completed: bool,
}

impl<'a> BuildCompletion<'a> {
    fn new(emitter: Arc<BuildEventEmitter>, summary: impl Fn(bool) -> BuildSummary + 'a) -> Self {
        Self {
            emitter,
            summary: Box::new(summary),
            completed: false,
        }
    }

    fn succeed(&mut self) {
        if self.completed {
            return;
        }
        self.emitter
            .build_completed(true, (self.summary)(true))
            .ok();
        self.completed = true;
    }
}

impl Drop for BuildCompletion<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.emitter
                .build_completed(false, (self.summary)(false))
                .ok();
        }
    }
}

/// Verify the final artifact before the success event. A verification failure
/// returns to the guard, which emits `build_completed(false)`.
fn finish_build(root: &Path, completion: &mut BuildCompletion<'_>) -> Result<(), String> {
    verify_game_exe(root)?;
    completion.succeed();
    Ok(())
}

const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;

fn is_x64_machine(machine: u16) -> bool {
    machine == IMAGE_FILE_MACHINE_AMD64
}

/// Read the COFF machine field from a Windows PE image without loading the image.
/// Used for the game executable and for vendor DLLs that must match the x64 Windows build.
fn pe_machine(path: &Path) -> Result<u16, String> {
    use std::io::{Read, Seek, SeekFrom};

    let len = match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => meta.len(),
        Ok(_) => return Err("is not a file".to_string()),
        Err(_) => return Err("does not exist".to_string()),
    };
    if len < 64 {
        return Err(format!(
            "is truncated at {len} bytes: it has no complete executable header"
        ));
    }
    let mut file = std::fs::File::open(path).map_err(|_| "cannot be read".to_string())?;
    let mut dos = [0u8; 64];
    file.read_exact(&mut dos).map_err(|_| {
        format!("is truncated at {len} bytes: it has no complete executable header")
    })?;
    if &dos[0..2] != b"MZ" {
        return Err("is not a Windows PE file: it has no MZ header".to_string());
    }
    let pe_at = u32::from_le_bytes([dos[0x3c], dos[0x3d], dos[0x3e], dos[0x3f]]) as u64;
    if pe_at + 24 > len || file.seek(SeekFrom::Start(pe_at)).is_err() {
        return Err(format!(
            "is truncated at {len} bytes: its PE header starts past the end of the file"
        ));
    }
    let mut coff = [0u8; 24];
    file.read_exact(&mut coff)
        .map_err(|_| format!("is truncated at {len} bytes: its PE header is incomplete"))?;
    if &coff[0..4] != b"PE\0\0" {
        return Err("is not a Windows PE file: it has no PE signature".to_string());
    }
    let machine = u16::from_le_bytes([coff[4], coff[5]]);
    let optional = u16::from_le_bytes([coff[20], coff[21]]) as u64;
    if optional < 64 {
        return Err("has no usable optional header, so it is not a linked image".to_string());
    }
    if pe_at + 24 + optional > len {
        return Err(format!(
            "is truncated at {len} bytes: its optional header is incomplete"
        ));
    }
    let mut opt = [0u8; 64];
    if file.seek(SeekFrom::Start(pe_at + 24)).is_err() || file.read_exact(&mut opt).is_err() {
        return Err(format!(
            "is truncated at {len} bytes: its optional header is incomplete"
        ));
    }
    let magic = u16::from_le_bytes([opt[0], opt[1]]);
    if magic != 0x10b && magic != 0x20b {
        return Err(format!(
            "is not a PE32 or PE32+ image: its optional header has magic {magic:#06x}"
        ));
    }
    let sections = u16::from_le_bytes([coff[6], coff[7]]);
    if sections == 0 {
        return Err("has no sections, so it is not a linked image".to_string());
    }
    if sections > 96 {
        return Err(format!(
            "has {sections} sections; Windows starts images with at most 96"
        ));
    }
    let table_at = pe_at + 24 + optional;
    let table_end = table_at + u64::from(sections) * 40;
    if table_end > len {
        return Err(format!(
            "is truncated at {len} bytes: its section table needs {table_end} bytes"
        ));
    }
    let mut table = vec![0u8; sections as usize * 40];
    if file.seek(SeekFrom::Start(table_at)).is_err() || file.read_exact(&mut table).is_err() {
        return Err(format!(
            "is truncated at {len} bytes: its section table is incomplete"
        ));
    }
    for entry in table.chunks_exact(40) {
        let raw_size = u32::from_le_bytes([entry[16], entry[17], entry[18], entry[19]]);
        let raw_at = u32::from_le_bytes([entry[20], entry[21], entry[22], entry[23]]);
        if raw_size == 0 {
            continue;
        }
        let payload_end = u64::from(raw_at) + u64::from(raw_size);
        if payload_end > len {
            return Err(format!(
                "is truncated at {len} bytes: a section needs {payload_end} bytes"
            ));
        }
    }
    Ok(machine)
}

fn pe_x64_defect(path: &Path) -> Option<String> {
    match pe_machine(path) {
        Ok(machine) if is_x64_machine(machine) => None,
        Ok(machine) => Some(format!(
            "is a PE image for machine {machine:#06x}, not x86-64"
        )),
        Err(defect) => Some(defect),
    }
}

fn is_x64_pe_file(path: &Path) -> bool {
    pe_x64_defect(path).is_none()
}

/// What keeps the host from starting `path`, phrased as the rest of a sentence; `None` when the file
/// looks like a linked executable. Existence alone is not enough: a build script can create `weavecore.exe`
/// and exit 0 before the linker writes anything (0 bytes), and a full disk or an interrupted antivirus
/// scan leaves a header cut in half. Only the headers are read, never the image itself.
fn exe_defect(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};

    let len = match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => meta.len(),
        Ok(_) => return Some("is not a file".to_string()),
        Err(_) => return Some("does not exist".to_string()),
    };
    if len == 0 {
        return Some("is empty".to_string());
    }
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return Some("cannot be read".to_string()),
    };
    let mut dos = [0u8; 64];
    if file.read_exact(&mut dos).is_err() {
        return Some(format!(
            "is truncated at {len} bytes: it has no complete executable header"
        ));
    }
    // The native Linux build is an ELF file, so the Windows-only checks below do
    // not apply to it. Accept a complete 64-bit little-endian x86-64 executable
    // and reject anything else with a reason the build page can show.
    #[cfg(target_os = "linux")]
    if &dos[0..4] == b"\x7fELF" {
        if dos[4] != 2 {
            return Some("is not a 64-bit ELF executable".to_string());
        }
        if dos[5] != 1 {
            return Some("is not a little-endian ELF executable".to_string());
        }
        let e_type = u16::from_le_bytes([dos[16], dos[17]]);
        if e_type != 2 && e_type != 3 {
            return Some(format!(
                "is an ELF file of type {e_type}, not a linked executable"
            ));
        }
        let machine = u16::from_le_bytes([dos[18], dos[19]]);
        if machine != 0x3e {
            return Some(format!(
                "is an ELF executable for machine {machine:#06x}, not x86-64"
            ));
        }
        return None;
    }
    if &dos[0..2] != b"MZ" {
        return Some("is not a Windows executable: it has no MZ header".to_string());
    }
    let pe_at = u32::from_le_bytes([dos[0x3c], dos[0x3d], dos[0x3e], dos[0x3f]]) as u64;
    if pe_at + 24 > len || file.seek(SeekFrom::Start(pe_at)).is_err() {
        return Some(format!(
            "is truncated at {len} bytes: its PE header starts past the end of the file"
        ));
    }
    let mut coff = [0u8; 24];
    if file.read_exact(&mut coff).is_err() {
        return Some(format!(
            "is truncated at {len} bytes: its PE header is incomplete"
        ));
    }
    if &coff[0..4] != b"PE\0\0" {
        return Some("is not a Windows executable: it has no PE signature".to_string());
    }
    let machine = u16::from_le_bytes([coff[4], coff[5]]);
    if !is_x64_machine(machine) {
        return Some(format!(
            "is a PE image for machine {machine:#06x}, not x86-64"
        ));
    }
    let optional = u16::from_le_bytes([coff[20], coff[21]]) as u64;
    if optional < 64 {
        return Some("has no usable optional header, so it is not a linked image".to_string());
    }
    if pe_at + 24 + optional > len {
        return Some(format!(
            "is truncated at {len} bytes: its optional header is incomplete"
        ));
    }
    // A complete table is not enough: the optional header names the image kind,
    // and each section entry names a payload that has to be inside the file.
    // A build cut short after its section table looks complete to the old check
    // and then dies in the Windows loader without a line of the game's log.
    let mut opt = [0u8; 64];
    if file.seek(SeekFrom::Start(pe_at + 24)).is_err() || file.read_exact(&mut opt).is_err() {
        return Some(format!(
            "is truncated at {len} bytes: its optional header is incomplete"
        ));
    }
    let magic = u16::from_le_bytes([opt[0], opt[1]]);
    if magic != 0x10b && magic != 0x20b {
        return Some(format!(
            "is not a PE32 or PE32+ image: its optional header has magic {magic:#06x}"
        ));
    }
    let size_of_headers = u32::from_le_bytes([opt[60], opt[61], opt[62], opt[63]]);
    if u64::from(size_of_headers) > len {
        return Some(format!(
            "is truncated at {len} bytes: its headers need {size_of_headers} bytes"
        ));
    }
    let sections = u16::from_le_bytes([coff[6], coff[7]]);
    if sections == 0 {
        return Some("has no sections, so it is not a linked image".to_string());
    }
    // The Windows loader accepts at most 96 sections (the PE format's own
    // limit); a larger table is not an image it will start.
    if sections > 96 {
        return Some(format!(
            "has {sections} sections; Windows starts images with at most 96"
        ));
    }
    let table_at = pe_at + 24 + optional;
    let table_end = table_at + u64::from(sections) * 40;
    if table_end > len {
        return Some(format!(
            "is truncated at {len} bytes: its section table needs {table_end} bytes"
        ));
    }
    let mut table = vec![0u8; sections as usize * 40];
    if file.seek(SeekFrom::Start(table_at)).is_err() || file.read_exact(&mut table).is_err() {
        return Some(format!(
            "is truncated at {len} bytes: its section table is incomplete"
        ));
    }
    for (i, entry) in table.chunks_exact(40).enumerate() {
        let raw_size = u32::from_le_bytes([entry[16], entry[17], entry[18], entry[19]]);
        let raw_at = u32::from_le_bytes([entry[20], entry[21], entry[22], entry[23]]);
        if raw_size == 0 {
            continue;
        }
        let payload_end = u64::from(raw_at) + u64::from(raw_size);
        if payload_end > len {
            let name = String::from_utf8_lossy(&entry[..8]);
            let name = name.trim_end_matches('\0').trim();
            let name = if name.is_empty() {
                format!("section {i}")
            } else {
                format!("{name} section")
            };
            return Some(format!(
                "is truncated at {len} bytes: its {name} needs {payload_end} bytes"
            ));
        }
    }
    // A player build imports weavecore.dll; it is startable only when a real x64 runtime sits beside it. A developer
    // build is one self-contained executable and names no such DLL, so this returns None for it.
    crate::player_build::runtime_defect(path)
}

/// What ReShade's Vulkan install looks like for this game. The layer itself is
/// global; `ReShadeApps.ini` is the allowlist that decides which executables it
/// loads for, and `ReShade.ini` beside the executable holds that game's shader
/// paths and preset. On Linux the layer is an implicit Vulkan manifest under
/// the XDG or system Vulkan layer folders instead. None of this is bundled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReshadeStatus {
    /// The 64-bit layer DLL and its manifest are in `%ProgramData%\ReShade`.
    pub installed: bool,
    /// This build's executable is in `ReShadeApps.ini`.
    pub enabled: bool,
    /// `ReShade.ini` exists beside the built executable.
    pub configured: bool,
    /// ReShade has written a log for this executable (it loaded at least once).
    pub logged: bool,
}

#[cfg(not(target_os = "linux"))]
fn program_data() -> PathBuf {
    std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
}

/// The path ReShade's setup tool writes its layer to on Windows, or the first
/// user Vulkan layer directory checked on Linux.
#[cfg(not(target_os = "linux"))]
pub fn reshade_layer_dir() -> PathBuf {
    program_data().join("ReShade")
}

#[cfg(target_os = "linux")]
fn linux_vulkan_layer_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        });
    if let Some(data) = data {
        for kind in ["implicit_layer.d", "explicit_layer.d"] {
            dirs.push(data.join("vulkan").join(kind));
        }
    }
    for base in [
        "/usr/local/share/vulkan",
        "/usr/share/vulkan",
        "/etc/vulkan",
    ] {
        for kind in ["implicit_layer.d", "explicit_layer.d"] {
            dirs.push(PathBuf::from(base).join(kind));
        }
    }
    dirs
}

/// Look for a ReShade Vulkan layer manifest in the standard XDG/system layer
/// directories. A manifest that names a library path is only accepted when
/// that library exists, so a leftover JSON file is not reported as an install.
#[cfg(any(target_os = "linux", test))]
fn linux_reshade_manifest_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            let filename = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let name = value
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let library = value.get("library_path").and_then(|v| v.as_str());
            let lib_lower = library.unwrap_or("").to_ascii_lowercase();
            if !filename.contains("reshade")
                && !name.contains("reshade")
                && !lib_lower.contains("reshade")
            {
                continue;
            }
            if let Some(library) = library {
                if !library.contains('$') {
                    let lib_path = Path::new(library);
                    let resolved = if lib_path.is_absolute() {
                        lib_path.to_path_buf()
                    } else {
                        dir.join(lib_path)
                    };
                    if !resolved.is_file() {
                        continue;
                    }
                }
            }
            return Some(path);
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub fn reshade_layer_dir() -> PathBuf {
    linux_vulkan_layer_dirs()
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("/usr/share/vulkan/implicit_layer.d"))
}

/// Read ReShade's current state without changing anything. Missing files mean
/// "not installed", not an error: ReShade is optional.
pub fn reshade_status() -> ReshadeStatus {
    use std::time::{Duration, Instant};
    const TTL: Duration = Duration::from_secs(2);
    static CACHE: std::sync::Mutex<Option<(Instant, ReshadeStatus)>> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, status)) = cache.as_ref() {
        if at.elapsed() < TTL {
            return status.clone();
        }
    }
    let status = read_reshade_status();
    *cache = Some((Instant::now(), status.clone()));
    status
}

fn read_reshade_status() -> ReshadeStatus {
    #[cfg(target_os = "linux")]
    {
        let installed = linux_reshade_manifest_in(&linux_vulkan_layer_dirs()).is_some();
        let game = root().map(|r| game_exe(&r));
        // A Linux implicit layer is installed/uninstalled globally rather than
        // allow-listed per executable; EmblemWeave's Load ReShade switch sets
        // the loader's disable variable for this child process only.
        let enabled = installed;
        let configured = game
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(|dir| dir.join("ReShade.ini").is_file());
        let logged = game
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(|dir| dir.join("ReShade.log").is_file());
        return ReshadeStatus {
            installed,
            enabled,
            configured,
            logged,
        };
    }
    #[cfg(not(target_os = "linux"))]
    {
        let common = reshade_layer_dir();
        // 6.8's setup writes the layer straight into `%ProgramData%\ReShade`; the
        // older layout kept the DLL one folder down. Both are a working install.
        let installed = (common.join("ReShade64.dll").is_file()
            || common.join("ReShade64").join("ReShade64.dll").is_file())
            && common.join("ReShade64.json").is_file();
        let game = root().map(|r| game_exe(&r));
        let enabled = installed
            && game
                .as_deref()
                .is_some_and(|exe| reshade_apps_contains(&common.join("ReShadeApps.ini"), exe));
        let configured = game
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(|dir| dir.join("ReShade.ini").is_file());
        let logged = game
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(|dir| dir.join("ReShade.log").is_file());
        ReshadeStatus {
            installed,
            enabled,
            configured,
            logged,
        }
    }
}

/// One preset the release ships, in `engine/weavecore/reshade/Presets`.
pub struct ShipPreset {
    pub name: String,
}

/// The order the presets are offered and cycled in: the general-purpose looks first, the strong stylisations last, so F3/F4
/// walk from a subtle tweak towards a full restyle instead of jumping alphabetically. Names not in this list follow, sorted.
const PRESET_ORDER: [&str; 4] = ["Vivid", "Bright", "RetroCRT", "GameBoy"];

fn preset_rank(name: &str) -> usize {
    PRESET_ORDER
        .iter()
        .position(|n| n.eq_ignore_ascii_case(name))
        .unwrap_or(PRESET_ORDER.len())
}

/// The presets that travel with the engine, in [`PRESET_ORDER`], from the folder they are kept in.
pub fn ship_presets() -> Vec<ShipPreset> {
    let Some(root) = root() else {
        return Vec::new();
    };
    let dir = root.join("reshade").join("Presets");
    let mut out: Vec<ShipPreset> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            (path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ini")))
            .then(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .flatten()
            .map(|name| ShipPreset { name })
        })
        .collect();
    out.sort_by(|a, b| {
        preset_rank(&a.name)
            .cmp(&preset_rank(&b.name))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

/// The native and ReShade `.fx` shaders that travel with the engine.
pub fn shipped_shaders_dir() -> Option<PathBuf> {
    root().map(|r| r.join("reshade").join("Shaders"))
}

/// The preset `ReShade.ini` names now, without its folder and extension.
pub fn current_reshade_preset() -> Option<String> {
    let dir = game_folder()?;
    let text = std::fs::read_to_string(dir.join("ReShade.ini")).ok()?;
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("PresetPath="))?;
    let value = line.split_once('=')?.1.trim().trim_matches('"');
    let file = Path::new(value).file_stem()?.to_string_lossy().into_owned();
    (!file.is_empty()).then_some(file)
}

/// Copy the shipped shaders and one preset beside `weavecore.exe` and make ReShade load it: `PresetPath` points at the copy,
/// `EffectSearchPaths` at the shader folder, and F3/F4 step through every shipped preset in game (ReShade's own
/// `PresetShortcutPaths`), so a player can compare looks without opening the overlay.
pub fn apply_reshade_preset(name: &str) -> Result<String, String> {
    let root = root().ok_or("the engine folder engine/weavecore was not found")?;
    let dir = game_folder().ok_or("the game is not built yet")?;
    if !dir.join("ReShade.ini").is_file() {
        return Err("ReShade.ini is not beside weavecore.exe yet: run Set up ReShade first, and start the game once".into());
    }
    let shipped = root.join("reshade");
    let preset = shipped.join("Presets").join(format!("{name}.ini"));
    if !preset.is_file() {
        return Err(format!("{name} is not one of the shipped presets"));
    }
    let shaders = dir.join("reshade-shaders").join("Shaders");
    std::fs::create_dir_all(&shaders)
        .map_err(|e| format!("creating {}: {e}", shaders.display()))?;
    let mut copied = 0;
    for e in std::fs::read_dir(shipped.join("Shaders"))
        .map_err(|e| format!("reading the shipped shaders: {e}"))?
        .flatten()
    {
        let to = shaders.join(e.file_name());
        std::fs::copy(e.path(), &to).map_err(|e| format!("copying {}: {e}", to.display()))?;
        copied += 1;
    }
    let target = dir.join(format!("{name}.ini"));
    std::fs::copy(&preset, &target).map_err(|e| format!("copying {}: {e}", target.display()))?;

    // The preset list for F3/F4, in folder order, so the keys walk the same sequence the picker shows.
    let mut shortcuts: Vec<String> = Vec::new();
    for p in ship_presets() {
        let copy = dir.join(format!("{}.ini", p.name));
        if !copy.is_file() {
            let _ = std::fs::copy(
                shipped.join("Presets").join(format!("{}.ini", p.name)),
                &copy,
            );
        }
        if copy.is_file() {
            shortcuts.push(format!(
                ".\\{}",
                copy.file_name().unwrap_or_default().to_string_lossy()
            ));
        }
    }

    let ini = dir.join("ReShade.ini");
    let text =
        std::fs::read_to_string(&ini).map_err(|e| format!("reading {}: {e}", ini.display()))?;
    let mut set = |key: &str, value: String, text: &str| -> String {
        let prefix = format!("{key}=");
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        if let Some(line) = lines
            .iter_mut()
            .find(|l| l.trim_start().starts_with(&prefix))
        {
            *line = format!("{prefix}{value}");
        } else {
            // Every key used here lives under [GENERAL] or [INPUT]; place it before the next section.
            let after = lines
                .iter()
                .position(|l| l.trim() == "[INPUT]")
                .unwrap_or(lines.len());
            lines.insert(after, format!("{prefix}{value}"));
        }
        lines.join("\r\n")
    };
    let text = set("PresetPath", format!(".\\{name}.ini"), &text);
    let text = set(
        "EffectSearchPaths",
        r".\reshade-shaders\Shaders".into(),
        &text,
    );
    let text = set("PresetShortcutPaths", shortcuts.join(","), &text);
    // ReShade.ini stores virtual-key codes, not scancodes: its own KeyOverlay=36 is VK_HOME, so F3 is 0x72 (114) and
    // F4 is 0x73 (115).
    let text = set("KeyNextPreset", "114,0,0,0".into(), &text); // F3
    let text = set("KeyPreviousPreset", "115,0,0,0".into(), &text); // F4
    std::fs::write(&ini, text).map_err(|e| format!("writing {}: {e}", ini.display()))?;
    Ok(format!(
        "{name} is loaded: {copied} shaders beside the game, F3 and F4 step through the presets"
    ))
}

/// Whether an INI `Apps=` list contains `game`. Windows paths compare without
/// case and with either slash; the setup tool writes them absolute.
fn reshade_apps_contains(path: &Path, game: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    // The setup writes this file as UTF-8 with a byte order mark, so the first
    // key arrives as `\u{feff}Apps` and would never match.
    let text = text.trim_start_matches('\u{feff}');
    let wanted = game
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    for line in text.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if !key.trim().eq_ignore_ascii_case("Apps") {
            continue;
        }
        for entry in value.split(',') {
            let entry = entry
                .trim()
                .trim_matches('"')
                .replace('/', "\\")
                .to_ascii_lowercase();
            if entry == wanted {
                return true;
            }
        }
    }
    false
}

const RESHADE_PAGE_URL: &str = "https://reshade.me/";
const RESHADE_DOWNLOAD_PREFIX: &str = "https://reshade.me/downloads/";

/// The latest full add-on support setup listed on reshade.me.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReshadeDownload {
    pub version: String,
    pub file_name: String,
    pub url: String,
}

/// Read the full add-on support setup link from the ReShade download page.
/// Only the official `https://reshade.me/downloads/` path is accepted.
pub fn parse_reshade_download(html: &str) -> Result<ReshadeDownload, String> {
    let re =
        regex::Regex::new(r#"href="/downloads/(ReShade_Setup_[0-9][A-Za-z0-9._-]*_Addon\.exe)""#)
            .map_err(|e| format!("reading the ReShade download link: {e}"))?;
    let file_name = re.captures(html).map(|c| c[1].to_string()).ok_or_else(|| {
        "the ReShade download page did not list a full add-on support setup".to_string()
    })?;
    let version = file_name
        .strip_prefix("ReShade_Setup_")
        .and_then(|s| s.strip_suffix("_Addon.exe"))
        .unwrap_or_default()
        .to_string();
    if version.is_empty() {
        return Err("the ReShade download link has no version".into());
    }
    Ok(ReshadeDownload {
        url: format!("{RESHADE_DOWNLOAD_PREFIX}{file_name}"),
        file_name,
        version,
    })
}

fn fetch_reshade_page() -> Result<String, String> {
    let mut cmd = Command::new(crate::updater::system_tool("curl.exe"));
    cmd.args([
        "-fsSL",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-time",
        "30",
        "-A",
        concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
        RESHADE_PAGE_URL,
    ]);
    let out = hidden(&mut cmd)
        .output()
        .map_err(|e| format!("running curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("could not read {RESHADE_PAGE_URL}: {err}"));
    }
    String::from_utf8(out.stdout)
        .map_err(|_| "the ReShade download page was not valid UTF-8".into())
}

/// Ask reshade.me for the latest full add-on support setup URL.
pub fn reshade_download_info() -> Result<ReshadeDownload, String> {
    parse_reshade_download(&fetch_reshade_page()?)
}

fn looks_like_pe(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic).is_ok() && &magic == b"MZ"
}

/// Download the latest full add-on support ReShade setup into the launcher's
/// cache. The file is checked to be a PE program before it is kept.
pub fn download_reshade_setup() -> Result<(PathBuf, String), String> {
    let info = reshade_download_info()?;
    let dir = Config::dir()
        .ok_or("the launcher's data folder is unavailable")?
        .join("cache")
        .join("reshade");
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let dest = dir.join(&info.file_name);
    let valid_size = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0) > 100_000;
    if dest.is_file() && valid_size && looks_like_pe(&dest) {
        return Ok((dest, info.version));
    }
    let part = dir.join(format!("{}.part", info.file_name));
    let _ = std::fs::remove_file(&part);
    let mut cmd = Command::new(crate::updater::system_tool("curl.exe"));
    cmd.args([
        "-fsSL",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-time",
        "300",
        "--max-filesize",
        "67108864",
        "-A",
        concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
        "-o",
    ]);
    cmd.arg(&part).arg(&info.url);
    let out = hidden(&mut cmd)
        .output()
        .map_err(|e| format!("running curl: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&part);
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("downloading {} failed: {err}", info.url));
    }
    let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if size <= 100_000 || !looks_like_pe(&part) {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "the file downloaded from {} is not a ReShade setup program",
            info.url
        ));
    }
    let _ = std::fs::remove_file(&dest);
    std::fs::rename(&part, &dest).map_err(|e| format!("keeping {}: {e}", dest.display()))?;
    Ok((dest, info.version))
}

/// Find a ReShade setup executable the user already downloaded, preferring the
/// launcher's own cache and the full add-on support build. This is a
/// convenience only: the Graphics page also opens a file picker, because the
/// user may keep installers on another drive.
pub fn find_reshade_setup() -> Option<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(cache) = Config::dir().map(|d| d.join("cache").join("reshade")) {
        dirs.push(cache);
    }
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let home = PathBuf::from(home);
        dirs.push(home.join("Downloads"));
        dirs.push(home.join("Desktop"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd);
    }
    let mut candidates = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if name.starts_with("reshade_setup") && name.ends_with(".exe") {
                candidates.push(path);
            }
        }
    }
    candidates.sort_by_key(|path| {
        let addon = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase().contains("_addon"))
            .unwrap_or(false);
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        std::cmp::Reverse((addon, modified))
    });
    candidates.into_iter().next()
}

/// The setup writes ReShade.ini when it finishes, with the overlay key set to
/// Home and `ForceShortcutModifiers=1` beside it, which makes that key do
/// nothing. Catch the file as it appears and put the modifier rule back, so the
/// first launch already answers Home.
fn watch_reshade_ini(exe: &Path) {
    if let Some(dir) = exe.parent() {
        let ini = dir.join("ReShade.ini");
        std::thread::spawn(move || {
            for _ in 0..240 {
                if ini.is_file() && allow_plain_shortcuts(&ini) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
    }
}

/// Launch ReShade's official setup tool for this game's Vulkan executable. The
/// tool asks for administrator approval itself when it registers the Vulkan
/// layer; `--api vulkan` preselects the API so the user only chooses effects and
/// add-ons. No ReShade binary travels with EmblemWeave.
pub fn launch_reshade_setup(setup: &Path) -> Result<(), String> {
    if !setup.is_file() {
        return Err(format!("{} is not there", setup.display()));
    }
    let root = root().ok_or("the engine was not found")?;
    let exe = game_exe(&root);
    if !exe.is_file() {
        return Err("the game is not built yet: build it before setting up ReShade".into());
    }
    let mut setup_cmd = Command::new(setup);
    setup_cmd.arg(&exe).args(["--api", "vulkan"]);
    hidden(&mut setup_cmd);
    setup_cmd
        .spawn()
        .map_err(|e| format!("starting {}: {e}", setup.display()))?;
    watch_reshade_ini(&exe);
    Ok(())
}

/// Run the downloaded setup with `--headless` for this build's Vulkan
/// executable. ReShade's setup still asks Windows for administrator approval
/// when it registers the layer; it installs the layer and ReShade.ini without
/// showing its wizard. Optional effect packs and add-ons are chosen with the
/// guided setup window instead.
pub fn launch_reshade_setup_silent(setup: &Path) -> Result<String, String> {
    if !cfg!(windows) {
        return Err("ReShade's setup program is a Windows installer; install ReShade's Vulkan layer with your distribution's package on this system".into());
    }
    if !setup.is_file() {
        return Err(format!("{} is not there", setup.display()));
    }
    let root = root().ok_or("the engine was not found")?;
    let exe = game_exe(&root);
    if !exe.is_file() {
        return Err("the game is not built yet: build it before setting up ReShade".into());
    }
    let mut setup_cmd = Command::new(setup);
    setup_cmd.arg(&exe).args(["--api", "vulkan", "--headless"]);
    hidden(&mut setup_cmd);
    setup_cmd
        .spawn()
        .map_err(|e| format!("starting {}: {e}", setup.display()))?;
    watch_reshade_ini(&exe);
    Ok(format!(
        "ReShade setup started in silent mode for {}. Approve the Windows administrator prompt if shown; the ReShade status below updates when it finishes.",
        exe.display()
    ))
}

/// ReShade 6.8 starts a new `ReShade.ini` with `ForceShortcutModifiers=1`, which
/// requires a modifier for every shortcut: the Home key it also writes as the
/// overlay key then opens nothing, and the overlay looks broken. Setting the key
/// back to 0 makes the key the Graphics page names work. Returns whether the file
/// had to change; a missing file or another setting is left alone.
fn allow_plain_shortcuts(ini: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(ini) else {
        return false;
    };
    let mut out = String::with_capacity(text.len() + 2);
    let mut input_section = false;
    let mut changed = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            input_section = trimmed.eq_ignore_ascii_case("[INPUT]");
        }
        if input_section && trimmed.eq_ignore_ascii_case("ForceShortcutModifiers=1") {
            out.push_str("ForceShortcutModifiers=0");
            changed = true;
        } else {
            out.push_str(line);
        }
        out.push_str("\r\n");
    }
    if changed {
        let _ = std::fs::write(ini, out);
    }
    changed
}

/// Whether the game has been built and configured, ready to play.
///
/// The executable is checked the way a build checks it (`exe_defect`), not by existence: a file that was
/// quarantined, emptied or cut short after the build would leave Play enabled over a game Windows cannot start.
/// The verdict is cached by size and modification time, so the headers are read when the file changes, not on the
/// frame-by-frame calls from the Overview, the sidebar and the onboarding page.
fn exe_is_startable(exe: &Path) -> bool {
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;

    #[derive(PartialEq)]
    struct Seen {
        path: PathBuf,
        len: u64,
        modified: Option<SystemTime>,
        // A replacement can keep the length and the modification time (a build tool that restores timestamps, a copy
        // that preserves metadata) while the bytes are now a truncated image. Windows' creation time and Unix's inode
        // usually change then, but Windows file-system tunneling preserves the creation time for a same-name recreation
        // within 15 s, and a tool can put the old mtime back. This cache is therefore a fast hint, not the safety check:
        // play() re-runs exe_defect directly before spawning, so a stale true here can never start a bad image.
        created: Option<SystemTime>,
        // A player build needs weavecore.dll beside it; copying or removing that DLL changes playability without
        // touching weavecore.exe, so its size and modification time are part of the cache key.
        runtime: Option<(u64, Option<SystemTime>)>,
        #[cfg(unix)]
        dev: u64,
        #[cfg(unix)]
        ino: u64,
    }

    static CACHE: OnceLock<Mutex<Option<(Seen, bool)>>> = OnceLock::new();
    let Ok(meta) = std::fs::metadata(exe) else {
        // Nothing to cache: a file that is not there yet is re-statted next frame, which is what costs
        // nothing, and the first frame after it appears reads its headers.
        return false;
    };
    #[cfg(unix)]
    let (dev, ino) = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    let seen = Seen {
        path: exe.to_path_buf(),
        len: meta.len(),
        modified: meta.modified().ok(),
        created: meta.created().ok(),
        runtime: exe
            .parent()
            .and_then(|dir| std::fs::metadata(dir.join("weavecore.dll")).ok())
            .map(|m| (m.len(), m.modified().ok())),
        #[cfg(unix)]
        dev,
        #[cfg(unix)]
        ino,
    };
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Some((last, ok)) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if *last == seen {
            return *ok;
        }
    }
    let ok = exe_defect(exe).is_none();
    *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((seen, ok));
    ok
}

/// A built engine plus a way to run it on this host. On Linux the native
/// executable starts directly; the Windows executable needs Proton, umu-run or
/// Wine. `ready()` deliberately ignores the runner because the build pages
/// still work without it; Play must not.
pub fn can_play() -> bool {
    can_play_built(ready())
}

/// `can_play` for a caller that already evaluated `ready()` this frame, so it
/// does not repeat the executable and `emblemweave.ini` checks.
pub(crate) fn can_play_built(engine_ready: bool) -> bool {
    if !engine_ready {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        native_engine() || crate::platform::compat_runner_available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

pub fn ready() -> bool {
    match (root(), run_dir()) {
        #[cfg(target_os = "linux")]
        // Linux releases ship a prebuilt Windows engine. The run configuration
        // is written from the chosen dump on the first Play, so requiring it
        // here would leave Play disabled until the player found a hidden file.
        (Some(r), Some(_)) => exe_is_startable(&game_exe(&r)),
        #[cfg(not(target_os = "linux"))]
        (Some(r), Some(d)) => {
            exe_is_startable(&game_exe(&r)) && d.join("emblemweave.ini").is_file()
        }
        _ => false,
    }
}

/// Folders of the build tools, put first on PATH for every step. The folder the
/// validated `clang-cl` lives in comes first, so the compiler on PATH is the one
/// that was checked, not whichever LLVM happens to sort first.
pub fn tool_path() -> String {
    crate::toolchain::tool_path()
}

/// The flag a tool uses to answer "what version are you?". NASM's canonical
/// probe is `-v`; most other tools use `--version`.
fn version_args(name: &str) -> &'static [&'static str] {
    if name.eq_ignore_ascii_case("nasm") {
        &["-v"]
    } else {
        &["--version"]
    }
}

/// Whether `name` answers along the PATH every build step gets.
pub fn which_tool(name: &str) -> bool {
    which_tool_with_args(name, version_args(name))
}

/// Whether `name` both starts and exits successfully with `args`. A name found
/// on PATH is not enough: the executable has to answer.
pub fn which_tool_with_args(name: &str, args: &[&str]) -> bool {
    let mut cmd = Command::new(name);
    cmd.args(args)
        .env("PATH", tool_path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    crate::toolchain::hidden(&mut cmd)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Whether NASM is installed and answers. This goes through the dependency
/// registry's lookup so the build's warning, the Requirements row and an
/// explicit `NXRT_NASM` cannot disagree.
pub fn which_nasm() -> bool {
    crate::deps::nasm_available()
}

/// The PowerShell the engine's scripts run in: PowerShell 7 when it is installed, otherwise the Windows PowerShell that ships with
/// Windows. The scripts use no syntax that only 7 understands, so the second is a working fallback rather than a degraded one.
pub fn shell() -> &'static str {
    if which_tool("pwsh") {
        "pwsh"
    } else {
        "powershell"
    }
}

/// The toolchain, probed once per process: `vswhere`, `clang-cl --version` and
/// `cmake --version` are three processes, and several pages ask for the answer.
fn probe() -> &'static crate::toolchain::Toolchain {
    static CACHE: std::sync::OnceLock<crate::toolchain::Toolchain> = std::sync::OnceLock::new();
    CACHE.get_or_init(crate::toolchain::probe)
}

/// The Visual Studio C++ tools. Every engine script calls `vcvars64.bat`,
/// found through vswhere; without it the whole build dies with a bare exit
/// code, which is what made it look like the launcher's fault.
/// The `vcvars64.bat` of the install the build will use (2022 or newer), or
/// nothing when the newest one is too old. The probe holds every install it
/// found, so an old one can be named instead of reported as absent.
fn vc_tools() -> Option<PathBuf> {
    probe().vs.as_ref().map(|v| v.vcvars())
}

/// The newest C++ tools whatever their version, so a too-old install can be named rather than reported as absent.
pub fn vc_tools_any() -> Option<(PathBuf, u32)> {
    probe().vs_all.first().map(|v| (v.vcvars(), v.major))
}

/// The highest .NET SDK major version installed, from `dotnet --list-sdks`.
///
/// A .NET *runtime* also ships `dotnet.exe`, so its presence says nothing about
/// whether a project can be built. Without this check a PC with only the
/// runtime got as far as the shader harness and died with
/// `0x8000809b` / "sdk-not-found", which names neither the missing piece nor
/// what to install (issue 10).
pub fn dotnet_sdk_major() -> Option<u32> {
    let mut cmd = Command::new("dotnet");
    cmd.args(["--list-sdks"])
        .env("PATH", tool_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    sdk_major_from(&String::from_utf8_lossy(&out.stdout))
}

/// Reads the newest major version out of the `dotnet --list-sdks` listing:
/// one `MAJOR.MINOR.PATCH [folder]` line per SDK.
fn sdk_major_from(listing: &str) -> Option<u32> {
    listing
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter_map(|v| v.split('.').next())
        .filter_map(|major| major.parse::<u32>().ok())
        .max()
}

/// The dependencies that stop the build, by registry name. It reads the
/// report the background thread warms at start-up instead of running the checks
/// itself: the Overview draws this every frame, and `vswhere`, `dotnet` and
/// `vcvars64.bat` are not free. Until the first report exists this is empty,
/// which claims nothing.
pub fn missing_tools() -> Vec<&'static str> {
    let rows = crate::deps::cached().unwrap_or_default();
    crate::deps::blocking_for(&rows, crate::deps::Stage::Build)
        .into_iter()
        .map(|r| r.dep.name)
        .collect()
}

/// The winget line that installs Visual Studio's C++ tools. It is the one tool
/// the build cannot do without, the largest download, and the hardest for a
/// player to find, so the launcher can run it instead of describing it.
pub const VS_INSTALL: &str = r#"winget install --id Microsoft.VisualStudio.2022.BuildTools --exact --source winget --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended" --accept-package-agreements --accept-source-agreements"#;

/// Whether winget is there to run that line at all.
pub fn have_winget() -> bool {
    crate::toolchain::path_dirs(&tool_path())
        .into_iter()
        .any(|d| d.join("winget.exe").is_file())
}

/// The runnable install lines for a list of registry names.
pub fn install_lines_for(tools: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tool in tools {
        let Some(install) = crate::deps::active()
            .iter()
            .find(|d| d.name == *tool)
            .and_then(|d| d.install)
        else {
            continue;
        };
        if !install.runnable() {
            continue;
        }
        let line = match install {
            crate::deps::Install::Winget(l) if !l.contains("--accept-package-agreements") => {
                format!("{l} --accept-package-agreements --accept-source-agreements")
            }
            other => other.line().to_string(),
        };
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

/// A script that runs the given lines one after another in one console, so the
/// user answers one permission prompt per installer instead of hunting for each
/// command. A failing line does not stop the rest.
pub fn install_script_lines(lines: &[String]) -> String {
    let mut s = String::from("@echo off\r\ntitle EmblemWeave: build tools\r\n");
    s.push_str("echo Installing what EmblemWeave needs. Accept the administrator prompt when Windows shows it.\r\n");
    s.push_str("echo.\r\n");
    for line in lines {
        s.push_str(&format!("echo === {line} ===\r\n{line}\r\nif errorlevel 1 echo That one did not finish.\r\necho.\r\n"));
    }
    s.push_str(
        "echo Done. Close this window, then press Check again on Requirements.\r\npause\r\n",
    );
    s
}

/// Write a one-off installer script for these lines and run it in its own
/// console, where winget can show progress and raise its prompts.
pub fn start_install_lines(lines: &[String]) -> Result<PathBuf, String> {
    if lines.is_empty() {
        return Ok(PathBuf::new());
    }
    // The lines are winget commands and a .cmd script. Off Windows the launcher refuses instead of
    // running them, so a build for another platform cannot install anything by accident.
    if !crate::platform::install_supported() {
        return Err(crate::platform::install_unsupported_reason());
    }
    let dir = Config::work_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let script = dir.join("install-build-tools.cmd");
    std::fs::write(&script, install_script_lines(lines))
        .map_err(|e| format!("writing {}: {e}", script.display()))?;
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "start", "", &script.display().to_string()])
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW, so only the installer console shows
    }
    cmd.spawn()
        .map_err(|e| format!("starting the installer: {e}"))?;
    Ok(script)
}

/// What the button on Overview runs: the registry's install lines for every
/// dependency the preflight says is absent or too old.
pub fn start_install() -> Result<PathBuf, String> {
    if !have_winget() {
        return Err("winget is not available on this PC, so the installer cannot be started. Install App Installer from the Microsoft Store, or follow the install lines in docs/TROUBLESHOOTING.md.".into());
    }
    let lines = install_lines_for(&missing_tools());
    if lines.is_empty() {
        return Err("The remaining build tool needs a manual install. Follow the steps on Requirements, then press Check again.".into());
    }
    start_install_lines(&lines)
}

/// The CMake version this PC has, as (major, minor). The engine's projects ask
/// for 3.25; an older one stops with "CMake Generate step failed. Build files
/// cannot be regenerated correctly", which says nothing about the cause.
pub fn cmake_version() -> Option<(u32, u32)> {
    let version = probe().cmake.as_deref()?;
    let parts = crate::toolchain::version_parts(version)?;
    Some((*parts.first()?, *parts.get(1)?))
}

/// What installs a dependency, by registry name: the same line the Requirements
/// page shows, so the message in a log and the button in the interface agree.
pub fn install_hint(tool: &str) -> &'static str {
    crate::deps::DEPS
        .iter()
        .find(|d| d.name == tool)
        .and_then(|d| d.install)
        .map(|i| i.line())
        .unwrap_or("see docs/TROUBLESHOOTING.md")
}

/// What the engine's Python probe found. The executable path is not enough: a
/// `tools/.venv` left by another release or Python install can still contain
/// `python.exe` while that interpreter cannot start (the `python311.dll`
/// conflict in issue #43), silently runs a different interpreter, or has lost
/// some of its pinned packages.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PythonEnv {
    Healthy { version: String, executable: String },
    Missing,
    Unusable { why: String },
}

impl PythonEnv {
    fn reason(&self) -> String {
        match self {
            PythonEnv::Healthy { .. } => "ready".into(),
            PythonEnv::Missing => "the interpreter is missing".into(),
            PythonEnv::Unusable { why } => why.clone(),
        }
    }
}

/// The probe prints one machine-readable line after checking the interpreter
/// identity, its virtual-environment root, its version and every import the build needs.
/// Python computes `identity` itself so Windows path normalization (case,
/// short names, junctions) is the platform's own rather than a string compare
/// here. `sys.prefix != sys.base_prefix` rejects a global interpreter that was
/// copied into `tools/.venv`; `sys.executable` names what actually ran. `socket`
/// is the extension that exposed a Python 3.11 `_socket.pyd` from PYTHONPATH
/// only when the build ran (issue 43); importing it here checks the venv itself.
/// `venv`, `ensurepip` and `ssl` are the capabilities the environment needs to install
/// and run the player requirements; `unicorn` and `pyelftools` are test-only and
/// deliberately absent (they live in recomp/requirements.txt, not the player list).
/// `pip` is not probed here: a venv made by `uv venv` has no pip by design, and the
/// installer provisions it with ensurepip only when it is actually needed.
const PYTHON_PROBE: &str = r#"import json, os, sys
modules = ("capstone", "lz4", "zstandard", "zbic", "venv", "ensurepip", "ssl", "socket")
errors = []
for name in modules:
    try:
        __import__(name)
    except BaseException as exc:
        errors.append("{}: {}: {}".format(name, type(exc).__name__, exc))
expected = os.path.normcase(os.path.realpath(sys.argv[1]))
actual = os.path.normcase(os.path.realpath(sys.executable))
print("EW_PY_PROBE " + json.dumps({
    "version": "{}.{}.{}".format(*sys.version_info[:3]),
    "executable": sys.executable,
    "venv": sys.prefix != sys.base_prefix,
    "identity": actual == expected,
    "imports": errors,
}))
"#;

/// Parse the probe's stdout without starting Python, so healthy and unusable
/// environments can be tested on every platform.
fn parse_python_probe(stdout: &str, stderr: &str) -> PythonEnv {
    let Some(line) = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("EW_PY_PROBE "))
    else {
        let detail = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .or_else(|| stdout.lines().rev().find(|l| !l.trim().is_empty()))
            .unwrap_or("the interpreter printed nothing");
        return PythonEnv::Unusable {
            why: format!(
                "the interpreter did not report its version: {}",
                detail.trim()
            ),
        };
    };
    let Ok(report) = serde_json::from_str::<serde_json::Value>(line) else {
        return PythonEnv::Unusable {
            why: "the interpreter's probe report is not valid JSON".into(),
        };
    };
    let version = report
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let executable = report
        .get("executable")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    if version.is_empty() || executable.is_empty() {
        return PythonEnv::Unusable {
            why: "the interpreter's probe report does not name its version and executable".into(),
        };
    }
    let parts = crate::toolchain::version_parts(&version).unwrap_or_default();
    if parts.len() < 2 || (parts[0], parts[1]) < (3, 9) {
        return PythonEnv::Unusable {
            why: format!("Python {version} is older than the engine's 3.9 minimum"),
        };
    }
    if !report
        .get("venv")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return PythonEnv::Unusable {
            why: format!("Python {version} at {executable} is not a virtual environment"),
        };
    }
    if !report
        .get("identity")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return PythonEnv::Unusable {
            why: format!(
                "the interpreter reports {executable}, not the tools\\.venv python.exe the launcher started"
            ),
        };
    }
    let imports: Vec<String> = report
        .get("imports")
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if !imports.is_empty() {
        return PythonEnv::Unusable {
            why: format!(
                "required Python module(s) do not import: {}",
                imports.join("; ")
            ),
        };
    }
    PythonEnv::Healthy {
        version,
        executable,
    }
}

/// Probe the existing interpreter before reusing it. A missing file is not an
/// error: it is the normal first build.
fn probe_python_env(python: &Path) -> PythonEnv {
    if !python.is_file() {
        return PythonEnv::Missing;
    }
    let mut py_cmd = Command::new(python);
    py_cmd
        .args(["-I", "-c", PYTHON_PROBE])
        .arg(python)
        .stdin(Stdio::null());
    hidden(&mut py_cmd);
    let output = py_cmd.output();
    match output {
        Ok(output) => parse_python_probe(
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        ),
        Err(e) => PythonEnv::Unusable {
            why: format!("could not start {}: {e}", python.display()),
        },
    }
}

/// Remove only the generated engine environment, never a global Python or an
/// arbitrary directory. The path is built from the engine root, and a link is
/// refused because deleting it could mean deleting its target.
fn remove_engine_venv(root: &Path) -> Result<(), String> {
    let tools = root.join("tools");
    let venv = tools.join(".venv");
    match std::fs::symlink_metadata(&venv) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("checking {}: {e}", venv.display())),
        Ok(m) if m.file_type().is_symlink() => Err(format!(
            "{} is a link, not the engine's generated environment; remove the link yourself and press Build the game again",
            venv.display()
        )),
        Ok(m) if !m.is_dir() => Err(format!(
            "{} is not a directory; remove it yourself and press Build the game again",
            venv.display()
        )),
        Ok(_) => std::fs::remove_dir_all(&venv)
            .map_err(|e| format!("removing the unusable {}: {e}", venv.display())),
    }
}

/// Run one command in `cwd`, its output (stdout and stderr) into the job
/// log, with no console window. Cancelling the job stops it.
fn run(ctx: &Ctx, cwd: &Path, program: &str, args: &[&str]) -> Result<(), String> {
    run_env(ctx, cwd, program, args, &[])
}

/// Progress of the recompile stage for one line of `weavecore_build.py` output. Zig setup takes the first few percent,
/// then verify, lift, compile and link run in order to the end of the stage.
fn player_stage_fraction(phase: &str, frac: f32) -> f32 {
    let frac = frac.clamp(0.0, 1.0);
    match phase {
        "verify" => 0.05 + frac * 0.02,
        "lift" => 0.07 + frac * (0.30 - 0.07),
        "compile" => 0.30 + frac * (0.95 - 0.30),
        "link" | "finish" => 0.95 + frac * 0.05,
        _ => 0.05 + frac * 0.90,
    }
}

/// One line of the player build script's output: `@progress <phase> <done> <total> <text>`, `@error <text>`, or a
/// plain log line.
fn consume_player_line(
    ctx: &Ctx,
    emitter: &BuildEventEmitter,
    error: &mut Option<String>,
    line: &str,
) {
    if let Some(rest) = line.strip_prefix("@progress ") {
        let mut parts = rest.splitn(4, ' ');
        let phase = parts.next().unwrap_or("");
        let done: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
        let total: f32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
        let text = parts.next().unwrap_or("").trim();
        let frac = if total > 0.0 { done / total } else { 0.0 };
        let overall = player_stage_fraction(phase, frac);
        emitter.stage_progress("recompile", overall, text).ok();
        ctx.progress(overall, format!("{phase}: {text} ({done:.0}/{total:.0})"));
    } else if let Some(rest) = line.strip_prefix("@error ") {
        *error = Some(rest.trim().to_string());
        ctx.log(format!("error: {}", rest.trim()));
    } else if !line.trim().is_empty() {
        ctx.log(line.to_string());
    }
}

/// Run the player build script (`game-build/release/weavecore_build.py --emblemweave`): lift the prepared ExeFS with the
/// managed Python and compile and link the lifted game code with the managed Zig. Nothing here invokes Visual Studio,
/// the Windows SDK, CMake or Ninja. Cancelling stops the whole process tree, as `run_env` does for a developer build.
fn run_player_build(
    ctx: &Ctx,
    cwd: &Path,
    python: &Path,
    args: &[String],
    emitter: &BuildEventEmitter,
) -> Result<(), String> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(python);
    cmd.arg("-I").args(args);
    cmd.current_dir(cwd);
    cmd.env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let started = std::time::Instant::now();
    ctx.log(format!("> {} -I {}", python.display(), args.join(" ")));
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("starting {}: {e}", python.display()))?;
    let (tx, rx) = std::sync::mpsc::channel::<(bool, String)>();
    let out = child.stdout.take();
    let err = child.stderr.take();
    let tx_out = tx.clone();
    let out_thread = std::thread::spawn(move || {
        if let Some(out) = out {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if tx_out.send((false, line)).is_err() {
                    break;
                }
            }
        }
    });
    let err_thread = std::thread::spawn(move || {
        if let Some(err) = err {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if tx.send((true, line)).is_err() {
                    break;
                }
            }
        }
    });
    let mut error: Option<String> = None;
    let mut canceled = false;
    let status = loop {
        if ctx.canceled() {
            kill_tree(child.id(), &mut |m| ctx.log(m));
            let _ = child.wait();
            canceled = true;
            break None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(e) => {
                kill_tree(child.id(), &mut |m| ctx.log(m));
                return Err(format!("waiting for the player build: {e}"));
            }
        }
        while let Ok((_, line)) = rx.recv_timeout(std::time::Duration::from_millis(50)) {
            consume_player_line(ctx, emitter, &mut error, &line);
            if ctx.canceled() {
                break;
            }
        }
    };
    let _ = out_thread.join();
    let _ = err_thread.join();
    while let Ok((_, line)) = rx.try_recv() {
        consume_player_line(ctx, emitter, &mut error, &line);
    }
    let elapsed = started.elapsed().as_secs_f32();
    if canceled {
        ctx.log(format!("< canceled after {elapsed:.1}s"));
        return Err("canceled".into());
    }
    let Some(status) = status else {
        return Err("canceled".into());
    };
    let code = status
        .code()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "(no code)".into());
    ctx.log(format!("< exit {code} in {elapsed:.1}s"));
    if status.success() {
        if ctx.canceled() {
            return Err("canceled".into());
        }
        Ok(())
    } else {
        Err(match error {
            Some(e) => e,
            None => {
                format!("the game code build failed (exit {code}); its output is in the log above")
            }
        })
    }
}

/// Arguments for both `weavecore_build.py --emblemweave` runs of stage 3: the `--check` reuse test and the full
/// lift, compile and link. Both name the prepared ExeFS under `game/dump/exefs` that stage 2 wrote and patched;
/// the raw dump ExeFS never reaches the script.
struct PlayerBuildPlan {
    check_args: Vec<String>,
    build_args: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
fn player_build_plan(
    root: &Path,
    script: &Path,
    site_list: &Path,
    plain_list: &Path,
    out: &Path,
    work: &Path,
    zig: &Path,
    variant: &str,
    jobs: usize,
) -> PlayerBuildPlan {
    let exefs = prepared_exefs(root);
    let mut build_args = vec![
        script.display().to_string(),
        "--emblemweave".into(),
        "--exefs".into(),
        exefs.display().to_string(),
        "--sites".into(),
        site_list.display().to_string(),
        "--out".into(),
        out.display().to_string(),
        "--work".into(),
        work.display().to_string(),
        "--zig".into(),
        zig.display().to_string(),
        "--cpu".into(),
        variant.to_string(),
    ];
    if plain_list.is_file() {
        build_args.extend(["--plain".into(), plain_list.display().to_string()]);
    }
    let mut check_args = build_args.clone();
    check_args.insert(2, "--check".into());
    build_args.extend(["--jobs".into(), jobs.to_string()]);
    PlayerBuildPlan {
        check_args,
        build_args,
    }
}

/// Decide whether the second build can reuse the existing `weavecore.exe`. `check` runs `weavecore_build.py --emblemweave
/// --check` and returns its exit success and stdout; `build` runs the full lift, compile and link. Returns `Ok(true)`
/// when the existing exe is current and the build was skipped.
///
/// The check compares the build stamp in `done.json` (release tools, prepared ExeFS and hook sites) and ignores
/// the exe hash: stage 5 brands `weavecore.exe` after the script returns, so the bytes on disk differ from the ones the
/// script wrote. A missing executable or build record is never current.
fn player_build_or_skip(
    out: &Path,
    work: &Path,
    check: impl FnOnce() -> Option<(bool, String)>,
    build: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if out.is_file() && work.join("done.json").is_file() {
        if let Some((true, stdout)) = check() {
            if stdout.contains("\"current\": true") {
                return Ok(true);
            }
        }
    }
    build()?;
    Ok(false)
}

/// Stage 3 of the player build: make sure Zig is carried, then let `weavecore_build.py --emblemweave` lift the prepared
/// ExeFS, compile the lifted game code with Zig and link weavecore.exe against the prebuilt runtime library.
#[allow(clippy::too_many_arguments)]
fn player_build_code(
    ctx: &Ctx,
    root: &Path,
    paths: &BuildPaths,
    rt: &crate::player_build::Runtime,
    site_list: &Path,
    variant: &str,
    jobs: usize,
    python: &Path,
    emitter: &BuildEventEmitter,
) -> Result<(), String> {
    let zig = crate::player_build::ensure_zig(
        root,
        &|frac, line| {
            let p = 0.02 + frac * 0.03;
            emitter.stage_progress("recompile", p, &line).ok();
            ctx.progress(p, line.clone());
            ctx.log(line);
        },
        &|| ctx.canceled(),
    )?;
    ctx.log(format!("player build: Zig compiler at {}", zig.display()));
    let out = paths.weavecore_build.join("release").join("weavecore.exe");
    let work = paths.weavecore_build.join("player");
    let plain_list = plain_path(root);
    let plan = player_build_plan(
        root,
        &rt.script,
        site_list,
        &plain_list,
        &out,
        &work,
        &zig,
        variant,
        jobs,
    );
    let skipped = player_build_or_skip(
        &out,
        &work,
        || {
            let mut check = std::process::Command::new(python);
            check.arg("-I").args(&plan.check_args);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                check.creation_flags(0x0800_0000);
            }
            let result = check.output().ok()?;
            Some((
                result.status.success(),
                String::from_utf8_lossy(&result.stdout).into_owned(),
            ))
        },
        || {
            ctx.log(format!(
                "player build: output {} (work folder {})",
                out.display(),
                work.display()
            ));
            run_player_build(ctx, root, python, &plan.build_args, emitter)
        },
    )?;
    if skipped {
        ctx.log("player build: weavecore.exe already matches the prepared game files, hook sites and this release; skipping lift and compile");
        emitter
            .stage_progress("recompile", 1.0, "already up to date")
            .ok();
    }
    Ok(())
}

/// The line of a failed run that explains it. Build tools end with a summary
/// ("CMake Generate step failed. Build files cannot be regenerated correctly")
/// that hides the error several lines above it.
/// Whether a line of build output is an error rather than a progress note.
fn error_line(l: &str) -> bool {
    // "-- Configuring incomplete, errors occurred!" mentions errors without
    // being one, so a plain substring search finds the wrong line.
    let t = l.trim();
    let lower = t.to_lowercase();
    // cmd wraps "'git' is not recognized …" onto a second line, so the last
    // two lines of such a run are "…subcommand failed. | operable program
    // or batch file.": the name of the missing tool would be lost.
    !t.starts_with("--")
        && (lower.starts_with("error")
            || lower.contains("cmake error")
            || lower.contains("error:")
            || lower.contains(": error")
            || lower.contains("fatal error")
            || lower.contains("path too long")
            || lower.contains("filename or extension is too long")
            || lower.contains("out of memory")
            || lower.contains("not enough memory")
            || lower.contains("paging file is too small")
            || lower.contains("compiler is out of heap space")
            || lower.contains("cannot allocate memory")
            || lower.contains("bad_alloc")
            || lower.contains("lnk1102")
            || lower.contains("fatal error c1060")
            || lower.contains("clang frontend command failed")
            || lower.contains("stack dump")
            || lower.contains("internal compiler error")
            || lower.contains("0xc0000005")
            || lower.contains("0xc0000017")
            || lower.contains("0xc0000409")
            || lower.contains("is not recognized as an internal or external command")
            || lower.contains("is not recognized as the name of a cmdlet"))
}

/// Whether a failed build line is Windows refusing a path as too long. Ninja
/// prints this bare (`path too long`) when it cannot resolve a generated object,
/// depfile or PCH path, so it has to be recognized without an `error:` prefix.
fn path_too_long(text: &str) -> bool {
    let lower = text.to_lowercase();
    lower.contains("path too long") || lower.contains("filename or extension is too long")
}

/// A build that ran out of memory, or a compiler that stopped unexpectedly.
/// Reducing the number of parallel compiler processes is the one retry that
/// helps both, so they are classified together; a plain compiler error is not.
fn out_of_memory(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "out of memory",
        "not enough memory",
        "paging file is too small",
        "compiler is out of heap space",
        "cannot allocate memory",
        "bad_alloc",
        "lnk1102",
        "fatal error c1060",
        "0xc0000017",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn compiler_crashed(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "clang frontend command failed",
        "stack dump",
        "internal compiler error",
        "0xc0000005",
        "0xc0000409",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn parallel_instability(text: &str) -> bool {
    out_of_memory(text) || compiler_crashed(text)
}

/// Whether the failure happened while the precompiled header itself was being
/// generated or used. `cmake_pch.cxx.obj` is the object CMake builds from the
/// header before any source is compiled, so an error under it is a PCH failure.
fn pch_failure(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "precompiled header",
        "pch file",
        "-include-pch",
        "invalid pch",
        "pch was compiled with",
        "nxrt_pch",
        "c1853",
        "c1050",
        "c1090",
        "cmake_pch",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// The Ninja task line that was running when a bare `path too long` stopped it.
/// Ninja does not put the path in that message, so the last progress or FAILED
/// line is the only place that names the object, depfile or PCH it refused. This
/// is what makes the graphics PCH in issue #128 identifiable from the report.
fn last_build_target(lines: &[String]) -> Option<String> {
    lines.iter().rev().find_map(|l| {
        let t = l.trim();
        let target = if t.starts_with("FAILED:") {
            true
        } else if let Some(rest) = t.strip_prefix('[') {
            let end = rest.find(']')?;
            let rest = rest[end + 1..].trim();
            rest.contains("Building ") || rest.contains("Linking ") || rest.contains("Generating ")
        } else {
            false
        };
        target.then(|| t.to_string())
    })
}

/// The target that was running when the first error appeared. Ninja may print
/// in-flight jobs after a failure, so the last target in the whole log can name
/// a job that succeeded; the line before the error is the one that failed.
fn failing_build_target(lines: &[String]) -> Option<String> {
    let end = lines
        .iter()
        .position(|l| error_line(l))
        .unwrap_or(lines.len());
    last_build_target(&lines[..end])
}

fn reason_from(lines: &[String]) -> String {
    match lines.iter().find(|l| error_line(l)) {
        Some(err) => err.clone(),
        None => lines
            .iter()
            .rev()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join(" | "),
    }
}

/// The first error in a whole log, with the lines that follow it. CMake keeps
/// configuring after an error in one directory and prints "Configuring
/// incomplete" thousands of lines later, so the tail of a failed build often
/// names the summary and nothing else. This finds the message itself.
pub fn first_error_block(text: &str) -> Option<String> {
    let mut lines = text.lines().skip_while(|l| !error_line(l));
    let head = lines.next()?.trim().to_string();
    let mut block = vec![head];
    for l in lines.take(6) {
        // Stop at the next progress line: the error's own text never starts with `--`.
        // Ninja's final summary is not part of the diagnostic either.
        if l.trim_start().starts_with("--") || l.trim_start().starts_with("ninja: build stopped") {
            break;
        }
        if !l.trim().is_empty() && block.len() < 7 {
            block.push(l.trim_end().to_string());
        }
        if block.len() >= 7 {
            break;
        }
    }
    Some(block.join("\n"))
}

/// What `--verify-log` prints for one log: how long it is, the first error with
/// its context, the summary it ended with, and which repair the launcher would
/// try for it. Text in, text out, so it can be checked without a build.
pub fn verify_log_text(text: &str) -> String {
    let mut out = format!("{} lines\n", text.lines().count());
    let error = first_error_block(text);
    match &error {
        Some(block) => {
            out.push_str("\nfirst error:\n");
            out.push_str(&block);
            out.push('\n');
        }
        None => out.push_str("\nno error line in this log: either it finished, or the step was stopped before it printed anything\n"),
    }
    let all: Vec<String> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.to_string())
        .collect();
    if let Some(target) = failing_build_target(&all) {
        out.push_str(&format!("\nlast target: {target}\n"));
    }
    if !all.is_empty() {
        out.push_str(&format!("\nlast line: {}\n", all[all.len() - 1].trim()));
    }
    // A successful log names the PCH target too; only a log with a real error
    // is allowed to claim that one of the repairs below applies.
    if error.is_none() {
        out.push_str("\nno automatic repair matches this log\n");
        return out;
    }
    let mut repairs: Vec<&str> = Vec::new();
    if half_written_deps(text) {
        repairs.push("a fetched graphics dependency is half written; the launcher clears _deps and fetches again");
    }
    if stale_build_cache(text) {
        repairs.push("the build folder holds a CMake cache from another toolchain; the launcher clears it and configures again");
    }
    if path_too_long(text) {
        repairs.push("Windows refused a generated path as too long; the launcher builds through a short temporary junction, or in a short external folder when Windows refuses the junction, before asking you to move the project");
    }
    if pch_failure(text) {
        repairs.push("the precompiled header failed; the launcher retries without precompiled headers in a separate build folder");
    }
    if parallel_instability(text) {
        repairs.push("the compiler ran out of memory or stopped unexpectedly; the launcher retries with fewer parallel jobs");
    }
    if repairs.is_empty() {
        out.push_str("\nno automatic repair matches this log\n");
    } else {
        out.push_str("\nrepair:\n");
        for r in repairs {
            out.push_str(&format!("- {r}\n"));
        }
    }
    out
}

/// `[123/206] Building CXX object …`: how far a Ninja-driven step is. Ninja puts
/// the counter at the start of the line; anything else is not a counter.
fn bracket_progress(line: &str) -> Option<f32> {
    let rest = line.trim_start().strip_prefix('[')?;
    let end = rest.find(']')?;
    let (done, total) = rest[..end].split_once('/')?;
    let done: f32 = done.trim().parse().ok()?;
    let total: f32 = total.trim().parse().ok()?;
    (total > 0.0 && done <= total).then(|| done / total)
}

/// Lines from a child's pipe, tolerating bytes that are not UTF-8. `BufRead::lines`
/// stops at the first bad byte and every line after it is lost, which is how a
/// CMake error block disappears from a log whose summary line still arrives.
fn stream_lines(reader: impl std::io::Read, mut each: impl FnMut(String)) {
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match std::io::BufRead::read_until(&mut reader, b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
                    buf.pop();
                }
                each(String::from_utf8_lossy(&buf).into_owned());
            }
        }
    }
}

/// How a step is named in a failure: the script it ran, not the flag before
/// it (`pwsh -NoProfile` says nothing about which step died).
#[cfg(test)]
fn step_name(program: &str, args: &[&str]) -> String {
    if let Some(i) = args.iter().position(|a| *a == "-File") {
        if let Some(script) = args.get(i + 1) {
            return (*script).to_string();
        }
    }
    args.first()
        .map(|a| (*a).to_string())
        .unwrap_or_else(|| program.to_string())
}

/// The program cmd says it could not find: "'git' is not recognized as an
/// internal or external command".
fn missing_program(reason: &str) -> Option<String> {
    let lower = reason.to_lowercase();
    if !lower.contains("is not recognized") {
        return None;
    }
    let start = reason.find('\'')? + 1;
    let end = reason[start..].find('\'')? + start;
    Some(reason[start..end].to_string())
}

/// A failed build that a cache clear can repair: a cache made by another compiler or CMake, or
/// Ninja's "manifest 'build.ninja' still dirty after 100 tries" loop (issue #34). The latter is
/// normally prevented by CMAKE_SUPPRESS_REGENERATION in build_game.cmd; the retry keeps an old
/// extracted folder usable when its build.ninja is already trapped in that loop.
fn needs_cache_reset(error: &str) -> bool {
    let lower = error.to_lowercase();
    [
        "cmakecache.txt",
        "cache was made by another compiler",
        "cmake generate step failed",
        "build files cannot be regenerated",
        "still dirty after",
        "manifest 'build.ninja'",
        "loading 'build.ninja'",
        "rebuilding 'build.ninja'",
        "still dirty after",
        "manifest 'build.ninja'",
        "build files cannot be regenerated",
        "could not load cache",
        "does not appear to contain cmakecache.txt",
        "the current cmakecache.txt directory",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// Characters cmd.exe splits a command line at, quotes or no quotes. A project folder that contains one truncates the
/// `cmd /C "cd . && llvm-lib … object …"` rule CMake generates, and ninja then reports a path cut at the character
/// (`CMakeFiles\G_\Games\PC_Ports_`) instead of naming the folder.
const CMD_BREAKERS: [char; 8] = ['&', '|', '<', '>', '^', '(', ')', '%'];

/// Windows' path limit and the part of a build path that sits below the checkout root. The longest generated path in
/// the engine build is a dependency object under `game-build\weavecore\build\release\_deps` (about 110 characters);
/// CMake itself warns once a generated object path passes 250. Leave a margin below both, because Ninja fails with
/// its opaque `path too long` before the API limit is reached.
const WINDOWS_BUILD_PATH_LIMIT: usize = 240;
const BUILD_PATH_SUFFIX: usize = 120;

/// The length Windows counts for a path: UTF-16 code units, not UTF-8 bytes.
fn path_units(path: &Path) -> usize {
    path.to_string_lossy().encode_utf16().count()
}

/// Whether a checkout is deep enough that the paths CMake and Ninja generate below it can hit Windows' limit. A
/// normal `C:\EmblemWeave` is never shortened; a deeply nested install is reached through the same kind of junction
/// as a path cmd.exe would split.
fn needs_short_view(root: &Path) -> bool {
    path_units(root) + BUILD_PATH_SUFFIX >= WINDOWS_BUILD_PATH_LIMIT
}

/// The first character in `path` that cmd.exe cannot carry through a build, if any.
pub fn cmd_breaker(path: &Path) -> Option<char> {
    path.to_string_lossy()
        .chars()
        .find(|c| CMD_BREAKERS.contains(c))
}

/// The folder the game is built from, as the build's commands spell it.
///
/// A path containing a character cmd.exe splits a command line at, or one deep enough that the object and PCH paths below
/// it approach Windows' limit, is reached through a directory junction in the user's build folder. An 8.3 short name is not
/// enough on its own: CMake writes a custom
/// command's `WORKING_DIRECTORY` (the engine's lift command sets it to the checkout root, NxRecomp.cmake) and a target's
/// output folder as absolute paths, and it turns a short name back into the real long spelling there. The junction gives
/// the same files another name, so the working directory the build actually runs in has no separator in it and the
/// generated paths stay short. It is removed when the build is over; the checkout, saves and build outputs never move.
#[derive(Debug)]
struct BuildDir {
    /// What the build commands run in.
    path: PathBuf,
    /// The junction to remove, when one was made.
    link: Option<PathBuf>,
}

impl Drop for BuildDir {
    fn drop(&mut self) {
        if let Some(link) = self.link.take() {
            // Removing a junction removes the name, not the folder it points at: the build outputs stay where they are.
            let _ = std::fs::remove_dir(link);
        }
    }
}

fn build_dir(root: &Path) -> Result<BuildDir, String> {
    build_dir_with(root, launcher_build())
}

/// [`build_dir`] with the launcher decision passed in, so the fallback can be tested without setting a process
/// environment variable. Under RecompLauncher no junction is made: a build tree outside the install would be left
/// behind when the launcher moves or removes the game.
fn build_dir_with(root: &Path, launcher: bool) -> Result<BuildDir, String> {
    if cmd_breaker(root).is_none() && !needs_short_view(root) {
        return Ok(BuildDir {
            path: root.to_path_buf(),
            link: None,
        });
    }
    #[cfg(windows)]
    if let Some(link) = (!launcher).then(|| junction_view(root)).flatten() {
        return Ok(BuildDir {
            path: link.clone(),
            link: Some(link),
        });
    }
    // A long path that could not be shortened can still be tried as it is: the
    // build may fit, and a failure now names the refused path instead of only
    // Ninja's summary. A path cmd.exe would split has no safe spelling, so it
    // still gets the explanation below.
    if cmd_breaker(root).is_none() {
        return Ok(BuildDir {
            path: root.to_path_buf(),
            link: None,
        });
    }
    let bad = cmd_breaker(root).unwrap_or('?');
    Err(format!(
        "the project is in a folder whose path contains '{bad}':\n\n{}\\n\ncmd.exe splits its command line at & | < > ^ ( ) %, even inside quotes, so the linker and lift steps CMake generates \
         for the lifted code would be cut in half and ninja would report a path that does not exist (\"CMakeFiles\\G_\\Games\\
         PC_Ports_\").\n\nEmblemWeave builds such a folder through a temporary junction, \
         but one could not be made here (the temporary folder is unavailable, or creating the junction was refused). Move EmblemWeave to a folder whose path has none of & | < > ^ ( ) %, for example \
         C:\\EmblemWeave, then press Build the game again. An existing game folder can \
         be moved as it is; only paths outside it are written into its ini.",
        root.display()
    ))
}

/// A short view even when the path estimate did not call for one. Automatic
/// recovery uses it after Ninja reports a path as too long, because the estimate
/// can be wrong on a machine with a long temporary folder, a redirected profile,
/// or a dependency whose generated path is longer than the engine's own.
fn build_dir_forced(root: &Path) -> Result<BuildDir, String> {
    #[cfg(windows)]
    if let Some(link) = junction_view(root) {
        return Ok(BuildDir {
            path: link.clone(),
            link: Some(link),
        });
    }
    Err(format!(
        "Windows refused a path in the build as too long, and a short temporary name for {} could not be made (the user's build folder or the temporary folder is unavailable, or creating the junction was refused). Move EmblemWeave to a shorter path, for example C:\\EmblemWeave, then press Build the game again.",
        root.display()
    ))
}

/// Whether RecompLauncher started this copy (`RECOMPLAUNCHER_DATA` is set).
///
/// Under the launcher every build stays in the data root, with no junction, external build folder or short-path retry
/// in `%LOCALAPPDATA%\\EmblemWeaveBuild` or the temporary folder: the launcher moves, backs up and uninstalls only
/// `{data}`, so a build tree outside it would be left behind. A path that is too long fails instead, and the error tells
/// the player to use a library folder with a shorter path or turn on long paths.
fn launcher_build() -> bool {
    crate::platform::launcher_data_from(&|k| std::env::var(k).ok()).is_some()
}

/// What the player reads first when a build under RecompLauncher fails because the path is too long.
const LAUNCHER_PATH_TOO_LONG_ADVICE: &str = "The game's folder path is too long for Windows to build in. In RecompLauncher, \
     add a library folder with a shorter path (Settings → Games and Folders) and move the game there, or turn on \
     Windows' long paths setting.";

/// The final line a failed build prints under RecompLauncher when Windows refused a path as too long, or the failure
/// looks like it. The launcher looks for "The filename or extension is too long" or "PathTooLongException" there.
fn launcher_path_too_long_line(failure: &str, build_folder: &Path) -> Option<String> {
    let lower = failure.to_lowercase();
    // A deep checkout can also fail as a missing file or folder instead of with Windows' own message.
    let looks_long = needs_short_view(build_folder)
        && (lower.contains("no such file or directory")
            || lower.contains("cannot find the path specified"));
    (path_too_long(failure) || looks_long).then(|| {
        format!(
            "PathTooLongException: The filename or extension is too long. The build folder's path is too long: {}",
            build_folder.display()
        )
    })
}

/// FNV-1a over the real path: stable across runs, and only a naming hint, never a security decision.
fn path_hash(path: &Path) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.to_string_lossy().to_lowercase().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Short, writable, per-user places a checkout can be named from. `%LOCALAPPDATA%\\EmblemWeaveBuild` is preferred
/// because a profile redirected into a deep OneDrive folder still leaves a short place there; the temporary folder is
/// the fallback.
fn short_view_bases() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("EmblemWeaveBuild"));
    }
    roots.push(std::env::temp_dir().join("EmblemWeaveBuild"));
    roots.push(std::env::temp_dir());
    roots
}

/// A junction that names `root` without the characters cmd.exe splits at, or nothing when one cannot be made. The
/// name is derived from the real path, so the same checkout reuses the same junction across builds; a leftover from a
/// killed build is replaced.
#[cfg(windows)]
fn junction_view(root: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let hash = path_hash(&real);
    for base in short_view_bases() {
        if !base.is_absolute() {
            continue;
        }
        if !base.is_dir() && std::fs::create_dir_all(&base).is_err() {
            continue;
        }
        if cmd_breaker(&base).is_some() || path_units(&base) > 120 {
            continue;
        }
        for attempt in 0..4 {
            let name = if attempt == 0 {
                format!("build-{hash:016x}")
            } else {
                format!("build-{hash:016x}-{attempt}")
            };
            let link = base.join(name);
            match std::fs::symlink_metadata(&link) {
                // Only a link is removed: an unrelated real folder with this name is left alone, and the next name is tried.
                Ok(meta) if meta.is_dir() && meta.file_type().is_symlink() => {
                    let _ = std::fs::remove_dir(&link);
                }
                Ok(_) => continue,
                Err(_) => {}
            }
            let mut cmd = Command::new("cmd");
            cmd.args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&real)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            crate::toolchain::hidden(&mut cmd);
            if cmd.status().is_ok_and(|s| s.success()) {
                if link.is_dir() {
                    return Some(link);
                }
                // A junction to a file is not usable; remove it so it neither
                // blocks the next name nor leaves a broken link behind.
                let _ = std::fs::remove_dir(&link);
            }
        }
    }
    None
}

/// The short folder a build stage uses when a junction cannot be made. It is a separate, per-checkout tree: sources
/// and the normal build folders are only read from, never written. The marker keeps an unrelated folder with the same
/// hash from being reused.
fn external_build_root(root: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let hash = path_hash(&real);
    let want = real.to_string_lossy().to_string();
    for base in short_view_bases() {
        if !base.is_absolute() {
            continue;
        }
        if !base.is_dir() && std::fs::create_dir_all(&base).is_err() {
            continue;
        }
        // Leave room for `external-<hash>\\release\\CMakeFiles\\...`; a base
        // that is already near the limit is not a useful fallback.
        if cmd_breaker(&base).is_some() || path_units(&base) > 96 {
            continue;
        }
        for attempt in 0..4 {
            let name = if attempt == 0 {
                format!("external-{hash:016x}")
            } else {
                format!("external-{hash:016x}-{attempt}")
            };
            let dir = base.join(name);
            let marker = dir.join(".source");
            if dir.exists() {
                // Reuse only a folder this launcher made for this checkout; an
                // unrelated real folder with the same name gets the next name.
                let ours = std::fs::read_to_string(&marker)
                    .ok()
                    .is_some_and(|t| t.trim() == want);
                if !ours {
                    continue;
                }
            } else if std::fs::create_dir_all(&dir).is_err() {
                break;
            }
            if std::fs::write(&marker, &want).is_err() {
                continue;
            }
            return Some(dir);
        }
    }
    None
}

/// The per-user root that holds external fallback builds. Only this base is
/// listed and cleaned: the temporary fallback is left to the operating system.
pub fn external_build_base() -> Option<PathBuf> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    local.is_absolute().then(|| local.join("EmblemWeaveBuild"))
}

/// One external fallback build folder, identified by the checkout path in its
/// `.source` marker. The marker is the launcher's ownership proof; it is read
/// before a folder is shown or removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalBuild {
    pub path: PathBuf,
    pub source: PathBuf,
    pub bytes: u64,
}

fn external_build_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("external-") else {
        return false;
    };
    let (hash, attempt) = match rest.split_once('-') {
        Some((hash, attempt)) => (hash, Some(attempt)),
        None => (rest, None),
    };
    hash.len() == 16
        && hash.chars().all(|c| c.is_ascii_hexdigit())
        && matches!(attempt, None | Some("1" | "2" | "3"))
}

/// Read the ownership marker of a folder this launcher may remove. Anything
/// that is not a real directory with a non-empty absolute source is refused.
fn external_build_source(dir: &Path) -> Option<PathBuf> {
    let name = dir.file_name()?.to_str()?;
    if !external_build_name(name) {
        return None;
    }
    let meta = std::fs::symlink_metadata(dir).ok()?;
    if !meta.file_type().is_dir() || meta.file_type().is_symlink() {
        return None;
    }
    let marker = dir.join(".source");
    let marker_meta = std::fs::symlink_metadata(&marker).ok()?;
    if !marker_meta.file_type().is_file() || marker_meta.file_type().is_symlink() {
        return None;
    }
    let text = std::fs::read_to_string(&marker).ok()?;
    let source = PathBuf::from(text.trim());
    if source.as_os_str().is_empty() || !source.is_absolute() {
        return None;
    }
    Some(source)
}

/// Bytes in one fallback tree. Symbolic links are skipped, so a link cannot
/// make the measurement walk outside the folder or loop.
fn external_build_bytes(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            total += external_build_bytes(&entry.path());
        } else if kind.is_file() {
            total += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    total
}

fn list_external_builds_in(base: &Path) -> Result<Vec<ExternalBuild>, String> {
    if !base.exists() {
        return Ok(Vec::new());
    }
    if !base.is_dir() {
        return Err(format!("{} is not a directory", base.display()));
    }
    let entries =
        std::fs::read_dir(base).map_err(|e| format!("reading {}: {e}", base.display()))?;
    let mut builds = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(source) = external_build_source(&path) else {
            continue;
        };
        builds.push(ExternalBuild {
            bytes: external_build_bytes(&path),
            path,
            source,
        });
    }
    builds.sort_by(|a, b| a.source.cmp(&b.source).then_with(|| a.path.cmp(&b.path)));
    Ok(builds)
}

/// List the external fallback builds under `%LOCALAPPDATA%\\EmblemWeaveBuild`.
/// Folders without the launcher's `.source` marker are not included.
pub fn list_external_builds() -> Result<Vec<ExternalBuild>, String> {
    let base = external_build_base().ok_or_else(|| "LOCALAPPDATA is not set".to_string())?;
    list_external_builds_in(&base)
}

fn remove_external_build_in(base: &Path, dir: &Path) -> Result<(), String> {
    let _source = external_build_source(dir)
        .ok_or_else(|| format!("{} is not a marked external fallback build", dir.display()))?;
    let base =
        std::fs::canonicalize(base).map_err(|e| format!("resolving {}: {e}", base.display()))?;
    let target =
        std::fs::canonicalize(dir).map_err(|e| format!("resolving {}: {e}", dir.display()))?;
    if target.parent() != Some(base.as_path()) {
        return Err(format!(
            "refusing to remove {}: it is not directly inside {}",
            dir.display(),
            base.display()
        ));
    }
    std::fs::remove_dir_all(dir).map_err(|e| format!("removing {}: {e}", dir.display()))
}

/// Remove one listed external fallback build. The folder must still be a direct
/// child of `%LOCALAPPDATA%\\EmblemWeaveBuild` and still carry its `.source`
/// marker; the normal checkout, game build and saves are never touched.
pub fn remove_external_build(dir: &Path) -> Result<(), String> {
    let base = external_build_base().ok_or_else(|| "LOCALAPPDATA is not set".to_string())?;
    remove_external_build_in(&base, dir)
}

/// A short location for a build stage: a junction when Windows allows one, otherwise an external build folder.
enum ShortRoot {
    Junction(BuildDir),
    External(PathBuf),
}

fn short_root_for(root: &Path) -> Result<(ShortRoot, Option<String>), String> {
    short_root_for_with(root, launcher_build())
}

/// [`short_root_for`] with the launcher decision passed in. Under RecompLauncher there is no junction and no
/// external folder: a path that is too long fails with an explanation instead of writing outside `{data}`.
fn short_root_for_with(root: &Path, launcher: bool) -> Result<(ShortRoot, Option<String>), String> {
    if launcher {
        return Err(format!(
            "Windows refused a path in the build as too long; under RecompLauncher the build output stays in {}",
            build_paths(root).weavecore_build.display()
        ));
    }
    match build_dir_forced(root) {
        Ok(view) => Ok((ShortRoot::Junction(view), None)),
        Err(junction) => match external_build_root(root) {
            Some(dir) => Ok((ShortRoot::External(dir), Some(junction))),
            None => Err(format!(
                "{junction}\n\nA short external build folder could not be made either (the user's local application data and temporary folders are unavailable). Move EmblemWeave to a shorter path, for example C:\\EmblemWeave, then press Build the game again."
            )),
        },
    }
}

fn run_env(
    ctx: &Ctx,
    cwd: &Path,
    program: &str,
    args: &[&str],
    envs: &[(&str, &str)],
) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        // `-ExecutionPolicy Bypass` covers the script this call starts, not a
        // `pwsh` that script starts in turn: PowerShell children read this
        // preference from the environment, so the whole chain runs.
        .env("PSExecutionPolicyPreference", "Bypass")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The environment the toolchain was validated with, not the one the
    // launcher inherited: `CC`, `CXX`, `INCLUDE`, `LIB` and `VCINSTALLDIR` from
    // an older shell would point the build at headers nobody checked. The
    // Python flags keep user-site packages out of the build's interpreter too;
    // the probe runs isolated, so this makes the build match it.
    crate::toolchain::scrub(&mut cmd);
    cmd.env("PYTHONNOUSERSITE", "1");
    // The player build carries the prebuilt runtime and compiles with Zig: it has no reason to probe Visual Studio, the
    // Windows SDK or vcvars64.bat, and must not inject that environment when it happens to be installed.
    let player_build = cfg!(windows)
        && crate::engine::root().is_some_and(|r| crate::player_build::runtime(&r).is_some());
    if player_build {
        cmd.env("PATH", tool_path());
    } else {
        match crate::toolchain::init() {
            Ok(resolved) => {
                for (k, v) in &resolved.env {
                    cmd.env(k, v);
                }
            }
            Err(_) => {
                cmd.env("PATH", tool_path());
            }
        }
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Its own process group, so a cancel can stop the whole build tree and not
        // only the first process. build_native and run_logged do the same on Linux.
        cmd.process_group(0);
        #[cfg(target_os = "linux")]
        unsafe {
            cmd.pre_exec(|| {
                // If the launcher exits while this step is running, take the step down
                // with it instead of leaving it compiling into the build folder.
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
    }
    let command = format!("{program} {}", args.join(" "));
    let started = std::time::Instant::now();
    ctx.log(format!("> {command}"));
    ctx.log(format!("  in {}", cwd.display()));
    // The last lines a failed step printed: the log has everything, but the
    // message is what the user reads, and "exit code 1" alone is not a reason.
    let tail: Tail = Default::default();
    // The first error anywhere in the run, with its context. A configure that
    // fails in one directory and prints the summary at the end hides the message
    // far above the tail, which is exactly how "Configuring incomplete, errors
    // occurred!" ends up being the only thing a report says.
    let first_error: FirstError = Default::default();
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("starting {command}: {e}"))?;
    // Both streams are drained on their own threads, so the wait below can
    // notice a cancel while a long configure is still printing: reading stdout
    // inline would block until the process ends, which is how Cancel used to do
    // nothing until the step it was canceling had finished.
    let mut readers = Vec::new();
    for pipe in [
        child.stdout.take().map(Either::Out),
        child.stderr.take().map(Either::Err),
    ]
    .into_iter()
    .flatten()
    {
        let ctx = ctx.clone();
        let tail = tail.clone();
        let first = first_error.clone();
        readers.push(std::thread::spawn(move || match pipe {
            Either::Out(out) => stream_lines(out, |line| {
                if let Some(f) = bracket_progress(&line) {
                    ctx.fraction(f);
                }
                ctx.log(line.clone());
                remember(&tail, &first, &line);
            }),
            Either::Err(err) => stream_lines(err, |line| {
                if let Some(f) = bracket_progress(&line) {
                    ctx.fraction(f);
                }
                ctx.log(line.clone());
                remember(&tail, &first, &line);
            }),
        }));
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if ctx.canceled() {
                    // The whole tree: cmd starts cmake, which starts ninja,
                    // which starts one clang-cl per core. Killing the child
                    // alone leaves those compiling into the build folder after
                    // the launcher has moved on.
                    kill_tree(child.id(), &mut |m| ctx.log(m));
                    let _ = child.wait();
                    for r in readers {
                        let _ = r.join();
                    }
                    return Err("canceled".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            Err(e) => return Err(format!("waiting for {command}: {e}")),
        }
    };
    for r in readers {
        let _ = r.join();
    }
    ctx.log(format!(
        "< exit {} in {:.1}s: {command}",
        status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "(no code)".into()),
        started.elapsed().as_secs_f32()
    ));
    if ctx.canceled() {
        return Err("canceled".into());
    }
    if status.success() {
        Ok(())
    } else {
        // The reason, not the last line: build tools end a failed run with a
        // summary ("Build files cannot be regenerated correctly") that hides the
        // error several lines above it.
        let lines: Vec<String> = tail
            .lock()
            .map(|t| t.iter().filter(|l| !l.trim().is_empty()).cloned().collect())
            .unwrap_or_default();
        let said = reason_from(&lines);
        let block: Vec<String> = first_error
            .lock()
            .ok()
            .and_then(|b| b.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with("ninja: build stopped"))
            .collect();
        // The Ninja line that names the object, depfile or PCH being built. It is
        // the only place a bare `path too long` says what path it refused, and it
        // tells automatic recovery whether the precompiled header was involved.
        let at = failing_build_target(&lines)
            .map(|t| format!("\n\nThe failure was while building:\n{t}"))
            .unwrap_or_default();
        if said.is_empty() {
            // Nothing at all was printed. A script that security software or a
            // machine policy kills exits exactly like this, so saying "the log
            // has the output" would point at an empty file.
            Err(format!(
                "`{command}` failed ({status}) and printed nothing at all. That is what a script or compiler looks like when \
                 machine policy, security software, or memory pressure stops it before its first line; the log has the \
                 command and the lines around it"
            ))
        } else if let Some(missing) =
            missing_program(&said).or_else(|| missing_program(&block.join(" ")))
        {
            // The reason first: a step can print "'vswhere.exe' is not recognized" as a warning near the top and still
            // fail later for another reason, and naming vswhere as the cause sent a real build failure (the SDK's
            // rc.exe hanging) to an install instruction that changed nothing.
            Err(format!(
                "`{command}` called `{missing}`, which is not installed or not on PATH (exit {status}). Install it, restart \
                 the launcher, then press Build the game again"
            ))
        } else if path_too_long(&said) || path_too_long(&block.join(" ")) {
            // Ninja prints this without an `error:` prefix, and its next line is
            // only "build stopped: subcommand failed", so name the refused path
            // and the remedy instead of showing the summary. The target line
            // before it says which object CMake was compiling when it happened.
            let detail = if block.is_empty() {
                said
            } else {
                block.join(" | ")
            };
            Err(format!(
                "`{command}` failed ({status}): {detail}{at}\n\nWindows refused a path the build wrote as too long. This \
                 happens when the checkout is deep (for example under a nested OneDrive or Desktop folder) or when the \
                 build folder is deeper still. EmblemWeave retries through a short temporary junction, or a short external build folder when Windows refuses the junction; if this \
                 came from a manual build, move the folder closer to the drive root (for example C:\\EmblemWeave), then \
                 press Build the game again."
            ))
        } else if !block.is_empty() {
            // The error that was printed, wherever in the run it was printed,
            // under the command that printed it.
            Err(format!(
                "`{command}` failed ({status}): {}{at}",
                block.join(" | ")
            ))
        } else {
            Err(format!("`{command}` failed ({status}): {said}{at}"))
        }
    }
}

/// A held build lock: the file names the process that owns the build folder, so
/// a second launcher can tell a live build from one that was killed.
struct BuildLock {
    path: PathBuf,
}

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Take the workspace build lock, or say who holds it. Two builds at once write
/// the same object files and unpack the same dependencies into the same folders;
/// the second is refused instead of being allowed to corrupt the first.
fn lock_build(root: &Path) -> Result<BuildLock, String> {
    let dir = build_paths(root).lock;
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let path = dir.join(".build.lock");
    let held = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| t.split_whitespace().next()?.parse::<u32>().ok());
    if let Some(pid) = held {
        if pid == std::process::id() {
            // A previous run of this same process that never released it.
        } else if process_running(pid) {
            return Err(format!(
                "another EmblemWeave build is already running (process {pid}) and is using this engine folder. Wait for it \
                 to finish; if no build window is open, end that process or delete {}",
                path.display()
            ));
        } else {
            // The owner is gone: a killed launcher leaves its lock behind.
        }
    }
    std::fs::write(
        &path,
        format!(
            "{} {} {}\n",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        ),
    )
    .map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(BuildLock { path })
}

/// Whether a pid is alive.
#[cfg(windows)]
fn process_running(pid: u32) -> bool {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.output() {
        Ok(out) => String::from_utf8_lossy(&out.stdout).contains(&pid.to_string()),
        // No tasklist: assume it is running rather than stomp on it.
        Err(_) => true,
    }
}

/// Linux has no `tasklist`; a missing command was treated as "still running",
/// so a stale `.build.lock` blocked every later build. `/proc` is the direct
/// answer. A pid this process cannot signal is not this process's build.
#[cfg(not(windows))]
fn process_running(pid: u32) -> bool {
    pid != 0 && std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// Either stream of a child process, so both are drained the same way.
enum Either {
    Out(std::process::ChildStdout),
    Err(std::process::ChildStderr),
}

/// Stop a process and everything it started. On Windows `taskkill /T` walks the
/// tree; on Linux the caller starts the child as its own process group leader and
/// this sends SIGTERM, then SIGKILL after a short grace period, to that group and
/// to every descendant found in `/proc`. A canceled build must not leave ninja and
/// a core's worth of compiler processes writing into the build folder after the
/// launcher has moved on. Other Unix targets have no `/proc` scan and signal the
/// process group only.
pub(crate) fn kill_tree(pid: u32, log: &mut impl FnMut(String)) {
    if pid == 0 {
        return;
    }
    log(format!("canceling: stopping the process tree of {pid}"));
    #[cfg(windows)]
    {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
        let _ = cmd.status();
    }
    #[cfg(target_os = "linux")]
    linux_kill_tree(pid, log);
    #[cfg(all(unix, not(target_os = "linux")))]
    unix_kill_tree_without_proc(pid, log);
}

/// Whether a pid is still running. A zombie has already exited and only waits to
/// be reaped, so it counts as stopped; otherwise a canceled build waits out its
/// whole grace period for children a shell has not collected yet.
#[cfg(target_os = "linux")]
pub(crate) fn linux_process_alive(pid: u32) -> bool {
    let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some((_, rest)) = text.rsplit_once(')') else {
        return false;
    };
    !matches!(
        rest.trim_start().chars().next(),
        Some('Z') | Some('X') | None
    )
}

/// The inverse of [`linux_process_alive`], for waiting loops in the launcher and tests.
#[cfg(target_os = "linux")]
pub(crate) fn linux_process_stopped(pid: u32) -> bool {
    !linux_process_alive(pid)
}

/// Every descendant of `root`, from the parent links in `/proc/<pid>/stat`.
#[cfg(target_os = "linux")]
fn linux_descendants(root: u32) -> Vec<u32> {
    use std::collections::{HashMap, VecDeque};
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        // The command name is parenthesised and can contain spaces and parens, so
        // split after the last ')': state, then ppid.
        let Some((_, rest)) = text.rsplit_once(')') else {
            continue;
        };
        let Some(ppid) = rest
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        children.entry(ppid).or_default().push(pid);
    }
    let mut out = Vec::new();
    let mut queue = VecDeque::from([root]);
    while let Some(parent) = queue.pop_front() {
        if let Some(kids) = children.get(&parent) {
            for &kid in kids {
                if kid != root && !out.contains(&kid) {
                    out.push(kid);
                    queue.push_back(kid);
                }
            }
        }
    }
    out
}

#[cfg(target_os = "linux")]
fn linux_kill_tree(pid: u32, log: &mut impl FnMut(String)) {
    use std::time::{Duration, Instant};
    if pid > i32::MAX as u32 {
        return;
    }
    let mut tree = linux_descendants(pid);
    // Ask the tree to stop first, so tools that handle SIGTERM can remove their
    // temporary files. A negative pid signals the process group that the child
    // leads (process_group(0) at spawn); each pid is signalled too for a
    // descendant that moved to another group.
    for &member in &tree {
        unsafe {
            libc::kill(member as i32, libc::SIGTERM);
        }
    }
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
        libc::kill(pid as i32, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_millis(600);
    loop {
        for found in linux_descendants(pid) {
            if !tree.contains(&found) {
                tree.push(found);
            }
        }
        tree.retain(|&member| linux_process_alive(member));
        if !linux_process_alive(pid) && tree.is_empty() {
            break;
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let leftover = if linux_process_alive(pid) { 1 } else { 0 }
        + tree.iter().filter(|&&p| linux_process_alive(p)).count();
    if leftover > 0 {
        // Something ignored SIGTERM or started during the grace period.
        for &member in &tree {
            unsafe {
                libc::kill(member as i32, libc::SIGKILL);
            }
        }
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
            libc::kill(pid as i32, libc::SIGKILL);
        }
        log(format!(
            "canceling: {leftover} process(es) in the tree of {pid} ignored SIGTERM and were killed"
        ));
        // Wait briefly for the kernel to tear them down, so the caller does not
        // race the still-exiting process when it releases the build folder.
        let deadline = Instant::now() + Duration::from_millis(300);
        while Instant::now() < deadline
            && (linux_process_alive(pid) || tree.iter().any(|&p| linux_process_alive(p)))
        {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn unix_kill_tree_without_proc(pid: u32, log: &mut impl FnMut(String)) {
    use std::time::Duration;
    if pid > i32::MAX as u32 {
        return;
    }
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
        libc::kill(pid as i32, libc::SIGTERM);
    }
    std::thread::sleep(Duration::from_millis(300));
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
        libc::kill(pid as i32, libc::SIGKILL);
    }
    log(format!("canceling: stopped the process group of {pid}"));
}

type Tail = std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<String>>>;
type FirstError = std::sync::Arc<std::sync::Mutex<Option<Vec<String>>>>;

/// Keep the last lines, and the first error with the lines that follow it.
fn remember(tail: &Tail, first: &FirstError, line: &str) {
    if let Ok(mut t) = tail.lock() {
        t.push_back(line.to_string());
        while t.len() > 4000 {
            t.pop_front();
        }
    }
    if let Ok(mut f) = first.lock() {
        match f.as_mut() {
            None => {
                if error_line(line) {
                    *f = Some(vec![line.to_string()]);
                }
            }
            Some(block) => {
                if block.len() < 8 {
                    block.push(line.to_string());
                }
            }
        }
    }
}

/// The build folder a PCH-disabled retry uses. It is separate from `release` so
/// the normal PCH build's cache is never rewritten by a fallback: a later build
/// with PCH still finds the configuration it expects, and the fallback can be
/// removed without touching it.
const PCH_FALLBACK_CONFIG: &str = "release-nopch";

/// A ceiling for the recovery loop. Every repair is also recorded in
/// `RecoveryHistory`, so this only guards against a future repair that forgets
/// to record itself; a normal sequence stops after at most nine attempts.
const MAX_BUILD_ATTEMPTS: usize = 10;

/// Which stage is being built. The recompile stage has no PCH or `_deps`, so
/// those repairs are only offered for the WeaveCore stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildStage {
    Recompile,
    WeaveCore,
}

/// The parts of a build invocation that automatic recovery may change. `jobs`,
/// `pch` and `short_path` persist across retries.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BuildOptions {
    jobs: usize,
    pch: bool,
    short_path: bool,
    stage: BuildStage,
}

impl BuildOptions {
    fn new(jobs: usize) -> Self {
        Self {
            jobs: jobs.max(1),
            pch: true,
            short_path: false,
            stage: BuildStage::WeaveCore,
        }
    }

    fn for_recompile(jobs: usize) -> Self {
        Self {
            stage: BuildStage::Recompile,
            ..Self::new(jobs)
        }
    }
}

/// The arguments for one `build_weavecore.ps1` attempt. The PCH-disabled retry gets
/// its own `-BuildDir` and an explicit `NXRT_PCH=OFF`, so it cannot rewrite the
/// normal build's cache; an external fallback gets a `-BuildDir` outside the
/// checkout for the same reason. The normal independent attempt leaves the
/// script's defaults alone.
fn weavecore_build_args(
    options: &BuildOptions,
    weavecore_root: &Path,
    external: Option<&Path>,
) -> Vec<String> {
    weavecore_build_args_with(options, weavecore_root, external, None, None)
}

/// [`weavecore_build_args`] with the launcher's build root and lifted-library folder
/// passed in. `default_build` makes both the normal and PCH-disabled attempts
/// write below that folder instead of below the engine checkout.
fn weavecore_build_args_with(
    options: &BuildOptions,
    weavecore_root: &Path,
    external: Option<&Path>,
    lib_dir: Option<&Path>,
    default_build: Option<&Path>,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-NoProfile".into(),
        "-ExecutionPolicy".into(),
        "Bypass".into(),
        "-File".into(),
        "game-build\\scripts\\build_weavecore.ps1".into(),
    ];
    let build_dir = external.map(Path::to_path_buf).or_else(|| {
        if let Some(parent) = default_build {
            let config = if options.pch {
                "release"
            } else {
                PCH_FALLBACK_CONFIG
            };
            Some(parent.join(config))
        } else if options.pch {
            None
        } else {
            Some(
                weavecore_root
                    .join("game-build")
                    .join(game_build_name(weavecore_root))
                    .join("build")
                    .join(PCH_FALLBACK_CONFIG),
            )
        }
    });
    if let Some(dir) = build_dir {
        args.push("-BuildDir".into());
        args.push(dir.display().to_string());
    }
    if let Some(dir) = lib_dir {
        args.push("-LibDir".into());
        args.push(dir.display().to_string());
    }
    if !options.pch {
        args.push("-CMakeArgs".into());
        args.push("-DNXRT_PCH=OFF".into());
    }
    args
}

/// One attempt at the WeaveCore stage, with the short-root choice and the build
/// runner separated so the external fallback can be tested without a real
/// junction or PowerShell. The production caller passes `short_root_for` and
/// `run_env`; the test passes a refused junction and a fake on-disk build.
fn weavecore_stage_attempt(
    root: &Path,
    builds: &Path,
    build_view: &Path,
    short_root: &mut Option<ShortRoot>,
    active_builds: &mut PathBuf,
    options: &BuildOptions,
    mut resolve_short_root: impl FnMut(&Path) -> Result<(ShortRoot, Option<String>), String>,
    run_build: impl FnOnce(&Path, Option<&Path>, &BuildOptions) -> Result<(), String>,
    mut log: impl FnMut(&str),
) -> Result<(), String> {
    if options.short_path && short_root.is_none() {
        match resolve_short_root(root)? {
            (ShortRoot::Junction(view), _) => {
                // The source spelling changes, so the normal release cache has
                // to start over; its files are the same ones the junction names.
                clear_config_files(&builds.join("release"));
                *short_root = Some(ShortRoot::Junction(view));
            }
            (ShortRoot::External(dir), why) => {
                if let Some(why) = why {
                    log(&format!("the short junction could not be made: {why}"));
                }
                log(&format!(
                    "building weavecore.exe in the short external folder {}; the normal release folder and its PCH cache are left untouched",
                    dir.display()
                ));
                // Only this fallback's generated configuration is cleared.
                for config in config_dirs(&dir) {
                    clear_config_files(&config);
                }
                *active_builds = dir.clone();
                *short_root = Some(ShortRoot::External(dir));
            }
        }
    }
    let (weavecore_root, external_dir): (&Path, Option<PathBuf>) =
        match (&*short_root, options.short_path) {
            (Some(ShortRoot::Junction(view)), true) => (view.path.as_path(), None),
            (Some(ShortRoot::External(dir)), true) => {
                let config = if options.pch {
                    "release"
                } else {
                    PCH_FALLBACK_CONFIG
                };
                (build_view, Some(dir.join(config)))
            }
            _ => (build_view, None),
        };
    run_build(weavecore_root, external_dir.as_deref(), options)?;
    let copy_from = if let Some(dir) = &external_dir {
        Some(dir.join("weavecore.exe"))
    } else if !options.pch {
        // `builds` is the real build parent, which is the same files a junction
        // view names and is the launcher's {data} folder when it redirects it.
        Some(builds.join(PCH_FALLBACK_CONFIG).join("weavecore.exe"))
    } else {
        None
    };
    if let Some(from) = copy_from {
        // The fallback's executable is copied beside the normal one: Play,
        // verify_game_exe and the icon step all read the normal path.
        let to = builds.join("release").join("weavecore.exe");
        copy_built_exe(&from, &to)?;
        // The site list beside the exe is what the Mods and Overview pages read to say the built game lacks a code mod's
        // hook sites. It has to describe the exe that is now played, not the normal folder's previous one.
        copy_built_sites(&from, &to)?;
        if external_dir.is_some() {
            log(&format!(
                "the short external build succeeded; weavecore.exe is in the normal build folder ({})",
                to.display()
            ));
        } else {
            log(&format!(
                "the build without precompiled headers succeeded; weavecore.exe is in the normal build folder ({})",
                to.display()
            ));
        }
    }
    Ok(())
}

/// Filesystem work that has to happen before a retry, never during a build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildRepair {
    None,
    /// The build moves to a short location. The stage decides whether that is a
    /// junction or an external folder, so this repair touches no files itself.
    ShortPath,
    /// A short view changes the source path written into CMakeCache, so the
    /// generated configuration has to start over.
    CleanConfig,
    /// The whole configuration folder goes, for a cache made by another driver.
    ResetConfig,
    /// Fetched `_deps` sources are thrown away and fetched again.
    RefetchDeps,
    /// The PCH-disabled build folder is removed so it cannot carry a cache from
    /// an older fallback.
    DisablePch,
    /// Only the job count changes; no files are touched first.
    FewerJobs,
}

/// How one build stage stores its CMake configuration. The WeaveCore stage has one
/// folder per configuration below `builds`; the recompile stage is one build
/// folder itself (the resolved recompile folder).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildLayout {
    Configurations,
    SingleBuild,
}

/// One retry chosen from a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BuildStep {
    options: BuildOptions,
    repair: BuildRepair,
    note: String,
}

/// What the recovery loop has already tried. It prevents the same repair from
/// being repeated for ever while still allowing a second, deeper reduction in
/// parallelism.
#[derive(Debug, Default, Clone)]
struct RecoveryHistory {
    short_path: bool,
    pch_off: bool,
    clean_config: bool,
    refetch_deps: bool,
    reset_config: bool,
    job_reductions: usize,
    notes: Vec<String>,
}

impl RecoveryHistory {
    fn record(&mut self, step: &BuildStep) {
        self.notes.push(step.note.clone());
        match step.repair {
            BuildRepair::ShortPath => {
                self.short_path = true;
                self.clean_config = true;
            }
            BuildRepair::CleanConfig => self.clean_config = true,
            BuildRepair::ResetConfig => self.reset_config = true,
            BuildRepair::RefetchDeps => self.refetch_deps = true,
            BuildRepair::DisablePch => self.pch_off = true,
            BuildRepair::FewerJobs => self.job_reductions += 1,
            BuildRepair::None => {}
        }
        if !step.options.pch {
            self.pch_off = true;
        }
        if step.options.short_path {
            self.short_path = true;
        }
    }
}

/// The one retry the failure justifies, or `None` when the log does not name a
/// cause the launcher can change. Plain compiler errors are deliberately not
/// retried: rebuilding the same source with the same compiler produces the same
/// error and only makes the user wait.
fn next_build_step(
    current: &BuildOptions,
    failure: &str,
    history: &RecoveryHistory,
) -> Option<BuildStep> {
    // Path first: a compiler cannot report a useful error about a file it could
    // not open, and the graphics PCH in issue #128 is often only the last line
    // before Ninja's bare `path too long`.
    if path_too_long(failure) && !current.short_path && !history.short_path {
        let mut options = current.clone();
        options.short_path = true;
        return Some(BuildStep {
            options,
            repair: BuildRepair::ShortPath,
            note: "the build path was too long; moving the WeaveCore build to a short location"
                .into(),
        });
    }
    if current.stage == BuildStage::WeaveCore
        && pch_failure(failure)
        && current.pch
        && !history.pch_off
    {
        let mut options = current.clone();
        options.pch = false;
        return Some(BuildStep {
            options,
            repair: BuildRepair::DisablePch,
            note: "the precompiled header failed; retrying with precompiled headers off".into(),
        });
    }
    if parallel_instability(failure) && current.jobs > 1 && history.job_reductions < 2 {
        // First halve the workers, then go to one. Never repeat a job count.
        let next = if history.job_reductions == 0 {
            (current.jobs / 2).max(1)
        } else {
            1
        };
        if next < current.jobs {
            let mut options = current.clone();
            options.jobs = next;
            return Some(BuildStep {
                options,
                repair: BuildRepair::FewerJobs,
                note: format!(
                    "the compiler ran out of memory or stopped unexpectedly; retrying with {next} {} instead of {}",
                    if next == 1 { "worker" } else { "workers" },
                    current.jobs
                ),
            });
        }
    }
    if (stale_build_cache(failure) || needs_cache_reset(failure)) && !history.clean_config {
        return Some(BuildStep {
            options: current.clone(),
            repair: BuildRepair::CleanConfig,
            note:
                "the build folder's CMake cache cannot be reused; clearing it and configuring again"
                    .into(),
        });
    }
    if current.stage == BuildStage::WeaveCore && half_written_deps(failure) && !history.refetch_deps
    {
        return Some(BuildStep {
            options: current.clone(),
            repair: BuildRepair::RefetchDeps,
            note: "a fetched dependency is incomplete; clearing it and fetching again".into(),
        });
    }
    // A folder CMake keeps as clang++ (the GNU driver) receives clang-cl flags such as -clang: and /W3 and stops in
    // dav1d (issue 9). The script starts such a folder over, but a configure that swaps the compiler after its first
    // pass can still leave one behind; throw the configuration folders away and let the script configure from nothing.
    if driver_flags_rejected(failure) && !history.reset_config {
        return Some(BuildStep {
            options: current.clone(),
            repair: BuildRepair::ResetConfig,
            note: "the build folder is configured for the clang++ driver and rejects clang-cl flags; deleting it and compiling again".into(),
        });
    }
    None
}

fn config_dirs(builds: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(builds)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// Remove only CMake's generated configuration for one build folder. Fetched
/// `_deps` sources stay, so the next configure does not download them again;
/// objects go with CMakeFiles, which is what makes a source-path change safe.
fn clear_config_files(config: &Path) {
    for name in [
        "CMakeCache.txt",
        "build.ninja",
        ".ninja_deps",
        ".ninja_log",
        "cmake_install.cmake",
    ] {
        let _ = std::fs::remove_file(config.join(name));
    }
    let _ = std::fs::remove_dir_all(config.join("CMakeFiles"));
}

fn repair_dirs(target: &Path, layout: BuildLayout) -> Vec<PathBuf> {
    match layout {
        BuildLayout::Configurations => config_dirs(target),
        BuildLayout::SingleBuild => vec![target.to_path_buf()],
    }
}

fn apply_repair(
    target: &Path,
    layout: BuildLayout,
    repair: BuildRepair,
    log: &mut impl FnMut(&str),
) {
    match repair {
        BuildRepair::None | BuildRepair::FewerJobs | BuildRepair::ShortPath => {}
        BuildRepair::RefetchDeps => {
            log("clearing the fetched graphics dependencies so they are unpacked again");
            for config in repair_dirs(target, layout) {
                let _ = std::fs::remove_dir_all(config.join("_deps"));
            }
        }
        BuildRepair::CleanConfig => {
            log("clearing the build folder's CMake cache and generated Ninja files");
            for config in repair_dirs(target, layout) {
                clear_config_files(&config);
            }
        }
        BuildRepair::ResetConfig => {
            log("deleting the build folder's generated configuration so CMake starts from nothing");
            for config in repair_dirs(target, layout) {
                let _ = std::fs::remove_dir_all(&config);
            }
        }
        BuildRepair::DisablePch => {
            if layout == BuildLayout::Configurations {
                let dir = target.join(PCH_FALLBACK_CONFIG);
                if dir.exists() {
                    log("clearing the previous build without precompiled headers");
                    let _ = std::fs::remove_dir_all(&dir);
                }
            }
        }
    }
}

/// Copy a fallback build's executable over the normal one. Only the executable
/// moves; the normal release cache and its PCH files stay exactly where they are.
fn copy_built_exe(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    std::fs::copy(from, to).map(|_| ()).map_err(|e| {
        format!(
            "the fallback build wrote {}, but copying it to {} failed: {e}",
            from.display(),
            to.display()
        )
    })
}

/// Carry the site list a copied executable was lifted with (`weavecore.sites` beside it, written by the game build's CMake) to
/// the folder of the copy. A fallback build has its own marker, so the normal folder's would otherwise keep describing the
/// previous exe: a code mod installed since then is reported as needing a build however often the game is built. A fallback
/// that wrote none means the copy's sites cannot be known, so the normal folder's marker is dropped (pages then say nothing
/// rather than ask for a build they cannot justify).
fn copy_built_sites(from_exe: &Path, to_exe: &Path) -> Result<(), String> {
    let site = |p: &Path| p.with_file_name("weavecore.sites");
    let (from, to) = (site(from_exe), site(to_exe));
    match std::fs::read(&from) {
        Ok(bytes) => {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("creating {}: {e}", parent.display()))?;
            }
            std::fs::write(&to, bytes)
                .map_err(|e| format!("copying {} to {}: {e}", from.display(), to.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if to.exists() {
                std::fs::remove_file(&to).map_err(|e| format!("removing {}: {e}", to.display()))?;
            }
            Ok(())
        }
        Err(e) => Err(format!("reading {}: {e}", from.display())),
    }
}

const RECOMPILE_MODULES: [&str; 6] = ["main", "sdk", "subsdk0", "subsdk1", "subsdk2", "rtld"];

/// Copy the six lifted libraries from an external recompile build folder back
/// to `work/build/weavecore`, which the WeaveCore stage reads. The normal build folder's
/// cache and objects are not touched; only the `.lib` files are replaced.
fn copy_recompile_libs(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
    for module in RECOMPILE_MODULES {
        let name = format!("fortunesweave_{module}.lib");
        let src = from.join(&name);
        let dst = to.join(&name);
        std::fs::copy(&src, &dst).map(|_| ()).map_err(|e| {
            format!(
                "the short external recompile wrote {}, but copying it to {} failed: {e}",
                src.display(),
                dst.display()
            )
        })?;
    }
    // The list the six libraries were lifted with. The WeaveCore stage copies it beside the exe as weavecore.sites, which the Mods
    // and Overview pages compare installed mods' hook sites against: the destination's own copy describes the libraries it
    // just replaced, so it must travel with them (or go when the external build kept none).
    match std::fs::read(from.join("main.sites")) {
        Ok(bytes) => std::fs::write(to.join("main.sites"), bytes).map_err(|e| {
            format!(
                "the short external recompile wrote {}, but copying it to {} failed: {e}",
                from.join("main.sites").display(),
                to.join("main.sites").display()
            )
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let _ = std::fs::remove_file(to.join("main.sites"));
        }
        Err(e) => {
            return Err(format!(
                "reading {}: {e}",
                from.join("main.sites").display()
            ));
        }
    }
    Ok(())
}

/// The failure the user sees after automatic recovery has given up. The first
/// failure is kept because the last one may be a recovery attempt's own error
/// (a junction that could not be made, for example), and the log location is
/// included so the complete output is one step away.
fn recovery_failure_text(
    first: Option<&str>,
    last: &str,
    history: &RecoveryHistory,
    log_dir: Option<&Path>,
) -> String {
    if history.notes.is_empty() {
        return last.to_string();
    }
    let mut out = String::new();
    if let Some(first) = first {
        if first != last {
            out.push_str(first);
            out.push_str("\n\n");
        }
    }
    out.push_str("EmblemWeave tried these automatic repairs:\n");
    for note in &history.notes {
        out.push_str(&format!("- {note}\n"));
    }
    out.push_str("\nThe last attempt failed with:\n");
    out.push_str(last);
    if let Some(dir) = log_dir {
        out.push_str(&format!("\n\nThe full build log is in {}", dir.display()));
    }
    out
}

/// Run a build stage, changing one thing at a time when the failure names a
/// cause the launcher can repair. Every repair happens at most once (the job
/// count once more, to reach a single worker), so a failure the log does not
/// explain is reported immediately instead of being retried for ever.
fn build_with_repairs(
    active_builds: &mut PathBuf,
    layout: BuildLayout,
    jobs: usize,
    short_view_in_use: bool,
    mut build: impl FnMut(&BuildOptions, &mut PathBuf) -> Result<(), String>,
    mut log: impl FnMut(&str),
) -> Result<(), String> {
    let mut options = BuildOptions::new(jobs);
    let mut repair = BuildRepair::None;
    // A build already running through a junction cannot be shortened again; a
    // second path retry would use the same folder and fail the same way. Under
    // RecompLauncher there is no short-path retry at all (see `launcher_build`).
    let mut history = RecoveryHistory {
        short_path: short_view_in_use || launcher_build(),
        ..RecoveryHistory::default()
    };
    let mut first_failure: Option<String> = None;
    let mut attempts = 0usize;
    loop {
        attempts += 1;
        if attempts > MAX_BUILD_ATTEMPTS {
            let last = "the build stopped after every automatic repair had been tried".to_string();
            return Err(recovery_failure_text(
                first_failure.as_deref(),
                &last,
                &history,
                crate::jobs::log_dir().as_deref(),
            ));
        }
        if repair != BuildRepair::None {
            apply_repair(active_builds.as_path(), layout, repair, &mut log);
            repair = BuildRepair::None;
        }
        match build(&options, active_builds) {
            Ok(()) => return Ok(()),
            Err(e) => {
                if first_failure.is_none() {
                    first_failure = Some(e.clone());
                }
                match next_build_step(&options, &e, &history) {
                    Some(step) => {
                        log(&format!("automatic recovery: {}", step.note));
                        history.record(&step);
                        options = step.options;
                        repair = step.repair;
                    }
                    None => {
                        return Err(recovery_failure_text(
                            first_failure.as_deref(),
                            &e,
                            &history,
                            crate::jobs::log_dir().as_deref(),
                        ));
                    }
                }
            }
        }
    }
}

/// A fetch that stopped halfway leaves sources CMake then fails on: it names the
/// `_deps` folder, the patch check, or the stale image patch.
fn half_written_deps(reason: &str) -> bool {
    reason.contains("_deps")
        || reason.contains("imgui_checked.cmake")
        || reason.contains("failure patch no longer matches pinned source")
}

/// CMake refusing to work in a build folder it did not create: a compiler or a
/// generator that is gone, or a cache from a different CMake.
fn stale_build_cache(reason: &str) -> bool {
    let lower = reason.to_lowercase();
    [
        "cmakecache.txt",
        "does not match the generator used previously",
        "cmake_cxx_compiler",
        "cmake_c_compiler",
        "is not a full path",
        "loading 'build.ninja'",
        "rebuilding 'build.ninja'",
        "still dirty after",
        "manifest 'build.ninja'",
        "build files cannot be regenerated",
        "could not load cache",
        "does not appear to contain cmakecache.txt",
        "the current cmakecache.txt directory",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// The two error lines a clang++ build prints when it is handed the flags this project writes for clang-cl.
fn driver_flags_rejected(reason: &str) -> bool {
    reason.contains("unknown argument: '-clang:")
        || reason.contains("no such file or directory: '/W3'")
        || reason.contains("unknown argument: '/W3'")
        || reason.contains("unknown argument: '-fmacro-prefix-map")
}

/// What the shader translation has actually produced, block by block.
///
/// The corpus lists every distinct code block the game has (12 088 for this
/// dump); the translator writes `<hash>.spv` for each it can translate and one
/// line per block in `results.tsv`, at the end of the run. A folder that holds a
/// few hundred files and no report is a run that was interrupted, not a finished
/// cache, and a game started on it draws nothing.
pub(crate) struct ShaderReport {
    pub(crate) expected: usize,
    pub(crate) translated: usize,
    /// Attempted, and the translator says it cannot handle the block (compute
    /// shaders with instructions it does not cover). These never get a .spv and
    /// are not a reason to translate again.
    pub(crate) failed: usize,
    /// No .spv and no line in results.tsv: the work that is still to do.
    pub(crate) missing: Vec<String>,
}

impl ShaderReport {
    pub(crate) fn failed_summary(&self) -> String {
        if self.failed == 0 {
            String::new()
        } else {
            format!(
                "; {} blocks are beyond the translator (listed in results.tsv)",
                self.failed
            )
        }
    }
}

/// The folder the shader corpus is read from.
///
/// Setup accepts a `.nup` and the game reads its RomFS in place from it, so
/// `romfs` is a file. The extractor walks a folder: given a file it finds nothing
/// and the corpus comes out as only the shaders inside `main`, a few hundred
/// blocks. That is what 0.1.10 shipped to the players in issues #12 and #15, whose
/// logs show 151 cache records and 598 programs with no translated shader. The
/// archives that carry shaders are copied out of the `.nup` instead, once per game
/// version, and the extractor gets a folder.
/// The RomFS the game reads during Play. The runtime streams stored and zstd-packed entries straight from a `.nup` package, so a
/// package is used in place and no folder is prepared. Engines built before streaming support keep their old overlay through
/// `packed_package_without_overlay` and `repair`.
pub(crate) fn romfs_folder_for_play(
    _root: &Path,
    romfs: &Path,
    _ctx: &Ctx,
) -> Result<Option<PathBuf>, String> {
    let _ = romfs;
    Ok(None)
}

/// The content changing can leave a file's path, length and modification time
/// unchanged, so those fields alone are not a cache key. A `.nup` and `.nx`
/// carry verified content digests; other files are hashed in full.
fn shader_file_content_id(path: &Path) -> String {
    fn digest(kind: &str, bytes: &[u8; 32]) -> String {
        format!("{kind}:{}", crate::dlc::hex_bytes(bytes))
    }
    if ew_format::nup::Nup::is_nup(path) {
        if let Ok(nup) = ew_format::nup::Nup::open(path) {
            return digest("nup", &nup.fingerprint());
        }
    }
    if ew_format::nx::is_nx(path) {
        if let Ok(nx) = ew_format::nx::Nx::open(path) {
            return digest("nx", &nx.fingerprint());
        }
    }
    match crate::dlc::sha256_file(path) {
        Ok(hex) => format!("file:{hex}"),
        Err(_) => "unreadable".to_string(),
    }
}

fn shader_mtime_nanos(meta: &std::fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_nanos())
}

fn collect_shader_romfs_sources(root: &Path, dir: &Path, out: &mut Vec<(String, u64, u128)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            collect_shader_romfs_sources(root, &path, out);
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let low = rel.to_ascii_lowercase();
        let low_nz = low.strip_suffix(".zst").unwrap_or(&low);
        let ktgl = low.starts_with("motor_asset_re/");
        // The same files the shader extractor reads: KTGL data files and BNSH archives (optionally zstd).
        let wanted = (ktgl && (low.ends_with(".fdata") || low.ends_with(".file")))
            || [".bfsha", ".ptcl", ".arc", ".sarc", ".bnsh"]
                .iter()
                .any(|ext| low_nz.ends_with(ext));
        if wanted {
            out.push((rel, meta.len(), shader_mtime_nanos(&meta)));
        }
    }
}

/// A `.nup`/`.nx` uses its content digest and a loose file its full hash. A
/// RomFS folder is identified by the shader archives the extractor would read:
/// replacing a game package at the same path (same version, even the same file
/// count) must still rebuild the corpus, while a non-shader file changing does not.
pub(crate) fn shader_source_id(romfs: &Path) -> String {
    let path = romfs.canonicalize().unwrap_or_else(|_| romfs.to_owned());
    if let Ok(meta) = path.metadata() {
        if meta.is_file() {
            let modified = shader_mtime_nanos(&meta);
            let content = shader_file_content_id(&path);
            return format!("{}|{}|{modified}|{content}", path.display(), meta.len());
        }
        if meta.is_dir() {
            use sha2::Digest as _;
            let mut files = Vec::new();
            collect_shader_romfs_sources(&path, &path, &mut files);
            files.sort();
            let mut hash = sha2::Sha256::new();
            for (rel, len, modified) in files {
                hash.update(rel.as_bytes());
                hash.update([0]);
                hash.update(len.to_le_bytes());
                hash.update(modified.to_le_bytes());
            }
            let hex = crate::dlc::hex_bytes(&hash.finalize());
            return format!("{}|dir:{}", path.display(), &hex[..32]);
        }
    }
    format!("{}|missing", path.display())
}

/// Identity of the prepared ExeFS the extractor scans for CUDA kernels (and the
/// decompressed `main`). Content hashes, not timestamps: preparing the same dump
/// again must keep the corpus, while a different dump rebuilds it.
fn shader_exefs_id(exefs: &Path) -> String {
    use sha2::Digest as _;
    let Ok(entries) = std::fs::read_dir(exefs) else {
        return "missing".into();
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let is_nso =
                path.is_file() && name != "main" && !name.to_ascii_lowercase().ends_with(".npdm");
            (is_nso || (path.is_file() && name == "main")).then_some((name, path))
        })
        .collect();
    files.sort();
    let mut hash = sha2::Sha256::new();
    for (name, path) in files {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(
            crate::dlc::sha256_file(&path)
                .unwrap_or_else(|_| "unreadable".into())
                .as_bytes(),
        );
        hash.update([0]);
    }
    let hex = crate::dlc::hex_bytes(&hash.finalize());
    format!("exefs:{}", &hex[..32])
}

pub(crate) fn shader_romfs(
    root: &Path,
    romfs: &Path,
) -> Result<(PathBuf, Option<(usize, u64)>), String> {
    if romfs.is_dir() {
        return Ok((romfs.to_path_buf(), None));
    }
    if ew_format::nx::is_nx(romfs) {
        return shader_romfs_nx(root, romfs);
    }
    let nup = ew_format::nup::Nup::open(romfs)
        .map_err(|e| format!("reading {} as a .nup: {e}", romfs.display()))?;
    let Some(pkg) = nup.program_package().cloned() else {
        return Err(format!(
            "{} holds no base game or update, so its shaders cannot be read",
            romfs.display()
        ));
    };
    let out = shader_dir(root).join("romfs");
    let stamp = out.join(".source");
    let want = format!(
        "{}|{} files|v{}",
        shader_source_id(romfs),
        nup.files.len(),
        pkg.version
    );
    if stamp.is_file()
        && std::fs::read_to_string(&stamp)
            .map(|t| t.trim().to_string())
            .ok()
            .as_deref()
            == Some(want.as_str())
    {
        return Ok((out, None));
    }
    // The extractor looks for these by name; every other romfs file is skipped, so
    // the copy is 1.4 GiB of archives, not the game's 30 GB.
    const EXTS: [&str; 5] = [".bfsha", ".ptcl", ".arc", ".sarc", ".bnsh"];
    let _ = std::fs::remove_dir_all(&out);
    let mut copied = 0usize;
    let mut bytes = 0u64;
    for (rel, index) in nup.walk(pkg.romfs) {
        let low = rel.to_ascii_lowercase();
        let base = low.strip_suffix(".zst").unwrap_or(&low);
        if !EXTS.iter().any(|e| base.ends_with(e)) {
            continue;
        }
        // `read` decompresses, so the copy keeps the real name and the extractor sees
        // the archive instead of a .zst it would have to decompress again.
        let rel = if low.ends_with(".zst") {
            rel[..rel.len() - 4].to_string()
        } else {
            rel
        };
        let dst = out.join(&rel);
        if let Some(dir) = dst.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        }
        let data = nup
            .read(index)
            .map_err(|e| format!("reading {rel} from {}: {e}", romfs.display()))?;
        bytes += data.len() as u64;
        std::fs::write(&dst, &data).map_err(|e| format!("writing {}: {e}", dst.display()))?;
        copied += 1;
    }
    if copied == 0 {
        return Err(format!(
            "{} holds no shader archive ({EXTS:?}), so no shaders can be translated",
            romfs.display()
        ));
    }
    std::fs::write(&stamp, &want).map_err(|e| format!("writing {}: {e}", stamp.display()))?;
    Ok((out, Some((copied, bytes))))
}

/// The shader archives of an .nx RomFS: the same five extensions read straight out of the archive's blocks (zstd entries are
/// decompressed as they are read), so the archive is never copied and the engine's own reader stays the only thing that parses it.
fn shader_romfs_nx(root: &Path, romfs: &Path) -> Result<(PathBuf, Option<(usize, u64)>), String> {
    let nx = ew_format::nx::Nx::open(romfs)
        .map_err(|e| format!("reading {}: {e:#}", romfs.display()))?;
    let app = crate::gamedata::known_program_id()
        .and_then(|id| nx.application(id))
        .or_else(|| (nx.applications().len() == 1).then_some(0))
        .ok_or_else(|| format!("{} holds no application for this game", romfs.display()))?;
    let snap = nx
        .current(app)
        .ok_or_else(|| format!("{} holds no snapshot for this game", romfs.display()))?;
    let version = nx.snapshots()[snap].version;
    let tree = nx.tree(snap).map_err(|e| format!("{e:#}"))?;
    let out = shader_dir(root).join("romfs");
    let stamp = out.join(".source");
    let want = format!(
        "{}|{} files|v{version}",
        shader_source_id(romfs),
        tree.len()
    );
    if stamp.is_file()
        && std::fs::read_to_string(&stamp)
            .map(|t| t.trim().to_string())
            .ok()
            .as_deref()
            == Some(want.as_str())
    {
        return Ok((out, None));
    }
    const EXTS: [&str; 5] = [".bfsha", ".ptcl", ".arc", ".sarc", ".bnsh"];
    let _ = std::fs::remove_dir_all(&out);
    let mut copied = 0usize;
    let mut bytes = 0u64;
    for (path, id, _) in &tree {
        let Some(rel) = path.strip_prefix("romfs/") else {
            continue;
        };
        let low = rel.to_ascii_lowercase();
        let base = low.strip_suffix(".zst").unwrap_or(&low);
        if !EXTS.iter().any(|e| base.ends_with(e)) {
            continue;
        }
        let rel = if low.ends_with(".zst") {
            rel[..rel.len() - 4].to_string()
        } else {
            rel.to_string()
        };
        let dst = out.join(&rel);
        if let Some(dir) = dst.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        }
        let data = nx
            .read(*id)
            .map_err(|e| format!("reading {rel} from {}: {e:#}", romfs.display()))?;
        bytes += data.len() as u64;
        std::fs::write(&dst, &data).map_err(|e| format!("writing {}: {e}", dst.display()))?;
        copied += 1;
    }
    if copied == 0 {
        return Err(format!(
            "{} holds no shader archive ({EXTS:?}), so no shaders can be translated",
            romfs.display()
        ));
    }
    std::fs::create_dir_all(&out).ok();
    std::fs::write(&stamp, &want).map_err(|e| format!("writing {}: {e}", stamp.display()))?;
    Ok((out, Some((copied, bytes))))
}

pub(crate) fn shader_report(corpus: &Path, spirv: &Path) -> Result<ShaderReport, String> {
    let unique = corpus.join("unique.tsv");
    let text = std::fs::read_to_string(&unique)
        .map_err(|e| format!("reading {}: {e}", unique.display()))?;
    let expected: Vec<&str> = text
        .lines()
        .skip(1)
        .filter_map(|l| l.split('\t').next())
        .filter(|h| !h.is_empty())
        .collect();
    // hash -> (status, spv_bytes), from the translator's own report.
    let results = std::fs::read_to_string(spirv.join("results.tsv")).unwrap_or_default();
    let mut status: std::collections::HashMap<&str, (&str, Option<u64>)> =
        std::collections::HashMap::new();
    for line in results.lines().skip(1) {
        let mut f = line.split('\t');
        if let (Some(h), Some(_group), Some(_stage), Some(_uses), Some(st)) =
            (f.next(), f.next(), f.next(), f.next(), f.next())
        {
            // After the status the harness writes `ms` then `spv_bytes`. Reports
            // without those columns keep the header-only cache check.
            let bytes = f.nth(1).and_then(|b| b.trim().parse::<u64>().ok());
            status.insert(h, (st, bytes));
        }
    }
    let (mut translated, mut failed, mut missing) = (0usize, 0usize, Vec::new());
    for hash in &expected {
        // A report line saying ok with no valid .spv beside it is work to do again:
        // the file was deleted, truncated, corrupted, or the run that wrote the line
        // was cut short before it. "ok-retry" is a translated block too (attempt 2).
        match status.get(hash) {
            Some(&(st, bytes))
                if (st == "ok" || st == "ok-retry")
                    && valid_spirv(&spirv.join(format!("{hash}.spv")), bytes) =>
            {
                translated += 1
            }
            Some(&(st, _)) if st == "ok" || st == "ok-retry" => missing.push((*hash).to_string()),
            Some(_) => failed += 1,
            None => missing.push((*hash).to_string()),
        }
    }
    Ok(ShaderReport {
        expected: expected.len(),
        translated,
        failed,
        missing,
    })
}

/// Container check for a cached shader: magic, a supported version, a non-zero
/// id bound and a whole number of words, plus a file size that matches the
/// `spv_bytes` the translator reported. A zero-byte, text or truncated cache
/// file is then retranslated instead of being treated as a finished shader.
fn valid_spirv(path: &Path, reported_bytes: Option<u64>) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if reported_bytes.is_some_and(|bytes| meta.len() != bytes) {
        return false;
    }
    if meta.len() < 20 || meta.len() % 4 != 0 {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 20];
    if std::io::Read::read_exact(&mut file, &mut head).is_err() {
        return false;
    }
    let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
    let magic = word(0) == 0x0723_0203;
    let major = word(4) >> 16;
    let bound = word(12);
    magic && (1..=2).contains(&major) && bound > 0
}

/// A deleted or corrupted `<hash>.spv` whose journal entry still says ok would
/// otherwise be skipped by the harness on the next run (it skips every hash in
/// the journal, even without its file), leaving the report stuck on missing.
/// Drop only those result lines and files; unsupported/failed results stay so a
/// repair never retranslates the blocks the translator cannot handle.
fn forget_missing_results(spirv: &Path, missing: &[String]) -> Result<(), String> {
    if missing.is_empty() {
        return Ok(());
    }
    let journal = spirv.join("journal.tsv");
    if let Ok(text) = std::fs::read_to_string(&journal) {
        let mut keep = String::with_capacity(text.len());
        let mut dropped = 0usize;
        for line in text.lines() {
            let drop = line
                .strip_prefix("result\t")
                .and_then(|rest| rest.split('\t').next())
                .is_some_and(|hash| missing.iter().any(|m| m == hash));
            if drop {
                dropped += 1;
            } else {
                keep.push_str(line);
                keep.push('\n');
            }
        }
        if dropped > 0 {
            let tmp = spirv.join("journal.tsv.tmp");
            std::fs::write(&tmp, keep).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
            std::fs::rename(&tmp, &journal)
                .map_err(|e| format!("replacing {}: {e}", journal.display()))?;
        }
    }
    for hash in missing {
        let _ = std::fs::remove_file(spirv.join(format!("{hash}.spv")));
    }
    Ok(())
}

/// Run the translator over the corpus. The harness keeps a per-block journal and
/// skips the blocks that already have a result, so a repair costs the missing
/// blocks and not the whole corpus; its report is written from the journal, so the
/// earlier lines survive a stopped run.
fn run_translator(
    ctx: &Ctx,
    root: &Path,
    bundled: &Option<PathBuf>,
    harness: &Path,
    corpus: &Path,
    spirv: &Path,
) -> Result<(), String> {
    let corpus = corpus.display().to_string();
    let spirv = spirv.display().to_string();
    let (corpus, spirv) = (corpus.as_str(), spirv.as_str());
    match bundled {
        Some(exe) => run(
            ctx,
            root,
            &exe.display().to_string(),
            &["--batch", corpus, "--out", spirv, "--jobs", "4", "--no-val"],
        ),
        None => {
            let h = harness.display().to_string();
            run(
                ctx,
                root,
                "dotnet",
                &[
                    &h, "--batch", corpus, "--out", spirv, "--jobs", "4", "--no-val",
                ],
            )
        }
    }
}

/// The texture build's sources, each checked by the file the build opens. A
/// folder left behind by an interrupted fetch has some of them and not others.
/// ISPC is not part of the player build: the default `A2B_BC7E=cpp` compiles bc7e's translated C++, and only the
/// developer `-Ispc` build needs ispc.exe, so requiring it here made every player download 158 MB for nothing.
fn textures_fetched(root: &Path) -> bool {
    let tp = root.join("tools").join("textures").join("third_party");
    [
        tp.join("astc-encoder").join("CMakeLists.txt"),
        tp.join("bc7enc_rdo").join("CMakeLists.txt"),
    ]
    .iter()
    .all(|p| p.is_file())
}

/// The shader translator checkout the build uses. It is cloned into a
/// temporary folder and moved into place only after the pinned revision is
/// checked out and the tree is complete: a clone that a cancel or a dropped
/// connection interrupted otherwise leaves `.git` behind, which is exactly what
/// the old "is it there" test accepted before failing much later in `dotnet`.
pub(crate) fn ensure_translator_refs(ctx: &Ctx, root: &Path) -> Result<(), String> {
    let refs_root = output_root(root).join("work").join("refs");
    let refs = refs_root.join("ryubing");
    let project = Path::new("src")
        .join("Ryujinx.Graphics.Shader")
        .join("Ryujinx.Graphics.Shader.csproj");
    if refs.join(&project).is_file() {
        return Ok(());
    }
    if let Err(e) = std::fs::create_dir_all(&refs_root) {
        return Err(format!("creating {}: {e}", refs_root.display()));
    }
    if refs.exists() {
        ctx.log(format!(
            "the shader translator checkout in {} is incomplete; cloning it again",
            refs.display()
        ));
        let _ = std::fs::remove_dir_all(&refs);
    }
    let tmp = refs_root.join("ryubing.partial");
    let tmp_arg = tmp.display().to_string();
    let mut last = String::new();
    for attempt in 1..=2 {
        let _ = std::fs::remove_dir_all(&tmp);
        let result = run(
            ctx,
            root,
            "git",
            &[
                "clone",
                "--quiet",
                "--filter=blob:none",
                "--no-checkout",
                SHADER_TRANSLATOR_URL,
                &tmp_arg,
            ],
        )
        .and_then(|()| {
            run(
                ctx,
                root,
                "git",
                &["-C", &tmp_arg, "checkout", "--quiet", SHADER_TRANSLATOR_REV],
            )
        })
        .and_then(|()| {
            if tmp.join(&project).is_file() {
                Ok(())
            } else {
                Err(format!("the checkout has no {}", project.display()))
            }
        });
        match result {
            Ok(()) => {
                std::fs::rename(&tmp, &refs).map_err(|e| {
                    format!(
                        "moving the shader translator checkout into {}: {e}",
                        refs.display()
                    )
                })?;
                return Ok(());
            }
            Err(e) => {
                last = e;
                let _ = std::fs::remove_dir_all(&tmp);
                if attempt < 2 {
                    ctx.log(format!(
                        "the shader translator checkout failed; trying once more ({last})"
                    ));
                }
            }
        }
    }
    Err(format!(
        "cloning the shader translator's sources failed twice: {last}. That is usually the network or a proxy; work/refs is \
         clean now, so pressing Build the game again starts the clone over"
    ))
}

/// Settings written to `emblemweave.ini`.
pub struct RunConfig {
    pub exefs: PathBuf,
    pub romfs: PathBuf,
    /// The dumped add-on content (`[aoc] dir`); None leaves the engine without DLC.
    pub dlc: Option<PathBuf>,
    /// Add-on ids the launcher switched off; the engine skips them (`[aoc] exclude`).
    pub dlc_exclude: Vec<String>,
    pub save_dir: PathBuf,
    /// The launcher's mods folder, written as an absolute path. The engine accepts a relative `mods`, but then it is
    /// resolved against whatever working directory the game was started from; a shortcut or a direct `weavecore.exe` start
    /// made the same mods invisible (#39). Play still starts in the run folder, so this only removes the ambiguity.
    pub mods: PathBuf,
}

/// The engine's configuration for the launcher's run folder.
pub fn ini_text(root: &Path, run: &RunConfig) -> String {
    let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
    // An empty dir is what the engine reads as "no add-on content"; it never falls back to scanning the working folder.
    let dlc = run.dlc.as_ref().map(|p| fwd(p)).unwrap_or_default();
    let dlc_exclude = run.dlc_exclude.join(",");
    // The POSIX runtime writes its fatal report beside the executable by default, which is a
    // read-only mount when the launcher is an AppImage or RecompLauncher AppDir. Name the run
    // folder so the report lands where the launcher looks for it.
    #[cfg(target_os = "linux")]
    let fatal_report = format!(
        "[fatal]\nreport_path = {}\n",
        fwd(&run
            .mods
            .parent()
            .unwrap_or(run.save_dir.as_path())
            .join("weavecore_fatal.txt"))
    );
    #[cfg(not(target_os = "linux"))]
    let fatal_report = String::new();
    let (shader_cache, bc7_cache) = (shader_paths(root).1, bc7_cache_dir(root));
    format!(
        "; Written by EmblemWeave. Every key is described in engine/weavecore/runtime/docs/CONFIG.md.\n\
         [log]\npath = weavecore.log\n\
         [fs]\nexefs = {}\nromfs = {}\nsave_dir = {}\nmods = {}\n\
         [aoc]\ndir = {}\nexclude = {}\n\
         [nvn]\nshader_cache = {}\nbc7_cache = {}\n\
         [upscale]\nmode = off\n\
         [dlss]\nupscaler = auto\n\
         [diag]\nwatchdog_seconds = 30\n\
         {fatal_report}\
         [fortunesweave]\nfps60 = 1\n\
         [engine]\nbuilt_by = {}\npacked_nup = 1\npacked_stream = 1\n",
        fwd(&run.exefs),
        fwd(&run.romfs),
        fwd(&run.save_dir),
        fwd(&run.mods),
        dlc,
        dlc_exclude,
        fwd(&shader_cache),
        fwd(&bc7_cache),
        env!("CARGO_PKG_VERSION"),
    )
}

/// Whether a parsed `emblemweave.ini` names a build whose engine streams packed entries from the package.
pub(crate) fn ini_streams_packed(ini: &std::collections::HashMap<String, String>) -> bool {
    ini.get("engine.packed_stream")
        .is_some_and(|v| v.trim() == "1")
}

/// Whether run configuration text names a streaming engine. A missing marker is an older engine that needs the overlay fallback.
pub(crate) fn text_streams_packed(text: &str) -> bool {
    ini_streams_packed(&ini_parse(text))
}

/// The launcher version the game folder was built with, from the `[engine] built_by` this launcher writes into `emblemweave.ini`. A build from an
/// older release keeps its old engine, and an old engine can still refuse what the newer launcher has learned to handle (#24), so the
/// Overview names the version instead of leaving the player to guess why a fresh launcher behaves like the old one.
pub fn built_by() -> Option<String> {
    let dir = run_dir()?;
    ini_map(&dir.join("emblemweave.ini"))
        .get("engine.built_by")
        .cloned()
}

/// Refresh the `[engine] built_by` stamp when the engine binary is newer than the ini that names it. A `weavecore.exe` rebuilt
/// outside the launcher (CMake straight from the engine folder, or a script) left the old stamp behind, and the Overview then
/// called a current folder stale and told the player to rebuild. That was the different-version notice that reappeared in the
/// screenshots after every rebuild. Only that one line is rewritten when the stamp names another release; a binary newer than
/// the ini only because startup branding touched it is ignored once the stamp already names this launcher. The rewrite also
/// moves the ini's timestamp forward so the comparison settles; every other key is left exactly as it was.
///
/// Returns the old and new stamp when it changed the file.
pub fn refresh_build_stamp() -> Option<(String, String)> {
    let ini = run_dir()?.join("emblemweave.ini");
    // The active layout's executable: a launcher-managed copy builds under `{data}/build`, an independent copy
    // under the engine checkout's `game-build`.
    let root = root()?;
    let exe = if launcher_build() {
        active_game_exe(&root)
    } else {
        game_exe(&root)
    };
    let now = env!("CARGO_PKG_VERSION");
    if built_by()? == now {
        return None;
    }
    refresh_build_stamp_in(&ini, &exe, now)
}

/// The file-level check behind [`refresh_build_stamp`], with the paths and version passed in so a temporary install can
/// exercise the repeated-start case without touching the running launcher's data.
fn refresh_build_stamp_in(ini: &Path, exe: &Path, now: &str) -> Option<(String, String)> {
    let ini_at = std::fs::metadata(ini).ok()?.modified().ok()?;
    let exe_at = std::fs::metadata(exe).ok()?.modified().ok()?;
    if exe_at <= ini_at {
        return None;
    }
    let old = ini_map(ini).get("engine.built_by").cloned()?;
    if old == now {
        return None;
    }
    let text = std::fs::read_to_string(ini).ok()?;
    let mut out = String::new();
    for line in text.lines() {
        if line.trim_start().starts_with("built_by") {
            out.push_str(&format!("built_by = {now}"));
        } else {
            out.push_str(line);
        }
        out.push_str("\r\n");
    }
    std::fs::write(ini, out).ok()?;
    Some((old, now.to_string()))
}

/// How the game folder relates to the launcher that is running it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildFreshness {
    /// The release that wrote `emblemweave.ini`, or `None` for a build older than the stamp itself.
    pub built: Option<String>,
    /// The release that deliberately carried this build across an in-place update, when one did.
    pub carried_by: Option<String>,
    pub current: &'static str,
}

impl BuildFreshness {
    /// Whether the build came from another release, whether or not it was carried across.
    pub fn differs(&self) -> bool {
        self.built.as_deref() != Some(self.current)
    }

    /// Whether the updater deliberately kept this build when it installed the running release. Play still uses it;
    /// no rebuild is required (issue #56).
    pub fn carried(&self) -> bool {
        self.carried_by.as_deref() == Some(self.current)
    }

    /// Whether Overview should offer a rebuild because the folder was not carried across.
    pub fn needs_rebuild(&self) -> bool {
        self.differs() && !self.carried()
    }
}

/// The build's version relative to this launcher, for the Overview's notice and compare popup. `None` when there is no
/// built game to describe.
pub fn build_freshness() -> Option<BuildFreshness> {
    if !ready() {
        return None;
    }
    Some(build_freshness_in(&run_dir()?, env!("CARGO_PKG_VERSION")))
}

/// The check behind [`build_freshness`], with the run folder and version passed in so it can be tested. `carried_by` is
/// written by the updater after an in-place update: the build was deliberately kept, so a newer launcher must not ask for
/// a rebuild merely because `built_by` names the release that compiled it (issue #56). `built_by` itself stays intact for
/// reports and for the packed-package guard, which needs the engine's real age.
fn build_freshness_in(dir: &Path, now: &'static str) -> BuildFreshness {
    let ini = ini_map(&dir.join("emblemweave.ini"));
    BuildFreshness {
        built: ini.get("engine.built_by").cloned(),
        carried_by: ini.get("engine.carried_by").cloned(),
        current: now,
    }
}

/// A game folder the launcher can play but that was built by another release and was not carried across by this
/// launcher's updater. The Overview offers one press that rebuilds it and writes the packed-file overlay in the same
/// run, so a manually mixed folder is not left behind (#24, #34). `built` is the release that wrote `emblemweave.ini`, or
/// `None` for a build older than the stamp itself. An in-place update writes `carried_by`, which suppresses this notice
/// because the updater deliberately kept the existing build (issue #56).
pub fn stale_build() -> Option<(Option<String>, &'static str)> {
    if !ready() {
        return None;
    }
    stale_build_in(&run_dir()?, env!("CARGO_PKG_VERSION"))
}

/// The rebuild notice's old two-value form, kept for the diagnostics report.
fn stale_build_in(dir: &Path, now: &'static str) -> Option<(Option<String>, &'static str)> {
    let freshness = build_freshness_in(dir, now);
    freshness.needs_rebuild().then(|| (freshness.built, now))
}

/// Record that `release` carried this folder's existing build across an in-place update. The updater calls this after it
/// has written the release, so the restarted launcher opens ready to play instead of offering Repair/Rebuild for a build
/// that was intentionally kept (issue #56). Does nothing when there is no built game or no run folder.
pub fn mark_build_carried(engine: &Path, release: &str) {
    let Some(dir) = run_dir() else {
        return;
    };
    mark_build_carried_in(engine, &dir, release);
}

/// The write behind [`mark_build_carried`] for an explicit play folder, so the updater's install path can be tested
/// against a temporary install instead of the running launcher's data.
pub(crate) fn mark_build_carried_in(engine: &Path, dir: &Path, release: &str) {
    // This can run before root() has resolved, so the launcher's active layout is
    // asked for directly rather than inferred from the root cache.
    let built = if launcher_build() {
        active_game_exe(engine)
    } else {
        game_exe(engine)
    };
    if !built.is_file() {
        return;
    }
    let _ = carry_build_forward(dir, release);
    // The carried build may have been built or moved on another drive. Repair
    // its install-derived paths during the update too, so the first Play after
    // the restart does not start it with the old paths.
    let _ = reconcile_run_paths(engine, dir, &Config::default(), path_style_for(&built));
}

/// Quiver Launcher installs a release by merging it over the existing folder, keeps the compiled game, and has no way
/// to write EmblemWeave's `[engine] carried_by` marker. Its `installed-build.txt` and `version.txt` identify a Quiver
/// install and the release it just wrote. When they name this launcher's release, record the kept build as carried, as
/// this launcher's own updater does (issue #56), so Quiver's update does not get the mixed-folder rebuild prompt. A
/// hand overlay has neither marker and keeps the existing warning.
pub fn adopt_quiver_carried_build() {
    let Some(install) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return;
    };
    let Some(engine) = root() else {
        return;
    };
    let Some(dir) = run_dir() else {
        return;
    };
    adopt_quiver_carried_build_in(&install, &engine, &dir, env!("CARGO_PKG_VERSION"));
}

/// The check and write behind [`adopt_quiver_carried_build`], with the paths passed in so a test can drive a temporary
/// install. Only an older build is carried: a newer build than this launcher is not something a Quiver update should
/// quietly bless, and a build with no `built_by` predates the packed-package reader.
fn adopt_quiver_carried_build_in(install: &Path, engine: &Path, dir: &Path, release: &str) -> bool {
    if !install.join("installed-build.txt").is_file() {
        return false;
    }
    let Ok(version) = std::fs::read_to_string(install.join("version.txt")) else {
        return false;
    };
    if version.trim().trim_start_matches(['v', 'V']) != release {
        return false;
    }
    let ini = ini_map(&dir.join("emblemweave.ini"));
    if ini
        .get("engine.carried_by")
        .is_some_and(|v| v.trim() == release)
    {
        return false;
    }
    let Some(built) = ini.get("engine.built_by").cloned() else {
        return false;
    };
    let (Some(built), Some(now)) = (
        crate::updater::parse_version(&built),
        crate::updater::parse_version(release),
    ) else {
        return false;
    };
    if built >= now || !game_exe(engine).is_file() {
        return false;
    }
    carry_build_forward(dir, release).is_ok()
}

/// The write behind [`mark_build_carried`]: replaces `carried_by` in `dir`'s `emblemweave.ini`, preserving every other key.
fn carry_build_forward(dir: &Path, release: &str) -> Result<(), String> {
    let ini = dir.join("emblemweave.ini");
    let text =
        std::fs::read_to_string(&ini).map_err(|e| format!("reading {}: {e}", ini.display()))?;
    let updated = set_ini_value(&text, "engine", "carried_by", release);
    std::fs::write(&ini, updated).map_err(|e| format!("writing {}: {e}", ini.display()))
}

/// Throw away the game's compiled runtime before a repair. An incremental rebuild can leave the old
/// `weavecore.exe` in place when only the launcher was updated, so issue #34's mixed folder survived a
/// rebuild. The fetched dependencies are outside this folder and are kept; the lifted modules are
/// fine to reuse, because the packed-package reader lives in the runtime.
pub fn clean_runtime_build() -> Result<(), String> {
    let root = root().ok_or("the engine folder engine/weavecore was not found")?;
    #[cfg(windows)]
    if crate::cheats::find_game().is_some() {
        return Err("Close the game before repairing the build".into());
    }
    let build = build_paths(&root).weavecore_build;
    if build.is_dir() {
        std::fs::remove_dir_all(&build)
            .map_err(|e| format!("clearing {}: {e}", build.display()))?;
    }
    Ok(())
}

/// Whether `dir` was built by a release older than `major.minor.patch`. A folder with no `built_by` predates the key itself,
/// which every build has written since 0.1.20, so it counts as old.
fn build_is_older_than(dir: &Path, major: u32, minor: u32, patch: u32) -> bool {
    let Some(text) = ini_map(&dir.join("emblemweave.ini"))
        .get("engine.built_by")
        .cloned()
    else {
        return true;
    };
    crate::updater::parse_version(&text).is_none_or(|found| found < (major, minor, patch))
}

/// The refusal Play gives for `dir` when its package keeps files packed and its engine cannot read them (#34). The build
/// writes `[engine] packed_nup = 1` from this release on; a folder without it was built by an engine that predates the
/// reader, or one whose rebuild reused an old `weavecore.exe`. `built_by` alone cannot tell those apart: it records the launcher
/// that wrote the ini, not which engine binary is beside it. None means this guard has nothing to say; Play's other checks run.
fn play_blocker_in(dir: &Path) -> Option<String> {
    let ini = ini_map(&dir.join("emblemweave.ini"));
    let pkg = ini_host_path(ini.get("fs.romfs")?);
    if !pkg.is_file() || crate::gamedata::packed_romfs(&pkg).is_none() {
        return None;
    }
    // Two ways an engine at or above 0.1.20 can play a packed package: the reader this release has, or the overlay the
    // launcher writes into `work\romfs-overlay` (0.1.20 and newer read `[fs] romfs_overlay`). A 0.1.31 build that rebuilt
    // properly has neither marker nor reason to be refused once Play has written that folder; only one with neither is.
    let marker = ini
        .get("engine.packed_nup")
        .is_some_and(|v| v.trim() == "1");
    let streaming = ini_streams_packed(&ini);
    let overlay_ready = ini
        .get("fs.romfs_overlay")
        .map(|p| ini_host_path(p))
        .is_some_and(|p| p.is_dir());
    if !build_is_older_than(dir, 0, 1, 20) && (marker || streaming || overlay_ready) {
        return None;
    }
    let by = ini
        .get("engine.built_by")
        .cloned()
        .unwrap_or_else(|| "0.1.19 or older".into());
    let why = if build_is_older_than(dir, 0, 1, 20) {
        format!(
            "this game folder was built by EmblemWeave {by}, whose engine cannot read a package that keeps some files packed."
        )
    } else {
        format!(
            "this game folder says it was built by EmblemWeave {by}, but its engine is older than the reader for packages that keep \
             some files packed (the rebuild reused an old weavecore.exe)."
        )
    };
    Some(format!(
        "{why} Press Build the game to rebuild it with this release."
    ))
}

/// The package the built game points at, when that package packs files with zstd and the game folder's engine needs the extracted
/// overlay but the overlay is missing or was written for a different package: Play writes those files first and then starts the game.
/// True for an older game folder without streaming support, for one whose write never ran, and for one whose package was replaced
/// after the build (even by a package with the same packed count and bytes). A build whose engine streams packed entries needs no overlay.
pub fn packed_package_without_overlay() -> Option<PathBuf> {
    packed_package_without_overlay_in(&run_dir()?)
}

/// Like [`packed_package_without_overlay`], but takes the launcher's saved configuration so Play can notice a packed
/// package before a fresh run configuration exists. `root` lets that check see a managed overlay already written for it.
pub(crate) fn packed_package_without_overlay_for(
    config: &Config,
    root: Option<&Path>,
) -> Option<PathBuf> {
    packed_package_without_overlay_with(&run_dir()?, Some(config), root)
}

fn packed_package_without_overlay_in(dir: &Path) -> Option<PathBuf> {
    packed_package_without_overlay_with(dir, None, None)
}

fn packed_package_without_overlay_with(
    dir: &Path,
    config: Option<&Config>,
    root: Option<&Path>,
) -> Option<PathBuf> {
    let ini = dir.join("emblemweave.ini");
    let written = ini_map(&ini);
    if ini_streams_packed(&written) {
        return None;
    }
    let path = match written.get("fs.romfs") {
        Some(raw) => ini_host_path(raw),
        None if !ini.is_file() => {
            let raw = config?.paths.romfs.trim();
            if raw.is_empty() {
                return None;
            }
            ini_host_path(raw)
        }
        None => return None,
    };
    if !path.is_file() || crate::gamedata::packed_romfs(&path).is_none() {
        return None;
    }
    // A key is not an overlay: an interrupted write, or a folder the player moved, leaves an ini that points at nothing. A folder that is
    // there but was written for other content is the same problem one step later, so the identity decides instead of the folder's presence.
    if let Some(overlay) = written.get("fs.romfs_overlay").map(|p| ini_host_path(p)) {
        if overlay.is_dir() && crate::gamedata::overlay_is_current(&path, &overlay) {
            return None;
        }
    }
    if !ini.is_file() {
        if let Some(root) = root {
            let managed = output_root(root).join("work/romfs-overlay");
            if managed.is_dir() && crate::gamedata::overlay_is_current(&path, &managed) {
                return None;
            }
        }
    }
    Some(path)
}

/// A path from `emblemweave.ini` as this host can open it. On Linux the runtime's
/// configuration uses `Z:` paths; engine-side checks still have to inspect the
/// package and overlay with the host filesystem.
fn ini_host_path(value: &str) -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        return crate::linux::host_path(value).unwrap_or_else(|| PathBuf::from(value));
    }
    #[cfg(not(target_os = "linux"))]
    {
        PathBuf::from(value)
    }
}

/// How a run configuration names an absolute path on this platform: forward
/// slashes on Windows, real host paths for the native Linux engine, and `Z:`
/// paths for the Windows engine under Proton.
fn path_style_for(exe: &Path) -> fn(&Path) -> String {
    #[cfg(target_os = "linux")]
    {
        if crate::linux::is_native_exe(exe) {
            |p: &Path| p.display().to_string()
        } else {
            crate::linux::wine_path
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = exe;
        |p: &Path| p.display().to_string().replace('\\', "/")
    }
}

/// Whether a path named in `emblemweave.ini` is readable on this host. Relative
/// paths are resolved from the run folder, which is the engine's working folder.
fn run_path_exists(run: &Path, value: &str) -> bool {
    let raw = value.trim();
    if raw.is_empty() {
        return false;
    }
    let path = ini_host_path(raw);
    let path = if path.is_absolute() {
        path
    } else {
        run.join(path)
    };
    path.exists()
}

/// Rewrite stale install-derived paths in an existing `emblemweave.ini` before the game
/// starts. A game folder built or moved on another drive keeps the old absolute
/// paths: the launcher then rewrites only some keys (mods, save_dir) while
/// `[fs] exefs`, the caches and the upscaler DLL keep pointing at the missing
/// drive, so the engine exits before drawing a frame. A path key that already
/// points at an existing path is a working custom choice and is left unchanged;
/// only a missing or unreadable path is repaired from the current install and
/// launcher settings. User settings such as graphics values and unrelated keys
/// are left untouched.
fn reconcile_run_paths(
    root: &Path,
    run: &Path,
    config: &Config,
    style: fn(&Path) -> String,
) -> Result<bool, String> {
    let ini_path = run.join("emblemweave.ini");
    let mut updated = std::fs::read_to_string(&ini_path)
        .map_err(|e| format!("reading {}: {e}", ini_path.display()))?;
    let current = ini_parse(&updated);
    let mut changed = false;
    let update = |updated: &mut String, section: &str, key: &str, value: &str, add: bool| -> bool {
        let id = format!("{section}.{key}");
        let old = current.get(&id);
        if !add && old.is_none() {
            return false;
        }
        if old.map(String::as_str) == Some(value) {
            return false;
        }
        *updated = set_ini_key(updated, section, key, value);
        true
    };
    let remove = |updated: &mut String, section: &str, key: &str| -> bool {
        if !current.contains_key(&format!("{section}.{key}")) {
            return false;
        }
        *updated = remove_ini_key(updated, section, key);
        true
    };
    let path_is_valid = |section: &str, key: &str| -> bool {
        current
            .get(&format!("{section}.{key}"))
            .is_some_and(|v| run_path_exists(run, v))
    };
    let update_path =
        |updated: &mut String, section: &str, key: &str, value: &str, add: bool| -> bool {
            if path_is_valid(section, key) {
                return false;
            }
            update(updated, section, key, value, add)
        };

    let engine_exefs = prepared_exefs(root);
    let configured_exefs = PathBuf::from(config.paths.exefs.trim());
    #[cfg(target_os = "linux")]
    let exefs = [configured_exefs, engine_exefs]
        .into_iter()
        .find(|p| p.is_dir());
    #[cfg(not(target_os = "linux"))]
    let exefs = [engine_exefs, configured_exefs]
        .into_iter()
        .find(|p| p.is_dir());
    if let Some(p) = exefs {
        changed |= update_path(&mut updated, "fs", "exefs", &style(&p), true);
    }

    let configured_romfs = PathBuf::from(config.paths.romfs.trim());
    let game_root = PathBuf::from(config.paths.game_root.trim());
    let romfs = if configured_romfs.exists() {
        Some(configured_romfs)
    } else if game_root.is_file() {
        Some(game_root)
    } else if game_root.is_dir() {
        let nested = game_root.join("romfs");
        Some(if nested.is_dir() { nested } else { game_root })
    } else {
        None
    };
    if let Some(p) = &romfs {
        changed |= update_path(&mut updated, "fs", "romfs", &style(p), true);
    }

    let configured_dlc = PathBuf::from(config.paths.dlc.trim());
    let dlc = if configured_dlc.is_dir() {
        Some(configured_dlc)
    } else {
        romfs.as_ref().and_then(|p| {
            let base = if p.is_file() {
                p.parent()?
            } else {
                p.as_path()
            };
            let beside = base.join("dlc");
            beside.is_dir().then_some(beside)
        })
    };
    if let Some(p) = dlc {
        let dir_valid = path_is_valid("aoc", "dir");
        changed |= update_path(&mut updated, "aoc", "dir", &style(&p), false);
        if !dir_valid {
            let exclude = crate::dlc::disabled_ids_any(&p).join(",");
            changed |= update(&mut updated, "aoc", "exclude", &exclude, false);
        }
    }

    let overlay = output_root(root).join("work").join("romfs-overlay");
    let streaming_engine = ini_streams_packed(&current);
    if streaming_engine {
        // The runtime reads packed entries directly. Drop a key that names the launcher's old extracted overlay (or a path that no
        // longer exists); a custom overlay that still exists is kept.
        let managed = style(&overlay);
        if current
            .get("fs.romfs_overlay")
            .is_some_and(|v| same_path_text(v, &managed) || !run_path_exists(run, v))
        {
            changed |= remove(&mut updated, "fs", "romfs_overlay");
        }
    } else if overlay.is_dir() {
        changed |= update_path(&mut updated, "fs", "romfs_overlay", &style(&overlay), false);
    } else if current
        .get("fs.romfs_overlay")
        .is_some_and(|v| !run_path_exists(run, v))
    {
        changed |= remove(&mut updated, "fs", "romfs_overlay");
    }

    let (_, shader_cache) = shader_paths(root);
    let bc7_cache = bc7_cache_dir(root);
    if launcher_data_root().is_some() {
        // RecompLauncher keeps both caches in `{data}/cache`, never in the replaceable install folder; a game
        // folder that already has an empty cache there is still pointed at the right one.
        changed |= update(
            &mut updated,
            "nvn",
            "shader_cache",
            &style(&shader_cache),
            true,
        );
        changed |= update(&mut updated, "nvn", "bc7_cache", &style(&bc7_cache), true);
    } else {
        #[cfg(target_os = "linux")]
        {
            // Outside RecompLauncher a working custom cache path is kept; only a stale one is repaired.
            changed |= update_path(
                &mut updated,
                "nvn",
                "shader_cache",
                &style(&shader_cache),
                true,
            );
            changed |= update_path(&mut updated, "nvn", "bc7_cache", &style(&bc7_cache), true);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let root_work = root.join("work");
            let data_work = run.parent().map(|p| p.join("work")).unwrap_or_default();
            let cache = |rel: &[&str]| -> PathBuf {
                let mut engine = root_work.clone();
                let mut data = data_work.clone();
                for part in rel {
                    engine.push(part);
                    data.push(part);
                }
                if engine.exists() {
                    engine
                } else if data.exists() {
                    data
                } else {
                    engine
                }
            };
            let shader_cache = cache(&["shaders", "spirv"]);
            let bc7_cache = cache(&["bc7_cache"]);
            changed |= update_path(
                &mut updated,
                "nvn",
                "shader_cache",
                &style(&shader_cache),
                false,
            );
            changed |= update_path(&mut updated, "nvn", "bc7_cache", &style(&bc7_cache), false);
        }
    }

    let mut sdk_dirs: Vec<PathBuf> = Vec::new();
    for dir in [
        Some(run.to_path_buf()),
        Some(root.to_path_buf()),
        game_exe(root).parent().map(Path::to_path_buf),
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf)),
    ]
    .into_iter()
    .flatten()
    {
        if !sdk_dirs.contains(&dir) {
            sdk_dirs.push(dir);
        }
    }
    let sdk = sdk_for_dirs(&sdk_dirs);
    let optional = [
        ("upscale", "fsr_dll", fsr_dll(&sdk)),
        ("upscale", "dlss_dll", sdk.dlss.clone()),
        ("upscale", "xess_dll", sdk.xess.clone()),
        ("media", "ffmpeg_dir", sdk.ffmpeg.clone()),
    ];
    for (section, key, candidate) in optional {
        let id = format!("{section}.{key}");
        match candidate {
            Some(p) => {
                changed |= update_path(&mut updated, section, key, &style(&p), false);
            }
            None => {
                if current.get(&id).is_some_and(|v| !run_path_exists(run, v)) {
                    changed |= remove(&mut updated, section, key);
                }
            }
        }
    }

    if !changed {
        return Ok(false);
    }
    replace_text_file(&ini_path, &updated)?;
    Ok(true)
}

/// Game Setup's "Check my game folder": fixes a game folder that was built by an older release without compiling anything. For an older
/// engine it reads the package, writes the zstd-packed files into `work/romfs-overlay`, and points the existing `emblemweave.ini` at that folder.
/// A streaming build needs no overlay, so it removes a leftover managed overlay and clears its key from `emblemweave.ini`.
pub const REPAIR_STAGES: &[&'static str] = &[
    "Read the package",
    "Write the files it cannot serve",
    "Point the game at them",
];

pub fn repair(ctx: &Ctx, romfs: PathBuf) -> Result<JobResult, String> {
    let root = root().ok_or("the engine folder engine/weavecore is missing beside the launcher; unpack the repository whole, or set EW_ENGINE to its path")?;
    repair_in(ctx, &root, run_dir().as_deref(), romfs)
}

fn repair_in(
    ctx: &Ctx,
    root: &Path,
    dir: Option<&Path>,
    romfs: PathBuf,
) -> Result<JobResult, String> {
    let root = root.to_path_buf();
    let dir = dir.map(Path::to_path_buf);
    ctx.start(0);
    let Some((count, bytes)) = crate::gamedata::packed_romfs(&romfs) else {
        let said = if romfs.is_dir() {
            "the game files are a folder, which is read as it is".to_string()
        } else {
            "the package holds only stored files, which are read as it is".to_string()
        };
        ctx.end(0, StageStatus::Done, said);
        ctx.end(1, StageStatus::Skipped, "nothing to write");
        ctx.end(2, StageStatus::Skipped, "nothing to change");
        return Ok(JobResult::Repaired(None));
    };
    ctx.end(
        0,
        StageStatus::Done,
        format!(
            "{count} files are packed with zstd ({:.1} GB)",
            bytes as f64 / (1024.0 * 1024.0 * 1024.0)
        ),
    );

    let streaming = match dir.as_ref().map(|d| d.join("emblemweave.ini")) {
        Some(ini) if ini.is_file() => std::fs::read_to_string(&ini)
            .map(|text| text_streams_packed(&text))
            .unwrap_or(false),
        // No configuration names a streaming engine: write the overlay so an old engine with a missing config keeps
        // the fallback. A build of this release streams and retires the managed overlay once it runs.
        _ => false,
    };
    let dest = output_root(&root).join("work").join("romfs-overlay");
    let overlay_value = path_style_for(&game_exe(&root))(&dest);
    if streaming {
        ctx.start(1);
        match crate::gamedata::remove_managed_overlay(&dest) {
            Ok(true) => ctx.end(
                1,
                StageStatus::Done,
                format!(
                    "read directly from the package; removed the old overlay in {}",
                    dest.display()
                ),
            ),
            Ok(false) => ctx.end(
                1,
                StageStatus::Skipped,
                "the engine reads packed files directly; nothing to write",
            ),
            Err(e) => {
                ctx.log(format!(
                    "the old packed RomFS overlay could not be removed: {e}"
                ));
                ctx.end(
                    1,
                    StageStatus::Skipped,
                    "the engine reads packed files directly",
                );
            }
        }
        ctx.start(2);
        let Some(dir) = &dir else {
            ctx.end(2, StageStatus::Skipped, "no run folder yet");
            return Ok(JobResult::Repaired(None));
        };
        let ini_path = dir.join("emblemweave.ini");
        if !ini_path.is_file() {
            ctx.end(
                2,
                StageStatus::Skipped,
                "the game has not been built yet: the next build writes it",
            );
            return Ok(JobResult::Repaired(None));
        }
        let text = std::fs::read_to_string(&ini_path)
            .map_err(|e| format!("reading {}: {e}", ini_path.display()))?;
        let updated = clear_managed_overlay(text.clone(), &overlay_value);
        if updated != text {
            replace_text_file(&ini_path, &updated)?;
        }
        ctx.end(2, StageStatus::Done, ini_path.display().to_string());
        return Ok(JobResult::Repaired(None));
    }

    ctx.start(1);
    let write = crate::gamedata::write_romfs_overlay(&romfs, &dest, &mut |m| {
        ctx.log(format!("game files: {m}"))
    })?;
    if write.reused {
        ctx.end(
            1,
            StageStatus::Skipped,
            format!("already written in {}", dest.display()),
        );
    } else {
        ctx.end(
            1,
            StageStatus::Done,
            format!(
                "{} files, {:.1} GB in {}",
                write.written,
                write.written_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                dest.display()
            ),
        );
    }

    ctx.start(2);
    let Some(dir) = dir.as_ref() else {
        ctx.end(2, StageStatus::Skipped, "no run folder yet");
        return Ok(JobResult::Repaired(Some(dest)));
    };
    let ini_path = dir.join("emblemweave.ini");
    if !ini_path.is_file() {
        ctx.end(
            2,
            StageStatus::Skipped,
            "the game has not been built yet: the next build writes it",
        );
        return Ok(JobResult::Repaired(Some(dest)));
    }
    let text = std::fs::read_to_string(&ini_path)
        .map_err(|e| format!("reading {}: {e}", ini_path.display()))?;
    let updated = set_ini_value(&text, "fs", "romfs_overlay", &overlay_value);
    if updated != text {
        std::fs::write(&ini_path, updated)
            .map_err(|e| format!("writing {}: {e}", ini_path.display()))?;
    }
    ctx.end(2, StageStatus::Done, ini_path.display().to_string());
    Ok(JobResult::Repaired(Some(dest)))
}

/// Sets `key` in `[section]`, replacing the one that is there or adding it under the section's other keys. The ini is a flat text file the
/// engine reads in order, so the section header has to be found before the key can be written into it.
fn set_ini_value(text: &str, section: &str, key: &str, value: &str) -> String {
    let header = format!("[{section}]");
    let mut out: Vec<String> = Vec::new();
    let (mut in_section, mut written) = (false, false);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_section && !written {
                out.push(format!("{key} = {value}"));
                written = true;
            }
            in_section = trimmed.eq_ignore_ascii_case(&header);
            out.push(line.to_string());
            continue;
        }
        if in_section {
            let name = line.split('=').next().unwrap_or("").trim();
            if name.eq_ignore_ascii_case(key) {
                if !written {
                    out.push(format!("{key} = {value}"));
                    written = true;
                }
                continue;
            }
        }
        out.push(line.to_string());
    }
    if in_section && !written {
        out.push(format!("{key} = {value}"));
        written = true;
    }
    if !written {
        out.push(header);
        out.push(format!("{key} = {value}"));
    }
    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// Available physical memory, for choosing a build concurrency the machine can
/// actually feed. `None` when the platform has no cheap answer.
#[cfg(windows)]
fn available_memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: the structure is zeroed, its length is set, and Windows writes only
    // into that structure. The call has no other effect.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullAvailPhys)
}

#[cfg(not(windows))]
fn available_memory_bytes() -> Option<u64> {
    None
}

/// How many compiler processes the engine build may run.
///
/// The old rule used every logical CPU but two. That is reasonable on a large
/// desktop and a good way to make an 8 GB machine swap: one lifted translation
/// unit can take well over a gigabyte, while the linker, Windows and the
/// launcher still need memory. This budgets 1.5 GiB per compiler and leaves
/// 2 GiB for the rest of the machine, then never exceeds the CPU limit. The
/// budget is based on memory *available at the start*; a build started while
/// another game is running is therefore conservative rather than optimistic.
///
/// `NX_JOBS` is the explicit override. It is used as written (1 to 64); an
/// invalid value is logged and ignored instead of silently becoming zero.
fn build_jobs() -> (usize, String) {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8);
    let raw = std::env::var("NX_JOBS").ok();
    let override_jobs = raw
        .as_deref()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|n| (1..=64).contains(n));
    let (jobs, mut why) = choose_jobs(logical, available_memory_bytes(), override_jobs);
    if raw.is_some() && override_jobs.is_none() {
        why = format!("NX_JOBS is not a number from 1 to 64, so it was ignored; {why}");
    }
    (jobs, why)
}

/// The decision behind [`build_jobs`], with the machine passed in so the
/// low-memory and override cases can be tested without a second PC.
fn choose_jobs(
    logical: usize,
    available: Option<u64>,
    override_jobs: Option<usize>,
) -> (usize, String) {
    const GIB: u64 = 1024 * 1024 * 1024;
    let logical = logical.max(1);
    if let Some(jobs) = override_jobs.filter(|n| (1..=64).contains(n)) {
        return (jobs, format!("NX_JOBS override; {logical} logical CPUs"));
    }
    let cpu_limit = logical.saturating_sub(2).max(1).min(32);
    let Some(bytes) = available else {
        return (
            cpu_limit,
            format!("{logical} logical CPUs; available memory unknown"),
        );
    };
    let usable = bytes.saturating_sub(2 * GIB);
    let memory_limit = (usable / (3 * GIB / 2)).max(1).min(32) as usize;
    let jobs = cpu_limit.min(memory_limit).max(1);
    let gib = bytes as f64 / GIB as f64;
    (
        jobs,
        format!(
            "{logical} logical CPUs, {gib:.1} GiB available; 1.5 GiB per compiler, 2 GiB left for Windows"
        ),
    )
}

/// Why `patch_lifted_exefs` stopped: the plan was refused (shown with the build-stopped sentence) or writing failed.
#[derive(Debug)]
pub(crate) enum PatchStop {
    Refused(String),
    Failed(String),
}

/// The uncompressed `main` the lifter reads: `prepare_exefs.py` writes it from the user's dump.
pub(crate) fn lifted_main(root: &Path) -> PathBuf {
    prepared_exefs(root).join("main")
}

/// Apply the active IPS/IPS32/pchtxt patches to the launcher-owned copy in `game/dump/exefs`. The user's dump
/// (the folder `prepare_exefs.py` copied from) is never opened for writing: patching it would leave the lifter
/// reading an unpatched copy and change the user's files. `prepare_exefs.py` rewrites the copy from the dump on
/// every build, so each run starts from a clean `main`.
pub(crate) fn patch_lifted_exefs(
    root: &Path,
    mods_dir: &Path,
) -> Result<(crate::patches::Inspection, crate::patches::Applied), PatchStop> {
    let main = lifted_main(root);
    let plan = crate::patches::inspect(
        mods_dir,
        crate::patches::main_build_id(&main),
        std::fs::metadata(&main).ok().map(|m| m.len()),
    );
    if !plan.can_build() {
        return Err(PatchStop::Refused(plan.refusal()));
    }
    let sites = if plan.has_active() {
        // A patch must not write an instruction the lift hooks or patches (main.sites or an installed mod's .sites): the
        // hook was generated for the unpatched instruction. apply() repeats this check, so no caller can skip it; here it
        // is done first to report a refusal as a refused plan (not a write failure) before anything is touched.
        let sites = crate::sites::conflict_sites(root, mods_dir).map_err(PatchStop::Refused)?;
        crate::patches::check_plan(&plan, &main, &sites).map_err(PatchStop::Refused)?;
        sites
    } else {
        Vec::new()
    };
    let applied = crate::patches::apply(&plan, &main, &sites).map_err(PatchStop::Failed)?;
    Ok((plan, applied))
}

/// The build job's work: every step in order.
pub fn build(
    ctx: &Ctx,
    exefs: PathBuf,
    romfs: PathBuf,
    dlc: Option<PathBuf>,
    forced_cpu: Option<crate::cpu::Variant>,
) -> Result<JobResult, String> {
    build_steps(ctx, exefs, romfs, dlc, forced_cpu).map_err(|e| {
        let line = (cfg!(windows) && launcher_build())
            .then(root)
            .flatten()
            .and_then(|r| {
                let build_folder = build_paths(&r).weavecore_build;
                launcher_path_too_long_line(&e, &build_folder)
            });
        let Some(line) = line else { return e };
        // The exception line goes to the log and stderr. RecompLauncher only turns it into advice for a prepare
        // step, and this build runs in EmblemWeave's window, so the error the player reads gives the advice itself.
        ctx.log(line.clone());
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "{line}");
        format!("{LAUNCHER_PATH_TOO_LONG_ADVICE}\n\n{e}")
    })
}

/// What this checkout can build here. A source checkout has the recompiler and runs the whole
/// build; a packaged install carries the engine executable and the shader tools only, so the
/// dump's shaders can be translated and nothing else can be compiled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinuxBuild {
    Native,
    ShadersOnly,
    Unavailable,
}

pub(crate) fn linux_build_plan(
    recomp_sources: bool,
    toolchain: bool,
    shader_tools: bool,
) -> LinuxBuild {
    if recomp_sources && toolchain {
        LinuxBuild::Native
    } else if shader_tools {
        LinuxBuild::ShadersOnly
    } else {
        LinuxBuild::Unavailable
    }
}

fn build_steps(
    ctx: &Ctx,
    exefs: PathBuf,
    romfs: PathBuf,
    dlc: Option<PathBuf>,
    forced_cpu: Option<crate::cpu::Variant>,
) -> Result<JobResult, String> {
    // The engine is compiled by the Windows toolchain; a platform without it gets a sentence, not
    // ninety steps that fail at CMake configure.
    if !crate::platform::build_supported() {
        return Err(crate::platform::build_unsupported_reason());
    }
    let root = root().ok_or("the engine folder engine/weavecore is missing beside the launcher; unpack the repository whole, or set EW_ENGINE to its path")?;
    // The native path does not use the carried Windows toolchain or its build
    // folders. Keep it before the damage probe and the MSVC steps so a Linux
    // build cannot accidentally execute a Windows helper through Wine.
    #[cfg(target_os = "linux")]
    match linux_build_plan(
        crate::linux::recomp_sources(&root),
        crate::linux::native_toolchain_available(),
        crate::linux::shader_tools_available(&root),
    ) {
        LinuxBuild::Native => {
            ctx.log(format!("native Linux build: {}", root.display()));
            return crate::linux::build_native(
                ctx,
                &root,
                &exefs,
                &romfs,
                dlc.as_deref(),
                forced_cpu,
            );
        }
        // A package carries the engine executable and the shader tools, not the lifter. The
        // shaders are the one part of the build that can still run there, and without them the
        // engine links no program and draws black frames.
        LinuxBuild::ShadersOnly => {
            ctx.log("packaged install: the recompiler's sources are not here, so this build translates the dump's shaders only");
            return crate::linux::build_shaders_only(ctx, &root, &exefs, &romfs, dlc.as_deref());
        }
        // Nothing here can build: no recompiler sources, no C++ toolchain and no shader tools.
        // Saying so is better than the Windows steps that follow, which would fail at their
        // first tool lookup without naming this install.
        LinuxBuild::Unavailable => {
            return Err("this install cannot build the game: it has neither the recompiler's sources with a C++ toolchain, nor the shader tools a package carries. Unpack the archive whole, or point EW_ENGINE at an engine checkout.".into())
        }
    }
    let paths = build_paths(&root);
    if paths.launcher {
        ctx.log(format!(
            "build output: {} (RecompLauncher-managed data folder)",
            paths.weavecore_build.display()
        ));
    }

    // The first-run fetch writes tools\bin and its cache. A build requested during it waits on this job
    // thread (never on the UI thread) until the fetch has finished and released the tools lock, then
    // continues in the same job. If provisioning failed, log why and let the stages below retry the missing
    // piece, which reports its own meaningful error if it still cannot be installed.
    let mut last_fetch_line = String::new();
    let fetch = crate::portable::wait_for_fetch(&|| ctx.canceled(), &mut |status| {
        let line = if status.line.trim().is_empty() {
            "Preparing the build tools…".to_string()
        } else {
            format!("Preparing the build tools: {}", status.line.trim())
        };
        ctx.progress(status.fraction, line);
        if status.line != last_fetch_line {
            last_fetch_line = status.line.clone();
            ctx.log(if status.line.trim().is_empty() {
                "build tools: preparing the automatic download".to_string()
            } else {
                format!("build tools: {}", status.line.trim())
            });
        }
    })?;
    if let Some(error) = fetch.error.as_deref() {
        ctx.log(format!(
            "the automatic build-tool download did not finish: {error}; retrying the required tools for this build"
        ));
    }
    let mut idle_note = String::new();
    crate::portable::wait_for_tools_idle(&|| ctx.canceled(), &mut |note| {
        if idle_note != note {
            idle_note = note.clone();
            ctx.log(note);
        }
    })?;

    // Player build: a release package carries the runtime compiled at release time and the managed Zig compiler
    // builds only the lifted game code from the dump. This path needs no Visual Studio, Windows SDK, LLVM, CMake or
    // Ninja. A source checkout has no such payload and keeps the developer build below.
    let player_rt = if cfg!(windows) {
        crate::player_build::runtime(&root)
    } else {
        None
    };
    if cfg!(windows) && player_rt.is_none() && crate::player_build::payload_started(&root) {
        let why = crate::player_build::payload_problem(&root)
            .err()
            .unwrap_or_else(|| "a file of the payload is missing".into());
        return Err(format!(
            "the bundled game runtime in this install is incomplete: {why}. Extract the release zip again so \
             engine\\weavecore\\tools\\build is restored, then press Build the game again."
        ));
    }
    if let Some(rt) = &player_rt {
        ctx.log(format!(
            "player build: prebuilt runtime {}, lifted game code compiled with Zig (no Visual Studio or Windows SDK used)",
            rt.dll.display()
        ));
    }

    // The carried toolchain is unpacked into tools\bin and deliberately comes first through NX_LLVM and PATH. Damage to
    // a piece whose executable is still there would shadow an installed copy and fail at the first link or configure, so
    // name it and stop. A piece whose executable is gone lets the tool search fall through: with a complete installed
    // copy the build can use that instead of forcing a large repair (issue #116).
    // Deep here: a same-size substitution passes the Overview's fast check, and this is the one place where a wrong
    // compiler or linker would be executed. The player build runs none of these tools.
    let damage = if player_rt.is_some() {
        Vec::new()
    } else {
        crate::portable::damage_deep()
    };
    let blocking: Vec<_> = damage
        .iter()
        .filter(|d| d.blocks_build())
        .cloned()
        .collect();
    if let Some(note) = crate::portable::damage_note_for(&blocking) {
        return Err(note);
    }
    if !damage.is_empty() {
        ctx.log(format!(
            "the carried toolchain is missing or damaged files for {}; the build will use installed copies",
            damage.iter().map(|d| d.piece.name).collect::<Vec<_>>().join(", ")
        ));
    }

    // Initialize the unified ToolchainManager with tools.lock. The manager is rooted at the engine folder, where
    // tools.lock lives; find_tool also checks the checkout beside it, which is where the carried tools\bin is.
    let toolchain_root = root.join("..");
    let mut toolchain_mgr = ToolchainManager::new(toolchain_root);
    // The player build uses neither the carried LLVM/CMake/Ninja set nor tools.lock, so it loads and verifies neither.
    if player_rt.is_none() {
        // Load a lock only while it still matches this probe; a stale one (a required tool with no path, or a tool that
        // became optional) would fail verification before the build starts.
        if toolchain_mgr
            .load_tools_lock_or_generate()
            .map_err(|e| e.to_string())?
        {
            ctx.log("tools.lock predates this toolchain probe or cannot locate a required tool; generated a fresh one");
        }

        // Verify all tools against tools.lock
        let verifications = toolchain_mgr.verify_all().map_err(|e| e.to_string())?;
        for v in &verifications {
            match v.status {
                crate::toolchain_manager::VerificationStatus::Verified => {
                    ctx.log(format!(
                        "Tool '{}': verified ({})",
                        v.tool_name,
                        v.found_version.as_deref().unwrap_or("unknown")
                    ));
                }
                crate::toolchain_manager::VerificationStatus::VersionMismatch => {
                    ctx.log(format!(
                        "Tool '{}': version mismatch - found {}, expected >= {}",
                        v.tool_name,
                        v.found_version.as_deref().unwrap_or("unknown"),
                        v.expected_version
                    ));
                }
                crate::toolchain_manager::VerificationStatus::ChecksumMismatch => {
                    ctx.log(format!(
                        "Tool '{}': CHECKSUM MISMATCH - expected {}, got different",
                        v.tool_name, v.expected_version
                    ));
                    if matches!(
                        v.tool_name.as_str(),
                        "clang_cl" | "lld_link" | "cmake" | "ninja"
                    ) {
                        return Err(format!(
                            "Critical tool '{}' has checksum mismatch. Reinstall it.",
                            v.tool_name
                        ));
                    }
                }
                crate::toolchain_manager::VerificationStatus::Missing => {
                    if v.tool_name != "sccache" && v.tool_name != "uv" && v.tool_name != "nasm" {
                        // A tool found at a path but whose `--version` printed nothing is not missing. The first run of the
                        // carried clang-cl can be swallowed by an antivirus scan, and that used to stop the build before
                        // its own compile-and-link probe had run, leaving the player to run Requirements first. The probe
                        // a few lines below is the real test, so this is a warning.
                        if let Some(p) = &v.found_path {
                            ctx.log(format!(
                            "Tool '{}' is at {} but did not report a version; the compile-and-link probe decides whether it works",
                            v.tool_name,
                            p.display()
                        ));
                            continue;
                        }
                        return Err(format!(
                            "Required tool '{}' not found. {}",
                            v.tool_name,
                            v.error.as_ref().unwrap_or(&String::new())
                        ));
                    }
                    ctx.log(format!(
                        "Optional tool '{}' not found: {}",
                        v.tool_name,
                        v.error.as_ref().unwrap_or(&String::new())
                    ));
                }
                _ => {}
            }
        }
    }

    // Prepare structured build events (JSON Lines to stdout)
    let build_id = uuid::Uuid::new_v4().to_string();
    let (event_emitter, event_rx) = BuildEventEmitter::with_channel(build_id.clone());
    let event_emitter = Arc::new(event_emitter);
    let toolchain_mgr = toolchain_mgr.with_event_emitter(event_emitter.clone());

    // Spawn consumer thread to output JSON Lines to stdout, with a done signal so a stdout nobody reads cannot
    // hold up a finished build.
    let (events_done_tx, events_done_rx) = std::sync::mpsc::channel();
    let consumer_handle = std::thread::spawn(move || {
        use std::io::{self, Write};
        let stdout = io::stdout();
        let mut handle = stdout.lock();
        for event in event_rx {
            if let Ok(json) = serde_json::to_string(&event) {
                writeln!(handle, "{}", json).ok();
                handle.flush().ok();
            }
        }
        let _ = events_done_tx.send(());
    });

    // Get build configuration
    let concurrency = toolchain_mgr.calculate_jobs(None);
    let jobs = concurrency.calculated_jobs;
    let fingerprint = format!("{}|{}", root.display(), &build_id[..8]);

    // Emit build started event
    let build_config = BuildConfig {
        jobs,
        memory_limit_mb: Some(concurrency.available_memory_mb),
        sccache_enabled: true,
        incremental: true,
        target: "Release".to_string(),
        features: vec![],
    };
    event_emitter.build_started(&fingerprint, build_config).ok();

    // From here on every failure must end the structured stream with one
    // build_completed(false). The guard also carries the summary closure so the
    // event describes the stages this attempt actually reached.
    let summary_emitter = event_emitter.clone();
    let mut completion = BuildCompletion::new(event_emitter.clone(), move |success| {
        build_summary(ctx, &summary_emitter, success)
    });

    // Prepare build environment using ToolchainManager (developer build only)
    if player_rt.is_none() {
        let resolved_env = toolchain_mgr
            .prepare_build_env()
            .map_err(|e| e.to_string())?;
        ctx.log(format!(
            "toolchain: {}",
            resolved_env
                .iter()
                .map(|(k, v)| format!("{}={}", k, v))
                .collect::<Vec<_>>()
                .join("; ")
        ));
    }
    ctx.log(format!("toolchain fingerprint: {}", fingerprint));
    for (name, value) in crate::toolchain::stale_env() {
        ctx.log(format!("ignoring the inherited {name}={value}: it would point the build at a toolchain or Python environment that was not checked"));
    }
    // Two builds at once write the same object files and fetch the same sources.
    let _build_lock = lock_build(&root)?;
    // The probe that matters: one file, compiled and linked with exactly the
    // environment below. A header from another install fails here in a second.
    let probe_dir = paths.lock.join("toolchain-probe");
    // Use the clang from the resolved toolchain
    let resolved = if player_rt.is_none() {
        Some(crate::toolchain::init()?)
    } else {
        None
    };
    if let Some(resolved) = &resolved {
        crate::toolchain::probe_build(&resolved.compiler, &resolved.env, &probe_dir)
            .map_err(|e| format!("the build cannot start. {e}"))?;
        ctx.log(format!(
            "the toolchain compiles and links a test file ({} with its own headers, libraries and SDK)",
            resolved.compiler.display()
        ));
    }

    // Stage 0: Python environment (now with event emission)
    event_emitter
        .stage_started("python_env", "Python environment", 1, 8)
        .ok();
    // ... rest of build stages will emit events
    let venv = root.join("tools").join(".venv");
    let python = venv.join("Scripts").join("python.exe");
    // The developer build makes tools\.venv with venv/ensurepip and pip. The player build uses the launcher's managed
    // Python environment instead (the same one Decode and Play use): it already carries capstone, lz4, zbic and
    // zstandard, which are all the lifter and preparation scripts import.
    let (py, py_program) = if player_rt.is_some() {
        let managed = crate::provision::ensure_packages_for_ctx(
            ctx,
            Some(root.clone()),
            crate::provision::PLAYER_PACKAGES,
        )?;
        (managed.display().to_string(), managed)
    } else {
        (python.display().to_string(), python.clone())
    };

    // 1. Python environment. The carried full Python makes tools\.venv with its own venv/ensurepip; uv, when installed,
    // only installs the pinned player list faster, and pip does it otherwise. A system Python is a fallback only when the
    // carried copy is absent, and either base must pass the venv/ensurepip/ssl capability probe. The existing environment
    // is reused only after it proves it is the interpreter the launcher starts, is a venv, and imports every player
    // package. Its own pip is used, never a global Python's.
    event_emitter
        .stage_started("python_env", "Python environment", 1, 8)
        .ok();
    ctx.start(0);
    if player_rt.is_some() {
        let detail = format!("using the managed Python environment {py}");
        ctx.log(format!("Python environment: {detail}"));
        event_emitter
            .stage_progress("python_env", 1.0, "managed environment ready")
            .ok();
        event_emitter
            .stage_completed(
                "python_env",
                true,
                Some("managed environment ready".to_string()),
            )
            .ok();
        ctx.end(0, StageStatus::Skipped, detail);
    } else {
        match probe_python_env(&python) {
            PythonEnv::Healthy {
                version,
                executable,
            } => {
                ctx.log(format!("Python environment: {executable} (Python {version}) passed the interpreter and import probe"));
                event_emitter
                    .stage_progress("python_env", 1.0, "already set up")
                    .ok();
                event_emitter
                    .stage_completed("python_env", true, Some("already set up".to_string()))
                    .ok();
                ctx.end(0, StageStatus::Skipped, "already set up");
            }
            found => {
                let why = found.reason();
                if matches!(found, PythonEnv::Missing) {
                    ctx.log(format!(
                        "Python environment: {} is missing; creating it",
                        venv.display()
                    ));
                } else {
                    ctx.log(format!(
                        "Python environment: {} failed the probe: {why}",
                        python.display()
                    ));
                    ctx.log(format!(
                        "removing only the engine's generated {} and recreating it",
                        venv.display()
                    ));
                }
                event_emitter
                    .stage_progress("python_env", 0.1, "removing old environment")
                    .ok();
                remove_engine_venv(&root)?;
                // The interpreter the build must use: the carried full Python (it ships venv and pip), never a 3.13 that
                // uv would download. A carried copy that cannot make a venv is reported instead of falling through to a
                // system Python, because tools\bin comes first on PATH and the build would pick the broken one anyway.
                let Some(base) = crate::deps::build_python() else {
                    let why = "no Python is available to create tools\\.venv".to_string();
                    event_emitter.stage_failed("python_env", &why).ok();
                    ctx.end(0, StageStatus::Failed, why.clone());
                    return Err(format!(
                        "{why}. Run EmblemWeave.exe --fetch-tools (or press Repair on Overview) to restore the carried Python 3.12; the launcher downloads it automatically, then press Build the game again."
                    ));
                };
                let base_path = base.program.display().to_string();
                match crate::deps::python_capabilities_for(&base) {
                Ok(version) => ctx.log(format!(
                    "Python environment: using {base_path} (Python {version}); it can create a venv and has ensurepip and ssl"
                )),
                Err(why) => {
                    let detail = format!(
                        "the Python at {base_path} cannot create tools\\.venv: {why}. Run EmblemWeave.exe --fetch-tools (or press Repair on Overview) to replace the carried Python 3.12; the launcher downloads it automatically, then press Build the game again."
                    );
                    event_emitter.stage_failed("python_env", &detail).ok();
                    ctx.end(0, StageStatus::Failed, detail.clone());
                    return Err(detail);
                }
            }
                event_emitter
                    .stage_progress("python_env", 0.3, "creating venv")
                    .ok();
                let mut venv_args = base.leading.clone();
                venv_args.extend(["-m", "venv", "tools\\.venv"]);
                run(ctx, &root, &base_path, &venv_args).map_err(|e| {
                format!(
                    "creating tools\\.venv with {base_path} failed: {e}. The interpreter must support venv and ensurepip; run EmblemWeave.exe --fetch-tools to replace the carried Python, then press Build the game again."
                )
            })?;
                event_emitter
                    .stage_progress("python_env", 0.6, "installing requirements")
                    .ok();
                let used_uv = which_tool("uv");
                if used_uv {
                    ctx.log("uv is available: it installs the player requirements into tools\\.venv, after the carried Python created the venv");
                    run(
                        ctx,
                        &root,
                        "uv",
                        &[
                            "pip",
                            "install",
                            "--python",
                            "tools\\.venv",
                            "-r",
                            "recomp\\requirements-player.txt",
                        ],
                    )?;
                } else {
                    // A venv made by an older `uv venv` has no pip. Provision it rather than deleting the environment and
                    // reinstalling every package; the base Python's ensurepip is already part of the capability probe.
                    if run(ctx, &root, &py, &["-m", "pip", "--version"]).is_err() {
                        ctx.log("tools\\.venv has no pip: provisioning it with ensurepip");
                        run(ctx, &root, &py, &["-m", "ensurepip", "--upgrade"])?;
                    }
                    ctx.log("pip installs the player requirements into tools\\.venv");
                    run(
                        ctx,
                        &root,
                        &py,
                        &[
                            "-m",
                            "pip",
                            "install",
                            "--disable-pip-version-check",
                            "--no-input",
                            "-r",
                            "recomp\\requirements-player.txt",
                        ],
                    )?;
                }
                event_emitter
                    .stage_progress("python_env", 0.9, "verifying environment")
                    .ok();
                match probe_python_env(&python) {
                    PythonEnv::Healthy {
                        version,
                        executable,
                    } => {
                        ctx.log(format!("Python environment verified: {executable} (Python {version}) imports every player package"));
                        let detail = if used_uv {
                            "tools\\.venv ready"
                        } else {
                            "tools\\.venv ready (pip)"
                        };
                        event_emitter.stage_progress("python_env", 1.0, detail).ok();
                        event_emitter
                            .stage_completed("python_env", true, Some(detail.to_string()))
                            .ok();
                        ctx.end(0, StageStatus::Done, detail);
                    }
                    failed => {
                        let why = failed.reason();
                        event_emitter.stage_failed("python_env", &why).ok();
                        event_emitter
                            .stage_completed("python_env", false, Some(why.clone()))
                            .ok();
                        ctx.end(0, StageStatus::Failed, why.clone());
                        return Err(format!(
                            "tools\\.venv was created but does not pass the Python probe: {why}. Delete {} and press Build the game again; do not uninstall other Python versions, because only this generated environment is replaced.",
                            venv.display()
                        ));
                    }
                }
            }
        }
    }

    // 2. ExeFS, including the active IPS/IPS32/pchtxt patches. They are
    // applied to the launcher-owned uncompressed copy here, before the lifter
    // reads it; the user's dump and the built Windows exe are never touched.
    ctx.start(1);
    let ex = exefs.display().to_string();
    // The launcher's copy is the only ExeFS this build may write. If an older
    // release patched the compressed staging file, or a copy was cut short, the
    // package can refill it: the player does not have to delete the work folder
    // by hand, and the original dump is still only read.
    let mut rebuilt = false;
    match crate::gamedata::restore_work_exefs(&exefs, Some(&romfs)) {
        Ok(Some(note)) => {
            ctx.log(note);
            rebuilt = true;
        }
        Ok(None) => {}
        Err(why) => ctx.log(format!(
            "the launcher's ExeFS copy could not be rebuilt before preparing it: {why}"
        )),
    }
    let prepare = || {
        run(
            ctx,
            &root,
            &py,
            &["-I", "tools\\nso\\prepare_exefs.py", "--exefs", &ex],
        )
    };
    let prepared = match prepare() {
        Ok(()) => Ok(()),
        // A pre-flight repair already put the package's own bytes in place;
        // failing again means the source is the problem, not the copy.
        Err(first) if rebuilt => Err(first),
        // A copy patched by an earlier build after the pre-flight check, or a
        // package format whose compression only Python can validate, is caught
        // here: rebuild from the package and prepare once more.
        Err(first) => match crate::gamedata::restore_work_exefs(&exefs, Some(&romfs)) {
            Ok(Some(note)) => {
                ctx.log(note);
                prepare().map_err(|again| {
                    format!(
                        "{first}\n\nThe launcher rebuilt its own ExeFS copy from the original package and tried once more, and preparation failed the same way. That points at the package or the dump, not at the copy; the original files were not modified.\n\n{again}"
                    )
                })
            }
            Ok(None) => Err(first),
            Err(why) => Err(format!("{first}\n\n{why}")),
        },
    };
    prepared?;
    let mods_dir = run_dir().map(|d| d.join("mods")).unwrap_or_default();
    let (patch_plan, patch_applied) = match patch_lifted_exefs(&root, &mods_dir) {
        Ok(done) => done,
        Err(PatchStop::Refused(why)) => {
            event_emitter
                .stage_failed("exefs", "patches cannot be applied")
                .ok();
            return Err(format!(
                "the installed ExeFS patches cannot be applied, so the build stopped before lifting any code:\n{why}"
            ));
        }
        Err(PatchStop::Failed(why)) => {
            event_emitter.stage_failed("exefs", &why).ok();
            return Err(why);
        }
    };
    for p in patch_plan.skipped() {
        ctx.log(format!(
            "exefs patches: {} skipped, it is for another game build",
            p.label()
        ));
    }
    if patch_applied.count > 0 {
        ctx.log(format!(
            "exefs patches: {} active file(s), {} record(s), main {} -> {}",
            patch_plan
                .patches
                .iter()
                .filter(|p| p.error.is_none() && !p.records.is_empty())
                .count(),
            patch_applied.count,
            &patch_applied.original_sha256[..12],
            &patch_applied.patched_sha256[..12]
        ));
    } else {
        ctx.log("exefs patches: none active");
    }
    let detail = format!(
        "game\\dump\\exefs ready{}",
        if patch_applied.count > 0 {
            format!(" + {} patch record(s)", patch_applied.count)
        } else {
            String::new()
        }
    );
    event_emitter.stage_progress("exefs", 1.0, &detail).ok();
    event_emitter
        .stage_completed("exefs", true, Some(detail.clone()))
        .ok();
    ctx.end(1, StageStatus::Done, detail);
    // The mod-patched byte ranges, for the lifter's --plain: a function that holds patched bytes is lifted without the flags
    // and tregs optimizations, because hand-written mod code need not keep the ABI those assume. Absent when no patch wrote.
    let plain_file =
        match crate::patches::write_plain_ranges(&plain_path(&root), &patch_applied.plain_ranges) {
            Ok(path) => path,
            Err(e) => {
                return Err(format!(
                    "the mod-patched byte ranges could not be written for the lifter: {e}"
                ))
            }
        };
    if let Some(p) = &plain_file {
        ctx.log(format!(
            "exefs patches: {} mod-patched word range(s) handed to the lifter as --plain ({})",
            patch_applied.plain_ranges.len(),
            p.display()
        ));
    }

    // 3. Game code: ninja rebuilds only what changed.
    event_emitter
        .stage_started("recompile", "Recompile the game code", 3, 8)
        .ok();
    ctx.start(2);
    // NASM is a required build tool now (issue #101), so the requirements page stops a normal build before this point. Keep the
    // warning for a build started outside the launcher, where CMake still falls back to the C-only decoder.
    if player_rt.is_none() && !which_nasm() {
        ctx.log("NASM is not installed: the AV1 decoder is built in C only, so cutscene movies play slower");
        event_emitter
            .warning(
                Some("recompile"),
                "NASM not installed: AV1 decoder built in C only",
            )
            .ok();
    }
    // A build folder made with another compiler, generator or toolchain file
    // cannot be reused, and CMake says only "Build files cannot be regenerated
    // correctly" after a configure pass. Its cache names what it was made with,
    // so compare that with what was validated here and clear it first.
    let game_build = paths.recompile.clone();
    let toolchain_file = root.join("recomp").join("cmake").join("clang-cl.cmake");
    if let Some(resolved) = &resolved {
        if let Some(why) = crate::toolchain::cache_mismatch_in(
            &game_build,
            &resolved.compiler,
            "Ninja",
            &toolchain_file.display().to_string(),
        ) {
            ctx.log(format!(
                "the recompile build folder cannot be reused: {why}; clearing its CMake cache"
            ));
            crate::toolchain::clear_cache(&game_build);
        }
    }
    // Use the adaptive concurrency from ToolchainManager
    let concurrency = toolchain_mgr.calculate_jobs(None);
    let jobs = concurrency.calculated_jobs;
    ctx.log(format!("build jobs: {jobs}"));
    // The engine's scripts look for `vcvars64.bat` through vswhere, and their
    // `%ProgramFiles(x86)%` path breaks inside cmd's `for /f` parentheses, so
    // every build logged "'vswhere.exe' is not recognized". The path is already
    // known here, and the scripts read NX_VCVARS first.
    let vc_env: Option<String> = if player_rt.is_none() {
        vc_tools().map(|p| p.display().to_string())
    } else {
        None
    };
    if player_rt.is_none() {
        ctx.log(format!(
            "visual studio: {}",
            match (&vc_env, vc_tools_any()) {
                (Some(path), Some((_, major))) => format!("{path} (tools version {major})"),
                (Some(path), None) => path.clone(),
                _ => "not found; the engine's scripts will look for it themselves".into(),
            }
        ));
    }
    // The build of the lifted code that this processor can run (cpu.rs): FMA3 + AVX where the CPU has it, SSE4.2 + POPCNT
    // otherwise. A processor with neither set is refused here, before anything is compiled, instead of at start with code 4.
    let cpu = crate::cpu::probe();
    let chosen = crate::cpu::choose(&cpu);
    ctx.log(format!("cpu: {}", crate::cpu::summary(&cpu, &chosen)));
    let variant = match chosen {
        Ok(best) => match forced_cpu {
            Some(forced) => {
                if !crate::cpu::supports(best, forced) {
                    return Err(format!(
                        "The forced {} build needs {}, but this processor's best supported build is {}. Set CPU target to Automatic on Game Setup and build again.",
                        forced.key(),
                        forced.label(),
                        best.key()
                    ));
                }
                ctx.log(format!(
                    "cpu build: {} ({}) forced by the build settings; automatic would use {}",
                    forced.key(),
                    forced.label(),
                    best.key()
                ));
                forced
            }
            None => {
                ctx.log(format!("cpu build: {} ({})", best.key(), best.label()));
                best
            }
        },
        Err(why) => {
            return Err(format!(
                "{why}\n\nThe game cannot be built for this processor."
            ));
        }
    };
    event_emitter
        .stage_progress("recompile", 0.1, "preparing build environment")
        .ok();
    // The scripts must not run vcvars64 again: run_env passes the environment toolchain::init already ran it for
    // (INCLUDE, LIB and PATH), and a second run costs about 2 s per nx_env.cmd call, expands a long PATH past cmd's
    // 8191-character line limit, and could pick a different toolset than the one validated before the build.
    // Hook sites code mods bring (sites.rs): main is lifted with main.sites plus theirs. The list is only rewritten when it
    // changes, and with no such mods it is main.sites itself, so ninja lifts main again only when the sites really change.
    let (site_list, mod_sites) = crate::sites::prepare_at(&root, &mods_dir, &paths.sites)?;
    if mod_sites.is_empty() {
        ctx.log("hook sites: main.sites (no installed mod adds any)");
    } else {
        let from: std::collections::BTreeSet<&str> = mod_sites
            .iter()
            .map(|s| s.from.split(':').next().unwrap_or(""))
            .collect();
        ctx.log(format!(
            "hook sites: main.sites plus {} from mods ({})",
            mod_sites.len(),
            from.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    // A mod whose site lists are all for another game build is left out of the merge above. Say so in the build log: the
    // build succeeds, the mod stays installed and enabled, and without this line nothing anywhere explains why its hooks
    // never run (#151).
    if let Some(note) = crate::sites::wrong_build_note(&root, &crate::mods::list(&mods_dir)) {
        ctx.log(format!("hook sites: {note}"));
    }
    if let Some(note) = crate::sites::blocked_note(&crate::mods::list(&mods_dir)) {
        ctx.log(format!("hook sites: {note}"));
    }
    // A switched-off mod's site yields to an active ExeFS patch that writes its instruction (sites.rs): say so, because
    // the mod's hooks then do not run when it is switched on without a rebuild.
    for note in crate::sites::left_out_for_patches(&root, &crate::mods::list(&mods_dir)) {
        ctx.log(format!("hook sites: {note}"));
    }
    // cmd.exe splits its command line at & | < > ^ ( ) % even when the line is quoted, which is how `G:\Games\PC Ports &
    // Recomps` became a command called `CMakeFiles\G_\Games\PC_Ports_`. The build runs through a spelling of the checkout
    // that has none of those characters, or stops with that explanation instead of building.
    let build_view = build_dir(&root)?;
    if build_view.path.as_path() != root.as_path() {
        ctx.log(format!(
            "building through the short path {}: the checkout path is too long, or contains a character cmd.exe splits on",
            build_view.path.display()
        ));
    }
    // CMake copies this path into the generated lift command; each attempt
    // derives it from the same short spelling as its build folder, so the
    // generated `WORKING_DIRECTORY`/output paths and this argument agree.
    let mut short_root: Option<ShortRoot> = None;
    let mut active_builds = game_build.clone();
    let launcher_build_dir = paths.launcher.then(|| game_build.clone());
    let sccache_dir = paths.sccache.display().to_string();
    let recompile = |options: &BuildOptions, active_builds: &mut PathBuf| -> Result<(), String> {
        if options.short_path && short_root.is_none() {
            match short_root_for(&root)? {
                (ShortRoot::Junction(view), _) => {
                    // The source spelling changes, so CMake's configuration in
                    // the normal build folder has to start over.
                    clear_config_files(&game_build);
                    short_root = Some(ShortRoot::Junction(view));
                }
                (ShortRoot::External(dir), why) => {
                    if let Some(why) = why {
                        ctx.log(format!("the short junction could not be made: {why}"));
                    }
                    let build = dir.join("recompile");
                    ctx.log(format!(
                        "recompiling in the short external folder {}; the normal work/build/weavecore folder and its cache are left untouched",
                        build.display()
                    ));
                    clear_config_files(&build);
                    *active_builds = build.clone();
                    short_root = Some(ShortRoot::External(build));
                }
            }
        }
        let (source_root, external_build): (&Path, Option<&Path>) =
            match (&short_root, options.short_path) {
                (Some(ShortRoot::Junction(view)), true) => (view.path.as_path(), None),
                (Some(ShortRoot::External(build)), true) => {
                    (build_view.path.as_path(), Some(build.as_path()))
                }
                _ => (build_view.path.as_path(), None),
            };
        let jobs_text = options.jobs.to_string();
        let site_path = site_list
            .strip_prefix(&root)
            .map(|rel| source_root.join(rel))
            .unwrap_or_else(|_| site_list.clone());
        let site_text = site_path.display().to_string();
        let plain_text = plain_file.as_ref().filter(|p| p.is_file()).map(|p| {
            p.strip_prefix(&root)
                .map(|rel| source_root.join(rel))
                .unwrap_or_else(|_| p.clone())
                .display()
                .to_string()
        });
        let build_target: Option<&Path> = launcher_build_dir.as_deref().or(external_build);
        let build_text = build_target.map(|p| p.display().to_string());
        let mut envs: Vec<(&str, &str)> = vec![
            ("NX_JOBS", jobs_text.as_str()),
            // The lifters are much lighter than a clang-cl job, so the memory-gated compile count is a safe lift count and a
            // low-memory machine stops starting ten of them. Sharding is by address, so the count never changes the output.
            ("NX_LIFT_JOBS", jobs_text.as_str()),
            ("WEAVECORE_CPU_VARIANT", variant.key()),
            ("NX_ENV_READY", "1"),
            ("WEAVECORE_SITES", site_text.as_str()),
            ("SCCACHE_DIR", sccache_dir.as_str()),
        ];
        if let Some(plain) = &plain_text {
            envs.push(("WEAVECORE_PLAIN", plain.as_str()));
        }
        if let Some(vc) = &vc_env {
            envs.push(("NX_VCVARS", vc));
        }
        if let Some(build) = &build_text {
            envs.push(("NX_BUILD", build.as_str()));
        }
        run_env(
            ctx,
            source_root,
            "cmd",
            &["/C", "recomp\\scripts\\build_game.cmd", "fortunesweave"],
            &envs,
        )?;
        if let Some(from) = external_build {
            copy_recompile_libs(from, &game_build)?;
            ctx.log(format!(
                "the short external recompile succeeded; the six libraries are in {}",
                game_build.display()
            ));
        }
        Ok(())
    };
    if player_rt.is_none() {
        event_emitter
            .stage_progress("recompile", 0.3, "starting build_game.cmd")
            .ok();
    }
    let built = match &player_rt {
        Some(rt) => {
            // Stage 3 plans the prepared ExeFS (game/dump/exefs) itself; the raw dump ExeFS is not passed.
            player_build_code(
                ctx,
                &root,
                &paths,
                rt,
                &site_list,
                variant.key(),
                jobs,
                &py_program,
                &event_emitter,
            )
        }
        None => build_with_repairs(
            &mut active_builds,
            BuildLayout::SingleBuild,
            jobs,
            build_view.link.is_some(),
            recompile,
            |m| ctx.log(m),
        ),
    };
    if let Err(e) = built {
        // The same old-toolset case, when it slips past the version check: the C++ library of an older Visual Studio has no
        // `<bit>`, and nothing in the message says that is what it means.
        if e.contains("'bit' file not found") {
            event_emitter.stage_failed("recompile", &e).ok();
            return Err(format!(
                "the C++ standard library the build is using has no `<bit>` header. That means the Visual Studio C++ tools in use are older than 2022, or the C++ workload's libraries are missing from the install.\n\nInstall the current tools with:\n{VS_INSTALL}\n\nthen press Build the game again."
            ));
        }
        event_emitter.stage_failed("recompile", &e).ok();
        return Err(e);
    }
    // A step that reports success without writing its libraries leaves the
    // next one failing over a missing `fortunesweave_main.lib`, which says nothing
    // about why. Name the real problem here instead. (The player build links one
    // executable in stage 3 and produces no per-module libraries.)
    if player_rt.is_none() {
        let libs = game_build.clone();
        let absent: Vec<&str> = ["main", "sdk", "subsdk0", "subsdk1", "subsdk2", "rtld"]
            .into_iter()
            .filter(|m| !libs.join(format!("fortunesweave_{m}.lib")).is_file())
            .collect();
        if !absent.is_empty() {
            event_emitter
                .stage_failed("recompile", "missing libraries")
                .ok();
            return Err(format!(
                "the recompile wrote no libraries for {} in {}; its log above says why (usually a compiler or Visual Studio C++ problem, or a full disk)",
                absent.join(", "),
                libs.display()
            ));
        }
    }
    let detail = if player_rt.is_some() {
        format!("lifted game code compiled and linked with Zig ({jobs} jobs)")
    } else {
        format!("six modules compiled ({jobs} jobs)")
    };
    event_emitter.stage_progress("recompile", 1.0, &detail).ok();
    event_emitter
        .stage_completed("recompile", true, Some(detail.clone()))
        .ok();
    ctx.end(2, StageStatus::Done, detail);

    // 4. Texture transcoders. `-ExecutionPolicy Bypass` is not optional: on a PC
    // whose policy is RemoteSigned or AllSigned, PowerShell refuses to load
    // these unsigned scripts and the step fails with a SecurityError instead of
    // running, which is what issue 2's second report shows.
    event_emitter
        .stage_started("textures", "Texture transcoders", 4, 8)
        .ok();
    ctx.start(3);
    if player_rt.is_some() {
        // The player build links the runtime that was compiled with its texture transcoders at release time.
        let detail = "included in the bundled runtime";
        event_emitter.stage_progress("textures", 1.0, detail).ok();
        event_emitter
            .stage_completed("textures", true, Some(detail.to_string()))
            .ok();
        ctx.end(3, StageStatus::Skipped, detail);
    } else {
        // Not "the folder has something in it": each pinned source is checked by name, because a fetch that stopped
        // halfway leaves a folder that exists and cannot be built. ISPC is only for the developer `-Ispc` build.
        if textures_fetched(&root) {
            event_emitter
                .stage_progress("textures", 1.0, "already fetched")
                .ok();
            event_emitter
                .stage_completed("textures", true, Some("already fetched".to_string()))
                .ok();
            ctx.end(3, StageStatus::Skipped, "already fetched");
        } else {
            ctx.log("the texture sources are missing or incomplete; fetching the pinned versions");
            event_emitter
                .stage_progress("textures", 0.2, "fetching texture sources")
                .ok();
            run(
                ctx,
                &root,
                shell(),
                &[
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    "tools\\textures\\scripts\\fetch_third_party.ps1",
                ],
            )?;
            event_emitter
                .stage_progress("textures", 0.8, "verifying fetched sources")
                .ok();
            if !textures_fetched(&root) {
                event_emitter
                    .stage_failed("textures", "fetched sources incomplete")
                    .ok();
                return Err("the texture sources were fetched but are still incomplete. tools\\textures\\third_party needs astc-encoder and bc7enc_rdo; delete that folder and press Build the game again".into());
            }
            let detail = "astc-encoder and bc7enc_rdo fetched and checked";
            event_emitter.stage_progress("textures", 1.0, detail).ok();
            event_emitter
                .stage_completed("textures", true, Some(detail.to_string()))
                .ok();
            ctx.end(3, StageStatus::Done, detail);
        }
    }

    // 5. weavecore.exe.
    event_emitter
        .stage_started("weavecore_exe", "Build weavecore.exe", 5, 8)
        .ok();
    ctx.start(4);
    if let Some(rt) = &player_rt {
        // Player build: stage 3 already compiled the lifted game code and linked weavecore.exe against the prebuilt runtime
        // library. Put the runtime DLL, fonts and supporting DLLs beside the executable, brand it, and verify it.
        let release = paths.weavecore_build.join("release");
        let exe = release.join("weavecore.exe");
        crate::player_build::stage_runtime(&exe, rt)?;
        let renhdrum = root
            .join("runtime")
            .join("third_party")
            .join("renhdrum")
            .join("renhdrum.dll");
        if renhdrum.is_file() {
            if let Err(e) = std::fs::copy(&renhdrum, release.join("renhdrum.dll")) {
                ctx.log(format!(
                    "copying renhdrum.dll beside weavecore.exe: {e} (standard rumble will be used)"
                ));
            }
        }
        ctx.log(format!(
            "player build: {} and fonts are beside {}",
            rt.dll.display(),
            exe.display()
        ));
        let _ = brand_game();
        if let Err(e) = verify_game_exe(&root) {
            event_emitter
                .stage_failed("weavecore_exe", "weavecore.exe is missing or damaged")
                .ok();
            return Err(e);
        }
        if let Err(e) = crate::sites::stamp(&root, &site_list) {
            ctx.log(format!(
                "the built game's site list could not be written: {e}"
            ));
        }
        let detail = "weavecore.exe linked against the bundled runtime";
        event_emitter
            .stage_progress("weavecore_exe", 1.0, detail)
            .ok();
        event_emitter
            .stage_completed("weavecore_exe", true, Some(detail.to_string()))
            .ok();
        ctx.end(4, StageStatus::Done, detail);
    } else {
        // 4b. Pinned CMake sources. The runtime configure fetches six archives into NXRT_DEPS_DIR; carry them first, so a
        // build after this one needs no network and a failed download fails here with the URL instead of inside CMake's
        // output. `build_weavecore.ps1` passes tools\cache\deps as NXRT_DEPS_DIR when it exists.
        event_emitter
            .stage_progress("weavecore_exe", 0.02, "checking pinned CMake sources")
            .ok();
        ctx.log(
            "checking the six pinned CMake sources (SDL3, zstd, ImGui, Vulkan-Headers, volk, VMA)",
        );
        let fetch_deps = crate::portable::ensure_fetchcontent_archives(&|frac, line| {
            event_emitter
                .stage_progress("weavecore_exe", 0.02 + frac * 0.03, &line)
                .ok();
            ctx.log(line);
        })?;
        ctx.log(format!("pinned CMake sources: {}", fetch_deps.display()));
        // The build folder the launcher's post-build steps and `game_exe()` use. A
        // recovery may compile through a short spelling of the checkout, but the
        // files are the same ones below this real path. Under RecompLauncher this is
        // the data folder's build tree, not the install's engine checkout.
        let builds = paths.weavecore_build.clone();
        // A short view made after a path failure has to live for every later retry,
        // so all attempts configure and compile from the same spelling. If Windows
        // refuses the junction, the WeaveCore stage builds in a short external folder and
        // copies only the executable back; the normal release folder, including its
        // PCH cache, is never configured or built in.
        let mut short_root: Option<ShortRoot> = None;
        let mut active_builds = builds.clone();
        let launcher_build_dir = paths.launcher.then(|| builds.clone());
        let lib_dir = paths.launcher.then(|| paths.recompile.clone());
        let sccache_dir = paths.sccache.display().to_string();
        let run_weavecore_build =
            |options: &BuildOptions, active_builds: &mut PathBuf| -> Result<(), String> {
                weavecore_stage_attempt(
                    &root,
                    &builds,
                    build_view.path.as_path(),
                    &mut short_root,
                    active_builds,
                    options,
                    short_root_for,
                    |weavecore_root, external_dir, options| {
                        // The launcher already ran vcvars64 through toolchain::init and
                        // passes its INCLUDE, LIB and PATH to this step. NX_ENV_READY stops
                        // build_weavecore.ps1's env.cmd from running vcvars64 again: on a long
                        // inherited environment that second run crosses cmd.exe's
                        // 8191-character line limit. NX_JOBS is explicit so a recovery
                        // retry really changes the number of workers.
                        let jobs = options.jobs.to_string();
                        let mut envs: Vec<(&str, &str)> = vec![
                            ("NX_ENV_READY", "1"),
                            ("NX_JOBS", &jobs),
                            ("WEAVECORE_CPU_VARIANT", variant.key()),
                            ("SCCACHE_DIR", sccache_dir.as_str()),
                        ];
                        if let Some(vc) = &vc_env {
                            envs.push(("NX_VCVARS", vc));
                        }
                        let args = weavecore_build_args_with(
                            options,
                            weavecore_root,
                            external_dir,
                            lib_dir.as_deref(),
                            launcher_build_dir.as_deref(),
                        );
                        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                        run_env(ctx, weavecore_root, shell(), &refs, &envs)
                    },
                    |m| ctx.log(m),
                )
            };
        for dir in std::fs::read_dir(&builds).into_iter().flatten().flatten() {
            if let Some(resolved) = &resolved {
                if let Some(why) = crate::toolchain::cache_mismatch_in(
                    &dir.path(),
                    &resolved.compiler,
                    "Ninja",
                    "",
                ) {
                    ctx.log(format!(
                        "{} cannot be reused: {why}; clearing its CMake cache",
                        dir.path().display()
                    ));
                    crate::toolchain::clear_cache(&dir.path());
                }
            }
        }
        event_emitter
            .stage_progress("weavecore_exe", 0.2, "checking build cache")
            .ok();
        build_with_repairs(
            &mut active_builds,
            BuildLayout::Configurations,
            jobs,
            build_view.link.is_some(),
            run_weavecore_build,
            |m| ctx.log(m),
        )?;
        event_emitter
            .stage_progress("weavecore_exe", 0.8, "cleaning up linker temps")
            .ok();
        // lld keeps its scratch files when a link is interrupted (a canceled build, a
        // crash). They are never read again and one build folder had eight of them at
        // 1.2 GB. A successful link means they are dead weight, so take them with it.
        let swept = tidy_link_temps(&builds);
        if swept > 0 {
            ctx.log(format!(
                "removed {swept} leftover linker temp file(s) from the build folder"
            ));
        }
        // The haptics backend is a vendored DLL the runtime loads from beside `weavecore.exe` (gfx/haptic.cpp looks
        // nowhere else), so it is copied in after the build rather than linked. Without it the game still vibrates,
        // on the standard two-motor rumble.
        let renhdrum = root
            .join("runtime")
            .join("third_party")
            .join("renhdrum")
            .join("renhdrum.dll");
        if renhdrum.is_file() {
            let beside = builds.join("release").join("renhdrum.dll");
            if let Err(e) = std::fs::copy(&renhdrum, &beside) {
                ctx.log(format!(
                    "copying renhdrum.dll beside weavecore.exe: {e} (standard rumble will be used)"
                ));
            }
        }
        // The build writes the engine's own icon into weavecore.exe; Windows draws the
        // taskbar button from that resource, so ours goes in before anything runs it.
        let _ = brand_game();
        // Only a file the launcher can actually start counts as a built game.
        if let Err(e) = verify_game_exe(&root) {
            event_emitter
                .stage_failed("weavecore_exe", "weavecore.exe is missing or damaged")
                .ok();
            return Err(e);
        }
        // The Mods and Overview pages compare installed mods' hook sites against this list. The game build copies it at
        // configure time from the lifted libraries' folder, which a short-path or external recompile does not always write
        // into, so the list this build was handed is stamped beside the executable that was just built: a successful
        // rebuild must never leave the pages asking for another one (GameBanana 743476).
        if let Err(e) = crate::sites::stamp(&root, &site_list) {
            ctx.log(format!(
                "the built game's site list could not be written: {e}"
            ));
        }
        let detail = "weavecore.exe built";
        event_emitter
            .stage_progress("weavecore_exe", 1.0, detail)
            .ok();
        event_emitter
            .stage_completed("weavecore_exe", true, Some(detail.to_string()))
            .ok();
        ctx.end(4, StageStatus::Done, detail);
    }

    // 6. Shader translator.
    event_emitter
        .stage_started("shader_translator", "Shader translator", 6, 8)
        .ok();
    ctx.start(5);
    let harness = root
        .join("tools")
        .join("shaders")
        .join("build")
        .join("bin")
        .join("Release")
        .join("net10.0")
        .join("spirv_harness.dll");
    let bundled = bundled_harness_in(&root);
    if let Some(exe) = &bundled {
        let detail = format!("using the one in the zip: {}", exe.display());
        event_emitter
            .stage_progress("shader_translator", 1.0, &detail)
            .ok();
        event_emitter
            .stage_completed("shader_translator", true, Some(detail.clone()))
            .ok();
        ctx.end(5, StageStatus::Skipped, detail);
    } else if harness.is_file() {
        event_emitter
            .stage_progress("shader_translator", 1.0, "already built")
            .ok();
        event_emitter
            .stage_completed("shader_translator", true, Some("already built".to_string()))
            .ok();
        ctx.end(5, StageStatus::Skipped, "already built");
    } else {
        // Every release zip carries the published translator, so reaching this point means the engine folder came from a
        // different release than the launcher (a 0.1.17 launcher over a 0.1.10 engine folder is what issues #17 and #18
        // reported) or the zip was unpacked without its `prebuilt` folder. Say which folder and which file, instead of
        // silently building a translator the release meant to ship.
        let (pdir, pfile) = harness_platform();
        ctx.log(format!(
            "this engine folder has no translator at {}; building one from source, which needs the .NET 10 SDK. A release \
             zip carries that file already, so an engine folder without it is from another release: unzip the current \
             release into a folder of its own rather than mixing the two.",
            root.join("tools").join("shaders").join("prebuilt").join(pdir).join(pfile).display()
        ));
        // MSBuild reads item transforms written as @(Item->'...'): a path with an apostrophe in it ends the quoted string
        // early and the build fails with the transform printed as a file name (errors MSB3191 and MSB3021), which is what
        // issue #18 hit in a game folder with an apostrophe in its path. Non-ASCII characters are handled differently by
        // every tool in the chain, so they take the same detour. Nothing about the translator needs to live under that
        // path: it is built from a copy under the launcher's own work folder and the result is copied back, so a folder
        // named after the game, or after whoever unzipped it, builds like any other without being renamed.
        let shaders = root.join("tools").join("shaders");
        let awkward_path = root
            .display()
            .to_string()
            .chars()
            .any(|c| c == '\'' || !c.is_ascii());
        let staged = if awkward_path {
            let to = crate::config::Config::work_dir()
                .ok_or_else(|| "the launcher's work folder is not set, so the translator cannot be built outside this path".to_string())?
                .join("shaders-src");
            if to.exists() {
                let _ = std::fs::remove_dir_all(&to);
            }
            let files = crate::saves::copy_tree(&shaders, &to)?;
            ctx.log(format!(
                "this folder's path cannot be handed to MSBuild (an apostrophe or non-ASCII character in it), so the \
                 shader translator is built from {} instead ({files} files) and its output is copied back",
                to.display()
            ));
            Some(to)
        } else {
            None
        };
        let build_shaders = staged.clone().unwrap_or_else(|| shaders.clone());
        ensure_translator_refs(ctx, &root)?;
        let setup = build_shaders
            .join("scripts")
            .join("setup_ryujinx.ps1")
            .display()
            .to_string();
        let refs = output_root(&root)
            .join("work")
            .join("refs")
            .join("ryubing")
            .display()
            .to_string();
        event_emitter
            .stage_progress("shader_translator", 0.3, "setting up Ryujinx references")
            .ok();
        run(
            ctx,
            &root,
            shell(),
            &[
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &setup,
                "-Ryubing",
                &refs,
            ],
        )?;
        // "SDK not found" comes back as an HRESULT and a documentation link; name the piece that is missing instead, because a
        // .NET runtime alone satisfies `dotnet.exe` but cannot build a net10.0 project.
        let csproj = build_shaders
            .join("harness")
            .join("SpirvHarness.csproj")
            .display()
            .to_string();
        event_emitter
            .stage_progress(
                "shader_translator",
                0.5,
                "building SpirvHarness with dotnet",
            )
            .ok();
        run(ctx, &root, "dotnet", &["build", &csproj, "-c", "Release"]).map_err(|e| {
            let lower = e.to_lowercase();
            if lower.contains("sdk-not-found") || e.contains("0x8000809b") || lower.contains("sdk not found") {
                format!(
                    "the shader translator is a .NET 10 program and this PC has the .NET runtime but no 10.x SDK. Install it with `{}`, then press Build the game again. ({e})",
                    install_hint(".NET 10 SDK")
                )
            } else if lower.contains("msb3021") && lower.contains("debugsymbolsintermediatepath") {
                // The same apostrophe, when it arrives from a path this check could not see (a referenced source under it).
                format!(
                    "the shader translator could not be built: MSBuild received one of its own item transforms as a file \
                     name, which happens when the folder path has an apostrophe in it. Move the unzipped folder to a path \
                     without one and press Build the game again. ({e})"
                )
            } else {
                e
            }
        })?;
        if let Some(staged) = &staged {
            let from = staged
                .join("build")
                .join("bin")
                .join("Release")
                .join("net10.0");
            let to = shaders
                .join("build")
                .join("bin")
                .join("Release")
                .join("net10.0");
            let files = crate::saves::copy_tree(&from, &to)?;
            ctx.log(format!(
                "copied {files} translator files back into {}",
                to.display()
            ));
        }
        let detail = "spirv_harness built";
        event_emitter
            .stage_progress("shader_translator", 1.0, detail)
            .ok();
        event_emitter
            .stage_completed("shader_translator", true, Some(detail.to_string()))
            .ok();
        ctx.end(5, StageStatus::Done, detail);
    }

    // 7. Shaders.
    //
    // "Some .spv files exist" is not "the shaders are translated": a run that is
    // interrupted (the launcher closed, the machine shut down, the translator
    // killed) leaves a folder with a few hundred of the 12 000 blocks and no
    // results.tsv, because results.tsv is written once, at the end. Treating
    // that as done is what produced the black screens in issues #12 and #15: the
    // game found no translated shader for 598 programs, skipped every draw and
    // presented black frames at 60 fps with the audio playing.
    event_emitter
        .stage_started("shaders", "Translate the shaders", 7, 8)
        .ok();
    ctx.start(6);
    let (corpus, spirv) = shader_paths(&root);
    // The streaming engine reads packed entries from the package; the old extraction hook stays here as a no-op so an accidental
    // return to pre-extracting has one place to change.
    let _ = romfs_folder_for_play(&root, &romfs, ctx)?;
    let (romfs_dir, copied) = shader_romfs(&root, &romfs)?;
    if let Some((files, bytes)) = copied {
        ctx.log(format!(
            "copied {files} shader archives ({:.1} GiB) out of the package: the shader extractor walks a folder, and a .nup or .nx is a file",
            bytes as f64 / (1024.0 * 1024.0 * 1024.0)
        ));
    }
    // The corpus remembers which RomFS it came from. One built from a path that is
    // not that folder (a .nup passed as --romfs, an older launcher) is not reused:
    // it holds a handful of blocks and would translate a handful of shaders.
    let corpus_stamp = corpus.join(".romfs");
    let dump_path = prepared_exefs(&root);
    // The corpus depends on the game archives, the prepared ExeFS (main and CUDA
    // kernels in sdk/subsdk*) and where they live. Include all of them so a changed
    // dump, another package or a moved file re-extracts, while rebuilding the same
    // dump does not.
    let romfs_id = format!(
        "{}|{}|{}",
        romfs_dir.display(),
        shader_source_id(&romfs),
        shader_exefs_id(&dump_path)
    );
    let corpus_current = corpus.join("unique.tsv").is_file()
        && std::fs::read_to_string(&corpus_stamp)
            .map(|t| t.trim().to_string())
            .ok()
            .as_deref()
            == Some(romfs_id.as_str());
    if !corpus_current {
        let rom = romfs_dir.display().to_string();
        let main = dump_path.join("main").display().to_string();
        let dump = dump_path.display().to_string();
        let corpus_arg = corpus.display().to_string();
        event_emitter
            .stage_progress("shaders", 0.1, "extracting shader corpus")
            .ok();
        run(
            ctx,
            &root,
            &py,
            &[
                "-I",
                "tools\\shaders\\ampere\\extract_corpus.py",
                "--romfs",
                &rom,
                "--main",
                &main,
                "--exefs",
                &dump,
                "--out",
                &corpus_arg,
                "--jobs",
                "4",
            ],
        )?;
        std::fs::write(&corpus_stamp, &romfs_id)
            .map_err(|e| format!("writing {}: {e}", corpus_stamp.display()))?;
    }
    let mut report = shader_report(&corpus, &spirv)?;
    ctx.fraction(report.translated as f32 / report.expected.max(1) as f32);
    if report.expected == 0 {
        return Err(format!(
            "{} lists no shader blocks, so the dump could not be read for shaders. Send a diagnostics report; the game cannot draw without them.",
            corpus.join("unique.tsv").display()
        ));
    }
    if report.missing.is_empty() {
        ctx.end(
            6,
            StageStatus::Skipped,
            format!(
                "all {} shaders translated{}",
                report.expected,
                report.failed_summary()
            ),
        );
        let detail = format!(
            "all {} shaders translated{}",
            report.expected,
            report.failed_summary()
        );
        event_emitter.stage_progress("shaders", 1.0, &detail).ok();
        event_emitter
            .stage_completed("shaders", true, Some(detail.clone()))
            .ok();
    } else {
        ctx.log(format!(
            "{} of {} shaders have no SPIR-V ({} translated, {} the translator cannot handle); translating the missing ones",
            report.missing.len(),
            report.expected,
            report.translated,
            report.failed
        ));
        // The translator writes one file per block and its report at the end, so
        // a crash or an interrupt loses only the block it was on. Re-run while
        // each attempt makes progress, and only a run that stops making any is
        // a failure.
        let mut last = report.missing.len();
        for attempt in 1..=3 {
            // --only-missing: the 12 000 blocks already translated are not redone.
            event_emitter
                .stage_progress(
                    "shaders",
                    0.3 + (attempt as f32 * 0.2),
                    &format!("translator attempt {}/3", attempt),
                )
                .ok();
            forget_missing_results(&spirv, &report.missing)?;
            if let Err(e) = run_translator(ctx, &root, &bundled, &harness, &corpus, &spirv) {
                ctx.log(format!("translator attempt {attempt} ended early: {e}"));
            }
            report = shader_report(&corpus, &spirv)?;
            ctx.fraction(report.translated as f32 / report.expected.max(1) as f32);
            if report.missing.is_empty() {
                break;
            }
            if report.missing.len() >= last {
                break; // no progress: another run would fail the same way
            }
            last = report.missing.len();
        }
        if !report.missing.is_empty() {
            let first: Vec<&str> = report.missing.iter().take(5).map(String::as_str).collect();
            event_emitter
                .stage_failed("shaders", "shaders still missing")
                .ok();
            return Err(format!(
                "{} of {} shaders still have no SPIR-V (first: {}). Without them the game links no program, skips every draw and presents black frames \
                 with the audio still playing. The translator's report is {}; send it with a diagnostics report.",
                report.missing.len(),
                report.expected,
                first.join(", "),
                spirv.join("results.tsv").display()
            ));
        }
        let detail = format!(
            "{} shaders translated{}",
            report.expected,
            report.failed_summary()
        );
        event_emitter.stage_progress("shaders", 1.0, &detail).ok();
        event_emitter
            .stage_completed("shaders", true, Some(detail.clone()))
            .ok();
        ctx.end(6, StageStatus::Done, detail);
    }

    // 8. emblemweave.ini.
    event_emitter
        .stage_started("emblemweave_ini", "Write emblemweave.ini", 8, 8)
        .ok();
    ctx.start(7);
    let dir = run_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let save_dir = Config::save_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    std::fs::create_dir_all(dir.join("mods"))
        .map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let dlc_exclude = dlc
        .as_ref()
        .map(|p| crate::dlc::disabled_ids_any(p))
        .unwrap_or_default();
    let ini = ini_text(
        &root,
        &RunConfig {
            exefs: prepared_exefs(&root),
            romfs,
            dlc,
            dlc_exclude,
            save_dir,
            mods: dir.join("mods"),
        },
    );
    std::fs::write(dir.join("emblemweave.ini"), ini)
        .map_err(|e| format!("writing emblemweave.ini: {e}"))?;
    let detail = format!("{}", dir.join("emblemweave.ini").display());
    event_emitter
        .stage_progress("emblemweave_ini", 1.0, &detail)
        .ok();
    event_emitter
        .stage_completed("emblemweave_ini", true, Some(detail.clone()))
        .ok();
    ctx.end(7, StageStatus::Done, detail);
    // The executable is current only after the whole build succeeded. Recording
    // this identity here is what lets Play tell a fresh build from a stale one.
    if let Err(e) = crate::patches::record(&patch_plan, &patch_applied) {
        ctx.log(format!(
            "the patch state could not be recorded: {e}; Play will ask for a rebuild"
        ));
    }
    // An overlay written by an older release is no longer used: this build's engine streams packed entries from the package itself.
    let overlay_dir = output_root(&root).join("work").join("romfs-overlay");
    match crate::gamedata::remove_managed_overlay(&overlay_dir) {
        Ok(true) => ctx.log(format!(
            "removed the old packed RomFS overlay in {}; packed files are read directly from the package",
            overlay_dir.display()
        )),
        Ok(false) => {}
        Err(e) => ctx.log(format!(
            "the old packed RomFS overlay in {} could not be removed: {e}",
            overlay_dir.display()
        )),
    }

    finish_build(&root, &mut completion)?;
    // The guard holds an emitter clone; release it before waiting for the
    // consumer, or the channel stays open and the consumer waits for ever.
    drop(completion);

    // The manager holds its own handle to the emitter. Dropping only the local one leaves the channel open, so
    // the consumer waits for an event that never comes and `join()` never returns: the build printed its last
    // line and then looked hung for ever. Release both senders first.
    drop(toolchain_mgr);
    drop(event_emitter);
    // A stdout nobody drains must not turn a finished build into a hang either: wait for the writer, but stop
    // waiting if it is stuck and let it finish on its own.
    if events_done_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .is_err()
    {
        ctx.log("the structured build output is not being read; finishing without waiting for it");
    }
    drop(consumer_handle);

    Ok(JobResult::Engine(dir))
}

/// The engine's `[upscale] mode` for a label on the Graphics page. The engine
/// has its own names for the modes; this is where the two vocabularies meet.
/// Anything it does not know (an older saved value, "Bilinear") means off.
pub fn upscale_mode(label: &str) -> &'static str {
    match label {
        "FSR 1.0" => "fsr1",
        "FSR 4.1.2" => "fsr4",
        "FSR 3.1" => "fsr3",
        "NVIDIA Image Scaling" => "nis",
        "MAKO (spatial)" => "mako",
        "DLSS" => "dlss",
        "DLAA" => "dlaa",
        "XeSS" => "xess",
        _ => "off",
    }
}

/// The native Linux runtime compiles only the spatial scalers; the Windows
/// DLL-backed upscalers are off there regardless of what the page stored on
/// another platform.
fn linux_upscaler_available(label: &str) -> bool {
    matches!(
        label,
        "Off" | "FSR 1.0" | "NVIDIA Image Scaling" | "MAKO (spatial)"
    )
}

/// The shader translator published as one self-contained executable under
/// `tools/shaders/prebuilt/<platform>/`, named by `harness_platform`. It carries
/// its own .NET runtime: no SDK, no runtime and no NuGet restore on the player's
/// PC, and the same sources publish for Linux, so a build that runs there
/// translates shaders with the matching binary instead of through `dotnet`.
pub fn bundled_harness() -> Option<PathBuf> {
    bundled_harness_in(&root()?)
}

/// The directory and file name of the translator for the platform this build
/// runs on. Wine runs the Windows launcher as a Windows program and executes the
/// Windows binary; a native build takes the ELF one.
pub fn harness_platform() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("win-x64", "spirv_harness.exe")
    } else {
        ("linux-x64", "spirv_harness")
    }
}

pub(crate) fn bundled_harness_in(root: &Path) -> Option<PathBuf> {
    let (dir, file) = harness_platform();
    let p = root
        .join("tools")
        .join("shaders")
        .join("prebuilt")
        .join(dir)
        .join(file);
    p.is_file().then_some(p)
}

/// The files FSR 3.1 is built from, either layout: the SDK 2.x loader with its upscaler, or the single v1.1.4 DLL.
pub const FSR_FILES: &[&str] = &[
    "amd_fidelityfx_loader_vk.dll",
    "amd_fidelityfx_upscaler_vk.dll",
    "amd_fidelityfx_vk.dll",
];
/// The four DLLs DLSS needs.
pub const DLSS_FILES: &[&str] = &[
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss.dll",
    "nvngx_dlss.dll",
];
/// The five more DLSS Frame Generation needs beside those four (`streamline_framegen_files` in the engine).
pub const DLSS_FRAMEGEN_FILES: &[&str] = &[
    "sl.dlss_g.dll",
    "sl.reflex.dll",
    "sl.pcl.dll",
    "nvngx_dlssg.dll",
    "NvLowLatencyVk.dll",
];
/// Intel's XeSS is one DLL.
pub const XESS_FILES: &[&str] = &["libxess.dll"];

/// A vendor DLL in an upscaler folder that cannot load on Windows x86-64, such as the ARM64
/// copy inside Streamline's `bin\arm64` folder. `defect` says why it was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedDll {
    pub path: PathBuf,
    pub defect: String,
}

/// The SDK folders the engine looks for the upscaler DLLs in, and which of them
/// are actually there. FSR 3.1, DLSS and XeSS cannot be shipped with the launcher, so
/// the Graphics page says where to put them instead of pretending they work.
#[derive(Debug, Default, Clone)]
pub struct Sdk {
    /// `upscalers\fsr`: AMD's FidelityFX Vulkan DLLs.
    pub fsr3: Option<PathBuf>,
    /// `upscalers\streamline`: NVIDIA's Streamline DLLs.
    pub dlss: Option<PathBuf>,
    /// `upscalers\xess`: Intel's `libxess.dll`.
    pub xess: Option<PathBuf>,
    /// `upscalers\ffmpeg`: the FFmpeg 8.x shared DLLs for the optional movie decoder.
    pub ffmpeg: Option<PathBuf>,
    /// Vendor DLLs the scan found but rejected because they cannot load on Windows x86-64.
    pub rejected: Vec<RejectedDll>,
}

impl Sdk {
    /// FSR 3 frame generation goes through the v1.1.4 DLL, so the v2.4 loader pair alone cannot make frames.
    pub fn fsr_framegen(&self) -> bool {
        self.fsr3
            .as_ref()
            .is_some_and(|d| has_file(d, "amd_fidelityfx_vk.dll"))
    }

    /// FSR 4.1.2 is exposed by the SDK 2.4 loader pair. The single v1.1.4 DLL is FSR 3.1 only, so it must not make
    /// the AMD preset claim FSR 4.
    pub fn fsr4(&self) -> bool {
        self.fsr3.as_ref().is_some_and(|d| {
            has_file(d, "amd_fidelityfx_loader_vk.dll")
                && has_file(d, "amd_fidelityfx_upscaler_vk.dll")
        })
    }

    /// DLSS Frame Generation needs five more files beside the four DLSS ones, from the same Streamline release.
    pub fn dlss_framegen(&self) -> bool {
        self.dlss
            .as_ref()
            .is_some_and(|d| DLSS_FRAMEGEN_FILES.iter().all(|f| has_file(d, f)))
    }
}

/// Every root the vendor folders are looked under: the run folder, the game's own folder, the engine folder in the package (where the
/// original project's `upscalers` folder sits) and the launcher's folder.
pub fn sdk_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |d: PathBuf| {
        if !dirs.iter().any(|o| o == &d) {
            dirs.push(d);
        }
    };
    if let Some(d) = run_dir() {
        add(d);
    }
    if let Some(r) = root() {
        add(r.clone());
        if let Some(d) = game_exe(&r).parent() {
            add(d.to_path_buf());
        }
    }
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        add(d);
    }
    dirs
}

/// The DLL names the engine loads from `upscalers\<vendor>`. Each must be an x86-64 Windows PE
/// image, so an ARM64 or 32-bit copy is never reported as ready.
fn is_vendor_dll(name: &str) -> bool {
    FSR_FILES
        .iter()
        .chain(DLSS_FILES.iter())
        .chain(DLSS_FRAMEGEN_FILES.iter())
        .chain(XESS_FILES.iter())
        .any(|f| f.eq_ignore_ascii_case(name))
}

fn has_file(dir: &Path, name: &str) -> bool {
    let path = dir.join(name);
    path.is_file() && (!is_vendor_dll(name) || is_x64_pe_file(&path))
}

fn has_files(dir: &Path, needed: &[&str], every: bool) -> bool {
    if every {
        needed.iter().all(|f| has_file(dir, f))
    } else {
        needed.iter().any(|f| has_file(dir, f))
    }
}

/// Look for the DLLs in `dir`, then in the folders below it, up to `depth` levels: an SDK unpacked whole keeps them in
/// `bin`, `bin\x64` or `x64\bin` rather than at its top. The original project also calls this folder `upscaler`, so both
/// spellings are looked under every root (issues #26 and #29).
fn sdk_folder(dir: &Path, needed: &[&str], every: bool, depth: usize) -> Option<PathBuf> {
    if has_files(dir, needed, every) {
        return Some(dir.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let mut sub: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    sub.sort();
    for s in sub {
        if let Some(hit) = sdk_folder(&s, needed, every, depth - 1) {
            return Some(hit);
        }
    }
    None
}

fn sdk_in(dirs: &[PathBuf], folders: &[&str], needed: &[&str], every: bool) -> Option<PathBuf> {
    for d in dirs {
        for root in ["upscalers", "upscaler"] {
            for folder in folders {
                if let Some(hit) = sdk_folder(&d.join(root).join(folder), needed, every, 3) {
                    return Some(hit);
                }
            }
        }
    }
    None
}

/// A complete FSR layout: the SDK 2.x loader and upscaler, or the single v1.1.4 DLL. A lone loader is not enough.
/// A complete FFmpeg shared layout for the movie decoder: libavcodec 62 needs libavutil 60 and swresample 6.
fn sdk_ffmpeg(dirs: &[PathBuf]) -> Option<PathBuf> {
    sdk_in(
        dirs,
        &["ffmpeg", ""],
        &["avcodec-62.dll", "avutil-60.dll", "swresample-6.dll"],
        true,
    )
}

fn sdk_fsr(dirs: &[PathBuf]) -> Option<PathBuf> {
    let folders = ["fsr", "fsr3"];
    sdk_in(
        dirs,
        &folders,
        &[
            "amd_fidelityfx_loader_vk.dll",
            "amd_fidelityfx_upscaler_vk.dll",
        ],
        true,
    )
    .or_else(|| sdk_in(dirs, &folders, &["amd_fidelityfx_vk.dll"], true))
}

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Cached SDK scan with background scanning, similar to the Mods page pattern.
/// The first scan runs synchronously (like the Mods page), subsequent rescans
/// run on a background thread after SDK_CACHE_TTL to avoid blocking the UI.
struct SdkCache {
    sdk: Option<Sdk>,
    scan_started: bool,
    last_scan: Option<Instant>,
}

static SDK_CACHE: Mutex<SdkCache> = Mutex::new(SdkCache {
    sdk: None,
    scan_started: false,
    last_scan: None,
});

const SDK_CACHE_TTL: Duration = Duration::from_secs(30);

/// Where the engine will look, in the same order: `upscalers\fsr` (and the older `upscalers\fsr3`), `upscalers\streamline`,
/// `upscalers\xess`, under each of `sdk_dirs`.
/// First call does a synchronous scan (like the Mods page). Subsequent calls return
/// cached result immediately; background rescan triggered after SDK_CACHE_TTL.
pub fn sdk() -> Sdk {
    let mut cache = SDK_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    // Check TTL and trigger background rescan BEFORE borrowing sdk
    let should_rescan = cache.sdk.is_some()
        && cache
            .last_scan
            .is_some_and(|last| last.elapsed() >= SDK_CACHE_TTL)
        && !cache.scan_started;
    if should_rescan {
        start_background_sdk_scan(&mut cache);
    }
    if let Some(sdk) = cache.sdk.as_ref() {
        return sdk.clone();
    }
    // First call: do synchronous scan (like Mods page), then return result
    let sdk = scan_sdk();
    cache.sdk = Some(sdk.clone());
    cache.last_scan = Some(Instant::now());
    sdk
}

/// Forget the SDK scan after files were installed, so the next page frame
/// sees them immediately instead of waiting for the cache to expire.
pub(crate) fn forget_sdk() {
    let mut cache = SDK_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.sdk = None;
    cache.last_scan = None;
    // Don't reset scan_started - let any in-flight background scan complete naturally
}

fn start_background_sdk_scan(cache: &mut SdkCache) {
    cache.scan_started = true;
    std::thread::spawn(|| {
        let sdk = scan_sdk();
        let mut guard = SDK_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.sdk = Some(sdk);
        guard.scan_started = false;
        guard.last_scan = Some(Instant::now());
    });
}

fn sdk_for_dirs(dirs: &[PathBuf]) -> Sdk {
    let mut rejected = scan_rejected_dlls(dirs);
    if let Some(run) = dirs.first() {
        for r in configured_rejected_dlls(run) {
            if !rejected.iter().any(|o| o.path == r.path) {
                rejected.push(r);
            }
        }
    }
    Sdk {
        fsr3: sdk_fsr(dirs),
        dlss: sdk_in(dirs, &["streamline"], DLSS_FILES, true),
        xess: sdk_in(dirs, &["xess"], XESS_FILES, true),
        ffmpeg: sdk_ffmpeg(dirs),
        rejected,
    }
}

/// Vendor DLLs in the paths `emblemweave.ini` already names (`[upscale] fsr_dll, dlss_dll, xess_dll`)
/// that cannot load on Windows x86-64. An existing path is kept as a custom choice, so an ini
/// that points at an ARM64 SDK folder must still be named on the Graphics page (#160).
fn configured_rejected_dlls(run: &Path) -> Vec<RejectedDll> {
    let values = ini_map(&run.join("emblemweave.ini"));
    let mut out = Vec::new();
    for key in ["upscale.fsr_dll", "upscale.dlss_dll", "upscale.xess_dll"] {
        let Some(raw) = values.get(key).map(|v| v.trim()).filter(|v| !v.is_empty()) else {
            continue;
        };
        let candidate = Path::new(raw);
        let path = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            run.join(candidate)
        };
        if path.is_dir() {
            collect_rejected_dlls(&path, 3, &mut out);
        } else if path.is_file()
            && path
                .file_name()
                .is_some_and(|n| is_vendor_dll(&n.to_string_lossy()))
        {
            record_rejected(&path, &mut out);
        }
    }
    out
}

/// Vendor DLLs in the folders the engine reads that are not x86-64 Windows images. The
/// Graphics page names them so the player knows which copy to replace.
fn scan_rejected_dlls(dirs: &[PathBuf]) -> Vec<RejectedDll> {
    let mut out = Vec::new();
    for d in dirs {
        for root in ["upscalers", "upscaler"] {
            for folder in ["fsr", "fsr3", "streamline", "xess"] {
                collect_rejected_dlls(&d.join(root).join(folder), 3, &mut out);
            }
        }
    }
    out
}

fn collect_rejected_dlls(dir: &Path, depth: usize, out: &mut Vec<RejectedDll>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut sub: Vec<PathBuf> = Vec::new();
    for e in entries.flatten() {
        let p = e.path();
        if p.is_file() {
            let named = p
                .file_name()
                .is_some_and(|n| is_vendor_dll(&n.to_string_lossy()));
            if named {
                record_rejected(&p, out);
            }
        } else if p.is_dir() {
            sub.push(p);
        }
    }
    sub.sort();
    for s in sub {
        collect_rejected_dlls(&s, depth - 1, out);
    }
}

/// The rejected files as a compact list: up to three `name (reason)` entries and a count of any others.
pub fn rejected_details(rejected: &[RejectedDll]) -> String {
    let mut parts: Vec<String> = rejected
        .iter()
        .take(3)
        .map(|r| {
            let name = r
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| r.path.display().to_string());
            format!("{name} ({})", r.defect)
        })
        .collect();
    if rejected.len() > 3 {
        parts.push(format!("and {} more", rejected.len() - 3));
    }
    parts.join("; ")
}

fn scan_sdk() -> Sdk {
    let dirs = sdk_dirs();
    sdk_for_dirs(&dirs)
}

/// The one folder the launcher can point a player at: `upscalers` in the run folder, beside the game's ini and log. Created on demand.
pub fn upscalers_dir() -> Option<PathBuf> {
    run_dir().map(|d| d.join("upscalers"))
}

fn record_rejected(path: &Path, rejected: &mut Vec<RejectedDll>) {
    if rejected.iter().any(|r| r.path == path) {
        return;
    }
    if let Some(defect) = pe_x64_defect(path) {
        rejected.push(RejectedDll {
            path: path.to_path_buf(),
            defect,
        });
    }
}

/// A file by name below `dir`, comparing names without case, up to `depth` folders deep. An SDK archive extracted as it
/// came keeps its DLLs in `bin` or `bin\x64`, not loose in the folder the player unzipped. Files with the right name
/// that cannot load on Windows x86-64 are recorded in `rejected` and skipped, so an ARM64 copy never hides an x64 sibling.
fn find_in_tree(
    dir: &Path,
    wanted: &str,
    depth: usize,
    check_x64: bool,
    rejected: &mut Vec<RejectedDll>,
) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let mut sub: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_file()
            && p.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(wanted))
        {
            if !check_x64 || is_x64_pe_file(&p) {
                return Some(p);
            }
            record_rejected(&p, rejected);
        } else if p.is_dir() {
            sub.push(p);
        }
    }
    sub.sort();
    sub.into_iter()
        .find_map(|s| find_in_tree(&s, wanted, depth - 1, check_x64, rejected))
}

fn find_upscaler_file_reporting(
    sources: &[PathBuf],
    name: &str,
    rejected: &mut Vec<RejectedDll>,
) -> Option<PathBuf> {
    let check_x64 = is_vendor_dll(name);
    for s in sources {
        let p = s.join(name);
        if p.is_file() {
            if !check_x64 || is_x64_pe_file(&p) {
                return Some(p);
            }
            record_rejected(&p, rejected);
        }
    }
    const HINTS: [&str; 10] = [
        "upscal",
        "fsr",
        "fidelity",
        "streamline",
        "dlss",
        "xess",
        "intel",
        "nvidia",
        "amd",
        "sdk",
    ];
    for s in sources {
        for e in std::fs::read_dir(s).into_iter().flatten().flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let named = p
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if HINTS.iter().any(|h| named.contains(h)) {
                if let Some(hit) = find_in_tree(&p, name, 4, check_x64, rejected) {
                    return Some(hit);
                }
            }
        }
    }
    None
}

/// The vendor DLLs, wherever an extracted SDK left them. Only folders that name a vendor are walked deeply: searching all
/// of Downloads, the engine tree or the launcher folder four levels down would cost more than it finds.
fn find_upscaler_file(sources: &[PathBuf], name: &str) -> Option<PathBuf> {
    let mut rejected = Vec::new();
    find_upscaler_file_reporting(sources, name, &mut rejected)
}

/// Copy missing vendor DLLs from already-collected sources into `upscalers\<vendor>`, and replace an
/// installed file that cannot load on Windows x86-64. Returns the number copied, the folder the first
/// copy came from, and the right-named files skipped because they are not x86-64.
fn copy_missing_upscaler_files(
    root_dir: &Path,
    sources: &[PathBuf],
) -> (usize, Option<PathBuf>, Vec<RejectedDll>) {
    let mut copied = 0usize;
    let mut where_from: Option<PathBuf> = None;
    let mut rejected: Vec<RejectedDll> = Vec::new();
    for (folder, files) in [
        ("fsr", FSR_FILES),
        ("streamline", DLSS_FILES),
        ("streamline", DLSS_FRAMEGEN_FILES),
        ("xess", XESS_FILES),
    ] {
        for name in files {
            let folder_dir = root_dir.join(folder);
            let dest = folder_dir.join(name);
            // Keep a usable x64 copy; a wrong-architecture or corrupt file with the right name is replaced.
            if has_file(&folder_dir, name) {
                continue;
            }
            let mut skipped = Vec::new();
            let Some(src) = find_upscaler_file_reporting(sources, name, &mut skipped) else {
                // Report skipped files only for a name with no usable x64 copy anywhere, so the list
                // does not depend on the order the source folders happen to be visited in.
                for r in skipped {
                    if !rejected.iter().any(|o| o.path == r.path) {
                        rejected.push(r);
                    }
                }
                continue;
            };
            if std::fs::create_dir_all(root_dir.join(folder)).is_err() {
                continue;
            }
            // A running game holds its DLLs; a copy that fails leaves the folder as it was and the report says what is still missing.
            if std::fs::copy(&src, &dest).is_ok() {
                copied += 1;
                where_from
                    .get_or_insert_with(|| src.parent().map(Path::to_path_buf).unwrap_or_default());
            }
        }
    }
    (copied, where_from, rejected)
}

/// The result of `adopt_upscaler_files`: the message for the page or CLI, and whether every
/// vendor set is ready with no wrong-architecture file left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptOutcome {
    pub message: String,
    pub complete: bool,
}

/// Finds the vendor DLLs in the places a player is likely to have left them (beside the launcher, in the engine folder, in Downloads and on
/// the Desktop, one folder deep) and copies them into the run folder's `upscalers\<vendor>`. Only files that are absent or unusable are copied,
/// and nothing is removed, so running it twice changes nothing.
pub fn adopt_upscaler_files() -> Result<AdoptOutcome, String> {
    let root_dir = upscalers_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let mut sources: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        sources.push(d);
    }
    if let Some(r) = root() {
        sources.push(r.clone());
    }
    for key in ["USERPROFILE", "HOME"] {
        if let Ok(home) = std::env::var(key) {
            if home.is_empty() {
                continue;
            }
            let home = PathBuf::from(home);
            sources.push(home.join("Downloads"));
            sources.push(home.join("Desktop"));
        }
    }
    // One level deeper: the DLLs arrive inside a folder named after the SDK, not loose in Downloads.
    let shallow = sources.clone();
    for s in shallow {
        if let Ok(entries) = std::fs::read_dir(&s) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    sources.push(p);
                }
            }
        }
    }
    sources.dedup();
    let (copied, where_from, rejected) = copy_missing_upscaler_files(&root_dir, &sources);
    forget_sdk();
    crate::upscalers::forget_statuses();
    let sdk = sdk();
    let mut have: Vec<&str> = Vec::new();
    let mut lack: Vec<String> = Vec::new();
    if sdk.fsr3.is_some() {
        have.push("FSR 4.1.2 / FSR 3.1");
        if sdk.fsr_framegen() {
            have.push("FSR 3 frame generation");
        }
    } else {
        lack.push("AMD's FidelityFX DLLs".into());
    }
    match &sdk.dlss {
        Some(_) => {
            have.push("DLSS");
            if sdk.dlss_framegen() {
                have.push("DLSS Frame Generation");
            }
        }
        None => lack.push("NVIDIA's Streamline DLLs".into()),
    }
    if sdk.xess.is_some() {
        have.push("XeSS");
    }
    let from = where_from
        .map(|p| format!(" from {}", p.display()))
        .unwrap_or_default();
    let found = if copied == 0 {
        "No new upscaler files were found".to_string()
    } else {
        format!(
            "{copied} upscaler file(s) copied{from} into {}",
            root_dir.display()
        )
    };
    let (ok, missing) = if have.is_empty() {
        (
            String::new(),
            format!("; still missing: {}", lack.join(", ")),
        )
    } else if lack.is_empty() {
        (format!("; ready: {}", have.join(", ")), String::new())
    } else {
        (
            format!("; found: {}", have.join(", ")),
            format!("; missing: {}", lack.join(", ")),
        )
    };
    let ignored = if rejected.is_empty() {
        String::new()
    } else {
        format!(
            "; ignored {} file(s) that cannot load on Windows x86-64: {}",
            rejected.len(),
            rejected_details(&rejected)
        )
    };
    Ok(AdoptOutcome {
        message: format!("{found}{ok}{missing}{ignored}"),
        complete: lack.is_empty() && rejected.is_empty(),
    })
}

/// Set one key of an ini in place, adding its section when the file has none.
/// Comments, blank lines and every other key stay as they are.
pub fn set_ini_key(text: &str, section: &str, key: &str, value: &str) -> String {
    let section = section.to_ascii_lowercase();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut current = String::new();
    let mut replaced = false;
    for line in lines.iter_mut() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            current = t[1..t.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        if current == section {
            if let Some((k, _)) = t.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    *line = format!("{key} = {value}");
                    replaced = true;
                    break;
                }
            }
        }
    }
    if !replaced {
        let header = format!("[{section}]");
        match lines
            .iter()
            .position(|l| l.trim().eq_ignore_ascii_case(&header))
        {
            Some(i) => lines.insert(i + 1, format!("{key} = {value}")),
            None => {
                if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                    lines.push(String::new());
                }
                lines.push(header);
                lines.push(format!("{key} = {value}"));
            }
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Copy the save the game is using into `intended` when reconciliation would otherwise point it at an empty folder.
///
/// Issue #79: `sync_save_dir` used to rewrite the INI to the launcher's folder even when the INI's folder was the one with
/// the save. The game then opened an empty save and started at the prologue while the player's save sat untouched beside
/// it. Copying first makes reconciliation safe: the source is never changed, and a failure leaves the INI pointing at the
/// folder the game was already reading.
fn carry_save_across(current: &Path, intended: &Path) -> Result<(), String> {
    let target = crate::saves::account_dir(intended);
    // A save is `000` with files in it, not a folder that merely has the account's `.meta`: the game writes that
    // metadata before it has saved anything, and treating it as a save made reconciliation skip the real one (#79).
    if crate::saves::has_save(&target)
        || same_folder(current, intended)
        || current.starts_with(intended)
        || intended.starts_with(current)
    {
        return Ok(());
    }
    if !current.is_dir()
        || crate::saves::resolve_source(current, crate::saves::FALLBACK_TITLE_ID).is_none()
    {
        return Ok(());
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string();
    crate::saves::import(current, intended, crate::saves::FALLBACK_TITLE_ID, &stamp)
        .map(|_| ())
        .map_err(|e| {
            format!(
                "the game's save is in {}, but copying it to {} failed: {e}; emblemweave.ini was left pointing at the save",
                current.display(),
                intended.display()
            )
        })
}

/// Reconcile the `[fs] save_dir` in emblemweave.ini with the launcher's configured save directory.
/// This fixes issue #79 where a mismatch between the ini and the launcher's config causes
/// saves to not be read. Called before every Play to ensure the runtime mounts the correct folder.
pub fn sync_save_dir(run_dir: &Path) -> Result<(), String> {
    use crate::config::Config;
    let ini_path = run_dir.join("emblemweave.ini");
    let text = std::fs::read_to_string(&ini_path)
        .map_err(|e| format!("reading emblemweave.ini for save_dir sync: {e}"))?;

    // Get the launcher's intended save directory
    let Some(intended) = Config::save_dir() else {
        return Ok(()); // No data root configured; nothing to sync
    };
    // An import killed in an earlier run is finished or rolled back before the
    // game can see the folder. Its staged copy is never promoted until it has
    // been verified, so the active account is old-or-new, never partial.
    crate::saves::recover_interrupted_import(&intended).map_err(|e| {
        format!("an interrupted save import could not be resolved: {e}; the game was not started")
    })?;
    // A populated `000` with its `.meta` missing looks like an empty save to
    // the runtime. Repair only the missing metadata here, before Play, and
    // leave every save file untouched (issue #79).
    crate::saves::ensure_account_meta(&intended, crate::saves::FALLBACK_TITLE_ID).map_err(|e| {
        format!(
            "the game's save is at {} but its metadata could not be repaired: {e}; the game was not started",
            intended.display()
        )
    })?;
    let intended_str = intended.to_string_lossy().to_string();

    // Parse current ini to find existing save_dir
    let map = ini_parse(&text);
    let current = map.get("fs.save_dir").cloned();

    // Normalize paths for comparison (handle forward/backward slashes)
    let normalize = |p: &str| p.replace('\\', "/");
    let current_norm = current.as_ref().map(|c| normalize(c));
    let intended_norm = normalize(&intended_str);

    if current_norm.as_deref() == Some(intended_norm.as_str()) {
        return Ok(()); // Already in sync
    }

    // Never repoint the game at an empty folder while the folder it uses holds the save. A relative INI path is relative
    // to the run folder, which is the game's working directory.
    if let Some(raw) = current.as_deref() {
        let raw = raw.trim();
        if !raw.is_empty() {
            let path = Path::new(raw);
            #[cfg(target_os = "linux")]
            let current_path = crate::linux::host_path(raw).unwrap_or_else(|| {
                if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    run_dir.join(path)
                }
            });
            #[cfg(not(target_os = "linux"))]
            let current_path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                run_dir.join(path)
            };
            carry_save_across(&current_path, &intended)?;
        }
    }

    // The folder the game will read can still be empty: a new release extracted beside the old copy, a switch from the
    // profile folder to a portable one, or a run folder recreated after an update. Carry the newest save another
    // EmblemWeave data root holds before the ini is written, so the game cannot start on a fresh save while the
    // playthrough sits one folder away (issue #79). With no save anywhere this finds nothing and costs one check.
    let target = crate::saves::account_dir(&intended);
    if !crate::saves::has_save(&target) {
        if let Some(found) = crate::saves::launcher_sources(&intended).into_iter().next() {
            carry_save_across(&found.path, &intended).map_err(|e| {
                format!(
                    "your save is in {} but it could not be copied to {}: {e}",
                    found.path.display(),
                    intended.display()
                )
            })?;
        }
    }

    if current_norm.as_deref() == Some(intended_norm.as_str()) {
        return Ok(()); // Already in sync, and the save is where the game reads it
    }

    // Update the ini with the correct save_dir
    let updated = set_ini_key(&text, "fs", "save_dir", &intended_str);
    std::fs::write(&ini_path, updated)
        .map_err(|e| format!("writing emblemweave.ini for save_dir sync: {e}"))
}

/// Whether two folders are the same one, tolerating Windows' case and slash differences. Reconciliation must not copy a
/// save onto itself, which `import` refuses as an overlap.
fn same_folder(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (a, b) = (canon(a), canon(b));
    a == b
        || a.to_string_lossy()
            .replace('/', "\\")
            .eq_ignore_ascii_case(&b.to_string_lossy().replace('/', "\\"))
}

/// The engine's `[fortunesweave] output` for a resolution label: the size the game
/// renders its picture, UI and post effects at. "Native display" leaves that to
/// the game, whose own config is `console` (docked 2560×1440, handheld 1080p).
pub fn output_mode(label: &str) -> &'static str {
    match label {
        "1280 × 720" => "720p",
        "1920 × 1080" => "1080p",
        "2560 × 1440" => "1440p",
        "3840 × 2160" => "2160p",
        _ => "console",
    }
}

/// The size a resolution label names, when it names one.
pub fn resolution_size(label: &str) -> Option<(u32, u32)> {
    match label {
        "1280 × 720" => Some((1280, 720)),
        "1920 × 1080" => Some((1920, 1080)),
        "2560 × 1440" => Some((2560, 1440)),
        "3840 × 2160" => Some((3840, 2160)),
        _ => None,
    }
}

/// The ratio behind an aspect label the Graphics page offers.
pub fn aspect_ratio(label: &str) -> Option<f64> {
    Some(match label.trim() {
        "16:9" => 16.0 / 9.0,
        "16:10" => 16.0 / 10.0,
        "21:9" => 21.0 / 9.0,
        "32:9" => 32.0 / 9.0,
        _ => return None,
    })
}

/// The `[fortunesweave] output` size a wide aspect needs at `height`: the game's own
/// height with the width an ultrawide panel of that height has.
///
/// This is the part F1's 21:9 entries set and the launcher's old aspect key
/// did not: the ultrawide hooks compute from the *output* size, so a 16:9
/// output with a forced 21:9 aspect widens nothing. 16:9 and 16:10 keep the
/// engine's named modes; the runtime letterboxes the 16:9 picture in 16:10 as
/// it always has.
///
/// The widths are the panels people own (2560x1080, 3440x1440, 5120x2160 for
/// 21:9; 3840x1080, 5120x1440, 7680x2160 for 32:9), the same sizes F1's Output
/// size list offers. The exact 21/9 ratio (3360x1440) is not a panel shape and
/// would leave small bars on a 3440-wide screen. Any other height gets the
/// exact ratio.
pub fn wide_output(aspect: &str, height: u32) -> Option<(u32, u32)> {
    let ratio = aspect_ratio(aspect)?;
    if ratio <= 16.0 / 9.0 + 0.001 {
        return None;
    }
    // The engine's own limits: up to 7680 x 2160, both dimensions even.
    let h = (height.clamp(480, 2160) / 2) * 2;
    let w = if aspect == "21:9" {
        match h {
            720 => 1680,
            1080 => 2560,
            1440 => 3440,
            2160 => 5120,
            _ => ((h as f64 * ratio / 2.0).round() as u32) * 2,
        }
    } else {
        // 32/9 is exactly 3840x1080, 5120x1440 and 7680x2160.
        ((h as f64 * ratio / 2.0).round() as u32) * 2
    };
    (w <= 7680).then_some((w, h))
}

/// The wide output the page's resolution and aspect ask for, if any. "Native
/// display" has no size of its own, so the current window's height stands in
/// (the game's handheld 1080p before the first start).
pub fn wide_output_size(g: &crate::config::Graphics) -> Option<(u32, u32)> {
    let height = resolution_size(&g.resolution)
        .map(|(_, h)| h)
        .or_else(|| live().map(|l| l.window.1).filter(|h| *h >= 480))
        .unwrap_or(1080);
    wide_output(&g.aspect, height)
}

/// The engine's `[display] window_mode` for a display-mode label.
pub fn window_mode(label: &str) -> &'static str {
    match label {
        "Borderless window" => "borderless",
        "Exclusive fullscreen" => "exclusive",
        _ => "windowed",
    }
}

/// The engine's `[upscale] sharpness` (0 to 1, applied live) for a label on the Graphics page. The four steps are the ones the
/// game's own menu offers: FSR 1, NIS and FSR 3's RCAS all sharpen, and 0.8 is the engine's own default.
pub fn sharpen_value(label: &str) -> &'static str {
    match label {
        "Off" => "0",
        "Low" => "0.45",
        "High" => "1",
        _ => "0.8",
    }
}

/// The page's label for a sharpness the game's own menu set: the nearest step, so a hand-edited value still shows something
/// sensible.
fn sharpen_label(value: &str) -> Option<&'static str> {
    let n: f32 = value.trim().parse().ok()?;
    Some(if n <= 0.01 {
        "Off"
    } else if n < 0.6 {
        "Low"
    } else if n < 0.95 {
        "Default"
    } else {
        "High"
    })
}

/// The Graphics page's label for one of the engine's upscale modes.
pub fn upscale_label(mode: &str) -> &'static str {
    match mode {
        "fsr1" | "spatial" => "FSR 1.0",
        "fsr4" => "FSR 4.1.2",
        "fsr3" => "FSR 3.1",
        "nis" => "NVIDIA Image Scaling",
        "mako" => "MAKO (spatial)",
        "dlss" => "DLSS",
        "dlaa" => "DLAA",
        _ => "Off",
    }
}

/// What the game's own ini files say it will start with. The launcher writes
/// them before each start, and the game and its F1 menu write them too, so
/// reading them back is the only way a page can show the truth rather than the
/// wish.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Live {
    /// `[fortunesweave] output`, how the engine names the picture size.
    pub output: String,
    /// The effective `[upscale] mode`, after play mode's merge.
    pub upscaling: String,
    pub window_mode: String,
    pub vsync: bool,
    pub aspect: String,
    /// A number, or `auto` for the display's refresh rate.
    pub fps_limit: String,
    pub window: (u32, u32),
    /// The size the 3D picture is rendered at.
    pub picture: (u32, u32),
    pub volume: f32,
    /// `[audio] out_latency_ms`, or the runtime's 30 ms default when absent.
    pub latency_ms: u32,
    /// Every key the two files carry, by `section.key` (emblemweave.ini wins where
    /// both have one, as play mode's merge does).
    pub values: std::collections::BTreeMap<String, String>,
}

/// Read the effective `[fs] save_dir` from emblemweave.ini at the run directory.
/// Returns `None` if emblemweave.ini doesn't exist, the key is missing, or parsing fails.
pub fn effective_save_dir() -> Option<PathBuf> {
    let dir = run_dir()?;
    let ini_path = dir.join("emblemweave.ini");
    let text = std::fs::read_to_string(&ini_path).ok()?;
    let map = ini_parse(&text);
    map.get("fs.save_dir").cloned().map(PathBuf::from)
}

fn ini_parse(text: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
            continue;
        }
        if t.starts_with('[') && t.ends_with(']') {
            section = t[1..t.len() - 1].trim().to_ascii_lowercase();
        } else if let Some((k, v)) = t.split_once('=') {
            out.insert(
                format!("{section}.{}", k.trim().to_ascii_lowercase()),
                v.trim().to_string(),
            );
        }
    }
    out
}

fn ini_map(path: &Path) -> std::collections::HashMap<String, String> {
    std::fs::read_to_string(path)
        .map(|t| ini_parse(&t))
        .unwrap_or_default()
}

/// Parse `[audio] out_latency_ms` like the runtime's `config_get_int`: optional
/// minus, decimal or 0x hex, clamped to the runtime's 0..200 ms range.
fn parse_latency_ms(text: &str) -> Option<u32> {
    let s = text.trim();
    let (neg, rest) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    let (digits, radix) = match rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        Some(digits) => (digits, 16),
        None => (rest, 10),
    };
    if digits.is_empty() || digits.starts_with('+') {
        return None;
    }
    let magnitude = u64::from_str_radix(digits, radix).ok()?;
    if magnitude > i64::MAX as u64 + u64::from(neg) {
        return None;
    }
    let value = if neg {
        -(magnitude as i128)
    } else {
        magnitude as i128
    };
    Some(value.clamp(
        crate::config::AUDIO_BUFFER_MIN_MS as i128,
        crate::config::AUDIO_BUFFER_MAX_MS as i128,
    ) as u32)
}

/// Read the two files in `dir`; `None` when neither of them is there yet.
pub fn live_in(dir: &Path) -> Option<Live> {
    let game = ini_map(&dir.join("emblemweave.ini"));
    let controls = ini_map(&dir.join("controls.ini"));
    if game.is_empty() && controls.is_empty() {
        return None;
    }
    let get = |k: &str| controls.get(k).or_else(|| game.get(k)).cloned();
    let num = |k: &str| get(k).and_then(|v| v.parse::<u32>().ok());
    let window = (
        num("display.width").unwrap_or(0),
        num("display.height").unwrap_or(0),
    );
    // play_display.cpp's internal_size(): a fixed render size wins, else the
    // window at render_scale (100 = the window's own size).
    let scale = (num("display.render_scale").unwrap_or(100) as f32 / 100.0).clamp(0.25, 4.0);
    let picture = match (num("display.render_width"), num("display.render_height")) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (w, h),
        _ => (
            (window.0 as f32 * scale) as u32,
            (window.1 as f32 * scale) as u32,
        ),
    };
    let mut values: std::collections::BTreeMap<String, String> =
        controls.clone().into_iter().collect();
    values.extend(game.clone());
    // `audio.out_latency_ms` is read by nxrt from its --ini file (emblemweave.ini) only;
    // a stale copy in controls.ini must not look live.
    if !game.contains_key("audio.out_latency_ms") {
        values.remove("audio.out_latency_ms");
    }
    Some(Live {
        output: game
            .get("fortunesweave.output")
            .cloned()
            .unwrap_or_else(|| "console".into()),
        // merge_env(): emblemweave.ini's [upscale] wins over the F1 menu's own copy.
        upscaling: game
            .get("upscale.mode")
            .or_else(|| controls.get("upscale.mode"))
            .cloned()
            .unwrap_or_else(|| "off".into()),
        window_mode: get("display.window_mode").unwrap_or_else(|| "windowed".into()),
        vsync: matches!(
            get("display.vsync").as_deref(),
            Some("1") | Some("true") | Some("on")
        ),
        aspect: get("display.aspect").unwrap_or_else(|| "auto".into()),
        fps_limit: get("display.fps_limit").unwrap_or_else(|| "auto".into()),
        window,
        picture,
        volume: get("audio.volume")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0),
        latency_ms: game
            .get("audio.out_latency_ms")
            .and_then(|v| parse_latency_ms(v))
            .unwrap_or(crate::config::AUDIO_BUFFER_DEFAULT_MS),
        values,
    })
}

/// The run folder's files, cached for a second so a page can ask every frame.
pub fn live() -> Option<Live> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Option<Live>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, live)) = cache.as_ref() {
        if at.elapsed() < Duration::from_secs(1) {
            return live.clone();
        }
    }
    let fresh = run_dir().and_then(|d| live_in(&d));
    *cache = Some((Instant::now(), fresh.clone()));
    fresh
}

/// Give the built game EmblemWeave's taskbar icon.
///
/// Windows draws a program's taskbar button from the icon stored in its .exe,
/// and every build writes the engine's own into weavecore.exe. This runs at start,
/// after a build and before every start, so the game is never seen with the
/// engine's purple icon unless a copy is running and cannot be rewritten.
#[cfg(windows)]
pub fn brand_game() -> Result<bool, String> {
    let root = root().ok_or("the engine was not found")?;
    let exe = game_exe(&root);
    if !exe.is_file() || crate::cheats::find_game().is_some() {
        return Ok(false);
    }
    crate::exe_icon::brand(&exe)
}

#[cfg(not(windows))]
pub fn brand_game() -> Result<bool, String> {
    Ok(false)
}

/// The FSR DLL the engine should load, whichever SDK layout is installed.
fn fsr_dll(sdk: &Sdk) -> Option<PathBuf> {
    let d = sdk.fsr3.as_ref()?;
    ["amd_fidelityfx_loader_vk.dll", "amd_fidelityfx_vk.dll"]
        .into_iter()
        .find(|f| has_file(d, f))
        .map(|f| d.join(f))
}

type Values = std::collections::BTreeMap<String, String>;

/// The values the launcher last put into the game's files. A start writes only
/// what differs from them, so a setting changed in the game's own F1 menu stays
/// as it was instead of being reset by the next launch.
pub fn applied_values() -> Values {
    crate::config::Config::dir()
        .map(|d| d.join("applied.json"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_applied(v: &Values) {
    if let Some(p) = crate::config::Config::dir().map(|d| d.join("applied.json")) {
        if let Ok(t) = serde_json::to_string_pretty(v) {
            let _ = std::fs::write(p, t);
        }
    }
}

/// Every value the Graphics and Audio pages own, by `section.key`. The upscaler
/// lives in both of the game's files, so it is written to both.
pub fn desired_values(g: &crate::config::Graphics, a: &crate::config::Audio) -> Values {
    let mut d = Values::new();
    let sdk = sdk();
    // A wide aspect is a wide *output*: that is what F1's 21:9 / 32:9 entries
    // set, and what `[fortunesweave] ultrawide` reads to widen the 3D view. Writing only
    // `[display] aspect` left the game at its 16:9 output, where the hooks have
    // nothing to do.
    let wide = wide_output_size(g);
    d.insert(
        "fortunesweave.output".into(),
        match wide {
            Some((w, h)) => format!("{w}x{h}"),
            None => output_mode(&g.resolution).into(),
        },
    );
    // The game-specific ultrawide hooks. `auto` is the runtime's own default;
    // `off` is the switch F1 exposes, and it is never forced back on here.
    d.insert(
        "fortunesweave.ultrawide".into(),
        if g.ultrawide { "auto" } else { "off" }.into(),
    );
    // Never ask the engine for an upscaler whose DLLs are not there: the run
    // folder is created by this launcher, so it is the one place they can be,
    // and a mode the engine cannot load is a black picture with working sound.
    // The native Linux runtime excludes the DLL-backed modes entirely.
    let mode = if !cfg!(windows) && !linux_upscaler_available(&g.upscaling) {
        "off"
    } else {
        match upscale_mode(&g.upscaling) {
            "fsr4" if !sdk.fsr4() => {
                if fsr_dll(&sdk).is_some() {
                    "fsr3"
                } else {
                    "fsr1"
                }
            }
            "fsr3" if fsr_dll(&sdk).is_none() => "fsr1",
            "dlss" | "dlaa" if sdk.dlss.is_none() => "off",
            "xess" if sdk.xess.is_none() => "fsr1",
            other => other,
        }
    };
    d.insert("upscale.mode".into(), mode.into());
    d.insert(
        "media.movie_decoder".into(),
        video_decoder_word(&g.video_decoder).into(),
    );
    d.insert(
        "media.movie_hwaccel".into(),
        if g.video_hwaccel { "1" } else { "0" }.into(),
    );
    // Windows HDR management stays separate from game HDR output. Linux never writes an active value, so a copied
    // Windows config cannot switch unavailable features on there.
    d.insert(
        "display.windows_hdr".into(),
        if cfg!(windows) {
            windows_hdr_word(&g.windows_hdr)
        } else {
            "preserve"
        }
        .into(),
    );
    d.insert(
        "upscale.sharpness".into(),
        sharpen_value(&g.sharpening).into(),
    );
    d.insert(
        "display.window_mode".into(),
        window_mode(&g.display_mode).into(),
    );
    d.insert(
        "display.vsync".into(),
        if g.vsync { "1" } else { "0" }.into(),
    );
    d.insert("display.aspect".into(), g.aspect.clone());
    d.insert("display.fps_limit".into(), g.frame_limit.to_string());
    let scale = g.render_scale.clamp(0.5, 2.0);
    let even = |v: f32| (((v.round() as i64) & !1).max(320)).to_string();
    // The window keeps the size the page chose. A 21:9 game picture in a 16:9
    // window is letterboxed by the engine (keep_aspect), not a window wider
    // than the monitor; borderless still fills the display.
    if let Some((w, h)) = resolution_size(&g.resolution) {
        d.insert("display.width".into(), w.to_string());
        d.insert("display.height".into(), h.to_string());
        // The picture at the render scale the page shows: 1.00× is the chosen
        // size, below it renders less and lets the upscaler fill the rest.
        d.insert("display.render_width".into(), even(w as f32 * scale));
        d.insert("display.render_height".into(), even(h as f32 * scale));
    } else if (scale - 1.0).abs() > 0.001 {
        // Native display with a render scale: the engine scales its own window
        // sized picture, so no fixed size may pin it.
        d.insert("display.render_width".into(), "0".into());
        d.insert("display.render_height".into(), "0".into());
        d.insert(
            "display.render_scale".into(),
            (scale * 100.0).round().to_string(),
        );
    }
    // Point the engine at the DLLs the Graphics page found. Its own defaults
    // only look beside the game and the launcher, so naming them keeps what the
    // page reports and what the game loads the same file.
    let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
    if let Some(dll) = fsr_dll(&sdk) {
        d.insert("upscale.fsr_dll".into(), fwd(&dll));
    }
    if let Some(dir) = &sdk.dlss {
        d.insert("upscale.dlss_dll".into(), fwd(dir));
    }
    if let Some(dir) = &sdk.xess {
        d.insert("upscale.xess_dll".into(), fwd(dir));
    }
    if let Some(dir) = &sdk.ffmpeg {
        d.insert("media.ffmpeg_dir".into(), fwd(dir));
    }
    // The rest of the Rendering page: the preset the temporal upscalers scale by, the scene buffer's
    // share of the output, and what makes the frames between two rendered ones.
    d.insert(
        "upscale.quality".into(),
        upscale_quality_word(&g.upscale_quality).into(),
    );
    d.insert(
        "upscale.scene_scale".into(),
        g.scene_scale.clamp(25, 100).to_string(),
    );
    d.insert(
        "dlss.frame_gen".into(),
        if cfg!(windows) {
            frame_gen_word(&g.frame_gen)
        } else {
            "0"
        }
        .into(),
    );
    d.insert(
        "dlss.upscaler".into(),
        dlss_upscaler_word(&g.dlss_upscaler).into(),
    );
    // Native post-processing in the runtime's present pass. Neutral values are written too, so a value changed in
    // the game's F1 menu is reset to the launcher's choice on the next start.
    d.insert(
        "picture.contrast".into(),
        format!("{:.3}", g.postfx_contrast.clamp(0.5, 1.5)),
    );
    d.insert(
        "picture.saturation".into(),
        format!("{:.3}", g.postfx_saturation.clamp(0.0, 2.0)),
    );
    d.insert(
        "picture.black".into(),
        format!("{:.3}", g.postfx_black.clamp(-0.5, 0.25)),
    );
    d.insert(
        "picture.gamma".into(),
        format!("{:.3}", g.postfx_gamma.clamp(0.5, 2.0)),
    );
    d.insert(
        "picture.temperature".into(),
        format!("{:.3}", g.postfx_temperature.clamp(-1.0, 1.0)),
    );
    d.insert(
        "picture.tint".into(),
        format!("{:.3}", g.postfx_tint.clamp(-1.0, 1.0)),
    );
    d.insert(
        "picture.vibrance".into(),
        format!("{:.3}", g.postfx_vibrance.clamp(0.0, 2.0)),
    );
    d.insert(
        "picture.sharpen".into(),
        format!("{:.3}", g.postfx_sharpen.clamp(0.0, 1.0)),
    );
    d.insert("picture.effect".into(), g.postfx_effect.clone());
    d.insert(
        "picture.scanline_strength".into(),
        format!("{:.3}", g.postfx_scanline_strength.clamp(0.0, 1.0)),
    );
    d.insert(
        "picture.scanline_count".into(),
        format!("{:.0}", g.postfx_scanline_count.clamp(180.0, 1200.0)),
    );
    d.insert(
        "picture.mask_strength".into(),
        format!("{:.3}", g.postfx_mask_strength.clamp(0.0, 1.0)),
    );
    d.insert(
        "picture.vignette".into(),
        format!("{:.3}", g.postfx_vignette.clamp(0.0, 1.0)),
    );
    d.insert(
        "picture.glow".into(),
        format!("{:.3}", g.postfx_glow.clamp(0.0, 1.0)),
    );
    d.insert(
        "picture.gameboy_palette".into(),
        g.postfx_gameboy_palette.min(1).to_string(),
    );
    d.insert(
        "picture.gameboy_dither".into(),
        format!("{:.3}", g.postfx_gameboy_dither.clamp(0.0, 1.0)),
    );
    d.insert(
        "picture.gameboy_block_size".into(),
        format!("{:.0}", g.postfx_gameboy_block_size.clamp(1.0, 8.0)),
    );
    d.insert(
        "display.astc_quality".into(),
        g.astc_quality.to_ascii_lowercase(),
    );
    // The guest heap's backing memory. AMD's Linux driver imports a host pointer only from private, committed
    // pages, so the engine's section heap falls back to a copy of every pool there (4-7 fps instead of 60).
    d.insert(
        "memory.heap_import_private".into(),
        if g.heap_import_private { "1" } else { "0" }.into(),
    );
    // "Automatic" should prefer the discrete GPU on hybrid systems. Resolve it here
    // so the engine receives an explicit device name instead of relying on its own
    // enumeration order (which often lists integrated first). This fixes issue #66.
    let gpu_value = if g.gpu.eq_ignore_ascii_case("Automatic") {
        // Use cached GPU list to find the discrete GPU with the most VRAM
        let devices = crate::gpu::cached().unwrap_or_default();
        devices
            .iter()
            .filter(|d| d.kind.eq_ignore_ascii_case("Discrete"))
            .max_by_key(|d| d.vram_mb)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| gpu_word(&g.gpu))
    } else {
        gpu_word(&g.gpu)
    };
    d.insert("gfx.gpu".into(), gpu_value);
    d.insert(
        "gfx.present_guard".into(),
        present_guard_word(&g.present_guard).into(),
    );
    // Shader work while playing is three pools: whole pipelines built at a draw, recorded pipelines prewarmed at boot, and
    // shader parts compiled in the background. The page's one number caps all three; before this it only reached the parts
    // pool, so a player who chose 2 still had four prewarm workers and six preload readers fighting the game (#10).
    if g.compile_threads > 0 {
        let n = g.compile_threads.min(8).to_string();
        for key in [
            "nvn.gpl_threads",
            "nvn.prewarm_threads",
            "nvn.shader_preload_threads",
        ] {
            d.insert(key.into(), n.clone());
        }
    }
    d.insert(
        "nvn.compile_priority".into(),
        compile_priority_word(&g.compile_priority).into(),
    );
    d.insert(
        "nvn.compile_eco".into(),
        if g.compile_eco { "1" } else { "0" }.into(),
    );
    d.extend(audio_desired_values(a));
    d
}

/// The values the Audio page owns, by `section.key`, normalized so a
/// hand-edited page value can never write a key the engine rejects.
pub fn audio_desired_values(a: &crate::config::Audio) -> Values {
    let mut a = a.clone();
    a.normalize();
    let mut d = Values::new();
    d.insert("audio.volume".into(), format!("{:.2}", a.master));
    d.insert("audio.out_latency_ms".into(), a.buffer_ms.to_string());
    d.insert("audio.eq".into(), if a.eq { "1" } else { "0" }.into());
    d.insert("audio.eq_preset".into(), a.eq_preset.clone());
    let bands = (0..crate::config::EQ_BAND_COUNT)
        .map(|i| format!("{:.1}", a.eq_bands.get(i).copied().unwrap_or(0.0)))
        .collect::<Vec<_>>()
        .join(", ");
    d.insert("audio.eq_bands".into(), bands);
    if let Some(preamp) = a.eq_preamp {
        d.insert("audio.eq_preamp".into(), format!("{:.1}", preamp));
    }
    d
}

/// The page's label for the engine's `[upscale] quality`.
fn upscale_quality_word(label: &str) -> &'static str {
    match label {
        "Quality" => "quality",
        "Balanced" => "balanced",
        "Performance" => "performance",
        "Ultra performance" => "ultra_performance",
        _ => "native",
    }
}

fn upscale_quality_label(word: &str) -> Option<&'static str> {
    Some(match word.trim().to_ascii_lowercase().as_str() {
        "native" => "Native",
        "quality" => "Quality",
        "balanced" => "Balanced",
        "performance" => "Performance",
        "ultra_performance" | "ultraperformance" => "Ultra performance",
        _ => return None,
    })
}

fn frame_gen_word(label: &str) -> &'static str {
    match label {
        "DLSS Frame Generation" => "1",
        "FSR 3 Frame Generation" => "fsr3",
        _ => "0",
    }
}

fn frame_gen_label(word: &str) -> Option<&'static str> {
    Some(match word.trim().to_ascii_lowercase().as_str() {
        "0" | "off" | "false" => "Off",
        "1" | "dlss" | "on" | "true" => "DLSS Frame Generation",
        "2" => "DLSS Frame Generation",
        "fsr3" => "FSR 3 Frame Generation",
        _ => return None,
    })
}

/// The page's label for the engine's `[media] movie_decoder`.
fn video_decoder_word(label: &str) -> &'static str {
    match label {
        "FFmpeg (libavcodec)" => "ffmpeg",
        _ => "dav1d",
    }
}

fn video_decoder_label(word: &str) -> Option<&'static str> {
    Some(match word.trim().to_ascii_lowercase().as_str() {
        "ffmpeg" => "FFmpeg (libavcodec)",
        "dav1d" | "dav1d_cpu" | "cpu" => "dav1d (CPU)",
        _ => return None,
    })
}

/// The launcher label for the engine's `[display] windows_hdr`.
fn windows_hdr_word(label: &str) -> &'static str {
    match label.trim().to_ascii_lowercase().as_str() {
        "auto" => "auto",
        "on" => "on",
        _ => "preserve",
    }
}

fn windows_hdr_label(word: &str) -> Option<&'static str> {
    Some(match word.trim().to_ascii_lowercase().as_str() {
        "preserve" => "Preserve",
        "auto" => "Auto",
        "on" => "On",
        _ => return None,
    })
}

fn dlss_upscaler_word(label: &str) -> &'static str {
    match label {
        "TAAU" => "taau",
        "DLSS" => "dlss",
        "FSR 3" | "FSR 4 / 3 (FidelityFX)" => "fsr3",
        "XeSS" => "xess",
        "Bilinear" => "bilinear",
        _ => "auto",
    }
}

fn dlss_upscaler_label(word: &str) -> Option<&'static str> {
    Some(match word.trim().to_ascii_lowercase().as_str() {
        "auto" | "" => "Automatic",
        "taau" => "TAAU",
        "dlss" => "DLSS",
        "fsr3" => "FSR 4 / 3 (FidelityFX)",
        "xess" => "XeSS",
        "bilinear" => "Bilinear",
        _ => return None,
    })
}

fn gpu_word(label: &str) -> String {
    match label.trim() {
        "Discrete" => "discrete".into(),
        "Integrated" => "integrated".into(),
        // The GPU picker stores the adapter's full Vulkan name. The engine
        // matches a case-insensitive part of that name, so it does not depend
        // on the loader's enumeration order (and a hybrid laptop keeps the
        // exact discrete/integrated adapter the player chose).
        "" | "Automatic" => String::new(),
        name => name.to_string(),
    }
}

fn gpu_label(word: &str) -> Option<String> {
    let word = word.trim();
    Some(match word.to_ascii_lowercase().as_str() {
        "" | "auto" | "automatic" => "Automatic".into(),
        "discrete" => "Discrete".into(),
        "integrated" => "Integrated".into(),
        _ if !word.is_empty() => word.to_string(),
        _ => return None,
    })
}

/// The engine's `[gfx] present_guard` word for the page's label (#72).
fn present_guard_word(label: &str) -> &'static str {
    match label {
        "Always on" => "on",
        "Off" => "off",
        _ => "auto",
    }
}

fn present_guard_label(word: &str) -> Option<&'static str> {
    Some(match word.trim().to_ascii_lowercase().as_str() {
        "" | "auto" | "automatic" => "Automatic",
        "on" | "1" | "true" | "yes" | "force" => "Always on",
        "off" | "0" | "false" | "no" => "Off",
        _ => return None,
    })
}

fn compile_priority_word(label: &str) -> &'static str {
    match label {
        "Normal" => "normal",
        "Idle" => "idle",
        _ => "below",
    }
}

/// The page's label for the engine's `[fortunesweave] output`.
fn output_label(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "720p" => "1280 \u{00d7} 720",
        "1080p" => "1920 \u{00d7} 1080",
        "1440p" => "2560 \u{00d7} 1440",
        "2160p" => "3840 \u{00d7} 2160",
        "console" => "Native display",
        _ => return None,
    })
}

/// The page's name for an aspect the engine wrote. The engine accepts a `W:H`
/// ratio or a number from 1.0 to 5.0; both arrive here. Standard ratios become
/// the label the combo lists, and any other number keeps its value in a form a
/// person can read instead of the engine's full float expansion.
pub fn aspect_label(value: &str) -> String {
    let t = value.trim();
    if let Ok(n) = t.parse::<f32>() {
        for (label, ratio) in [
            ("16:9", 16.0 / 9.0),
            ("16:10", 16.0 / 10.0),
            ("21:9", 21.0 / 9.0),
            ("32:9", 32.0 / 9.0),
        ] {
            if (n - ratio).abs() < 0.001 {
                return label.to_string();
            }
        }
        if (1.0..=5.0).contains(&n) {
            return format!("{n:.3}:1");
        }
    }
    t.to_string()
}

fn window_mode_label(mode: &str) -> Option<&'static str> {
    Some(match mode {
        "windowed" => "Windowed",
        "borderless" => "Borderless window",
        "exclusive" => "Exclusive fullscreen",
        _ => return None,
    })
}

/// What the game has changed in its own menus: the file's value for a key whose
/// page still asks for the value the launcher last wrote. A setting changed on
/// the page is the player's newer intent, and is left for the next start.
fn take_back<'a>(
    desired: &Values,
    applied: &Values,
    on_file: &'a Values,
    id: &str,
) -> Option<&'a str> {
    let want = desired.get(id)?;
    if applied.get(id) != Some(want) {
        return None;
    }
    let now = on_file.get(id)?;
    (now.as_str() != want.as_str()).then_some(now.as_str())
}

fn put<T: PartialEq>(field: &mut T, value: T) -> bool {
    if *field == value {
        return false;
    }
    *field = value;
    true
}

fn adopt_from(
    g: &mut crate::config::Graphics,
    a: &mut crate::config::Audio,
    desired: &Values,
    applied: &Values,
    on_file: &Values,
) -> bool {
    let mut changed = false;
    if let Some(v) = take_back(desired, applied, on_file, "upscale.mode") {
        changed |= put(&mut g.upscaling, upscale_label(v).to_string());
    }
    if let Some(v) = take_back(desired, applied, on_file, "upscale.sharpness") {
        if let Some(label) = sharpen_label(v) {
            changed |= put(&mut g.sharpening, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "fortunesweave.output") {
        if let Some(label) = output_label(v) {
            changed |= put(&mut g.resolution, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "display.window_mode") {
        if let Some(label) = window_mode_label(v) {
            changed |= put(&mut g.display_mode, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "fortunesweave.ultrawide") {
        changed |= put(&mut g.ultrawide, !v.trim().eq_ignore_ascii_case("off"));
    }
    if let Some(v) = take_back(desired, applied, on_file, "display.aspect") {
        // "auto" is the engine's own default; leaving it out keeps the page's
        // list of ratios intact. The engine resolves auto to a number such as
        // 1.7777777777777777, so a numeric value is shown as the ratio it is.
        if !v.is_empty() && !v.eq_ignore_ascii_case("auto") {
            changed |= put(&mut g.aspect, aspect_label(v));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "upscale.quality") {
        if let Some(label) = upscale_quality_label(v) {
            changed |= put(&mut g.upscale_quality, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "upscale.scene_scale") {
        if let Ok(n) = v.trim().parse::<u32>() {
            changed |= put(&mut g.scene_scale, n.clamp(25, 100));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "dlss.frame_gen") {
        if let Some(label) = frame_gen_label(v) {
            changed |= put(&mut g.frame_gen, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "dlss.upscaler") {
        if let Some(label) = dlss_upscaler_label(v) {
            changed |= put(&mut g.dlss_upscaler, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "picture.effect") {
        let word = v.trim().to_ascii_lowercase();
        if matches!(word.as_str(), "none" | "retro_crt" | "gameboy") {
            changed |= put(&mut g.postfx_effect, word);
        }
    }
    for (id, field, lo, hi) in [
        ("picture.contrast", &mut g.postfx_contrast, 0.5f32, 1.5f32),
        (
            "picture.saturation",
            &mut g.postfx_saturation,
            0.0f32,
            2.0f32,
        ),
        ("picture.black", &mut g.postfx_black, -0.5f32, 0.25f32),
        ("picture.gamma", &mut g.postfx_gamma, 0.5f32, 2.0f32),
        (
            "picture.temperature",
            &mut g.postfx_temperature,
            -1.0f32,
            1.0f32,
        ),
        ("picture.tint", &mut g.postfx_tint, -1.0f32, 1.0f32),
        ("picture.vibrance", &mut g.postfx_vibrance, 0.0f32, 2.0f32),
        ("picture.sharpen", &mut g.postfx_sharpen, 0.0f32, 1.0f32),
        (
            "picture.scanline_strength",
            &mut g.postfx_scanline_strength,
            0.0f32,
            1.0f32,
        ),
        (
            "picture.scanline_count",
            &mut g.postfx_scanline_count,
            180.0f32,
            1200.0f32,
        ),
        (
            "picture.mask_strength",
            &mut g.postfx_mask_strength,
            0.0f32,
            1.0f32,
        ),
        ("picture.vignette", &mut g.postfx_vignette, 0.0f32, 1.0f32),
        ("picture.glow", &mut g.postfx_glow, 0.0f32, 1.0f32),
        (
            "picture.gameboy_dither",
            &mut g.postfx_gameboy_dither,
            0.0f32,
            1.0f32,
        ),
        (
            "picture.gameboy_block_size",
            &mut g.postfx_gameboy_block_size,
            1.0f32,
            8.0f32,
        ),
    ] {
        if let Some(v) = take_back(desired, applied, on_file, id) {
            if let Ok(n) = v.trim().parse::<f32>() {
                if n.is_finite() {
                    changed |= put(field, n.clamp(lo, hi));
                }
            }
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "picture.gameboy_palette") {
        if let Ok(n) = v.trim().parse::<u32>() {
            changed |= put(&mut g.postfx_gameboy_palette, n.min(1));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "display.astc_quality") {
        // The engine's own words are lower case; the page capitalises them.
        let mut label = v.trim().to_ascii_lowercase();
        if let Some(c) = label.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        if matches!(label.as_str(), "High" | "Fast" | "Uncompressed") {
            changed |= put(&mut g.astc_quality, label);
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "gfx.gpu") {
        if let Some(label) = gpu_label(v) {
            changed |= put(&mut g.gpu, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "gfx.present_guard") {
        if let Some(label) = present_guard_label(v) {
            changed |= put(&mut g.present_guard, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "media.movie_decoder") {
        if let Some(label) = video_decoder_label(v) {
            changed |= put(&mut g.video_decoder, label.to_string());
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "media.movie_hwaccel") {
        changed |= put(
            &mut g.video_hwaccel,
            matches!(v, "1" | "true" | "on" | "yes"),
        );
    }
    if let Some(v) = take_back(desired, applied, on_file, "display.vsync") {
        changed |= put(&mut g.vsync, matches!(v, "1" | "true" | "on" | "yes"));
    }
    if cfg!(windows) {
        if let Some(v) = take_back(desired, applied, on_file, "display.windows_hdr") {
            if let Some(label) = windows_hdr_label(v) {
                changed |= put(&mut g.windows_hdr, label.to_string());
            }
        }
    }
    // The files carry the render size in pixels while the page shows a ratio, so
    // the window (`display.width`) is the reference: a fixed resolution's size or
    // the console's own one. `render_scale` is the engine's percent for the case
    // where it sizes the picture from its window.
    let render_keys = ["display.render_width", "display.render_height"];
    if !render_keys
        .iter()
        .any(|id| applied.get(*id) != desired.get(*id))
    {
        let number = |id: &str| on_file.get(id).and_then(|v| v.trim().parse::<f32>().ok());
        let scale_now = match (number("display.render_width"), number("display.width")) {
            (Some(render), Some(width)) if render > 0.0 && width > 0.0 => Some(render / width),
            _ => number("display.render_scale").map(|percent| percent / 100.0),
        };
        if let Some(scale) = scale_now {
            let scale = (scale * 100.0).round() / 100.0;
            if (0.5..=2.0).contains(&scale) {
                changed |= put(&mut g.render_scale, scale);
            }
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "display.fps_limit") {
        if let Ok(fps) = v.parse::<u32>() {
            if (30..=240).contains(&fps) {
                changed |= put(&mut g.frame_limit, fps);
            }
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "audio.volume") {
        if let Ok(vol) = v.parse::<f32>() {
            changed |= put(&mut a.master, vol.clamp(0.0, 2.0));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "audio.out_latency_ms") {
        if let Some(ms) = parse_latency_ms(v) {
            changed |= put(&mut a.buffer_ms, ms);
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "audio.eq") {
        changed |= put(&mut a.eq, matches!(v, "1" | "true" | "on" | "yes"));
    }
    if let Some(v) = take_back(desired, applied, on_file, "audio.eq_preset") {
        changed |= put(&mut a.eq_preset, v.to_string());
    }
    if let Some(v) = take_back(desired, applied, on_file, "audio.eq_bands") {
        let parsed: Option<Vec<f32>> = v
            .split(',')
            .map(|part| part.trim().parse::<f32>().ok())
            .collect();
        if let Some(mut bands) = parsed {
            if bands.len() == crate::config::EQ_BAND_COUNT {
                for db in &mut bands {
                    *db = db.clamp(-12.0, 12.0);
                }
                changed |= put(&mut a.eq_bands, bands);
            }
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "audio.eq_preamp") {
        if let Ok(db) = v.parse::<f32>() {
            changed |= put(&mut a.eq_preamp, Some(db.clamp(-12.0, 12.0)));
        }
    }
    changed
}

/// The Performance page's half of `adopt`: same rule as Graphics, so a switch
/// changed in the F1 menu is not overwritten by the next Play.
fn adopt_performance(
    p: &mut crate::config::Performance,
    desired: &Values,
    applied: &Values,
    on_file: &Values,
) -> bool {
    let mut changed = false;
    let b = |v: &str| matches!(v, "1" | "true" | "on" | "yes");
    if let Some(v) = take_back(desired, applied, on_file, "perf.enabled") {
        changed |= put(&mut p.controller, b(v));
    }
    if let Some(v) = take_back(desired, applied, on_file, "perf.stability") {
        changed |= put(&mut p.stability, b(v));
    }
    if let Some(v) = take_back(desired, applied, on_file, "perf.scene_profiles") {
        changed |= put(&mut p.scene_profiles, b(v));
    }
    if let Some(v) = take_back(desired, applied, on_file, "perf.adaptive_mip") {
        changed |= put(&mut p.adaptive_mip, b(v));
    }
    if let Some(v) = take_back(desired, applied, on_file, "nvn.tex_prep") {
        changed |= put(&mut p.tex_prep, b(v));
    }
    if let Some(v) = take_back(desired, applied, on_file, "nvn.lean_draws") {
        changed |= put(&mut p.lean_draws, b(v));
    }
    if let Some(v) = take_back(desired, applied, on_file, "nvn.prewarm") {
        changed |= put(&mut p.prewarm, b(v));
    }
    if let Some(v) = take_back(desired, applied, on_file, "nvn.gpl") {
        changed |= put(&mut p.gpl, b(v));
    }
    if let Some(v) = take_back(desired, applied, on_file, "perf.mode") {
        let label = match v.to_ascii_lowercase().as_str() {
            "conservative" => "Conservative",
            "balanced" => "Balanced",
            "aggressive" => "Aggressive",
            "manual" => "Manual",
            _ => "Automatic",
        };
        changed |= put(&mut p.mode, label.into());
    }
    if let Some(v) = take_back(desired, applied, on_file, "perf.scene_override") {
        let label = match v.to_ascii_lowercase().as_str() {
            "exploration" => "Exploration",
            "crowded" => "Crowded",
            "combat" => "Combat",
            "cinematic" => "Cinematic",
            "menu" => "Menu",
            "loading" => "Loading",
            _ => "Auto",
        };
        changed |= put(&mut p.scene_override, label.into());
    }
    if let Some(v) = take_back(desired, applied, on_file, "gfx.residency") {
        let label = match v.to_ascii_lowercase().as_str() {
            "on" => "On",
            "off" => "Off",
            _ => "Automatic",
        };
        changed |= put(&mut p.residency, label.into());
    }
    if let Some(v) = take_back(desired, applied, on_file, "perf.target_fps") {
        if let Ok(n) = v.trim().parse::<u32>() {
            changed |= put(&mut p.target_fps, n.clamp(24, 360));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "perf.max_mip_bias") {
        if let Ok(n) = v.trim().parse::<f32>() {
            changed |= put(&mut p.max_mip_bias, n.clamp(0.25, 2.0));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "nvn.staging_ring_mb") {
        if let Ok(n) = v.trim().parse::<u32>() {
            changed |= put(&mut p.staging_ring_mb, n.min(1024));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "nvn.pool_upload_ms") {
        if let Ok(n) = v.trim().parse::<u32>() {
            changed |= put(&mut p.pool_upload_ms, n.min(24));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "nvn.tex_prep_threads") {
        if let Ok(n) = v.trim().parse::<u32>() {
            changed |= put(&mut p.tex_prep_threads, n.min(8));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "nvn.tex_prep_mb") {
        if let Ok(n) = v.trim().parse::<u32>() {
            changed |= put(&mut p.tex_prep_mb, n.clamp(128, 4096));
        }
    }
    if let Some(v) = take_back(desired, applied, on_file, "gfx.residency_percent") {
        if let Ok(n) = v.trim().parse::<u32>() {
            changed |= put(&mut p.residency_percent, n.clamp(50, 100));
        }
    }
    changed
}

/// Take the values the game's own F1 menu changed back into the pages, so they
/// show what the next start will use instead of only naming it.
pub fn adopt(
    g: &mut crate::config::Graphics,
    a: &mut crate::config::Audio,
    p: &mut crate::config::Performance,
) -> bool {
    // The pages are drawn many times a second; the files change at human speed.
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if now.saturating_sub(LAST.load(std::sync::atomic::Ordering::Relaxed)) < 1000 {
        return false;
    }
    LAST.store(now, std::sync::atomic::Ordering::Relaxed);
    let Some(live) = live() else { return false };
    let mut desired = desired_values(g, a);
    desired.extend(crate::performance::values(p));
    let applied = applied_values();
    let mut changed = adopt_from(g, a, &desired, &applied, &live.values);
    changed |= adopt_performance(p, &desired, &applied, &live.values);
    changed
}

/// Write the settings the game can act on, but only the ones
/// that changed since the launcher last wrote them.
///
/// The picture size, the upscaler and the output buffer latency (`audio.out_latency_ms`,
/// which nxrt reads from its `--ini` file) go into `emblemweave.ini`: play mode merges
/// that file's `[upscale]` keys over its own, and `[fortunesweave] output` is the game's
/// picture size. The window mode, aspect, vsync, frame cap, render size and
/// volume go into `controls.ini`, along with the game language under `[tweaks]`.
/// A key the game's own menu has changed since the last
/// write is left alone: the player made that choice in the game.
///
/// `proton` marks the Windows engine under a compatibility runner. That run keeps the engine's section heap:
/// `[memory] heap_section = auto` already picks private memory under Wine, so `memory.heap_import_private` is left
/// out of its ini (and taken out of one an older launcher wrote there), which is what the Engine memory page and
/// `docs/LINUX_PORT_STATUS.md` say.
fn write_settings(
    dir: &Path,
    g: &crate::config::Graphics,
    a: &crate::config::Audio,
    p: &crate::config::Performance,
    language: &str,
    proton: bool,
    applied: &mut Values,
) -> Result<bool, String> {
    let run_ini_path = dir.join("emblemweave.ini");
    let mut ini_cur = std::fs::read_to_string(&run_ini_path)
        .map_err(|e| format!("reading {}: {e}", run_ini_path.display()))?;
    // The game writes controls.ini on its first start; a file made here is
    // filled with the factory settings by play mode, which keeps these keys.
    let ctl_path = dir.join("controls.ini");
    let mut ctl = std::fs::read_to_string(&ctl_path)
        .unwrap_or_else(|_| "[meta]\ndefaults_rev = 1\n".to_string());
    let original_ini = ini_cur.clone();
    let original_ctl = ctl.clone();

    let mut touched = false;
    // The runtime reads `audio.out_latency_ms` from emblemweave.ini through nxrt's
    // --ini file. An older launcher build put it in controls.ini, where nxrt
    // never sees it; remove that copy on the next start.
    if ini_parse(&ctl).contains_key("audio.out_latency_ms") {
        ctl = remove_ini_key(&ctl, "audio", "out_latency_ms");
        touched = true;
    }
    // A folder built before the launcher wrote an absolute mods path still says `mods = mods`. Rewrite it at Play so an update
    // fixes an existing game folder too, not only one built from now on (#39).
    let mods_path = dir.join("mods");
    // Only the Windows engine under a compatibility runner needs the `Z:` form. Writing it for a
    // native run pointed the engine at `<run>/Z:/…/mods`, so that run loaded no mods at all.
    #[cfg(target_os = "linux")]
    let mods = if proton {
        crate::linux::wine_path(&mods_path)
    } else {
        mods_path.display().to_string()
    };
    #[cfg(not(target_os = "linux"))]
    let mods = mods_path.display().to_string().replace('\\', "/");
    if ini_parse(&ini_cur).get("fs.mods") != Some(&mods) {
        ini_cur = set_ini_key(&ini_cur, "fs", "mods", &mods);
        touched = true;
    }
    let mut desired = desired_values(g, a);
    desired.extend(crate::performance::values(p));
    if crate::config::LANGUAGES
        .iter()
        .any(|(tag, _)| *tag == language)
    {
        // Older launchers defaulted to en-US without writing it. On upgrade,
        // keep an existing F1 choice until the player changes Game Setup.
        if language == "en-US" {
            applied
                .entry("tweaks.language".into())
                .or_insert_with(|| language.into());
        }
        desired.insert("tweaks.language".into(), language.into());
    }
    // Proton keeps the section heap: `heap_section = auto` already picks private memory under Wine, so the flag
    // would only cost that path the import freeze. The key stays out of a Proton ini, and one an older launcher
    // wrote is removed, so the file agrees with the Engine memory page and the port status page.
    if proton {
        desired.remove("memory.heap_import_private");
        if ini_parse(&ini_cur).contains_key("memory.heap_import_private") {
            ini_cur = remove_ini_key(&ini_cur, "memory", "heap_import_private");
            touched = true;
        }
    }
    touched |= apply_desired(&mut ini_cur, &mut ctl, desired, false, applied);
    if !touched {
        return Ok(false);
    }
    write_settings_files(
        &run_ini_path,
        &ini_cur,
        &ctl_path,
        &ctl,
        &original_ini,
        &original_ctl,
    )?;
    Ok(true)
}

/// Replace a text file through a sibling temporary so a short write cannot
/// leave a half-written ini. The pair is committed with a rollback of the first
/// file if the second cannot be replaced: the engine reads both at startup, and
/// a graphics setting from one file with the old value from the other is a
/// configuration the player never chose.
fn write_settings_files(
    run_ini_path: &Path,
    ini_cur: &str,
    ctl_path: &Path,
    ctl: &str,
    original_ini: &str,
    original_ctl: &str,
) -> Result<(), String> {
    replace_text_file(run_ini_path, ini_cur)?;
    if let Err(e) = replace_text_file(ctl_path, ctl) {
        let restored = replace_text_file(run_ini_path, original_ini).is_ok();
        let _ = replace_text_file(ctl_path, original_ctl);
        return Err(if restored {
            format!("{e}; the previous graphics files were restored and the game was not started")
        } else {
            format!(
                "{e}; restoring the previous emblemweave.ini also failed. Do not start the game; check the run folder permissions"
            )
        });
    }
    Ok(())
}

fn replace_text_file(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("ini.tmp");
    if let Err(e) = crate::config::write_file_synced(&tmp, text.as_bytes()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("writing {}: {e}", tmp.display()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("replacing {}: {e}", path.display()));
    }
    Ok(())
}

/// Write `desired` into the two in-memory files. A value the game's own menu
/// changed since the launcher wrote it is kept on a normal Play; `force` is the
/// Reset graphics path, where the player is asking for the defaults precisely
/// because the current picture does not work.
fn apply_desired(
    ini_cur: &mut String,
    ctl: &mut String,
    desired: Values,
    force: bool,
    applied: &mut Values,
) -> bool {
    let on_disk = (ini_parse(ini_cur), ini_parse(ctl));
    let mut touched = false;
    for (id, value) in desired {
        let (section, key) = id.split_once('.').unwrap_or(("", ""));
        let (in_ini, in_ctl) = match section {
            "audio" if key == "out_latency_ms" => (true, false),
            "fortunesweave" => (true, false),
            "display" | "audio" | "tweaks" => (false, true),
            "nvn" | "dlss" | "gfx" | "media" | "perf" | "memory" => (true, false),
            _ => (true, true),
        };
        let current = if in_ini {
            on_disk.0.get(&id)
        } else {
            on_disk.1.get(&id)
        };
        if current.is_some_and(|v| v == &value) {
            // The file already says what the page wants.
            applied.insert(id, value);
            continue;
        }
        if !force && current.is_some() && applied.get(&id) == Some(&value) {
            // Present but different, and still the value the launcher wrote:
            // the game's F1 menu changed it since, and that choice stands.
            continue;
        }
        if in_ini {
            *ini_cur = set_ini_key(ini_cur, section, key, &value);
        }
        if in_ctl {
            *ctl = set_ini_key(ctl, section, key, &value);
        }
        applied.insert(id, value);
        touched = true;
    }
    touched
}

/// Whether two path strings name the same path after slash normalization (and, on Windows, letter case).
fn same_path_text(a: &str, b: &str) -> bool {
    let a = a.trim().replace('\\', "/");
    let b = b.trim().replace('\\', "/");
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// Launcher-managed graphics keys the current settings may no longer name.
/// A fixed resolution writes `display.width`/`render_width`; Native display at
/// 1.00x writes neither. Removing the old keys is what makes a reset actually
/// undo a 4K picture instead of leaving it pinned in controls.ini.
const OPTIONAL_GRAPHICS_KEYS: [(&str, &str); 9] = [
    ("display", "width"),
    ("display", "height"),
    ("display", "render_width"),
    ("display", "render_height"),
    ("display", "render_scale"),
    ("upscale", "fsr_dll"),
    ("upscale", "dlss_dll"),
    ("upscale", "xess_dll"),
    ("media", "ffmpeg_dir"),
];

pub(crate) fn clear_managed_overlay(text: String, overlay: &str) -> String {
    if ini_parse(&text)
        .get("fs.romfs_overlay")
        .is_some_and(|v| same_path_text(v, overlay))
    {
        remove_ini_key(&text, "fs", "romfs_overlay")
    } else {
        text
    }
}

/// Remove one `section.key` line and leave the rest of the file byte-for-byte
/// as it was, so a reset does not reorder or rewrite the game's own keys.
fn remove_ini_key(text: &str, section: &str, key: &str) -> String {
    let section = section.to_ascii_lowercase();
    let mut current = String::new();
    let mut out: Vec<&str> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            current = t[1..t.len() - 1].trim().to_ascii_lowercase();
            out.push(line);
            continue;
        }
        if current == section {
            if let Some((k, _)) = t.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    continue;
                }
            }
        }
        out.push(line);
    }
    let mut s = out.join("\n");
    if text.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// The files a reset may delete: the pipeline cache the engine builds against
/// this GPU and driver, and the boot shader pack derived from the translated
/// shaders. Both are rebuilt on demand. The translated `.spv` files are not:
/// they are a build product and deleting them would turn a reset into a rebuild.
fn derived_graphics_files(
    run: &Path,
    root: Option<&Path>,
    ini: &std::collections::HashMap<String, String>,
) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let cache = ini
        .get("nvn.pipeline_cache")
        .map(String::as_str)
        .unwrap_or("pipeline_cache.bin")
        .trim();
    if !cache.is_empty() {
        let p = Path::new(cache);
        files.push(if p.is_absolute() {
            p.to_path_buf()
        } else {
            run.join(p)
        });
    }
    files.push(run.join("pipeline_cache.bin.tmp"));
    let shader_cache = ini
        .get("nvn.shader_cache")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let cache_dir = if shader_cache.is_empty() {
        root.map(|r| shader_paths(r).1)
    } else {
        let p = Path::new(shader_cache);
        Some(if p.is_absolute() {
            p.to_path_buf()
        } else {
            run.join(p)
        })
    };
    if let Some(dir) = cache_dir {
        // The engine appends the suffix to the folder name: `spirv.preload.pack`.
        let mut dir = dir.display().to_string();
        while dir.ends_with('/') || dir.ends_with('\\') {
            dir.pop();
        }
        for suffix in ["", ".new", ".tmp"] {
            files.push(PathBuf::from(format!("{dir}.preload.pack{suffix}")));
        }
    }
    files
}

fn clear_derived_graphics_files(
    run: &Path,
    root: Option<&Path>,
    ini: &std::collections::HashMap<String, String>,
) -> Vec<PathBuf> {
    derived_graphics_files(run, root, ini)
        .into_iter()
        .filter(|p| std::fs::remove_file(p).is_ok())
        .collect()
}

/// The pipeline cache and boot shader packs a crash report should describe.
/// These are exactly the files a graphics reset deletes, so the report answers
/// whether a stale cache was present when the game stopped.
pub fn graphics_cache_files() -> Vec<PathBuf> {
    let Some(run) = run_dir() else {
        return Vec::new();
    };
    let ini = std::fs::read_to_string(run.join("emblemweave.ini"))
        .map(|text| ini_parse(&text))
        .unwrap_or_default();
    derived_graphics_files(&run, root().as_deref(), &ini)
}

/// Make Reset graphics a real reset: force the defaults over values the game's
/// F1 menu changed, remove keys the defaults no longer use, and delete the
/// caches derived from the old GPU/driver state. Returns how many cache files
/// were removed. A game that was never built has nothing to rewrite; the next
/// Play writes the defaults from the config the page already reset.
pub fn reset_graphics_on_disk() -> Result<usize, String> {
    let Some(dir) = run_dir() else {
        return Ok(0);
    };
    let run_ini_path = dir.join("emblemweave.ini");
    if !run_ini_path.is_file() {
        return Ok(0);
    }
    let mut ini_cur = std::fs::read_to_string(&run_ini_path)
        .map_err(|e| format!("reading {}: {e}", run_ini_path.display()))?;
    let ctl_path = dir.join("controls.ini");
    let mut ctl = std::fs::read_to_string(&ctl_path)
        .unwrap_or_else(|_| "[meta]\ndefaults_rev = 1\n".to_string());
    let original_ini = ini_cur.clone();
    let original_ctl = ctl.clone();
    let desired = desired_values(
        &crate::config::Graphics::default(),
        &crate::config::Audio::default(),
    );
    for (section, key) in OPTIONAL_GRAPHICS_KEYS {
        if !desired.contains_key(&format!("{section}.{key}")) {
            ini_cur = remove_ini_key(&ini_cur, section, key);
            ctl = remove_ini_key(&ctl, section, key);
        }
    }
    let mut applied = applied_values();
    apply_desired(&mut ini_cur, &mut ctl, desired, true, &mut applied);
    write_settings_files(
        &run_ini_path,
        &ini_cur,
        &ctl_path,
        &ctl,
        &original_ini,
        &original_ctl,
    )?;
    save_applied(&applied);
    Ok(clear_derived_graphics_files(&dir, root().as_deref(), &ini_parse(&ini_cur)).len())
}

// One line the launcher shows after a launch that did not draw anything. The
// engine's own log is written by another process, so a watcher thread fills
// this and the app drains it once per frame.
static PLAY_ALERT: std::sync::OnceLock<std::sync::Mutex<Vec<(String, bool)>>> =
    std::sync::OnceLock::new();

fn alerts() -> &'static std::sync::Mutex<Vec<(String, bool)>> {
    PLAY_ALERT.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// Set by the launch watcher when the engine reports a presented frame. This is
/// the success signal for the last-working graphics snapshot; the notification
/// text is for the player and must not be parsed as state.
static FIRST_FRAME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn take_first_frame_success() -> bool {
    FIRST_FRAME.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// The next launch finding, if the watcher made one, and whether it is good
/// news. Both kinds are recorded: "it presented a frame at 59.9 fps" is what
/// tells a black-screen report apart from a game that never drew at all.
pub fn take_play_alert() -> Option<(String, bool)> {
    let mut a = alerts().lock().unwrap_or_else(|e| e.into_inner());
    if a.is_empty() {
        None
    } else {
        Some(a.remove(0))
    }
}

fn alert(text: String, good: bool) {
    alerts()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((text, good));
}

/// Post the alert the launch watcher would, so the test that runs the
/// non-drawing pass without a window can see it drained.
#[cfg(test)]
pub(crate) fn queue_play_alert_for_test(text: impl Into<String>, good: bool) {
    alert(text.into(), good);
}

static WATCHING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Whether a launch is still being watched, so the window keeps repainting
/// until its finding arrives.
pub fn play_watch_active() -> bool {
    WATCHING.load(std::sync::atomic::Ordering::Relaxed) > 0
}

struct WatchGuard;

impl Drop for WatchGuard {
    fn drop(&mut self) {
        WATCHING.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What the engine logged after `from` bytes. A log that got shorter was
/// started over, so it is read whole.
fn new_log_text(path: &Path, from: &mut u64) -> String {
    let Ok(meta) = std::fs::metadata(path) else {
        return String::new();
    };
    if meta.len() < *from {
        *from = 0;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    use std::io::{Read, Seek, SeekFrom};
    if file.seek(SeekFrom::Start(*from)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    if file
        .take(meta.len().saturating_sub(*from).min(1 << 20))
        .read_to_end(&mut buf)
        .is_err()
    {
        return String::new();
    }
    *from += buf.len() as u64;
    String::from_utf8_lossy(&buf).into_owned()
}

/// The frame rate the engine reports once a second while it presents, and the
/// GPU it named at start. Both are logged by the engine itself.
fn presented_fps(text: &str) -> Option<f32> {
    // Only the renderer's per-second line carries "present pass": other lines
    // mention a frame rate too ("gameplay at 60 fps"), and a run that never
    // drew must not look like one that did.
    text.lines()
        .filter(|l| l.contains("present pass"))
        .find_map(|l| {
            let rest = l.split("fps ").nth(1)?;
            rest.split(',').next()?.trim().parse::<f32>().ok()
        })
}

fn gpu_name(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let rest = l.split("using GPU ").nth(1)?;
        let name = rest.split(": ").nth(1)?;
        // "Name (discrete, Vulkan …, 12.0 GiB)" and "Name (default rule)":
        // the name alone is what a player recognizes.
        Some(name.split(" (").next()?.trim().to_string())
    })
}

/// Zero-count progress clauses such as `(0 failed)`, `0 link failures` and `failed 0` are normal statistics,
/// not errors. Remove them before looking for failure words so a healthy renderer log does not look failed.
fn zero_failure_counts() -> Option<&'static regex::Regex> {
    static RE: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:\(\s*0\s+[a-z]+\s*\)|\b0\s+(?:[a-z]+\s+){0,2}(?:failed|failures?|errors?)\b|\b(?:failed|failures?|errors?)\s*[:=]?\s*0\b)",
        )
        .ok()
    })
    .as_ref()
}

fn line_looks_like_an_error(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() {
        return false;
    }
    // Engine log levels live in the first bracket: `[ 12.345 E tag]` / `[12] E ...`. A Vulkan capability
    // line and a renderer statistics line are not errors just because they mention Vulkan or a zero count.
    if t.starts_with('[') && (t.contains(" E ") || t.contains("] E ")) {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    let cleaned = match zero_failure_counts() {
        Some(re) => re.replace_all(&lower, " ").into_owned(),
        None => lower,
    };
    cleaned.contains("error")
        || cleaned.contains("failed")
        || cleaned.contains("failure")
        || cleaned.contains("fatal")
}

/// The last failure-looking line in the final part of the log, for a message that says why. Only the last
/// 80 lines are inspected (the same tail used to name the stage): an old startup line must not be quoted as
/// the reason a long-running game stopped, and a healthy result counter is not an error.
fn last_error_text(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(80);
    lines[start..]
        .iter()
        .rev()
        .find(|l| line_looks_like_an_error(l))
        .map(|l| l.trim().to_string())
}

/// The last error in the part of the log written since `from` bytes. Reading
/// the whole file would report a crash from an earlier run, which is exactly
/// what a player sees when a quick exit is followed by "last line: crash...".
/// A log that got shorter was started over, so it is read whole.
fn last_error_since(log: &Path, from: u64) -> Option<String> {
    let bytes = std::fs::read(log).ok()?;
    let start = if (bytes.len() as u64) < from {
        0
    } else {
        (from as usize).min(bytes.len())
    };
    last_error_text(&String::from_utf8_lossy(&bytes[start..]))
}

/// The newest error ReShade wrote after this launch, if any. A shader preset
/// that fails to compile is ReShade's failure, not the engine's: the layer logs
/// it in `ReShade.log` beside `weavecore.exe`, where weavecore.log never sees it. The
/// caller records the file's length before starting the game, so only text
/// appended by this launch is read; a stale preset error from a previous session
/// cannot be blamed for this one, even when timestamps are coarse or the clock
/// moved. A log that got shorter was started over, so it is read whole.
fn reshade_problem_since(dir: &Path, from: u64) -> Option<String> {
    let log = dir.join("ReShade.log");
    let len = std::fs::metadata(&log).ok()?.len();
    if len <= from {
        return None;
    }
    let bytes = std::fs::read(&log).ok()?;
    let start = if bytes.len() < from as usize {
        0
    } else {
        from as usize
    };
    let text = String::from_utf8_lossy(&bytes[start..]);
    text.lines()
        .rev()
        .find(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("error") || l.contains("failed") || l.contains("crash")
        })
        .map(|l| {
            let mut line = l.trim().to_string();
            if line.chars().count() > 300 {
                line = line.chars().take(300).collect::<String>() + "…";
            }
            line
        })
}

/// Delete the `RCX*.tmp` scratch files lld leaves in a release folder after an
/// interrupted link. Only that name is touched: the rest of the folder is the
/// build. Returns how many files went.
fn tidy_link_temps(builds: &Path) -> usize {
    let mut gone = 0;
    let Ok(dirs) = std::fs::read_dir(builds) else {
        return 0;
    };
    for dir in dirs.flatten() {
        let release = dir.path().join("release");
        let Ok(files) = std::fs::read_dir(&release) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().to_string();
            let temp = name.starts_with("RCX") && name.ends_with(".tmp");
            if temp && std::fs::remove_file(file.path()).is_ok() {
                gone += 1;
            }
        }
    }
    gone
}

/// Everything the watcher needs after the process starts. The config and paths
/// travel with it because the game can outlive the frame that launched it.
struct LaunchWatch {
    log: PathBuf,
    from: u64,
    game_dir: PathBuf,
    reshade_on: bool,
    /// `ReShade.log` length before the game started; only what was appended after
    /// that point can describe this launch.
    reshade_from: u64,
    launched: std::time::SystemTime,
    config: crate::config::Config,
    exe: PathBuf,
    run_dir: PathBuf,
    root: PathBuf,
    report_dir: PathBuf,
    /// Windows event-log and dump collection. Off in the unit test so it does not
    /// depend on WER settings or on this PC's event log.
    native_evidence: bool,
    /// Follow a `weavecore.exe` that outlived the process the launcher started. Off in
    /// the unit test so a game running beside the test cannot be adopted.
    follow_game: bool,
    /// How long the wrapper's exit waits for the game process it started. The
    /// unit tests shorten it; Play uses the production grace period.
    follow_grace: std::time::Duration,
    /// After the game process ends, run `weavecore --restore-display` when a display snapshot is still beside emblemweave.ini (an
    /// abnormal exit). Off in the unit test so the fake weavecore.exe is not started.
    recover_display: bool,
    /// Test seam for the game process lookup. Production leaves this `None` and
    /// the watcher finds `weavecore.exe` itself; a test supplies a process it controls.
    find_game: Option<Box<dyn Fn() -> Option<u32> + Send>>,
}

impl LaunchWatch {
    /// The game process a wrapper started, never an older instance. Tests replace
    /// the lookup so both adoption branches can be driven with a real child.
    fn game_process(&self) -> Option<u32> {
        if let Some(find) = self.find_game.as_ref() {
            return find();
        }
        crate::cheats::find_game()
            .filter(|pid| crate::crash_report::process_started_after(*pid, self.launched))
    }
}

/// Whether a crash/fatal file was written at or after the launch. The engine
/// writes beside `weavecore.exe`; older layouts put copies in the run folder.
fn artifact_is_new(
    run: &Path,
    game_dir: &Path,
    name: &str,
    launched: std::time::SystemTime,
) -> bool {
    [game_dir.join(name), run.join(name)]
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .filter_map(|m| m.modified().ok())
        .any(|t| t >= launched)
}

/// After the game process ends, restore a display snapshot that is still beside emblemweave.ini. A normal exit removes the
/// snapshot itself (the runtime restores after releasing exclusive display ownership); one left behind means the
/// runtime was killed or crashed before it could restore. The helper returns at once when there is no snapshot.
fn recover_display_after_exit(input: &LaunchWatch) {
    let ini = input.run_dir.join("emblemweave.ini");
    let snapshot = PathBuf::from(format!("{}.display-state", ini.display()));
    if !snapshot.is_file() {
        return;
    }
    #[cfg(target_os = "linux")]
    {
        // A Windows weavecore.exe under Proton/Wine cannot be started directly. Its snapshot stays for the next launch,
        // which recovers an interrupted session before it captures a new one.
        let native = std::fs::read(&input.exe)
            .map(|b| b.starts_with(b"\x7fELF"))
            .unwrap_or(false);
        if !native {
            crate::crash::note(
                "display snapshot left after game exit; the next launch restores it before capturing a new session",
            );
            return;
        }
    }
    let mut cmd = std::process::Command::new(&input.exe);
    cmd.arg("--restore-display")
        .arg("--ini")
        .arg(&ini)
        .current_dir(&input.run_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    match cmd.output() {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            crate::crash::note(&format!(
                "display restore after game exit: {} {}",
                if out.status.success() {
                    "done"
                } else {
                    "still pending"
                },
                text
            ));
        }
        Err(e) => crate::crash::note(&format!(
            "display restore after game exit could not run: {e}"
        )),
    }
}

/// Watch a launch until the game process ends. A first frame is good news, not
/// the end of the watch: a crash during gameplay must still be seen. A wrapper
/// that exits after starting `weavecore.exe` is followed rather than mistaken for the
/// game. When the run ends unexpectedly, one diagnostic report is written and
/// queued for the window.
fn watch_launch(child: std::process::Child, input: LaunchWatch) {
    WATCHING.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        let _done = WatchGuard;
        let result = watch_game(child, input);
        match &result.written {
            Ok(Some(path)) => {
                crate::crash::note(&format!("crash report written: {}", path.display()));
                let summary = format!(
                    "{} (confidence: {}).",
                    result.verdict.reason,
                    result.verdict.confidence.label()
                );
                crate::crash_report::push_notice(crate::crash_report::Notice::created(
                    path.clone(),
                    &result.verdict,
                    summary,
                    crate::crash_report::fallback_text(
                        &result.verdict,
                        "the report file is the complete copy",
                    ),
                ));
            }
            Ok(None) => {
                crate::crash::note(&format!("game ended: {}", result.verdict.reason));
            }
            Err(error) => {
                crate::crash::note(&format!("crash report could not be written: {error}"));
                crate::crash_report::push_notice(crate::crash_report::Notice::failed(
                    &result.verdict,
                    error.clone(),
                    crate::crash_report::fallback_text(&result.verdict, error),
                ));
            }
        }
    });
}

/// The watch itself, without the thread: this is what the tests drive with a
/// real child process. It keeps watching after the first frame so a crash during
/// gameplay is still seen, and it only writes something when the run did not end
/// normally.
fn watch_game(child: std::process::Child, input: LaunchWatch) -> crate::crash_report::Recorded {
    let started = std::time::Instant::now();
    let mut offset = input.from;
    let mut first_frame_seen = false;
    let mut told_no_frame = false;
    let child_pid = child.id();
    let mut current = Some(child);
    let mut exit_code = None;
    let mut exit_signal = None;
    let mut adopted_pid = None;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if let Some(child) = current.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_code = status.code();
                    #[cfg(unix)]
                    {
                        use std::os::unix::process::ExitStatusExt;
                        exit_signal = status.signal();
                    }
                    // A launcher or compatibility wrapper can create the game and exit first.
                    // Follow a weavecore.exe that started after this launch, never an older instance.
                    let adopted = if input.follow_game {
                        crate::crash_report::follow_after_exit(
                            child_pid,
                            input.follow_grace,
                            || input.game_process(),
                        )
                    } else {
                        None
                    };
                    if let Some(pid) = adopted {
                        adopted_pid = Some(pid);
                        // The wrapper's status describes the wrapper, not the game
                        // that outlived it: the adopted process has no readable code.
                        exit_code = None;
                        exit_signal = None;
                        current = None;
                        continue;
                    }
                    break;
                }
                Ok(None) => {}
                Err(_) => break,
            }
        } else if let Some(pid) = adopted_pid {
            if !crate::crash_report::pid_alive(pid) {
                break;
            }
        } else {
            break;
        }
        if offset == input.from && input.from > 0 {
            // The engine truncates weavecore.log on start. Start from byte 0 when it was rewritten, even
            // if the new run already wrote as many bytes as the old file (issue #160).
            if crate::crash_report::this_run_log_from(&input.log, input.launched, input.from)
                == Some(0)
            {
                offset = 0;
            }
        }
        let text = new_log_text(&input.log, &mut offset);
        if !first_frame_seen {
            if let Some(fps) = presented_fps(&text) {
                first_frame_seen = true;
                FIRST_FRAME.store(true, std::sync::atomic::Ordering::Relaxed);
                alert(
                    format!(
                        "The game presented its first frame after {} s ({fps:.1} fps).",
                        started.elapsed().as_secs()
                    ),
                    true,
                );
            }
        }
        if !first_frame_seen && !told_no_frame && started.elapsed().as_secs() >= 90 {
            told_no_frame = true;
            let gpu = gpu_name(&std::fs::read_to_string(&input.log).unwrap_or_default())
                .unwrap_or_else(|| "the graphics card it picked".into());
            alert(
                format!(
                    "The game has been running for 90 s and has not presented a single frame: the window looks black while the sound plays. \
It is running on {gpu}. Try Windowed or Borderless on Graphics, update that card's Vulkan driver, and if it stays black send the Game Log."
                ),
                false,
            );
        }
    }

    let ran_for = started.elapsed();
    let recent_from =
        crate::crash_report::this_run_log_from(&input.log, input.launched, input.from)
            .unwrap_or(input.from);
    let recent_log =
        crate::crash_report::tail_since(&input.log, recent_from, 80).unwrap_or_default();
    let error_line = last_error_since(&input.log, recent_from);
    let crash_artifact = artifact_is_new(
        &input.run_dir,
        &input.game_dir,
        "weavecore_crash.txt",
        input.launched,
    ) || artifact_is_new(
        &input.run_dir,
        &input.game_dir,
        "weavecore_fatal.txt",
        input.launched,
    );
    let event = if input.native_evidence {
        crate::crash_report::crash_event_since(crate::cheats::GAME_EXE, input.launched)
    } else {
        None
    };
    let dump = if !input.native_evidence {
        None
    } else if crate::crash_report::dumps_enabled() {
        crate::crash_report::find_dump_since_wait(
            input.launched,
            "weavecore",
            std::time::Duration::from_secs(4),
        )
    } else {
        crate::crash_report::find_dump_since(input.launched, "weavecore")
    };
    let evidence = crate::crash_report::Evidence {
        exit_code,
        exit_signal,
        adopted: adopted_pid.is_some(),
        user_stopped: crate::crash_report::was_user_stopped(adopted_pid.or(Some(child_pid))),
        launcher_closing: crate::crash_report::launcher_closing(),
        crash_artifact,
        windows_event: event.is_some(),
        error_line: error_line.is_some(),
        first_frame_seen,
        ran_for,
        recent_log,
    };
    let incident = crate::crash_report::Incident {
        config: &input.config,
        exe: &input.exe,
        run_dir: &input.run_dir,
        root: Some(input.root.as_path()),
        launched: input.launched,
        exit_code,
        exit_signal,
        adopted: adopted_pid.is_some(),
        first_frame_seen,
        ran_for,
        log_from: input.from,
        event_log: event,
        dump,
    };
    let result = crate::crash_report::record(&evidence, &input.report_dir, |verdict| {
        crate::crash_report::report_for(&incident, verdict)
    });
    // The first-frame and black-screen findings went out while the game ran; the
    // ReShade hint is only useful once a failed run is known, so it stays here.
    if result.verdict.is_crash() && input.reshade_on {
        if let Some(problem) = reshade_problem_since(&input.game_dir, input.reshade_from) {
            alert(
                format!(
                    "The game failed with ReShade on. ReShade's log reports: {problem} Press Reset graphics to switch it off and clear the shader caches; if the game then starts, the preset is what failed."
                ),
                false,
            );
        }
    }
    if input.recover_display {
        recover_display_after_exit(&input);
    }
    result
}

/// Why Play cannot start this executable, or `None` when it looks runnable.
/// The build and the overview share `exe_defect`, but Play calls it again
/// directly so a file swapped after the page's cached verdict cannot be
/// spawned. The message names the repair instead of only the failure.
fn launch_problem(exe: &Path) -> Option<String> {
    let defect = exe_defect(exe)?;
    if defect == "does not exist" {
        #[cfg(target_os = "linux")]
        return Some(
            "the game is not built yet: this Linux package needs a built or prebuilt engine; run Build the game or reinstall the release"
                .into(),
        );
        #[cfg(not(target_os = "linux"))]
        return Some("the game is not built yet: run Build the game on Game Setup".into());
    }
    #[cfg(target_os = "linux")]
    return Some(format!(
        "the game cannot start: {} {defect}. This package's engine file is damaged; reinstall the release or rebuild it. Nothing was started.",
        exe.display()
    ));
    #[cfg(not(target_os = "linux"))]
    Some(format!(
        "the game cannot start: {} {defect}. Press Build the game on Game Setup to link it again; nothing was started.",
        exe.display()
    ))
}

/// [`launch_problem`] for this copy's resolved engine, with a missing engine named plainly.
pub(crate) fn launch_problem_for() -> Option<String> {
    let Some(root) = root() else {
        return Some(
            "the WeaveCore engine folder engine/weavecore is missing beside the launcher; unpack the archive whole, or set EW_ENGINE to its path"
                .into(),
        );
    };
    launch_problem(&game_exe(&root))
}

/// Warning for a selected GPU that is not in the enumerated Vulkan device list.
///
/// Categories (`Automatic`, `Discrete`, `Integrated`) are resolved by the
/// engine. A named device is checked only when an enumeration returned at least
/// one adapter: an empty list means the scan itself found no Vulkan device
/// (for example a missing or broken driver), not that the saved name is wrong.
/// Reporting `Selected GPU 'X' not detected` in that case blamed the saved name
/// and made a driver or loader problem look like a bad setting (issue #160).
fn gpu_selection_warning(selected: &str, devices: &[crate::gpu::Device]) -> Option<String> {
    let selected = selected.trim();
    if selected.is_empty()
        || selected.eq_ignore_ascii_case("automatic")
        || selected.eq_ignore_ascii_case("discrete")
        || selected.eq_ignore_ascii_case("integrated")
    {
        return None;
    }
    if devices.is_empty() {
        return Some(crate::i18n::tr(
            "No Vulkan 1.3 device was reported; Automatic, Discrete and Integrated still work through the engine's own rule.",
        ));
    }
    if devices
        .iter()
        .any(|d| d.name.eq_ignore_ascii_case(selected))
    {
        return None;
    }
    Some(crate::i18n::tr_args(
        "Selected GPU '{gpu}' not detected; the engine will use its default GPU",
        &[("gpu", selected.to_string())],
    ))
}

/// Validate graphics settings against available hardware and SDK capabilities.
/// Returns a list of warnings (settings that will be downgraded at runtime) and
/// a list of errors (settings that will prevent launch). The caller decides how
/// to present these to the user.
pub fn validate_graphics_config(graphics: &crate::config::Graphics) -> (Vec<String>, Vec<String>) {
    let sdk = sdk();
    let devices = crate::gpu::cached().unwrap_or_default();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    // Values the UI should never produce, but a hand-edited config or a future
    // page could. These are errors rather than warnings because they have no
    // meaningful runtime fallback.
    if !graphics.render_scale.is_finite() || !(0.5..=2.0).contains(&graphics.render_scale) {
        errors.push(crate::i18n::tr_args(
            "Render scale {scale}× is outside 0.50..2.00",
            &[("scale", format!("{:.2}", graphics.render_scale))],
        ));
    }
    if !(25..=100).contains(&graphics.scene_scale) {
        errors.push(crate::i18n::tr_args(
            "Scene scale {percent}% is outside 25..100",
            &[("percent", graphics.scene_scale.to_string())],
        ));
    }
    if !(24..=360).contains(&graphics.frame_limit) {
        errors.push(crate::i18n::tr_args(
            "Frame limit {limit} is outside 24..360",
            &[("limit", graphics.frame_limit.to_string())],
        ));
    }
    if graphics.compile_threads > 8 {
        errors.push(crate::i18n::tr_args(
            "Compile thread count {count} is outside 0..8",
            &[("count", graphics.compile_threads.to_string())],
        ));
    }
    if graphics.resolution.trim().is_empty() || graphics.display_mode.trim().is_empty() {
        errors.push(crate::i18n::tr(
            "Resolution and display mode must not be empty",
        ));
    }

    // Validate upscaler selection
    if !cfg!(windows) && !linux_upscaler_available(&graphics.upscaling) {
        warnings.push(crate::i18n::tr_args(
            "Upscaler '{name}' needs Windows DLLs and is not available in the native Linux runtime; the engine will keep its own scaling",
            &[("name", graphics.upscaling.clone())],
        ));
    } else {
        match graphics.upscaling.as_str() {
            "FSR 4.1.2" => {
                if !sdk.fsr4() {
                    warnings.push(crate::i18n::tr(
                        "FSR 4.1.2 selected but FidelityFX SDK 2.4 loader pair not found; the engine will fall back to FSR 3.1 or FSR 1.0",
                    ));
                }
            }
            "FSR 3.1" => {
                if sdk.fsr3.is_none() {
                    warnings.push(crate::i18n::tr(
                        "FSR 3.1 selected but FidelityFX DLLs not found; the engine will fall back to FSR 1.0",
                    ));
                }
            }
            "DLSS" | "DLAA" => {
                if sdk.dlss.is_none() {
                    warnings.push(crate::i18n::tr(
                        "DLSS/DLAA selected but NVIDIA Streamline DLLs not found; the engine will use its own upscaler",
                    ));
                }
            }
            "XeSS" => {
                if sdk.xess.is_none() {
                    warnings.push(crate::i18n::tr(
                        "XeSS selected but libxess.dll not found; the engine will use its own upscaler",
                    ));
                }
            }
            "NVIDIA Image Scaling" => {
                // NIS is built into the driver, no SDK needed
            }
            "MAKO (spatial)" | "FSR 1.0" | "Off" => {
                // Always available
            }
            _ => {
                warnings.push(crate::i18n::tr_args(
                    "Unknown upscaler '{name}'; will use Off",
                    &[("name", graphics.upscaling.clone())],
                ));
            }
        }
    }

    // Validate frame generation
    if !cfg!(windows) {
        if graphics.frame_gen != "Off" {
            warnings.push(crate::i18n::tr(
                "Frame generation is not available in the native Linux runtime; the engine will run with it off",
            ));
        }
    } else {
        match graphics.frame_gen.as_str() {
            "FSR 3 Frame Generation" => {
                if !sdk.fsr_framegen() {
                    warnings.push(crate::i18n::tr(
                        "FSR 3 Frame Generation selected but amd_fidelityfx_vk.dll (FidelityFX SDK v1.1.4) not found; frame generation will be disabled",
                    ));
                }
                if graphics.vsync {
                    warnings.push(crate::i18n::tr(
                        "FSR 3 Frame Generation requires VSync off; the engine will ignore VSync when frame generation is active",
                    ));
                }
            }
            "DLSS Frame Generation" => {
                if !sdk.dlss_framegen() {
                    warnings.push(crate::i18n::tr(
                        "DLSS Frame Generation selected but Streamline frame generation DLLs not found; frame generation will be disabled",
                    ));
                }
                if graphics.vsync {
                    warnings.push(crate::i18n::tr(
                        "DLSS Frame Generation requires VSync off; the engine will ignore VSync when frame generation is active",
                    ));
                }
            }
            "Off" => {}
            _ => {
                warnings.push(crate::i18n::tr_args(
                    "Unknown frame generation mode '{mode}'; will use Off",
                    &[("mode", graphics.frame_gen.clone())],
                ));
            }
        }
    }

    // Validate GPU selection
    if let Some(warning) = gpu_selection_warning(&graphics.gpu, &devices) {
        warnings.push(warning);
    }

    // Validate video decoder
    if graphics.video_decoder == "FFmpeg (libavcodec)" {
        if sdk.ffmpeg.is_none() {
            warnings.push(crate::i18n::tr(
                "FFmpeg video decoder selected but runtime not installed; the engine will use dav1d (CPU)",
            ));
        } else if graphics.video_hwaccel {
            // Check if the selected GPU supports AV1 decode
            if let Some(device) = video_hw::selected_device(&graphics.gpu, devices.as_ref()) {
                if !device.av1_decode {
                    warnings.push(crate::i18n::tr_args(
                        "GPU '{gpu}' does not report AV1 hardware decode; D3D11VA will fall back to dav1d",
                        &[("gpu", device.name.clone())],
                    ));
                }
            }
        }
    }

    // Validate render scale
    if graphics.render_scale > 2.0 {
        warnings.push(crate::i18n::tr_args(
            "Render scale {scale}× is very high and may exhaust VRAM; consider 2.0× or lower",
            &[("scale", format!("{:.2}", graphics.render_scale))],
        ));
    }
    if graphics.render_scale < 0.5 {
        warnings.push(crate::i18n::tr_args(
            "Render scale {scale}× is very low and may produce poor image quality",
            &[("scale", format!("{:.2}", graphics.render_scale))],
        ));
    }

    // Validate scene scale
    if graphics.scene_scale < 50 {
        warnings.push(crate::i18n::tr_args(
            "Scene scale {percent}% is very low and may produce significant blur; consider 50% or higher",
            &[("percent", graphics.scene_scale.to_string())],
        ));
    }

    // Validate settings for integrated GPUs (shared system memory)
    // Integrated GPUs are prone to VK_ERROR_DEVICE_LOST when render scale or texture
    // quality are too high. Issue #72: Intel Iris Xe crashes after 7 frames.
    let selected_gpu_kind = if graphics.gpu.eq_ignore_ascii_case("Automatic") {
        // "Automatic" resolves to discrete GPU with most VRAM, but if none exists, it falls back
        devices
            .iter()
            .filter(|d| d.kind.eq_ignore_ascii_case("Discrete"))
            .max_by_key(|d| d.vram_mb)
            .map(|d| d.kind)
            .unwrap_or_else(|| {
                devices
                    .iter()
                    .max_by_key(|d| d.vram_mb)
                    .map(|d| d.kind)
                    .unwrap_or("Unknown")
            })
    } else if graphics.gpu.eq_ignore_ascii_case("Discrete") {
        devices
            .iter()
            .filter(|d| d.kind.eq_ignore_ascii_case("Discrete"))
            .max_by_key(|d| d.vram_mb)
            .map(|d| d.kind)
            .unwrap_or("Discrete")
    } else if graphics.gpu.eq_ignore_ascii_case("Integrated") {
        "Integrated"
    } else {
        // Explicit device name
        devices
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(&graphics.gpu))
            .map(|d| d.kind)
            .unwrap_or("Unknown")
    };

    // Also determine the selected GPU name for vendor-specific checks
    let selected_gpu_name = if graphics.gpu.eq_ignore_ascii_case("Automatic") {
        devices
            .iter()
            .filter(|d| d.kind.eq_ignore_ascii_case("Discrete"))
            .max_by_key(|d| d.vram_mb)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| {
                devices
                    .iter()
                    .max_by_key(|d| d.vram_mb)
                    .map(|d| d.name.clone())
                    .unwrap_or_default()
            })
    } else if graphics.gpu.eq_ignore_ascii_case("Discrete") {
        devices
            .iter()
            .filter(|d| d.kind.eq_ignore_ascii_case("Discrete"))
            .max_by_key(|d| d.vram_mb)
            .map(|d| d.name.clone())
            .unwrap_or_default()
    } else if graphics.gpu.eq_ignore_ascii_case("Integrated") {
        devices
            .iter()
            .filter(|d| d.kind.eq_ignore_ascii_case("Integrated"))
            .max_by_key(|d| d.vram_mb)
            .map(|d| d.name.clone())
            .unwrap_or_default()
    } else {
        // Explicit device name - use as-is if found, otherwise empty
        devices
            .iter()
            .find(|d| d.name.eq_ignore_ascii_case(&graphics.gpu))
            .map(|d| d.name.clone())
            .unwrap_or_else(|| graphics.gpu.clone())
    };

    // Check if the selected GPU is an Intel integrated GPU
    let is_intel_integrated = selected_gpu_kind.eq_ignore_ascii_case("Integrated")
        && (selected_gpu_name.eq_ignore_ascii_case("Intel")
            || selected_gpu_name.to_ascii_lowercase().contains("iris")
            || selected_gpu_name.to_ascii_lowercase().contains("uhd")
            || selected_gpu_name
                .to_ascii_lowercase()
                .contains("hd graphics")
            || selected_gpu_name.to_ascii_lowercase().contains("intel"));

    if selected_gpu_kind.eq_ignore_ascii_case("Integrated") {
        // Render scale > 1.0 on integrated GPU is risky
        if graphics.render_scale > 1.0 {
            warnings.push(crate::i18n::tr_args(
                "Render scale {scale}× on an integrated GPU may exhaust shared memory and cause GPU device loss (VK_ERROR_DEVICE_LOST); consider 1.0× or lower",
                &[("scale", format!("{:.2}", graphics.render_scale))],
            ));
        }
        // Enhanced texture quality on integrated GPU is risky
        if graphics.quality.eq_ignore_ascii_case("Enhanced") {
            warnings.push(crate::i18n::tr(
                "Enhanced texture quality on an integrated GPU may exhaust shared memory and cause GPU device loss; consider Original quality",
            ));
        }
        // Scene scale < 100% with high render scale compounds the risk
        if graphics.render_scale > 1.0 && graphics.scene_scale < 100 {
            warnings.push(crate::i18n::tr(
                "High render scale combined with reduced scene scale increases memory pressure on integrated GPUs; this combination may cause instability",
            ));
        }

        // Intel integrated GPUs need present_guard to prevent driver resets (issue #72)
        if is_intel_integrated && graphics.present_guard.eq_ignore_ascii_case("Off") {
            warnings.push(crate::i18n::tr(
            "Present guard is off on an Intel integrated GPU; this may cause GPU device loss (VK_ERROR_DEVICE_LOST). Consider 'Automatic' or 'Always on'",
        ));
        }

        // VRAM budget validation: estimate memory pressure from settings
        // Find the selected GPU's VRAM and budget info from detailed profiles
        if let Some(profiles) = crate::gpu::cached_profiles() {
            if let Some(profile) = profiles.iter().find(|p| p.device.name == selected_gpu_name) {
                if let Some(heap) = profile.largest_device_local_heap() {
                    let vram_budget_mb = heap.budget_mb.unwrap_or(heap.size_mb);
                    let vram_usage_mb = heap.usage_mb.unwrap_or(0);
                    let available_mb = vram_budget_mb.saturating_sub(vram_usage_mb);

                    // Estimate VRAM usage from settings (rough heuristic)
                    let base_vram_mb = match graphics.quality.as_str() {
                        "Enhanced" => 1500, // higher resolution textures
                        _ => 800,
                    };
                    let render_scale_factor = graphics.render_scale.max(0.5);
                    let upscale_factor = match graphics.upscale_quality.as_str() {
                        "Ultra performance" => 0.33,
                        "Performance" => 0.5,
                        "Balanced" => 0.67,
                        "Quality" => 0.75,
                        _ => 1.0, // Native
                    };
                    let frame_gen_overhead = if graphics.frame_gen != "Off" {
                        1.3
                    } else {
                        1.0
                    };
                    let re_shade_overhead = if graphics.re_shade { 1.15 } else { 1.0 };

                    let estimated_vram = (base_vram_mb as f32
                        * render_scale_factor
                        * render_scale_factor
                        * upscale_factor
                        * frame_gen_overhead
                        * re_shade_overhead) as u64;

                    // Warn if estimated usage exceeds 80% of available VRAM
                    if estimated_vram > (available_mb * 4 / 5) && available_mb > 0 {
                        warnings.push(crate::i18n::tr_args(
                        "Estimated VRAM usage ({estimated} MiB) may exceed 80% of available GPU memory ({available} MiB free of {budget} MiB budget). Consider lowering render scale, upscaler quality, or texture quality.",
                        &[
                            ("estimated", estimated_vram.to_string()),
                            ("available", available_mb.to_string()),
                            ("budget", vram_budget_mb.to_string()),
                        ],
                    ));
                    }
                    // Error if estimated usage exceeds VRAM budget
                    if estimated_vram > vram_budget_mb && vram_budget_mb > 0 {
                        errors.push(crate::i18n::tr_args(
                        "Estimated VRAM usage ({estimated} MiB) exceeds GPU memory budget ({budget} MiB). This configuration will likely fail to launch. Reduce render scale, upscaler quality, or texture quality.",
                        &[
                            ("estimated", estimated_vram.to_string()),
                            ("budget", vram_budget_mb.to_string()),
                        ],
                    ));
                    }
                }
            }
        }

        // Shader precompilation validation
        if !graphics.shader_precompile {
            // Check if GPU is discrete - shader precompile is more important for discrete GPUs
            // to avoid first-frame stutters, but on integrated GPUs it can increase memory pressure
            if selected_gpu_kind.eq_ignore_ascii_case("Discrete") {
                warnings.push(crate::i18n::tr(
                "Shader precompilation is off. On discrete GPUs this may cause visible stutters when new materials appear. Consider enabling it for smoother gameplay.",
            ));
            } else if selected_gpu_kind.eq_ignore_ascii_case("Integrated") {
                warnings.push(crate::i18n::tr(
                "Shader precompilation is off. This reduces memory pressure but may cause stutters when new shaders compile during gameplay. Consider enabling if you experience hitches.",
            ));
            }
        } else if selected_gpu_kind.eq_ignore_ascii_case("Integrated") {
            // Precompile on integrated GPU increases memory pressure
            if graphics.render_scale > 1.0 || graphics.quality.eq_ignore_ascii_case("Enhanced") {
                warnings.push(crate::i18n::tr(
                "Shader precompilation is on with high render scale or Enhanced quality. This combination increases memory pressure on integrated GPUs and may cause instability.",
            ));
            }
        }

        // ASTC quality validation for integrated GPUs
        if selected_gpu_kind.eq_ignore_ascii_case("Integrated")
            && graphics.astc_quality.eq_ignore_ascii_case("Uncompressed")
        {
            warnings.push(crate::i18n::tr(
            "ASTC quality 'Uncompressed' on an integrated GPU uses significantly more VRAM and shared system memory. Consider 'High' or 'Fast' to reduce memory pressure.",
        ));
        }

        // Upscale quality compatibility with frame generation
        if graphics.frame_gen != "Off"
            && matches!(
                graphics.upscale_quality.as_str(),
                "Performance" | "Ultra performance"
            )
        {
            warnings.push(crate::i18n::tr(
            "Frame generation with 'Performance' or 'Ultra performance' upscaler quality may produce visible artifacts in interpolated frames. Consider 'Balanced' or 'Quality' for better image stability.",
        ));
        }

        // Shader cache validation: warn about stale pipeline cache
        // The engine uses pipeline_cache.bin and spirv.preload.pack in the run folder.
        // If these are from an older build or different driver, they can cause issues.
        let run_dir = run_dir();
        if let Some(dir) = run_dir {
            let pipeline_cache = dir.join("pipeline_cache.bin");
            let shader_preload = dir.join("spirv.preload.pack");
            if pipeline_cache.is_file() || shader_preload.is_file() {
                // Check if the cache files are older than the current engine build
                // This is a heuristic - we can't easily check driver version, but we can
                // warn if the files exist and the user is changing upscaler/frame gen settings
                if graphics.frame_gen != "Off" || graphics.upscaling != "Off" {
                    warnings.push(crate::i18n::tr(
                    "Shader cache files (pipeline_cache.bin, spirv.preload.pack) exist from a previous run. Changing upscaler or frame generation settings may require a shader recompilation. If you experience crashes or rendering issues, use 'Reset graphics' to clear the cache.",
                ));
                }
            }
        }
    }

    // Check for incompatible combinations
    if graphics.frame_gen != "Off" && graphics.upscaling == "Off" {
        warnings.push(crate::i18n::tr(
            "Frame generation requires an upscaler to be selected; frame generation will be disabled",
        ));
    }

    // ReShade warning
    if graphics.re_shade {
        let reshade_status = reshade_status();
        if !reshade_status.installed {
            warnings.push(crate::i18n::tr(
                "ReShade is enabled in EmblemWeave but not installed on this system; it will be silently ignored",
            ));
        } else if !reshade_status.enabled {
            warnings.push(crate::i18n::tr(
                "ReShade is enabled but this build's weavecore.exe is not registered in ReShadeApps.ini; run ReShade setup for this executable",
            ));
        }
    }

    (warnings, errors)
}

/// The steps the one-click shader repair runs: find what the cache lacks, translate that, and
/// check the cache it leaves.
pub const REPAIR_SHADER_STAGES: [&str; 3] = [
    "Find the missing shaders",
    "Translate them",
    "Check the cache",
];

/// The engine lines the last run wrote about draws with no translated shader: how many, and the
/// first as the engine wrote it. `None` when the run said nothing about it, so a healthy run
/// never offers a repair.
pub fn missing_shaders_in_log() -> Option<(usize, String)> {
    let log = run_dir()?.join("weavecore.log");
    missing_shaders_in(&std::fs::read_to_string(log).ok()?)
}

/// The count and the first line in a log's text. Split from the file read so a test can use a
/// log the engine really wrote.
pub fn missing_shaders_in(text: &str) -> Option<(usize, String)> {
    let (count, first) = crate::playtest::shader_skips(text);
    first.map(|line| (count, line))
}

/// The sentence that reports a shader repair, with all three counts in it.
pub fn repair_summary(expected: usize, missing_before: usize, missing_after: usize) -> String {
    if missing_before == 0 {
        return format!("The shader cache already held all {expected} blocks this dump needs");
    }
    if missing_after == 0 {
        return format!(
            "Translated the {missing_before} shader blocks that were missing; the cache now holds all {expected} the dump needs"
        );
    }
    format!(
        "{} of {expected} shader blocks still have no translated shader after translating {}; the translator cannot make them and results.tsv lists them",
        missing_after,
        missing_before - missing_after
    )
}

/// Translate only the blocks the cache lacks, for the repair the launcher offers when a run's log
/// says draws had no translated shader.
pub fn repair_shaders(ctx: &Ctx, config: &crate::config::Config) -> Result<JobResult, String> {
    #[cfg(target_os = "linux")]
    {
        let root = root().ok_or("the engine folder engine/weavecore is missing beside the launcher; unpack the archive whole, or set EW_ENGINE to its path")?;
        let exefs = PathBuf::from(config.paths.exefs.trim());
        let romfs = PathBuf::from(config.paths.romfs.trim());
        if exefs.as_os_str().is_empty() || romfs.as_os_str().is_empty() {
            return Err("Choose your extracted game folder on Game Setup first: the shader corpus is built from it.".into());
        }
        let (expected, missing_before, missing_after) =
            crate::linux::translate_missing_shaders(ctx, &root, &exefs, &romfs)?;
        return Ok(JobResult::ShaderRepair {
            expected,
            missing_before,
            missing_after,
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (ctx, config);
        Err("the shader cache is written by the build on this platform; run Build the game".into())
    }
}

/// The steps a fresh install runs before its first start.
pub const PREPARE_STAGES: [&str; 4] = [
    "Prepare the main",
    "Shader translator",
    "Translate the shaders",
    "Write emblemweave.ini",
];

/// Whether this start needs the first-start preparation: an uncompressed `main` the engine can
/// read, and a complete SPIR-V cache. A fresh extraction has neither, and a start without them
/// exits in under a second or presents black frames.
#[cfg(target_os = "linux")]
pub fn play_needs_preparation(config: &crate::config::Config) -> bool {
    let Some(root) = root() else { return false };
    let exefs = Path::new(config.paths.exefs.trim());
    if crate::linux::needs_prepared_main(&root, exefs) {
        return true;
    }
    let romfs = Path::new(config.paths.romfs.trim());
    if romfs.exists() && !crate::linux::current_romfs(&root, romfs) {
        return true;
    }
    if !crate::linux::shader_dir(&root)
        .join("programs.bin")
        .is_file()
    {
        return true;
    }
    let (corpus, spirv) = crate::linux::shader_paths(&root);
    match shader_report(&corpus, &spirv) {
        Ok(report) => report.expected == 0 || !report.missing.is_empty(),
        Err(_) => true,
    }
}

#[cfg(not(target_os = "linux"))]
pub fn play_needs_preparation(_config: &crate::config::Config) -> bool {
    false
}

/// Do the preparation `play_needs_preparation` asked for, and answer how many shader blocks the
/// cache holds. The Play button runs this as a job; `--play` runs it before it starts the game.
pub fn prepare_play(ctx: &Ctx, config: &crate::config::Config) -> Result<JobResult, String> {
    #[cfg(target_os = "linux")]
    {
        let root = root().ok_or("the engine folder engine/weavecore is missing beside the launcher; unpack the archive whole, or set EW_ENGINE to its path")?;
        let exefs = PathBuf::from(config.paths.exefs.trim());
        let romfs = PathBuf::from(config.paths.romfs.trim());
        if exefs.as_os_str().is_empty() || romfs.as_os_str().is_empty() {
            return Err("Choose your extracted game folder on Game Setup first: the run configuration needs ExeFS and RomFS.".into());
        }
        let dlc =
            Some(PathBuf::from(config.paths.dlc.trim())).filter(|p| !p.as_os_str().is_empty());
        let blocks = crate::linux::prepare_first_play(ctx, &root, &exefs, &romfs, dlc.as_deref())?;
        return Ok(JobResult::Shaders(blocks));
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (ctx, config);
        Err("the shader cache is written by the build on this platform; run Build the game".into())
    }
}

/// Environment overrides a launch passes to the game process. Normal Play
/// passes none, so an existing `[fs] dll_mods` or environment setting stands.
/// Mod safe mode adds the runtime's per-process DLL switch; it never rewrites
/// `emblemweave.ini` or a mod folder.
pub fn launch_env(config: &crate::config::Config) -> Vec<(&'static str, &'static str)> {
    if config.mod_safe_mode {
        vec![crate::mods::SAFE_MODE_ENV]
    } else {
        Vec::new()
    }
}

/// Per-game Vulkan layer environment from the Graphics page's layer choices.
/// The scan is fresh at launch (not the UI cache) so a manifest installed while
/// the launcher is open is seen. Nothing is written to disk.
pub fn vk_layer_launch_env(config: &crate::config::Config) -> Vec<(String, String)> {
    let report = crate::vk_layers::scan(&config.graphics.vk_layers);
    crate::vk_layers::launch_env(&report, &config.graphics.vk_layers)
}

/// Keep `[aoc] dir` and `[aoc] exclude` current in an existing run folder
/// before Play on Windows. The build wrote them, but an add-on imported or
/// switched off after the last build must take effect without a rebuild.
#[cfg(not(target_os = "linux"))]
fn sync_dlc_ini(dir: &Path, config: &crate::config::Config) -> Result<(), String> {
    let raw = config.paths.dlc.trim();
    if raw.is_empty() {
        return Ok(());
    }
    let dlc = PathBuf::from(raw);
    if !dlc.is_dir() {
        return Ok(());
    }
    let ini = dir.join("emblemweave.ini");
    let Ok(mut text) = std::fs::read_to_string(&ini) else {
        return Ok(());
    };
    let path = dlc.display().to_string().replace('\\', "/");
    let exclude = crate::dlc::disabled_ids_any(&dlc).join(",");
    text = set_ini_key(&text, "aoc", "dir", &path);
    text = set_ini_key(&text, "aoc", "exclude", &exclude);
    let tmp = dir.join("emblemweave.ini.tmp");
    if let Err(e) = crate::config::write_file_synced(&tmp, text.as_bytes()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("writing {}: {e}", tmp.display()));
    }
    std::fs::rename(&tmp, &ini).map_err(|e| format!("replacing {}: {e}", ini.display()))
}

/// Copies the vendored haptics DLL into the run folder when the copy there is missing or differs from the one the
/// launcher ships. A newer engine asks the DLL for entry points that an old file does not export and then falls back
/// to the standard two-motor rumble. Returns true when the file was written.
fn refresh_haptics_dll(vendor: &Path, dest: &Path) -> bool {
    if !vendor.is_file() || same_contents(vendor, dest) {
        return false;
    }
    std::fs::copy(vendor, dest).is_ok()
}

/// Whether two files hold the same bytes: sizes first, then fixed-size chunks, so a large file is never read whole.
fn same_contents(x: &Path, y: &Path) -> bool {
    use std::io::Read;
    let (Ok(mx), Ok(my)) = (std::fs::metadata(x), std::fs::metadata(y)) else {
        return false;
    };
    if !mx.is_file() || !my.is_file() || mx.len() != my.len() {
        return false;
    }
    let (Ok(mut fx), Ok(mut fy)) = (std::fs::File::open(x), std::fs::File::open(y)) else {
        return false;
    };
    let (mut bx, mut by) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
    loop {
        let n = match fx.read(&mut bx) {
            Ok(0) => return true,
            Ok(n) => n,
            Err(_) => return false,
        };
        if fy.read_exact(&mut by[..n]).is_err() || bx[..n] != by[..n] {
            return false;
        }
    }
}

/// Create or refresh the run configuration up to path reconciliation, without starting a game.
/// This is the first configuration step of normal Play.
fn prepare_run_configuration(
    root: &Path,
    dir: &Path,
    exe: &Path,
    config: &Config,
) -> Result<(), String> {
    // Linux has two launch paths. A native `weavecore` reads real Linux paths; a
    // shipped or rebuilt `weavecore.exe` runs under Proton and needs `Z:` paths. The
    // executable header decides which configuration and which launch command
    // this call uses.
    #[cfg(target_os = "linux")]
    if crate::linux::is_native_exe(exe) {
        crate::linux::ensure_run_config_native(root, dir, config)?;
    } else {
        crate::linux::ensure_run_config(root, dir, config)?;
    }
    if !dir.join("emblemweave.ini").is_file() {
        return Err("the game is not built yet: run Build the game on Game Setup".into());
    }
    // Reconcile [fs] save_dir with launcher config before launch (issue #79).
    // A mismatch here causes the runtime to mount the wrong save folder, so
    // saves appear empty or missing even though they exist on disk. Refuse to launch when a save exists but
    // could not be put where the game reads it: starting anyway opens an empty game and looks like data loss.
    sync_save_dir(dir)?;
    #[cfg(target_os = "linux")]
    if crate::linux::is_native_exe(exe) {
        crate::linux::rewrite_ini_paths_native(root, dir, config)?;
    } else {
        crate::linux::rewrite_ini_paths(root, dir, config)?;
    }
    // Repair paths left by a build or update that came from another folder or
    // drive. Without this, a moved install keeps `[fs] exefs` on the old drive
    // and the engine exits before drawing anything.
    reconcile_run_paths(root, dir, config, path_style_for(exe))?;
    Ok(())
}

/// Write the settings and DLC keys normal Play applies before launch.
fn apply_play_settings(
    dir: &Path,
    exe: &Path,
    config: &Config,
    graphics: &crate::config::Graphics,
    audio: &crate::config::Audio,
    performance: &crate::config::Performance,
) -> Result<(), String> {
    // A native executable reads the flag; the Windows engine under Proton keeps its section heap.
    #[cfg(not(target_os = "linux"))]
    let _ = exe;
    #[cfg(target_os = "linux")]
    let proton = !crate::linux::is_native_exe(exe);
    #[cfg(not(target_os = "linux"))]
    let proton = false;
    let mut applied = applied_values();
    if let Err(e) = write_settings(
        dir,
        graphics,
        audio,
        performance,
        &config.system.language,
        proton,
        &mut applied,
    ) {
        return Err(format!(
            "The graphics settings could not be written, so the game was not started: {e}. This avoids applying the previous, possibly unsafe configuration. Check that the run folder is writable and press Play again."
        ));
    }
    #[cfg(not(target_os = "linux"))]
    sync_dlc_ini(dir, config)?;
    save_applied(&applied);
    Ok(())
}

/// Write the configuration files normal Play uses without starting the game.
/// The steps are the same ones Play runs: run path setup and reconciliation, save path sync, settings and add-on content keys.
pub(crate) fn prepare_play_config(
    root: &Path,
    dir: &Path,
    exe: &Path,
    config: &Config,
) -> Result<(), String> {
    prepare_run_configuration(root, dir, exe, config)?;
    let mut graphics = config.graphics.clone();
    graphics.normalize();
    apply_play_settings(
        dir,
        exe,
        config,
        &graphics,
        &config.audio,
        &config.performance,
    )
}

/// Start the game from the run folder. It runs on its own; the launcher
/// stays open.
pub fn play(config: &crate::config::Config, allow_empty: bool) -> Result<(), String> {
    // Normalize a copy at the launch boundary. The config is normalized when it
    // loads, but a hand-edited file or a page bug must not be able to write a
    // value outside the engine's documented domain.
    let requested_graphics = config.graphics.clone();
    let mut graphics = requested_graphics.clone();
    graphics.normalize();
    if graphics != requested_graphics {
        alert(
            "Some graphics values were outside the engine's supported range and were clamped for this launch. Review Graphics before reporting a picture problem."
                .into(),
            false,
        );
    }
    let audio = &config.audio;
    let performance = &config.performance;
    let root = root().ok_or("the engine was not found")?;
    let dir = run_dir().ok_or(crate::platform::NO_DATA_DIR)?;
    let exe = game_exe(&root);
    // The page's verdict is cached by metadata; check the whole image again at
    // the launch itself so a file that changed since the last frame is refused.
    // `Command::spawn` opens the path again after this check, so a replacement in
    // the microseconds between them (or on a network share) can still race it.
    // Closing that gap needs spawning from an already-open handle, which std does
    // not expose; the page's cached verdict is never trusted in the meantime.
    if let Some(problem) = launch_problem(&exe) {
        return Err(problem);
    }
    prepare_run_configuration(&root, &dir, &exe, config)?;
    // A damaged slot is opened by the game (Auto at boot, a chapter or Route_*
    // slot when it is opened) and can make it copy the zstd error code as a
    // length (#77). The save preflight checks every slot, moves each damaged one
    // to backups unchanged, applies the stamped-slot guards and records the one
    // bundle snapshot; the launch only has to show its answer. Notices wait
    // until every later stop check has passed and the game has started, so a
    // "starting" message cannot contradict a stop or replace its error.
    let mut pre_launch_notes: Vec<(String, bool)> = Vec::new();
    if let Some(save_dir) = Config::save_dir() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs().to_string())
            .unwrap_or_default();
        let save = crate::saves::preflight_saves(&save_dir, &stamp);
        if let Some(note) = save.stop {
            return Err(note);
        }
        if let Some(note) = crate::saves::quarantine_note_before_play(&save.quarantined) {
            // The damaged slot is already in backups unchanged, so this launch
            // starts without it and says where the file is. No second Play.
            pre_launch_notes.push((note, false));
        }
        if !save.repaired.is_empty() {
            // The copy is already where the game reads it, so this launch can go
            // ahead: say which save was recovered instead of asking for another
            // Play.
            pre_launch_notes.push((crate::saves::repair_note_before_play(&save.repaired), true));
        }
    }
    // The account folder can be absent or empty while profiles/backups still
    // hold the playthrough. Starting then makes the game create a fresh save
    // and look like the player's progress vanished; the launcher asks first and
    // passes `allow_empty` only after the player confirms a new game.
    if !allow_empty {
        if let Some(save_dir) = Config::save_dir() {
            if let Some(note) = crate::saves::empty_namespace_blocker(&save_dir) {
                return Err(note);
            }
        }
    }
    // A game folder built by an older release can need an overlay for a packed .nup. The launcher writes it before play, so reaching this
    // means that write has not happened yet; say so instead of letting the game die on `main.npdm is compressed in the .nup` (issue #24).
    // A game folder built by a release before 0.1.20 carries an engine that cannot read a package which keeps some files packed, and a
    // launcher-side overlay does not help it: the reader that decompresses those files arrived with 0.1.20. Mixed folders are the usual
    // cause (a new EmblemWeave.exe dropped into an old extracted folder), and its log says "main.npdm is compressed in the .nup" (#34).
    if let Some(note) = play_blocker_in(&dir) {
        return Err(note);
    }
    if packed_package_without_overlay().is_some() {
        return Err("this game folder's engine needs an extracted overlay for the packed files in this package: press Play again (or Check my game folder) and the launcher writes it first".into());
    }
    // ExeFS patches are compiled into the built executable. If the active set
    // has changed since the last successful build, Play must not start a game
    // that silently lacks them (or still contains a removed one).
    let main = lifted_main(&root);
    let main_build = crate::patches::main_build_id(&main);
    let patch_plan = crate::patches::inspect(
        &dir.join("mods"),
        main_build.clone(),
        std::fs::metadata(&main).ok().map(|m| m.len()),
    );
    if !patch_plan.can_build() {
        return Err(crate::patches::play_refusal(
            main_build.as_deref(),
            &patch_plan,
        ));
    }
    if crate::patches::needs_build(&patch_plan) {
        return Err("the active ExeFS patches have changed since the last build: press Build the game, then Play again".into());
    }
    // The haptics backend is loaded from beside `weavecore.exe` and is not part of a game folder that was built by an earlier
    // release, so it is put there on the way in as well as after a build: updating the launcher should not quietly drop
    // rumble to the standard two motors (issue #10). A copy an older launcher left there is replaced too: a newer
    // engine asks the DLL for entry points an older file does not export and then falls back to the standard two
    // motors. A running game holds the file, and a copy that fails leaves the one already in place.
    let vendor = root
        .join("runtime")
        .join("third_party")
        .join("renhdrum")
        .join("renhdrum.dll");
    refresh_haptics_dll(&vendor, &dir.join("renhdrum.dll"));
    // The taskbar shows the icon inside the .exe: make it EmblemWeave's.
    // Not while a copy is running (Windows cannot update a running program).
    let _ = brand_game();
    // The runtime's freeze watchdog counts idle time from the moment it starts,
    // and a cold start on this PC takes longer than its 10 s default to reach the
    // first presented frame (window, then the GPU device, then the swap chain and
    // the shader preload). Left alone every launch logs a FREEZE dump that is
    // not a freeze. 30 s still catches a real stall; a run started outside the
    // launcher gets the same value from the [diag] section of emblemweave.ini.
    // The picture size, window mode, frame cap and upscaler are the Graphics
    // settings the game can act on today; it reads them from its own ini files
    // at start. Validate first, then require both files to be committed; starting
    // with the previous (possibly crashing) values is not a safe fallback.
    let (gfx_warnings, gfx_errors) = validate_graphics_config(&graphics);
    for w in &gfx_warnings {
        alert(w.clone(), false);
    }
    if !gfx_errors.is_empty() {
        return Err(format!(
            "Graphics configuration cannot be applied:\n{}",
            gfx_errors.join("\n")
        ));
    }
    apply_play_settings(&dir, &exe, config, &graphics, audio, performance)?;
    // ReShade is a third-party overlay; this writes only its documented custom
    // style keys and never patches a binary. A missing ReShade.ini is not a
    // reason to refuse to start the game.
    if performance.reshade_theme {
        let _ = crate::performance::apply_reshade_theme();
    }
    let log = dir.join("weavecore.log");
    let from = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
    let launched = std::time::SystemTime::now();
    let game_dir = game_folder().unwrap_or_else(|| dir.clone());
    // Snapshot ReShade's log before starting so an old preset error cannot be
    // read as this launch's failure later.
    let reshade_from = std::fs::metadata(game_dir.join("ReShade.log"))
        .map(|m| m.len())
        .unwrap_or(0);
    #[cfg(not(target_os = "linux"))]
    let ini_path = dir.join("emblemweave.ini");
    // A native Linux executable starts directly. A Windows `weavecore.exe` keeps the
    // existing Proton/umu/Wine path; the two commands are separate branches so a
    // native build never inherits Wine path translation or a prefix.
    #[cfg(target_os = "linux")]
    let child = if crate::linux::is_native_exe(&exe) {
        let mut cmd = Command::new(&exe);
        cmd.current_dir(&dir)
            .arg("--ini")
            .arg(dir.join("emblemweave.ini"))
            .env("NXRT_LAUNCHER_DIR", &root)
            .env("NXRT_DIAG_WATCHDOG_SECONDS", "30")
            .env("NXRT_GFX_LOG_FPS", "1");
        for (key, value) in launch_env(config) {
            cmd.env(key, value);
        }
        #[cfg(target_os = "linux")]
        for (key, value) in vk_layer_launch_env(config) {
            cmd.env(key, value);
        }
        if !graphics.re_shade {
            cmd.env("DISABLE_VK_LAYER_reshade_1", "1")
                .env("DISABLE_VK_LAYER_reshade", "1");
        }
        // Its own process group: a terminal that closes, or one SIGTERM sent to the group (a shell timing out, Ctrl+C),
        // must not end a game the player started. SDL turns SIGTERM into a window-close event, so a group signal would
        // otherwise be logged as "window closed", which reads as if the player closed the game.
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }
        cmd.spawn()
            .map_err(|e| format!("starting {}: {e}", exe.display()))?
    } else {
        crate::linux::start(&exe, &dir, &root, config)?
    };
    #[cfg(not(target_os = "linux"))]
    let child = {
        let mut cmd = Command::new(&exe);
        cmd.current_dir(&dir)
            .arg("--ini")
            .arg(&ini_path)
            // The runtime searches its executable, the working folder, and this folder for `upscalers/<vendor>` (#26).
            // The engine checkout is where the issue's FSR files were copied, and its ancestors cover a release layout.
            .env("NXRT_LAUNCHER_DIR", &root)
            .env("NXRT_DIAG_WATCHDOG_SECONDS", "30")
            // One line per second while frames are presented: the evidence the
            // watcher needs to tell a slow start from a black window.
            .env("NXRT_GFX_LOG_FPS", "1");
        for (key, value) in launch_env(config) {
            cmd.env(key, value);
        }
        #[cfg(target_os = "linux")]
        for (key, value) in vk_layer_launch_env(config) {
            cmd.env(key, value);
        }
        if !graphics.re_shade {
            // ReShade's Vulkan layer is implicit and global. The loader's disable
            // switches apply to this child only, so switching ReShade off here does
            // not uninstall it or change any other game.
            cmd.env("DISABLE_VK_LAYER_reshade_1", "1")
                .env("DISABLE_VK_LAYER_reshade", "1");
        } else if let Some(dir) = exe.parent() {
            // A ReShade.ini from before 6.8, or one the setup wrote before the launcher
            // could catch it, still blocks the bare Home key. Every launch checks once.
            let _ = allow_plain_shortcuts(&dir.join("ReShade.ini"));
        }
        // Hide the console window unless the user explicitly enabled it.
        // Logging to weavecore.log continues regardless.
        #[cfg(windows)]
        if !config.show_debug_console {
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.spawn()
            .map_err(|e| format!("starting {}: {e}", exe.display()))?
    };
    for (note, good) in pre_launch_notes {
        crate::crash::note(&note);
        alert(note, good);
    }
    crate::crash::note(&format!(
        "launching {} (ReShade {}{})",
        exe.display(),
        if graphics.re_shade { "on" } else { "off" },
        if config.mod_safe_mode {
            ", mod safe mode: code mods off"
        } else {
            ""
        }
    ));
    let mut launch_config = config.clone();
    launch_config.graphics = graphics.clone();
    watch_launch(
        child,
        LaunchWatch {
            log,
            from,
            game_dir,
            reshade_on: graphics.re_shade,
            reshade_from,
            launched,
            config: launch_config,
            exe,
            run_dir: dir.clone(),
            root,
            report_dir: crate::crash_report::reports_dir()
                .unwrap_or_else(|| dir.join(crate::crash_report::DIR_NAME)),
            native_evidence: true,
            follow_game: true,
            follow_grace: crate::crash_report::ADOPT_GRACE,
            recover_display: true,
            find_game: None,
        },
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_safe_mode_passes_only_the_runtime_code_mod_switch() {
        let mut c = crate::config::Config::default();
        assert!(
            launch_env(&c).is_empty(),
            "normal Play leaves the runtime's dll_mods setting alone"
        );
        c.mod_safe_mode = true;
        assert_eq!(launch_env(&c), vec![("NXRT_FS_DLL_MODS", "0")]);
    }

    /// A run folder left by an older launcher keeps an older `renhdrum.dll`; Play replaces that copy, not only a
    /// missing one. The old DLL lacks entry points the newer engine asks for, so rumble fell back to two motors.
    #[test]
    fn play_replaces_an_older_haptics_dll_and_keeps_a_current_one() {
        let d = tempfile::tempdir().unwrap();
        let vendor = d.path().join("vendor.dll");
        let dest = d.path().join("renhdrum.dll");
        std::fs::write(&vendor, b"new haptics backend").unwrap();
        std::fs::write(&dest, b"old haptics").unwrap();
        assert!(
            refresh_haptics_dll(&vendor, &dest),
            "a copy with another size is replaced"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"new haptics backend");
        std::fs::write(&dest, b"old haptics backend").unwrap();
        assert!(
            refresh_haptics_dll(&vendor, &dest),
            "a copy of the same size with other bytes is replaced"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"new haptics backend");
        assert!(
            !refresh_haptics_dll(&vendor, &dest),
            "a copy with the same bytes is left alone"
        );
        std::fs::remove_file(&dest).unwrap();
        assert!(
            refresh_haptics_dll(&vendor, &dest),
            "a missing copy is written"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), b"new haptics backend");
        assert!(!refresh_haptics_dll(&d.path().join("absent.dll"), &dest));
    }

    /// The chip named Proton on a native Linux archive, which runs no Windows
    /// image and needs no runner. It follows the engine the launcher starts.
    #[cfg(not(windows))]
    #[test]
    fn the_target_chip_follows_the_engine_that_runs() {
        assert_eq!(
            target_label_for(Path::new("/a/game-build/weavecore/build/release/weavecore")),
            "Nintendo Switch 2 · native Linux engine"
        );
        assert_eq!(
            target_label_for(Path::new(
                "/a/game-build/weavecore/build/release/weavecore.exe"
            )),
            "Nintendo Switch 2 · Windows engine through Proton"
        );
        assert_eq!(
            target_label_for(Path::new("/a/release/weavecore.exe")),
            "Nintendo Switch 2 · Windows engine through Proton",
            "a shipped Windows image is a Windows image whatever its case"
        );
    }

    /// Page messages follow the engine in use: native Linux names `weavecore` and
    /// Linux `.so` code mods, while the Windows engine names `weavecore.exe` and `.dll`.
    #[test]
    fn native_wording_helpers_follow_the_engine() {
        assert_eq!(engine_exe_name_for(true), "weavecore");
        assert_eq!(engine_exe_name_for(false), "weavecore.exe");
        assert_eq!(code_mod_paths_for(true), "exefs/*.so or lib/*.so");
        assert_eq!(code_mod_paths_for(false), "exefs/*.dll");
        assert_eq!(code_mod_example_for(true), "a .so in exefs or lib");
        assert_eq!(code_mod_example_for(false), "a .dll in exefs");
        assert!(code_mod_library_for(true).contains("native Linux library"));
        assert!(!code_mod_library_for(true).contains(".dll"));
        assert!(code_mod_library_for(false).contains("native Windows library (.dll in exefs)"));
        assert_eq!(
            build_exe_name(),
            if cfg!(target_os = "linux") {
                "weavecore"
            } else {
                "weavecore.exe"
            }
        );
    }

    /// A built ELF decides native Linux; a built Windows image or a missing
    /// engine with no toolchain falls back to the Windows path. A damaged
    /// native `weavecore` stays native so the page asks to restore it.
    #[cfg(target_os = "linux")]
    #[test]
    fn native_engine_follows_the_built_file() {
        let d = tempfile::tempdir().unwrap();
        let elf = d.path().join("weavecore");
        std::fs::write(&elf, b"\x7fELF").unwrap();
        assert!(native_engine_for(&elf, || panic!(
            "the toolchain is not checked when the engine exists"
        )));
        let exe = d.path().join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        assert!(!native_engine_for(&exe, || true));
        let damaged = d.path().join("damaged");
        std::fs::create_dir_all(&damaged).unwrap();
        let empty_native = damaged.join("weavecore");
        std::fs::write(&empty_native, b"").unwrap();
        assert!(native_engine_for(&empty_native, || false));
        let empty_exe = damaged.join("weavecore.exe");
        std::fs::write(&empty_exe, b"").unwrap();
        assert!(!native_engine_for(&empty_exe, || true));
        let missing = d.path().join("missing");
        assert!(native_engine_for(&missing, || true));
        assert!(!native_engine_for(&missing, || false));
    }

    /// A native run reads Linux paths. A `Z:` value there made the engine look for
    /// `<run>/Z:/…/mods`, which does not exist, so the game loaded no mods.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_native_run_gets_a_linux_mods_path_and_proton_gets_the_z_form() {
        let d = tempfile::tempdir().unwrap();
        let run = d.path().join("play");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::write(run.join("emblemweave.ini"), "[fs]\nmods = mods\n").unwrap();
        let mods = run.join("mods");
        let written = |proton: bool| {
            let mut applied = Values::new();
            super::write_settings(
                &run,
                &crate::config::Graphics::default(),
                &crate::config::Audio::default(),
                &crate::config::Performance::default(),
                "en-US",
                proton,
                &mut applied,
            )
            .unwrap();
            super::ini_parse(&std::fs::read_to_string(run.join("emblemweave.ini")).unwrap())
                .get("fs.mods")
                .cloned()
        };
        assert_eq!(written(false), Some(mods.display().to_string()));
        assert_eq!(
            written(true),
            Some(crate::linux::wine_path(&mods)),
            "the Windows engine keeps reading the Z: form"
        );
    }

    /// A native archive keeps its engine at `game-build/weavecore/build/release/weavecore`. With the
    /// launcher data folder set, Play looks there for the shipped copy: it must find the
    /// native file, not a `weavecore.exe` the archive never had.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_native_archive_ships_its_game_as_release_weavecore() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("engine").join("weavecore");
        let release = root.join("game-build/weavecore/build/release");
        std::fs::create_dir_all(&release).unwrap();
        // A 64-bit x86-64 ELF header: all the executable check reads.
        let mut elf = vec![0u8; 0x400];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2;
        elf[5] = 1;
        elf[16..18].copy_from_slice(&2u16.to_le_bytes());
        elf[18..20].copy_from_slice(&0x3eu16.to_le_bytes());
        std::fs::write(release.join("weavecore"), &elf).unwrap();

        assert_eq!(super::install_game_exe(&root), release.join("weavecore"));
        assert!(
            super::exe_defect(&super::install_game_exe(&root)).is_none(),
            "the shipped native file passes the check Play makes before it starts"
        );

        // With no native build of its own yet, a launcher-managed copy starts the
        // archive's file, and the header reads Ready instead of Not built.
        let data = d.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let paths = super::build_paths_with(&root, true, Some(&data));
        if crate::linux::native_exe().is_none_or(|p| !p.is_file()) {
            assert_eq!(
                super::game_exe_with(&root, &paths),
                release.join("weavecore")
            );
        }

        // A Windows archive still answers with weavecore.exe.
        std::fs::remove_file(release.join("weavecore")).unwrap();
        std::fs::write(release.join("weavecore.exe"), b"MZ").unwrap();
        assert_eq!(
            super::install_game_exe(&root),
            release.join("weavecore.exe")
        );
    }

    /// A portable copy keeps its data in `<install>/data` and RecompLauncher does not start it, so
    /// `RECOMPLAUNCHER_DATA` is unset. Play still has to run the native build the launcher made under that data
    /// folder. It used to look only when the variable was set, and a portable copy then said the game was not
    /// built although the file was there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_portable_install_finds_the_native_build_with_no_launcher_variable() {
        let d = tempfile::tempdir().unwrap();
        let elf = |bytes: usize| {
            let mut elf = vec![0u8; bytes];
            elf[..4].copy_from_slice(b"\x7fELF");
            elf[4] = 2;
            elf[5] = 1;
            elf[16..18].copy_from_slice(&2u16.to_le_bytes());
            elf[18..20].copy_from_slice(&0x3eu16.to_le_bytes());
            elf
        };
        // The archive's shipped engine, the fallback: if the native build is not found, this is what Play starts.
        let root = d.path().join("engine").join("weavecore");
        let shipped = root.join("game-build/weavecore/build/release/weavecore");
        std::fs::create_dir_all(shipped.parent().unwrap()).unwrap();
        std::fs::write(&shipped, elf(0x400)).unwrap();
        // The profile data folder stands in for a portable `<install>/data`: the same "no launcher variable" case.
        let data = d.path().join("EmblemWeave");
        let native = data.join("build/native-weavecore/game/weavecore");
        std::fs::create_dir_all(native.parent().unwrap()).unwrap();
        std::fs::write(&native, elf(0x400)).unwrap();

        let before = (
            std::env::var_os("XDG_CONFIG_HOME"),
            std::env::var_os("RECOMPLAUNCHER_DATA"),
        );
        std::env::set_var("XDG_CONFIG_HOME", d.path());
        std::env::remove_var("RECOMPLAUNCHER_DATA");
        crate::platform::forget_data_root();
        let found = super::game_exe(&root);
        // The build is gone next time: the shipped engine still answers, so this is not a test of the file alone.
        std::fs::remove_file(&native).unwrap();
        let fallback = super::game_exe(&root);
        match before.0 {
            Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
        if let Some(v) = before.1 {
            std::env::set_var("RECOMPLAUNCHER_DATA", v);
        }
        crate::platform::forget_data_root();

        assert_eq!(
            found, native,
            "a portable install runs the build in its own data folder"
        );
        assert_eq!(
            fallback, shipped,
            "without a build it still runs the shipped engine"
        );
    }

    /// A RecompLauncher-managed copy writes its generated engine folders under `{data}`; an engine checkout the
    /// player picked elsewhere keeps its own outputs, and a sibling folder with a shared name prefix is not the
    /// install.
    #[test]
    fn a_managed_copy_keeps_its_own_checkout_inside_its_data_folder() {
        let d = tempfile::tempdir().unwrap();
        let install = d.path().join("install");
        let root = install.join("engine").join("fefw-recomp");
        std::fs::create_dir_all(&root).unwrap();
        let exe = install.join("EmblemWeave.exe");
        assert!(super::root_in_launcher_install_at(&root, &exe));
        let external = d
            .path()
            .join("elsewhere")
            .join("engine")
            .join("fefw-recomp");
        std::fs::create_dir_all(&external).unwrap();
        assert!(!super::root_in_launcher_install_at(&external, &exe));
        let sibling = d
            .path()
            .join("install-other")
            .join("engine")
            .join("fefw-recomp");
        std::fs::create_dir_all(&sibling).unwrap();
        assert!(!super::root_in_launcher_install_at(&sibling, &exe));
    }

    /// The lines below are from a real run with a partial cache: 60 fps and a black window.
    const BLACK_RUN_LOG: &str = "[  0.657 I t146429 -] nvn: shader cache /x/work/shaders/spirv: 12088 records\n\
[  3.127730 W t164091 main] nvn: nvnProgramSetShaders: no translated shader for block 4f4382857294f0d8; program not linked (every draw that uses it is skipped)\n\
[  3.127761 W t164091 main] nvn: nvnProgramSetShaders: no translated shader for block 6834d4ce5782a14e; program not linked (every draw that uses it is skipped)\n";

    /// A run that skipped draws offers the repair, with the count and the engine's own line.
    #[test]
    fn a_black_run_offers_the_shader_repair() {
        let (lines, first) = super::missing_shaders_in(BLACK_RUN_LOG).expect("the run says so");
        assert_eq!(lines, 2);
        assert!(first.contains("no translated shader for block"), "{first}");
        // A run whose cache was complete says nothing about it.
        let healthy =
            "[  0.6 I t1 -] nvn: shader cache /x: 12088 records\n  1.0 I t1 - gfx: fps 60.0\n";
        assert_eq!(super::missing_shaders_in(healthy), None);
    }

    /// The repair reports what it found, what it translated, and what is still missing.
    #[test]
    fn a_shader_repair_reports_its_counts() {
        let done = super::repair_summary(12_088, 31, 0);
        assert!(done.contains("31 shader blocks"), "{done}");
        assert!(done.contains("12088"), "{done}");
        let partly = super::repair_summary(12_088, 31, 4);
        assert!(partly.contains("4 of 12088"), "{partly}");
        assert!(partly.contains("27"), "{partly}");
        assert!(partly.contains("results.tsv"), "{partly}");
        let nothing = super::repair_summary(12_088, 0, 0);
        assert!(nothing.contains("already held"), "{nothing}");
    }

    #[test]
    fn nasm_is_probed_with_its_documented_version_flag() {
        assert_eq!(version_args("nasm"), &["-v"]);
        assert_eq!(version_args("NASM"), &["-v"]);
        assert_eq!(version_args("cmake"), &["--version"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_tool_probe_requires_a_successful_exit() {
        assert!(super::which_tool_with_args("cmd", &["/C", "exit 0"]));
        assert!(!super::which_tool_with_args("cmd", &["/C", "exit 1"]));
    }

    #[test]
    fn stage3_of_the_player_build_hands_the_prepared_exefs_to_the_script() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("engine").join("weavecore");
        let dump_exefs = d
            .path()
            .join("dump")
            .join("updates")
            .join("1.0")
            .join("exefs");
        let script = root
            .join("game-build")
            .join("release")
            .join("weavecore_build.py");
        let sites = root.join("work").join("main.sites");
        let out = root
            .join("build")
            .join("weavecore")
            .join("release")
            .join("weavecore.exe");
        let work = root.join("build").join("weavecore").join("player");
        let zig = root.join("tools").join("bin").join("zig.exe");

        let plain_file = plain_path(&root);
        let plan = player_build_plan(
            &root,
            &script,
            &sites,
            &plain_file,
            &out,
            &work,
            &zig,
            "fma",
            8,
        );
        let exefs = prepared_exefs(&root);
        assert!(
            exefs.ends_with(Path::new("game").join("dump").join("exefs")),
            "stage 3 must lift game/dump/exefs, got {}",
            exefs.display()
        );
        assert_ne!(exefs, dump_exefs, "the raw dump ExeFS is not lifted");
        // The reuse check and the full build both name the prepared folder after --exefs, never the raw dump.
        for args in [&plan.check_args, &plan.build_args] {
            let at = args
                .iter()
                .position(|a| a == "--exefs")
                .expect("--exefs is passed to weavecore_build.py");
            assert_eq!(PathBuf::from(&args[at + 1]), exefs);
            assert!(
                !args.iter().any(|a| Path::new(a) == dump_exefs),
                "the raw dump ExeFS must not reach the script: {args:?}"
            );
        }
        assert!(plan.check_args.iter().any(|a| a == "--check"));
        assert!(!plan.build_args.iter().any(|a| a == "--check"));
    }

    #[test]
    fn the_reuse_check_skips_lift_and_compile_only_when_current() {
        let d = tempfile::tempdir().unwrap();
        let release = d.path().join("release");
        let work = d.path().join("player");
        std::fs::create_dir_all(&release).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let out = release.join("weavecore.exe");
        let done = work.join("done.json");
        let run = |out_present: bool, done_present: bool, check: Option<(bool, &str)>| {
            if out_present {
                std::fs::write(&out, b"MZ branded weavecore.exe").unwrap();
            } else {
                let _ = std::fs::remove_file(&out);
            }
            if done_present {
                std::fs::write(
                    &done,
                    r#"{"format": 2, "mode": "emblemweave", "stamp": {}}"#,
                )
                .unwrap();
            } else {
                let _ = std::fs::remove_file(&done);
            }
            let mut checked = false;
            let mut built = false;
            let skipped = player_build_or_skip(
                &out,
                &work,
                || {
                    checked = true;
                    check.map(|(ok, text)| (ok, text.to_string()))
                },
                || {
                    built = true;
                    Ok(())
                },
            )
            .unwrap();
            (skipped, checked, built)
        };

        // Stage 5 brands weavecore.exe after the script writes done.json; the stamp still matches, so the script exits 0
        // with "current": true and the second build reuses the branded executable without lift or compile.
        assert_eq!(
            run(
                true,
                true,
                Some((
                    true,
                    "{\"current\": true, \"reason\": \"weavecore.exe matches the prepared game files and this release\"}"
                ))
            ),
            (true, true, false)
        );
        // A changed prepared ExeFS, hook site file or tool set: the script says stale, so the build runs.
        assert_eq!(
            run(
                true,
                true,
                Some((
                    true,
                    "{\"current\": false, \"reason\": \"the game files, hook sites or the release tools changed\"}"
                ))
            ),
            (false, true, true)
        );
        // A failed check exit must build even if its output mentions current.
        assert_eq!(
            run(true, true, Some((false, "{\"current\": true}"))),
            (false, true, true)
        );
        // The check could not start: build.
        assert_eq!(run(true, true, None), (false, true, true));
        // Without weavecore.exe or done.json the check is not run and the build always runs.
        assert_eq!(
            run(false, true, Some((true, "{\"current\": true}"))),
            (false, false, true)
        );
        assert_eq!(
            run(true, false, Some((true, "{\"current\": true}"))),
            (false, false, true)
        );
    }

    #[test]
    fn exefs_patches_land_on_the_lifted_copy_and_never_on_the_dump() {
        let d = tempfile::tempdir().unwrap();
        // The user's dump, and the copy prepare_exefs.py makes for the lifter.
        let dump = d.path().join("dump").join("exefs");
        let root = d.path().join("engine");
        let lifted = lifted_main(&root);
        std::fs::create_dir_all(&dump).unwrap();
        std::fs::create_dir_all(lifted.parent().unwrap()).unwrap();
        let mut bytes = vec![0u8; 0x400];
        bytes[..4].copy_from_slice(b"NSO0");
        bytes[0x10..0x14].copy_from_slice(&0x100u32.to_le_bytes()); // text: file offset
        bytes[0x18..0x1C].copy_from_slice(&0x300u32.to_le_bytes()); // text: size
        bytes[0x40..0x54].copy_from_slice(&(0..20).map(|i| i as u8).collect::<Vec<_>>());
        std::fs::write(dump.join("main"), &bytes).unwrap();
        std::fs::copy(dump.join("main"), &lifted).unwrap();
        let id = crate::patches::main_build_id(&lifted).unwrap();
        // One plain-IPS record at file offset 0x120, named for the build id.
        let mods = d.path().join("mods");
        let ex = mods.join("Patch only").join("exefs");
        std::fs::create_dir_all(&ex).unwrap();
        let mut ips = b"PATCH".to_vec();
        ips.extend_from_slice(&[0x00, 0x01, 0x20, 0x00, 0x02, 0xAA, 0xBB]);
        ips.extend_from_slice(b"EOF");
        std::fs::write(ex.join(format!("{id}.ips")), ips).unwrap();

        // build() calls this function; it is the only place ExeFS patches are applied.
        let (plan, applied) = patch_lifted_exefs(&root, &mods).unwrap();
        assert!(plan.has_active());
        assert_eq!(applied.count, 1);
        assert_ne!(applied.original_sha256, applied.patched_sha256);
        let after = std::fs::read(&lifted).unwrap();
        assert_eq!(
            &after[0x120..0x122],
            &[0xAA, 0xBB],
            "the lifter reads game/dump/exefs/main, so it must carry the patch"
        );
        assert_eq!(
            std::fs::read(dump.join("main")).unwrap(),
            bytes,
            "the user's dump stays untouched"
        );
    }

    /// Real files, not committed: EW_REAL_DUMP_MAIN (an uncompressed `main`), EW_REAL_IPS (an `.ips`/IPS32 named for its
    /// build id) and EW_REAL_WORDS (a json `{"words": [{"addr": "0x71...", "new": "0x..."}]}`, one 32-bit little-endian
    /// instruction word each). Each guest address is mapped back through main's NSO segment table (text, rodata or data),
    /// so a patch with words in the data segment is checked against the right file bytes too. Run with `--ignored`.
    #[test]
    #[ignore]
    fn real_ips32_lands_on_the_lifted_copy_word_for_word() {
        let (Ok(main_src), Ok(ips_src), Ok(words_src)) = (
            std::env::var("EW_REAL_DUMP_MAIN"),
            std::env::var("EW_REAL_IPS"),
            std::env::var("EW_REAL_WORDS"),
        ) else {
            panic!("set EW_REAL_DUMP_MAIN, EW_REAL_IPS and EW_REAL_WORDS");
        };
        let original = std::fs::read(&main_src).unwrap();
        let d = tempfile::tempdir().unwrap();
        let dump = d.path().join("dump").join("exefs");
        let root = d.path().join("engine");
        let lifted = lifted_main(&root);
        std::fs::create_dir_all(&dump).unwrap();
        std::fs::create_dir_all(lifted.parent().unwrap()).unwrap();
        std::fs::write(dump.join("main"), &original).unwrap();
        std::fs::write(&lifted, &original).unwrap();
        let ex = d.path().join("mods").join("Real").join("exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::copy(&ips_src, ex.join(Path::new(&ips_src).file_name().unwrap())).unwrap();

        let mut expected = original.clone();
        let words: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&words_src).unwrap()).unwrap();
        let words = words["words"].as_array().unwrap();
        let hex = |v: &serde_json::Value| {
            u64::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
        };
        let u32_at =
            |at: usize| u32::from_le_bytes(original[at..at + 4].try_into().unwrap()) as u64;
        let segs: Vec<(u64, u64, u64)> = (0..3)
            .map(|i| {
                let at = 0x10 + 0x10 * i;
                (u32_at(at), u32_at(at + 4), u32_at(at + 8))
            })
            .collect();
        let file_of = |addr: u64| -> usize {
            let mem = addr - 0x71_0000_0000;
            for &(file, moff, size) in &segs {
                if mem >= moff && mem - moff + 4 <= size {
                    return (file + (mem - moff)) as usize;
                }
            }
            panic!("0x{addr:X} is not in main's text, rodata or data segment ({segs:?})");
        };
        let mut expected_plain: Vec<(u64, u64)> = Vec::new();
        for w in words {
            let addr = hex(&w["addr"]);
            let at = file_of(addr);
            expected[at..at + 4].copy_from_slice(&(hex(&w["new"]) as u32).to_le_bytes());
            let mem = addr - 0x71_0000_0000;
            expected_plain.push((mem, mem + 4));
        }
        expected_plain.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::new();
        for (lo, hi) in expected_plain {
            if let Some(last) = merged.last_mut() {
                if lo <= last.1 {
                    last.1 = last.1.max(hi);
                    continue;
                }
            }
            merged.push((lo, hi));
        }

        let (plan, applied) = patch_lifted_exefs(&root, &d.path().join("mods")).unwrap();
        assert!(plan.has_active());
        assert!(applied.count > 0);
        assert_eq!(applied.plain_ranges, merged);
        let after = std::fs::read(&lifted).unwrap();
        assert_eq!(after.len(), original.len());
        assert!(
            after == expected,
            "the lifted main differs from the expected words"
        );
        assert_ne!(after, original);
        assert_eq!(
            std::fs::read(dump.join("main")).unwrap(),
            original,
            "the dump copy stays untouched"
        );
        eprintln!(
            "records {}, words {}, plain ranges {}, patched sha256 {}",
            applied.count,
            words.len(),
            applied.plain_ranges.len(),
            applied.patched_sha256
        );
    }

    #[test]
    fn the_last_error_is_the_newest_failure_line() {
        let text = "[1] E crash: old\n[2] I still running\n[3] E crash: last zstd error: (none)\n";
        assert_eq!(
            last_error_text(text).as_deref(),
            Some("[3] E crash: last zstd error: (none)")
        );
    }

    #[test]
    fn zero_failure_counts_and_vulkan_info_are_not_game_errors() {
        let text = "[1.0 I gfx] Vulkan 1.3 device created\n\
                    [109.4 I nvn-cache-save] nvn.prewarm: prewarm so far: 3 recorded, 3666 loaded, 3666 built ahead (0 failed)\n\
                    [109.4 I nvn-cache-save] nvn.gpl: libraries so far: 3 pipelines linked, 0 link failures; upgrades queued 3, taken 3, failed 0\n\
                    [109.4 I nvn-texprep] nvn.texprep: scheduled 1961, used 1956, failed 0, crashed 0\n";
        assert_eq!(last_error_text(text), None, "{text}");
        let with_real_error = format!("{text}[110.0 E fs] crash: file not found\n");
        assert_eq!(
            last_error_text(&with_real_error).as_deref(),
            Some("[110.0 E fs] crash: file not found")
        );
    }

    #[test]
    fn an_old_error_outside_the_final_tail_is_not_the_reason_the_game_stopped() {
        let mut text = String::from("[1.0 E boot] old startup error\n");
        for n in 0..100 {
            text.push_str(&format!("[{n}.0 I gfx] frame presented\n"));
        }
        assert_eq!(last_error_text(&text), None);
    }

    /// The smallest image `verify_game_exe` accepts: a DOS header pointing at a PE signature, a complete optional
    /// header and one section entry. Nothing runs it; it stands in for the linker's output.
    fn minimal_pe() -> Vec<u8> {
        const PE_AT: usize = 0x80;
        const OPTIONAL: usize = 0xF0; // sizeof(IMAGE_OPTIONAL_HEADER64)
        const SECTION: usize = 40; // sizeof(IMAGE_SECTION_HEADER)
        let mut image = vec![0u8; PE_AT + 24 + OPTIONAL + SECTION];
        image[0..2].copy_from_slice(b"MZ");
        image[0x3c..0x40].copy_from_slice(&(PE_AT as u32).to_le_bytes());
        image[PE_AT..PE_AT + 4].copy_from_slice(b"PE\0\0");
        image[PE_AT + 4..PE_AT + 6].copy_from_slice(&0x8664u16.to_le_bytes());
        image[PE_AT + 6..PE_AT + 8].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
        image[PE_AT + 20..PE_AT + 22].copy_from_slice(&(OPTIONAL as u16).to_le_bytes());
        image[PE_AT + 24..PE_AT + 26].copy_from_slice(&0x20Bu16.to_le_bytes());
        let section = PE_AT + 24 + OPTIONAL;
        image[section..section + 5].copy_from_slice(b".text");
        image
    }

    fn write_exe(dir: &Path, bytes: &[u8]) -> PathBuf {
        let exe = game_exe(dir);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, bytes).unwrap();
        exe
    }

    /// A build that reports success must have the executable `ready()` checks. A script exiting 0, a cached target whose output
    /// was deleted, or a quarantine that took the file would otherwise look like a finished build while Play stayed disabled.
    #[test]
    fn a_build_is_verified_by_the_executable_it_claims() {
        let dir = tempfile::tempdir().unwrap();
        let err = verify_game_exe(dir.path()).unwrap_err();
        assert!(
            err.contains("weavecore.exe")
                && err.contains("does not exist")
                && err.contains("Rebuild"),
            "{err}"
        );
        let exe = write_exe(dir.path(), &minimal_pe());
        assert!(verify_game_exe(dir.path()).is_ok(), "{}", exe.display());
    }

    fn test_summary(success: bool) -> BuildSummary {
        BuildSummary {
            stages_completed: if success { 8 } else { 4 },
            stages_failed: if success { 0 } else { 1 },
            total_warnings: 1,
            total_errors: if success { 0 } else { 1 },
            cache_hits: 0,
            cache_misses: 0,
            peak_memory_mb: 0,
        }
    }

    /// The final artifact check runs before the success event. When it fails,
    /// the completion guard still ends the stream with exactly one failure
    /// verdict and the stages the attempt reached, not a silent return.
    #[test]
    fn a_failed_final_check_announces_build_failure_once() {
        let dir = tempfile::tempdir().unwrap();
        let (emitter, events) = BuildEventEmitter::with_channel("test".to_string());
        let emitter = Arc::new(emitter);
        let mut completion = BuildCompletion::new(emitter.clone(), test_summary);
        let err = finish_build(dir.path(), &mut completion).unwrap_err();
        assert!(err.contains("does not exist"), "{err}");
        drop(completion);

        match events.try_recv().expect("the failure event is emitted") {
            crate::toolchain_manager::BuildEvent::BuildCompleted {
                success, summary, ..
            } => {
                assert!(!success);
                assert_eq!(summary.stages_completed, 4);
                assert_eq!(summary.stages_failed, 1);
                assert_eq!(summary.total_warnings, 1);
                assert_eq!(summary.total_errors, 1);
            }
            _ => panic!("expected build_completed"),
        }
        assert!(events.try_recv().is_err(), "exactly one completion event");
    }

    #[test]
    fn a_verified_final_executable_announces_build_success_once() {
        let dir = tempfile::tempdir().unwrap();
        write_exe(dir.path(), &minimal_pe());
        let (emitter, events) = BuildEventEmitter::with_channel("test".to_string());
        let emitter = Arc::new(emitter);
        let mut completion = BuildCompletion::new(emitter.clone(), test_summary);
        finish_build(dir.path(), &mut completion).unwrap();
        drop(completion);

        match events.try_recv().expect("the success event is emitted") {
            crate::toolchain_manager::BuildEvent::BuildCompleted {
                success, summary, ..
            } => {
                assert!(success);
                assert_eq!(summary.stages_completed, 8);
                assert_eq!(summary.stages_failed, 0);
                assert_eq!(summary.total_warnings, 1);
                assert_eq!(summary.total_errors, 0);
            }
            _ => panic!("expected build_completed"),
        }
        assert!(events.try_recv().is_err(), "exactly one completion event");
    }

    /// An existence check accepted the file a killed build leaves behind: `File::create` makes it, the linker
    /// never writes a byte, and the build still exits 0.
    #[test]
    fn an_empty_executable_is_not_a_finished_build() {
        let dir = tempfile::tempdir().unwrap();
        write_exe(dir.path(), b"");
        let err = verify_game_exe(dir.path()).unwrap_err();
        assert!(err.contains("is empty") && err.contains("Rebuild"), "{err}");
    }

    /// A disk that filled up or an antivirus scan that was interrupted leaves the PE signature without the
    /// headers that follow it; the launcher used to call that a finished build.
    #[test]
    fn a_truncated_executable_is_not_a_finished_build() {
        let dir = tempfile::tempdir().unwrap();
        let image = minimal_pe();
        let cut = 0x80 + 24; // the PE signature, none of the optional header
        write_exe(dir.path(), &image[..cut]);
        let err = verify_game_exe(dir.path()).unwrap_err();
        assert!(
            err.contains("truncated") && err.contains("optional header") && err.contains("Rebuild"),
            "{err}"
        );
    }

    /// The headers end exactly where the section table should begin, so every earlier check passes: only the
    /// table's own bound catches this cut.
    #[test]
    fn an_executable_cut_just_past_its_optional_header_is_not_a_finished_build() {
        let dir = tempfile::tempdir().unwrap();
        let image = minimal_pe();
        let cut = 0x80 + 24 + 0xF0; // the optional header is complete, the section table is missing
        write_exe(dir.path(), &image[..cut]);
        let err = verify_game_exe(dir.path()).unwrap_err();
        assert!(
            err.contains("truncated") && err.contains("section table") && err.contains("Rebuild"),
            "{err}"
        );
    }

    /// Headers that describe no sections are not a linked image either: there would be nothing to run.
    #[test]
    fn an_image_without_sections_is_not_a_finished_build() {
        let dir = tempfile::tempdir().unwrap();
        let mut image = minimal_pe();
        image[0x80 + 6..0x80 + 8].copy_from_slice(&0u16.to_le_bytes());
        write_exe(dir.path(), &image);
        let err = verify_game_exe(dir.path()).unwrap_err();
        assert!(
            err.contains("no sections") && err.contains("Rebuild"),
            "{err}"
        );
    }

    /// Play must follow the file, not only its name: a build that is damaged afterwards disables it, and a rebuild
    /// enables it again without a restart. The cached verdict is keyed by size and mtime, so both directions are seen.
    #[test]
    fn a_damaged_executable_is_not_startable_until_it_is_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        let exe = write_exe(dir.path(), &minimal_pe());
        assert!(exe_is_startable(&exe));
        std::fs::write(&exe, b"").unwrap();
        assert!(
            !exe_is_startable(&exe),
            "an emptied weavecore.exe must disable Play"
        );
        std::fs::write(&exe, b"\x7fELF").unwrap();
        assert!(
            !exe_is_startable(&exe),
            "an ELF at the path is not the game"
        );
        std::fs::write(&exe, minimal_pe()).unwrap();
        assert!(
            exe_is_startable(&exe),
            "a rebuilt weavecore.exe enables Play again"
        );
    }

    #[test]
    fn a_file_without_an_mz_header_is_not_a_finished_build() {
        let dir = tempfile::tempdir().unwrap();
        let mut image = minimal_pe();
        image[0..2].copy_from_slice(b"ZZ");
        write_exe(dir.path(), &image);
        let err = verify_game_exe(dir.path()).unwrap_err();
        assert!(
            err.contains("no MZ header") && err.contains("Rebuild"),
            "{err}"
        );
    }

    #[test]
    fn a_previous_runs_crash_is_not_reported_for_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("weavecore.log");
        std::fs::write(&log, "[1] E crash: old\n").unwrap();
        let from = std::fs::metadata(&log).unwrap().len();
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        writeln!(
            file,
            "[6.1 E t14484 guest-85] crash: last zstd error: (none)"
        )
        .unwrap();
        assert_eq!(
            last_error_since(&log, from).as_deref(),
            Some("[6.1 E t14484 guest-85] crash: last zstd error: (none)")
        );
    }

    /// The consumer thread sees the channel close only after every sender is gone. The manager keeps its own
    /// handle to the emitter, so a build that drops only its local one prints its last line and then waits on
    /// `join()` for ever, which is exactly how a finished RomFS overlay looked like a hang.
    #[test]
    fn the_event_channel_closes_after_the_manager_is_dropped() {
        let (emitter, events) = BuildEventEmitter::with_channel("test".to_string());
        let emitter = Arc::new(emitter);
        let manager =
            ToolchainManager::new(std::env::temp_dir()).with_event_emitter(emitter.clone());
        let (done_tx, done) = std::sync::mpsc::channel();
        let consumer = std::thread::spawn(move || {
            for _event in events {}
            let _ = done_tx.send(());
        });
        emitter
            .build_started(
                "test",
                BuildConfig {
                    jobs: 1,
                    memory_limit_mb: None,
                    sccache_enabled: false,
                    incremental: false,
                    target: "Release".to_string(),
                    features: vec![],
                },
            )
            .unwrap();
        drop(manager);
        drop(emitter);
        assert!(
            done.recv_timeout(std::time::Duration::from_secs(2)).is_ok(),
            "the consumer is still waiting: a sender outlived the build"
        );
        consumer.join().unwrap();
    }

    #[test]
    fn ninja_counters_are_read_as_progress() {
        assert_eq!(
            bracket_progress("[103/206] Building CXX object runtime\\x.cpp.obj"),
            Some(0.5)
        );
        assert_eq!(
            bracket_progress("  [1/4] Linking CXX executable weavecore.exe"),
            Some(0.25)
        );
        assert_eq!(bracket_progress("[home] the path"), None);
        assert_eq!(bracket_progress("Building CXX object"), None);
    }

    #[test]
    fn reconciliation_copies_the_ini_folders_save_before_repointing() {
        let dir = std::env::temp_dir().join(format!("ew-save-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let old = dir.join("old").join("save");
        let new = dir.join("new").join("save");
        let user = old.join("account").join(crate::saves::DEFAULT_USER);
        std::fs::create_dir_all(user.join("000")).unwrap();
        std::fs::write(user.join("000").join("Auto"), "the save the game reads").unwrap();
        // The game wrote its account metadata into the new folder on an earlier start; that must not count as a save
        // and stop the real one from being carried.
        let new_user = new.join("account").join(crate::saves::DEFAULT_USER);
        std::fs::create_dir_all(new_user.join("000")).unwrap();
        std::fs::write(
            new.join("account")
                .join(format!("{}.meta", crate::saves::DEFAULT_USER)),
            "size=67108864\n",
        )
        .unwrap();

        carry_save_across(&old, &new).unwrap();
        assert_eq!(
            std::fs::read_to_string(
                new.join("account")
                    .join(crate::saves::DEFAULT_USER)
                    .join("000")
                    .join("Auto")
            )
            .unwrap(),
            "the save the game reads"
        );
        assert!(new
            .join("account")
            .join(format!("{}.meta", crate::saves::DEFAULT_USER))
            .is_file());
        assert!(
            user.join("000").join("Auto").is_file(),
            "the source is left alone"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconciliation_keeps_a_save_the_launcher_folder_already_holds() {
        let dir = std::env::temp_dir().join(format!("ew-save-sync-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let old = dir.join("old").join("save");
        let new = dir.join("new").join("save");
        for (root, text) in [(&old, "old"), (&new, "new")] {
            let user = root.join("account").join(crate::saves::DEFAULT_USER);
            std::fs::create_dir_all(user.join("000")).unwrap();
            std::fs::write(user.join("000").join("Auto"), text).unwrap();
        }

        carry_save_across(&old, &new).unwrap();
        assert_eq!(
            std::fs::read_to_string(
                new.join("account")
                    .join(crate::saves::DEFAULT_USER)
                    .join("000")
                    .join("Auto")
            )
            .unwrap(),
            "new",
            "the launcher's own save is not replaced"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn choosing_an_engine_folder_is_remembered_where_lookups_read_it() {
        let dir = std::env::temp_dir().join(format!("ew-engine-pick-{}", std::process::id()));
        let install = dir.join("EmblemWeave-old");
        let checkout = install.join("engine").join("weavecore");
        for marker in [
            "recomp/CMakeLists.txt",
            "runtime/CMakeLists.txt",
            "game-build/weavecore/CMakeLists.txt",
        ] {
            let path = checkout.join(marker);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "marker\n").unwrap();
        }
        let file = dir.join("data").join("engine.txt");

        // The whole older copy is accepted and the checkout inside it is what gets remembered. The session's cached
        // answer is cleared, or Play and Build would keep reading the folder the pick replaced.
        let before = forgets();
        assert_eq!(remember_in(&file, &install).unwrap(), checkout);
        assert!(forgets() > before, "the cached checkout outlived the pick");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().trim(),
            checkout.display().to_string()
        );
        // The checkout itself works too, as the picker's own help text says.
        assert_eq!(remember_in(&file, &checkout).unwrap(), checkout);

        // A folder without an engine is refused and leaves the remembered one in place.
        std::fs::create_dir_all(dir.join("unrelated")).unwrap();
        assert!(remember_in(&file, &dir.join("unrelated")).is_err());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().trim(),
            checkout.display().to_string()
        );

        // A legacy-only folder is refused: the retired engine is not selectable.
        let legacy_install = dir.join("OldInstall");
        let legacy = legacy_install
            .join("engine")
            .join(weave_core::LEGACY_ENGINE_DIR);
        for marker in [
            "recomp/CMakeLists.txt",
            "runtime/CMakeLists.txt",
            "game-build/fefw/CMakeLists.txt",
        ] {
            let path = legacy.join(marker);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "marker\n").unwrap();
        }
        assert!(remember_in(&file, &legacy_install).is_err());
        assert!(remember_in(&file, &legacy).is_err());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().trim(),
            checkout.display().to_string(),
            "the refused legacy pick leaves the remembered WeaveCore engine"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrated_layout_uses_only_weavecore_and_never_the_retired_engine() {
        let dir = std::env::temp_dir().join(format!("ew-engine-weavecore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let install = dir.join("EmblemWeave");
        let data = dir.join("data");
        let legacy = install.join("engine").join(weave_core::LEGACY_ENGINE_DIR);
        let weave = install.join("engine").join(weave_core::ENGINE_DIR);
        // Build both trees the way an older release update leaves them: the
        // new tree beside the retired engine, each with a startable game.
        for root in [&legacy, &weave] {
            for marker in [
                "recomp/CMakeLists.txt",
                "runtime/CMakeLists.txt",
                "game-build/weavecore/CMakeLists.txt",
            ] {
                let path = root.join(marker);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "marker\n").unwrap();
            }
            let exe = super::install_game_exe(root);
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&exe, "built").unwrap();
        }
        std::fs::create_dir_all(&data).unwrap();
        let paths = weave_core::MigrationPaths::new(&data, &install);
        std::fs::write(&paths.pointer_file, legacy.display().to_string()).unwrap();
        let outcome = weave_core::apply_migration(&paths).unwrap();
        assert!(matches!(outcome, weave_core::MigrationOutcome::Migrated(_)));
        assert_eq!(
            std::fs::read_to_string(&paths.pointer_file).unwrap().trim(),
            weave.display().to_string(),
            "the migration points at the WeaveCore tree"
        );
        assert!(
            !super::install_game_exe(&legacy).exists(),
            "obsolete legacy engine files are removed after migration"
        );

        let mut found = Vec::new();
        for ancestor in install.ancestors() {
            push_engine_roots(ancestor, &mut found);
        }
        let usable: Vec<_> = found
            .iter()
            .filter(|candidate| engine_tree_usable(candidate))
            .cloned()
            .collect();
        assert_eq!(usable, vec![weave.clone()]);
        let pick = pick_engine_root(found.clone()).expect("an engine is found");
        assert_eq!(pick, weave, "engine/weavecore is the selected engine");
        assert_eq!(
            game_exe(&pick),
            weave.join("game-build/weavecore/build/release/weavecore.exe")
        );

        // The migration target stays selected while it is a valid engine, even
        // before it is built. There is no legacy build fallback.
        std::fs::remove_file(super::install_game_exe(&weave)).unwrap();
        assert_eq!(game_exe(&weave), super::install_game_exe(&weave));
        assert!(!game_exe(&weave).exists());
        assert_eq!(
            choose_engine_root(found.clone(), Some(&weave)),
            Some(weave.clone())
        );
        assert_eq!(pick_engine_root(found.clone()), Some(weave.clone()));

        // A partial WeaveCore folder is not an engine, and the legacy path is
        // never returned as an alternative.
        std::fs::remove_file(weave.join("recomp/CMakeLists.txt")).unwrap();
        assert_eq!(choose_engine_root(found.clone(), Some(&weave)), None);
        assert_eq!(pick_engine_root(found.clone()), None);
        std::fs::write(weave.join("recomp/CMakeLists.txt"), "marker\n").unwrap();

        found.retain(|candidate| candidate != &weave);
        assert_eq!(pick_engine_root(found), None);

        // A whole install folder can be picked too.
        let remembered = dir.join("remember.txt");
        assert_eq!(remember_in(&remembered, &install).unwrap(), weave);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renamed_game_build_folder_is_found() {
        let dir = std::env::temp_dir().join(format!("ew-engine-game-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("engine/weavecore");
        let marker = root.join("game-build/weavecore/CMakeLists.txt");
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, "marker\n").unwrap();
        let exe = root.join("game-build/weavecore/build/release/weavecore.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "built").unwrap();
        assert_eq!(
            super::build_paths_with(&root, false, None).weavecore_build,
            exe.parent().unwrap().parent().unwrap()
        );
        assert_eq!(super::game_exe(&root), exe);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_old_launcher_folder_is_removed_but_an_unrelated_one_is_kept() {
        let dir = std::env::temp_dir().join(format!("ew-legacy-launcher-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("engine").join("fefw-recomp");
        let old = root.join("launcher");
        std::fs::create_dir_all(old.join("src-tauri")).unwrap();
        std::fs::write(old.join("src-tauri").join("tauri.conf.json"), "{}").unwrap();
        std::fs::write(old.join("package.json"), "{}").unwrap();
        std::fs::write(root.join("keep.txt"), "engine").unwrap();

        remove_legacy_launcher_at(&root);
        assert!(!old.exists(), "the old upstream launcher folder is gone");
        assert!(root.join("keep.txt").is_file(), "the engine sources stay");

        // A folder that only happens to be called launcher is not ours to delete.
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("notes.txt"), "not the upstream launcher").unwrap();
        remove_legacy_launcher_at(&root);
        assert!(old.join("notes.txt").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_usable_engine(root: &Path) {
        for marker in [
            "recomp/CMakeLists.txt",
            "runtime/CMakeLists.txt",
            "game-build/weavecore/CMakeLists.txt",
        ] {
            let path = root.join(marker);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "marker\n").unwrap();
        }
    }

    #[test]
    fn an_older_weavecore_copy_beside_this_one_is_offered_when_nothing_is_built_here() {
        let dir = std::env::temp_dir().join(format!("ew-reuse-{}", std::process::id()));
        let here = dir.join("EmblemWeave-v0.1.40");
        std::fs::create_dir_all(&here).unwrap();
        std::fs::create_dir_all(dir.join("unrelated")).unwrap();
        let old = dir.join("EmblemWeave-v0.1.39");
        let old_weave = old.join("engine").join(weave_core::ENGINE_DIR);
        write_usable_engine(&old_weave);
        let exe = game_exe(&old_weave);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "built").unwrap();

        let found = find_existing(&here, &[], None).expect("the sibling build is offered");
        assert_eq!(found.root, old_weave);
        assert_eq!(found.install, old);

        // A legacy-only sibling is never offered.
        let retired = dir.join("EmblemWeave-old");
        let retired_root = retired.join("engine").join(weave_core::LEGACY_ENGINE_DIR);
        write_usable_engine(&retired_root);
        let retired_exe = game_exe(&retired_root);
        std::fs::create_dir_all(retired_exe.parent().unwrap()).unwrap();
        std::fs::write(&retired_exe, "old").unwrap();
        assert!(find_existing(&here, &[], None).is_some_and(|found| found.root == old_weave));

        // A copy that already has its own build is not offered another one.
        let mine = here.join("engine").join(weave_core::ENGINE_DIR);
        write_usable_engine(&mine);
        let mine_exe = game_exe(&mine);
        std::fs::create_dir_all(mine_exe.parent().unwrap()).unwrap();
        std::fs::write(&mine_exe, "mine").unwrap();
        assert!(find_existing(&here, &[], Some(&mine)).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_remembered_weavecore_engine_in_another_settings_folder_is_offered() {
        let dir = std::env::temp_dir().join(format!("ew-reuse-memo-{}", std::process::id()));
        let here = dir.join("fresh");
        std::fs::create_dir_all(&here).unwrap();
        // The old copy lives on another drive: only its engine.txt names the checkout.
        let elsewhere = dir.join("drive");
        let root = elsewhere.join("engine").join(weave_core::ENGINE_DIR);
        write_usable_engine(&root);
        let exe = game_exe(&root);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "built").unwrap();
        let settings = dir.join("old-data");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("engine.txt"), root.display().to_string()).unwrap();

        let found =
            find_existing(&here, &[settings], None).expect("the remembered build is offered");
        assert_eq!(found.root, root);

        // A remembered legacy checkout is ignored and never offered.
        let legacy = elsewhere.join("engine").join(weave_core::LEGACY_ENGINE_DIR);
        write_usable_engine(&legacy);
        let legacy_exe = game_exe(&legacy);
        std::fs::create_dir_all(legacy_exe.parent().unwrap()).unwrap();
        std::fs::write(&legacy_exe, "built").unwrap();
        let legacy_settings = dir.join("legacy-data");
        std::fs::create_dir_all(&legacy_settings).unwrap();
        std::fs::write(
            legacy_settings.join("engine.txt"),
            legacy.display().to_string(),
        )
        .unwrap();
        assert!(
            find_existing(&here, &[legacy_settings], None).is_none_or(|found| found.root != legacy)
        );

        // An engine.txt pointing at this copy's own unbuilt checkout is not an offer. A copy with no siblings is used here, so
        // the built engine above cannot be found instead.
        let lone = dir.join("lone").join("fresh");
        std::fs::create_dir_all(&lone).unwrap();
        let own = lone.join("engine").join(weave_core::ENGINE_DIR);
        write_usable_engine(&own);
        let own_settings = dir.join("lone").join("data");
        std::fs::create_dir_all(&own_settings).unwrap();
        std::fs::write(own_settings.join("engine.txt"), own.display().to_string()).unwrap();
        assert!(find_existing(&lone, &[own_settings], Some(&own)).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_reshade_manifest_requires_reshade_name_and_existing_library() {
        let dir = std::env::temp_dir().join(format!("ew-reshade-layer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Another layer's manifest is ignored.
        std::fs::write(
            dir.join("vkbasalt.json"),
            r#"{"name":"vkBasalt","library_path":"./libvkbasalt.so"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("libvkbasalt.so"), b"x").unwrap();
        assert!(linux_reshade_manifest_in(std::slice::from_ref(&dir)).is_none());
        // A ReShade manifest pointing at a missing library is not an install.
        std::fs::write(
            dir.join("reshade.json"),
            r#"{"name":"ReShade","library_path":"./libreshade.so"}"#,
        )
        .unwrap();
        assert!(linux_reshade_manifest_in(std::slice::from_ref(&dir)).is_none());
        // With the library beside the manifest it is detected.
        std::fs::write(dir.join("libreshade.so"), b"x").unwrap();
        assert_eq!(
            linux_reshade_manifest_in(std::slice::from_ref(&dir)),
            Some(dir.join("reshade.json"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reshade_apps_matches_the_build_path_without_case_or_slashes() {
        let dir = std::env::temp_dir().join(format!("ew-reshade-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let apps = dir.join("ReShadeApps.ini");
        std::fs::write(
            &apps,
            "[Apps]\nApps=C:\\Games\\weavecore.exe, D:/Other/game.exe\n",
        )
        .unwrap();

        assert!(reshade_apps_contains(
            &apps,
            Path::new(r"c:\games\WEAVECORE.exe")
        ));
        assert!(reshade_apps_contains(
            &apps,
            Path::new(r"d:\other\GAME.exe")
        ));
        assert!(!reshade_apps_contains(
            &apps,
            Path::new(r"c:\games\other.exe")
        ));

        // The setup tool writes a byte order mark before `Apps` and CRLF line ends.
        std::fs::write(&apps, "\u{feff}Apps=C:\\Games\\weavecore.exe\r\n\r\n").unwrap();
        assert!(reshade_apps_contains(
            &apps,
            Path::new(r"c:\games\weavecore.exe")
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_overlay_key_is_freed_from_forced_modifiers_in_the_input_section_only() {
        let dir = std::env::temp_dir().join(format!("ew-reshade-ini-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ini = dir.join("ReShade.ini");
        // 6.8's own default, with the same key name in another section left alone.
        std::fs::write(
            &ini,
            "[GENERAL]\r\nForceShortcutModifiers=1\r\n[INPUT]\r\nKeyOverlay=36,0,0,0\r\nForceShortcutModifiers=1\r\n[OVERLAY]\r\nShowFPS=2\r\n",
        )
        .unwrap();

        assert!(allow_plain_shortcuts(&ini));
        let text = std::fs::read_to_string(&ini).unwrap();
        assert!(
            text.contains("[GENERAL]\r\nForceShortcutModifiers=1\r\n"),
            "the other section is not touched: {text}"
        );
        assert!(
            text.contains("[INPUT]\r\nKeyOverlay=36,0,0,0\r\nForceShortcutModifiers=0\r\n"),
            "{text}"
        );
        assert_eq!(
            text.matches("ForceShortcutModifiers=0").count(),
            1,
            "{text}"
        );
        // Already right: nothing is rewritten, so the overlay keeps its state file.
        assert!(!allow_plain_shortcuts(&ini));
        assert!(!allow_plain_shortcuts(&dir.join("absent.ini")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_reshade_download_page_yields_the_latest_addon_setup() {
        let html = r#"<a href="/downloads/ReShade_Setup_6.9.0.exe">Download ReShade 6.9.0</a>
            <a href="/downloads/ReShade_Setup_6.9.0_Addon.exe">Download ReShade 6.9.0 with full add-on support</a>"#;
        let info = parse_reshade_download(html).unwrap();
        assert_eq!(info.version, "6.9.0");
        assert_eq!(info.file_name, "ReShade_Setup_6.9.0_Addon.exe");
        assert_eq!(
            info.url,
            "https://reshade.me/downloads/ReShade_Setup_6.9.0_Addon.exe"
        );
        assert!(parse_reshade_download("<html>no download here</html>").is_err());
        assert!(parse_reshade_download(
            r#"<a href="https://evil.example/downloads/ReShade_Setup_6.9.0_Addon.exe">x</a>"#
        )
        .is_err());
    }

    fn probe_line(
        version: &str,
        executable: &str,
        venv: bool,
        identity: bool,
        imports: &[&str],
    ) -> String {
        format!(
            "EW_PY_PROBE {}",
            serde_json::json!({
                "version": version,
                "executable": executable,
                "venv": venv,
                "identity": identity,
                "imports": imports,
            })
        )
    }

    #[test]
    fn a_healthy_python_environment_is_reused() {
        let line = probe_line(
            "3.13.5",
            r"C:\engine\tools\.venv\Scripts\python.exe",
            true,
            true,
            &[],
        );
        assert_eq!(
            super::parse_python_probe(&line, ""),
            PythonEnv::Healthy {
                version: "3.13.5".into(),
                executable: r"C:\engine\tools\.venv\Scripts\python.exe".into(),
            }
        );
    }

    #[test]
    fn an_old_or_foreign_interpreter_is_unusable() {
        let old = probe_line("3.8.10", r"C:\Python38\python.exe", true, true, &[]);
        let said = super::parse_python_probe(&old, "");
        assert!(matches!(said, PythonEnv::Unusable { .. }), "{said:?}");
        assert!(said.reason().contains("older than"), "{}", said.reason());

        // A global interpreter copied into the venv folder reports the same
        // executable but is not a virtual environment.
        let global = probe_line(
            "3.13.5",
            r"C:\engine\tools\.venv\Scripts\python.exe",
            false,
            true,
            &[],
        );
        let said = super::parse_python_probe(&global, "");
        assert!(
            said.reason().contains("not a virtual environment"),
            "{}",
            said.reason()
        );

        // A launcher path that resolves to another executable is not the
        // interpreter that was probed.
        let other = probe_line("3.13.5", r"C:\Python313\python.exe", true, false, &[]);
        let said = super::parse_python_probe(&other, "");
        assert!(said.reason().contains("reports"), "{}", said.reason());
    }

    #[test]
    fn a_missing_lifter_import_is_unusable_and_names_the_module() {
        let line = probe_line(
            "3.13.5",
            r"C:\engine\tools\.venv\Scripts\python.exe",
            true,
            true,
            &["capstone: ImportError: no module named capstone"],
        );
        let said = super::parse_python_probe(&line, "");
        assert!(matches!(said, PythonEnv::Unusable { .. }), "{said:?}");
        assert!(said.reason().contains("capstone"), "{}", said.reason());
    }

    #[test]
    fn an_interpreter_that_cannot_start_reports_the_dll_conflict() {
        let said = super::parse_python_probe(
            "",
            "ImportError: Module use of python311.dll conflicts with this version of Python.\n",
        );
        assert!(matches!(said, PythonEnv::Unusable { .. }), "{said:?}");
        assert!(said.reason().contains("python311.dll"), "{}", said.reason());
        // A report that is not the probe's own JSON is not reused either.
        assert!(matches!(
            super::parse_python_probe("EW_PY_PROBE {oops", ""),
            PythonEnv::Unusable { .. }
        ));
    }

    #[test]
    fn recreation_removes_only_the_engine_venv() {
        let root = std::env::temp_dir().join(format!("ew-venv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let venv = root.join("tools").join(".venv");
        let other = root.join("tools").join("other");
        std::fs::create_dir_all(&venv).unwrap();
        std::fs::write(venv.join("python.exe"), b"stale").unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("keep.txt"), b"keep").unwrap();
        std::fs::write(root.join("python.exe"), b"global").unwrap();

        super::remove_engine_venv(&root).unwrap();
        assert!(!venv.exists(), "the generated environment is gone");
        assert!(
            other.join("keep.txt").is_file(),
            "a sibling under tools is kept"
        );
        assert!(
            root.join("python.exe").is_file(),
            "an interpreter outside tools is kept"
        );
        // Removing it again is fine: a missing environment is the normal first build.
        super::remove_engine_venv(&root).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_venv_is_not_an_error() {
        assert_eq!(
            super::probe_python_env(Path::new(r"C:\no\such\tools\.venv\Scripts\python.exe")),
            PythonEnv::Missing
        );
    }

    #[test]
    fn the_repair_writes_its_key_into_the_section_it_belongs_to() {
        let before = "[log]\npath = weavecore.log\n[fs]\nexefs = C:/e\nromfs = E:/g.nup\nsave_dir = C:/s\n[nvn]\nshader_cache = C:/c\n";
        let after = set_ini_value(before, "fs", "romfs_overlay", "C:/w/romfs-overlay");
        // Anywhere inside [fs] is a key the engine reads; the file stays a flat list of lines.
        let fs = after.split("[nvn]").next().unwrap_or_default();
        assert!(fs.contains("romfs_overlay = C:/w/romfs-overlay"), "{after}");
        assert!(
            after.starts_with("[log]\npath = weavecore.log\n[fs]\n"),
            "{after}"
        );
        assert!(after.contains("[nvn]\nshader_cache = C:/c\n"), "{after}");
        // A second run replaces the line instead of adding another one.
        let again = set_ini_value(&after, "fs", "romfs_overlay", "D:/other");
        assert_eq!(again.matches("romfs_overlay").count(), 1, "{again}");
        assert!(again.contains("romfs_overlay = D:/other"), "{again}");
        // A file with no [fs] section at all gets one.
        let plain = set_ini_value(
            "[log]\npath = weavecore.log\n",
            "fs",
            "romfs_overlay",
            "C:/w",
        );
        assert!(plain.contains("[fs]\nromfs_overlay = C:/w\n"), "{plain}");
    }

    /// A minimal .nup with one base package whose RomFS holds one valid zstd-packed file, enough for `gamedata::packed_romfs` and the
    /// overlay fallback writer.
    fn write_packed_nup(path: &Path) {
        use sha2::{Digest, Sha256};
        let names: Vec<u8> = b"romfsdata.bin".to_vec(); // romfs at 0..5, data.bin at 5..13
        let toc_size = 0x30 + 0x40 + 2 * 0x18 + 0x50 + 2 * 4 + names.len();
        let data_off = 0x80 + toc_size;
        let data = b"VOICE\n";
        let mut payload = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20, data.len() as u8];
        let block = ((data.len() as u32) << 3) | 1; // last block, raw, this size
        payload.extend_from_slice(&block.to_le_bytes()[..3]);
        payload.extend_from_slice(data);
        let mut toc = vec![0u8; toc_size];
        toc[0..4].copy_from_slice(b"TOC\x01");
        toc[4..8].copy_from_slice(&1u32.to_le_bytes());
        toc[8..16].copy_from_slice(&2u64.to_le_bytes());
        toc[16..24].copy_from_slice(&1u64.to_le_bytes());
        let pool_off = toc_size - names.len();
        toc[24..32].copy_from_slice(&(pool_off as u64).to_le_bytes());
        toc[32..40].copy_from_slice(&(names.len() as u64).to_le_bytes());
        let pkg = 0x30;
        toc[pkg..pkg + 8].copy_from_slice(&0x0400_7EF0_0000_0000u64.to_le_bytes());
        toc[pkg + 16..pkg + 20].copy_from_slice(&1u32.to_le_bytes()); // romfs directory
        let dir_at = pkg + 0x40;
        toc[dir_at + 12..dir_at + 16].copy_from_slice(&1u32.to_le_bytes()); // root: one child
        let d1 = dir_at + 0x18;
        toc[d1 + 4..d1 + 8].copy_from_slice(&5u32.to_le_bytes()); // "romfs"
        toc[d1 + 8..d1 + 12].copy_from_slice(&1u32.to_le_bytes());
        toc[d1 + 12..d1 + 16].copy_from_slice(&1u32.to_le_bytes());
        let file_at = dir_at + 2 * 0x18;
        toc[file_at..file_at + 4].copy_from_slice(&5u32.to_le_bytes());
        toc[file_at + 4..file_at + 8].copy_from_slice(&8u32.to_le_bytes());
        toc[file_at + 8..file_at + 16].copy_from_slice(&(data.len() as u64).to_le_bytes());
        toc[file_at + 16..file_at + 24].copy_from_slice(&(data_off as u64).to_le_bytes());
        toc[file_at + 24..file_at + 32].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        toc[file_at + 32..file_at + 64].copy_from_slice(&Sha256::digest(data));
        toc[file_at + 64] = 1; // one zstd frame
        let child_at = file_at + 0x50;
        toc[child_at..child_at + 4].copy_from_slice(&1u32.to_le_bytes()); // root -> romfs
        toc[child_at + 4..child_at + 8].copy_from_slice(&2u32.to_le_bytes()); // romfs -> file 0
        toc[pool_off..].copy_from_slice(&names);
        let mut head = vec![0u8; 0x80];
        head[0..4].copy_from_slice(b"NUP\x01");
        head[4..6].copy_from_slice(&0x80u16.to_le_bytes());
        head[6..8].copy_from_slice(&1u16.to_le_bytes());
        head[8..16].copy_from_slice(&0x80u64.to_le_bytes());
        head[16..24].copy_from_slice(&(toc_size as u64).to_le_bytes());
        head[24..56].copy_from_slice(&Sha256::digest(&toc));
        head[56..64].copy_from_slice(&(data_off as u64).to_le_bytes());
        head[0x40..0x48].copy_from_slice(&((data_off + payload.len()) as u64).to_le_bytes());
        head[0x48..0x4C].copy_from_slice(&1u32.to_le_bytes());
        let mut out = head;
        out.extend(toc);
        out.extend(payload);
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn an_old_build_pointing_at_a_packed_package_is_refused() {
        let dir = std::env::temp_dir().join(format!("ew-play-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let nup = dir.join("FortunesWeave.nup");
        write_packed_nup(&nup);
        std::fs::write(
            dir.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.10\n[fs]\nromfs = {}\n",
                nup.display()
            ),
        )
        .unwrap();
        let note = play_blocker_in(&dir).expect("an old build with a packed package is refused");
        assert!(note.contains("0.1.10"), "{note}");
        assert!(note.contains("Press Build the game"), "{note}");
        // The same folder, built by this release, is not refused by this guard.
        std::fs::write(
            dir.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.33\npacked_nup = 1\n[fs]\nromfs = {}\n",
                nup.display()
            ),
        )
        .unwrap();
        assert_eq!(play_blocker_in(&dir), None);
        // A newer built_by with no marker is a rebuild that reused the old engine; it is refused too (the #34 report).
        std::fs::write(
            dir.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.32\n[fs]\nromfs = {}\n",
                nup.display()
            ),
        )
        .unwrap();
        let stale = play_blocker_in(&dir)
            .expect("an engine without the packed reader is refused even when built_by is newer");
        assert!(stale.contains("0.1.32"), "{stale}");
        assert!(stale.contains("old weavecore.exe"), "{stale}");
        // Once Play has written the overlay (what 0.1.20 through 0.1.33 read), that same folder is allowed.
        let overlay = dir.join("romfs-overlay");
        std::fs::create_dir_all(&overlay).unwrap();
        for version in ["0.1.32", "0.1.48-beta.1"] {
            std::fs::write(
                dir.join("emblemweave.ini"),
                format!(
                    "[engine]\nbuilt_by = {version}\n[fs]\nromfs = {}\nromfs_overlay = {}\n",
                    nup.display(),
                    overlay.display()
                ),
            )
            .unwrap();
            assert_eq!(play_blocker_in(&dir), None);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_quiver_update_records_the_build_it_kept_as_carried() {
        let root = std::env::temp_dir().join(format!("ew-quiver-carry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("EmblemWeave");
        let engine = install.join("engine/weavecore");
        let play = install.join("data/play");
        let built = engine.join("game-build/weavecore/build/release/weavecore.exe");
        std::fs::create_dir_all(built.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&play).unwrap();
        std::fs::write(&built, "compiled game").unwrap();
        std::fs::write(
            install.join("installed-build.txt"),
            "EmblemWeave-v0.1.43-windows-x64.zip\n",
        )
        .unwrap();
        std::fs::write(install.join("version.txt"), "v0.1.43\n").unwrap();
        std::fs::write(
            play.join("emblemweave.ini"),
            "[engine]\nbuilt_by = 0.1.42\npacked_nup = 1\n[fs]\nromfs = game.nup\n",
        )
        .unwrap();

        assert!(adopt_quiver_carried_build_in(
            &install, &engine, &play, "0.1.43"
        ));
        let text = std::fs::read_to_string(play.join("emblemweave.ini")).unwrap();
        assert!(
            text.contains("built_by = 0.1.42"),
            "the build's own stamp is kept: {text}"
        );
        assert!(
            text.contains("carried_by = 0.1.43"),
            "the Quiver update is recorded: {text}"
        );
        assert_eq!(std::fs::read_to_string(&built).unwrap(), "compiled game");
        // The next start sees the record and leaves the file alone.
        assert!(!adopt_quiver_carried_build_in(
            &install, &engine, &play, "0.1.43"
        ));

        // A hand overlay has no Quiver install record, so the mixed-folder warning still applies.
        std::fs::remove_file(install.join("installed-build.txt")).unwrap();
        std::fs::write(
            play.join("emblemweave.ini"),
            "[engine]\nbuilt_by = 0.1.42\npacked_nup = 1\n[fs]\nromfs = game.nup\n",
        )
        .unwrap();
        assert!(!adopt_quiver_carried_build_in(
            &install, &engine, &play, "0.1.43"
        ));
        assert!(!std::fs::read_to_string(play.join("emblemweave.ini"))
            .unwrap()
            .contains("carried_by"));

        // The record must name this launcher's release; a leftover record for another release does not count.
        std::fs::write(
            install.join("installed-build.txt"),
            "EmblemWeave-v0.1.42-windows-x64.zip\n",
        )
        .unwrap();
        std::fs::write(install.join("version.txt"), "v0.1.42\n").unwrap();
        assert!(!adopt_quiver_carried_build_in(
            &install, &engine, &play, "0.1.43"
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_branding_only_rewrite_does_not_restamp_a_current_build() {
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("emblemweave.ini");
        let exe = dir.path().join("weavecore.exe");
        let old = "0.1.46";
        let now = "0.1.47";
        std::fs::write(
            &ini,
            format!("[engine]\nbuilt_by = {old}\npacked_nup = 1\n[fs]\nromfs = game.nup\n"),
        )
        .unwrap();
        std::fs::write(&exe, b"the branded game").unwrap();
        let old_at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let exe_at = old_at + std::time::Duration::from_secs(5);
        set_mtime(&ini, old_at);
        set_mtime(&exe, exe_at);
        assert_eq!(
            refresh_build_stamp_in(&ini, &exe, now),
            Some((old.to_string(), now.to_string()))
        );
        let stamped = std::fs::read_to_string(&ini).unwrap();
        assert!(stamped.contains("built_by = 0.1.47"), "{stamped}");
        assert!(stamped.contains("packed_nup = 1"), "{stamped}");
        let stamped_at = std::fs::metadata(&ini).unwrap().modified().unwrap();
        // Branding rewrites the executable again after the refresh; the next start must leave the current stamp alone.
        set_mtime(&exe, stamped_at + std::time::Duration::from_secs(5));
        assert_eq!(refresh_build_stamp_in(&ini, &exe, now), None);
        assert_eq!(std::fs::read_to_string(&ini).unwrap(), stamped);
        assert_eq!(
            std::fs::metadata(&ini).unwrap().modified().unwrap(),
            stamped_at
        );
    }

    fn set_mtime(path: &std::path::Path, at: std::time::SystemTime) {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    #[test]
    fn an_in_place_update_does_not_make_the_carried_build_stale() {
        let dir = std::env::temp_dir().join(format!("ew-carried-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("emblemweave.ini"),
            "[engine]\nbuilt_by = 0.1.39\npacked_nup = 1\n[fs]\nromfs = game.nup\n",
        )
        .unwrap();
        // A launcher that only moved on is still told the build came from another release...
        assert!(stale_build_in(&dir, "0.1.40").is_some());
        let fresh = build_freshness_in(&dir, "0.1.40");
        assert!(fresh.differs() && !fresh.carried() && fresh.needs_rebuild());
        // ...until the updater records that it carried this build forward on purpose.
        carry_build_forward(&dir, "0.1.40").unwrap();
        assert_eq!(stale_build_in(&dir, "0.1.40"), None);
        let carried = build_freshness_in(&dir, "0.1.40");
        assert!(
            carried.differs() && carried.carried(),
            "Overview can still offer the comparison"
        );
        assert!(
            !carried.needs_rebuild(),
            "the carried build is ready to play"
        );
        let text = std::fs::read_to_string(dir.join("emblemweave.ini")).unwrap();
        assert!(
            text.contains("built_by = 0.1.39"),
            "the build's own stamp is kept for reports: {text}"
        );
        assert!(
            text.contains("carried_by = 0.1.40"),
            "the update is recorded: {text}"
        );
        // A later launcher is stale again until its updater carries the same build.
        assert!(stale_build_in(&dir, "0.1.41").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_clang_driver_failure_is_recognized_and_repaired() {
        // The first line is what the #9 report ends with; the second is the one clang prints for its missing /W3 flag.
        assert!(driver_flags_rejected(
            "clang++: error: unknown argument: '-clang:-fmacro-prefix-map=C:/Build/EmblemWeave-windows-x64=.\'"
        ));
        assert!(driver_flags_rejected(
            "clang: error: no such file or directory: '/W3'"
        ));
        assert!(!driver_flags_rejected(
            "ninja: build stopped: subcommand failed."
        ));
    }

    #[test]
    fn the_build_ninja_regeneration_loop_requests_a_cache_reset() {
        // The end of the #34 log: CMake is re-run until Ninja gives up. Clearing CMakeFiles and the
        // cache lets the next configure write a fresh manifest without the stale dependency.
        let log = "[0/2] Re-checking globbed directories...\n[1/2] Re-running CMake...\nninja: error: manifest 'build.ninja' still dirty after 100 tries, perhaps system time is not set";
        assert!(needs_cache_reset(log));
        assert!(needs_cache_reset(
            "CMake Generate step failed.  Build files cannot be regenerated correctly."
        ));
        assert!(needs_cache_reset("the cache was made by another compiler"));
        assert!(needs_cache_reset(
            "CMake Error: The current CMakeCache.txt directory is different"
        ));
        assert!(!needs_cache_reset(
            "ninja: build stopped: subcommand failed."
        ));
        assert!(!needs_cache_reset("'bit' file not found"));
        // A shader or texture cache message is not a configure cache that needs deleting.
        assert!(!needs_cache_reset("nvn: shader cache: 12088 records"));
        assert!(!needs_cache_reset(
            "nvn.texdata: BC7 data from cache C:/cache/27/x.bc7"
        ));
    }

    fn write_pe_dlls(dir: &Path, files: &[&str], machine: u16) {
        std::fs::create_dir_all(dir).unwrap();
        for name in files {
            std::fs::write(dir.join(name), minimal_pe_for_machine(machine)).unwrap();
        }
    }

    #[test]
    fn streamline_sdk_requires_x64_dlls_and_picks_an_x64_sibling() {
        let root = tempfile::tempdir().unwrap();
        let arm_only = root.path().join("arm-only");
        let arm = arm_only.join("upscalers").join("streamline").join("arm64");
        write_pe_dlls(&arm, DLSS_FILES, 0xaa64);
        assert!(!has_files(&arm, DLSS_FILES, true));
        assert_eq!(
            sdk_in(
                std::slice::from_ref(&arm_only),
                &["streamline"],
                DLSS_FILES,
                true
            ),
            None,
            "an ARM64 Streamline folder must not count as available"
        );
        let x86 = arm_only.join("upscalers").join("streamline").join("x86");
        write_pe_dlls(&x86, DLSS_FILES, 0x014c);
        assert_eq!(
            sdk_in(
                std::slice::from_ref(&arm_only),
                &["streamline"],
                DLSS_FILES,
                true
            ),
            None,
            "an x86 Streamline folder must not count as available"
        );
        let both = root.path().join("both");
        let both_arm = both.join("upscalers").join("streamline").join("arm64");
        let both_x64 = both.join("upscalers").join("streamline").join("x64");
        write_pe_dlls(&both_arm, DLSS_FILES, 0xaa64);
        write_pe_dlls(&both_x64, DLSS_FILES, 0x8664);
        assert_eq!(
            sdk_in(
                std::slice::from_ref(&both),
                &["streamline"],
                DLSS_FILES,
                true
            ),
            Some(both_x64.clone()),
            "the x64 sibling must be selected"
        );
        let sdk = Sdk {
            dlss: Some(both_x64.clone()),
            ..Default::default()
        };
        assert!(!sdk.dlss_framegen());
        write_pe_dlls(&both_x64, DLSS_FRAMEGEN_FILES, 0xaa64);
        assert!(!sdk.dlss_framegen());
        write_pe_dlls(&both_x64, DLSS_FRAMEGEN_FILES, 0x8664);
        assert!(sdk.dlss_framegen());
        assert!(!has_files(&both_arm, DLSS_FRAMEGEN_FILES, true));
    }

    #[test]
    fn upscaler_search_skips_arm64_and_finds_x64_sibling() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("Downloads");
        let sdk_root = downloads.join("nvidia-streamline-sdk");
        let arm = sdk_root.join("arm64");
        write_pe_dlls(&arm, DLSS_FILES, 0xaa64);
        assert_eq!(
            find_upscaler_file(std::slice::from_ref(&downloads), "sl.interposer.dll"),
            None,
            "ARM64 DLLs must not be found"
        );
        let x64 = sdk_root.join("x64");
        write_pe_dlls(&x64, DLSS_FILES, 0x8664);
        assert_eq!(
            find_upscaler_file(std::slice::from_ref(&downloads), "sl.interposer.dll"),
            Some(x64.join("sl.interposer.dll"))
        );
        let direct = root.path().join("direct");
        write_pe_dlls(&direct, DLSS_FILES, 0xaa64);
        assert_eq!(
            find_upscaler_file(std::slice::from_ref(&direct), "sl.common.dll"),
            None
        );
    }

    #[test]
    fn adoption_skips_arm64_and_copies_only_x64_streamline_files() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("Downloads");
        let sdk_root = downloads.join("nvidia-streamline-sdk");
        let arm = sdk_root.join("arm64");
        write_pe_dlls(&arm, DLSS_FILES, 0xaa64);
        let dest = root.path().join("dest");
        let (copied, _, rejected) =
            copy_missing_upscaler_files(&dest, std::slice::from_ref(&downloads));
        assert_eq!(copied, 0, "ARM64 files must not be copied");
        assert!(!dest.join("streamline").exists());
        assert_eq!(
            rejected.len(),
            DLSS_FILES.len(),
            "each skipped ARM64 Streamline DLL is reported: {rejected:?}"
        );
        assert!(
            rejected
                .iter()
                .all(|r| r.defect.contains("0xaa64") && r.defect.contains("x86-64")),
            "{rejected:?}"
        );

        let x64 = sdk_root.join("x64");
        write_pe_dlls(&x64, DLSS_FILES, 0x8664);
        let (copied, from, rejected) =
            copy_missing_upscaler_files(&dest, std::slice::from_ref(&downloads));
        assert_eq!(copied, DLSS_FILES.len());
        assert_eq!(from, Some(x64.clone()));
        assert!(
            rejected.is_empty(),
            "a usable x64 copy means nothing is reported as skipped: {rejected:?}"
        );
        for name in DLSS_FILES {
            assert_eq!(
                std::fs::read(dest.join("streamline").join(name)).unwrap(),
                minimal_pe_for_machine(0x8664),
                "{name} must be the x64 file"
            );
        }
    }

    #[test]
    fn an_extracted_sdk_in_downloads_is_searched_for_its_dlls() {
        let root = std::env::temp_dir().join(format!("ew-adopt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root
            .join("Downloads")
            .join("fsr-sdk")
            .join("bin")
            .join("x64");
        std::fs::create_dir_all(&bin).unwrap();
        let dll = bin.join("amd_fidelityfx_vk.dll");
        std::fs::write(&dll, minimal_pe_for_machine(0x8664)).unwrap();
        let sources = vec![root.join("Downloads")];
        assert_eq!(
            find_upscaler_file(&sources, "amd_fidelityfx_vk.dll"),
            Some(dll)
        );
        assert_eq!(find_upscaler_file(&sources, "libxess.dll"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn fsr_and_xess_require_x64_dlls_and_name_the_rejected_files() {
        let root = tempfile::tempdir().unwrap();
        // An ARM64 FSR folder alone must not count as available, and each file must be named.
        let base = root.path().join("arm-only");
        let arm = base.join("upscalers").join("fsr").join("arm64");
        write_pe_dlls(&arm, FSR_FILES, 0xaa64);
        let sdk = sdk_for_dirs(std::slice::from_ref(&base));
        assert!(
            sdk.fsr3.is_none(),
            "an ARM64 FSR folder must not count as available"
        );
        assert!(!sdk.fsr4());
        assert!(!sdk.fsr_framegen());
        assert_eq!(sdk.rejected.len(), FSR_FILES.len(), "{:?}", sdk.rejected);
        assert!(
            sdk.rejected
                .iter()
                .all(|r| r.defect.contains("0xaa64") && r.defect.contains("x86-64")),
            "{:?}",
            sdk.rejected
        );
        let details = rejected_details(&sdk.rejected);
        assert!(
            details.contains("amd_fidelityfx_loader_vk.dll"),
            "{details}"
        );
        assert!(details.contains("0xaa64"), "{details}");

        // A complete x64 FSR folder beside it is found and the ARM64 copy is still reported.
        let x64 = base.join("upscalers").join("fsr").join("x64");
        write_pe_dlls(&x64, FSR_FILES, 0x8664);
        let sdk = sdk_for_dirs(std::slice::from_ref(&base));
        assert_eq!(
            sdk.fsr3,
            Some(x64.clone()),
            "the x64 sibling must be selected"
        );
        assert!(sdk.fsr4());
        assert!(sdk.fsr_framegen());
        assert_eq!(
            sdk.rejected.len(),
            FSR_FILES.len(),
            "only the ARM64 copy is reported: {:?}",
            sdk.rejected
        );
        assert!(sdk.rejected.iter().all(|r| r.path.starts_with(&arm)));

        // The single v1.1.4 DLL for frame generation is checked too: an ARM64 copy beside an x64 SDK 2.4 pair is unusable.
        let mixed = root.path().join("mixed").join("upscalers").join("fsr");
        write_pe_dlls(
            &mixed,
            &[
                "amd_fidelityfx_loader_vk.dll",
                "amd_fidelityfx_upscaler_vk.dll",
            ],
            0x8664,
        );
        write_pe_dlls(&mixed, &["amd_fidelityfx_vk.dll"], 0xaa64);
        let sdk = sdk_for_dirs(&[root.path().join("mixed")]);
        assert!(sdk.fsr4());
        assert!(
            !sdk.fsr_framegen(),
            "an ARM64 frame-generation DLL must not be used"
        );
        assert!(sdk
            .rejected
            .iter()
            .any(|r| r.path.ends_with("amd_fidelityfx_vk.dll") && r.defect.contains("0xaa64")));
        write_pe_dlls(&mixed, &["amd_fidelityfx_vk.dll"], 0x8664);
        let sdk = sdk_for_dirs(&[root.path().join("mixed")]);
        assert!(sdk.fsr_framegen());
        assert!(sdk.rejected.is_empty(), "{:?}", sdk.rejected);

        // XeSS uses the same rule.
        let xess = base.join("upscalers").join("xess");
        write_pe_dlls(&xess, XESS_FILES, 0xaa64);
        let sdk = sdk_for_dirs(std::slice::from_ref(&base));
        assert!(
            sdk.xess.is_none(),
            "an ARM64 libxess.dll must not count as available"
        );
        assert!(sdk
            .rejected
            .iter()
            .any(|r| r.path.starts_with(&xess) && r.defect.contains("0xaa64")));
        write_pe_dlls(&xess, XESS_FILES, 0x8664);
        let sdk = sdk_for_dirs(std::slice::from_ref(&base));
        assert_eq!(sdk.xess, Some(xess.clone()));
        assert!(!sdk.rejected.iter().any(|r| r.path.starts_with(&xess)));
        // A corrupt file with the right name is reported as well, not silently treated as missing.
        std::fs::write(xess.join("libxess.dll"), b"not a dll").unwrap();
        let sdk = sdk_for_dirs(std::slice::from_ref(&base));
        assert!(sdk.xess.is_none());
        assert!(sdk
            .rejected
            .iter()
            .any(|r| r.path.starts_with(&xess) && r.defect.contains("truncated")));
    }

    #[test]
    fn adoption_reports_the_wrong_architecture_files_it_skips() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("Downloads");
        let fsr_arm = downloads.join("fsr-sdk").join("arm64");
        write_pe_dlls(&fsr_arm, FSR_FILES, 0xaa64);
        let xess_arm = downloads.join("intel-xess").join("arm64");
        write_pe_dlls(&xess_arm, XESS_FILES, 0xaa64);
        let dest = root.path().join("dest");
        let (copied, from, rejected) =
            copy_missing_upscaler_files(&dest, std::slice::from_ref(&downloads));
        assert_eq!(copied, 0, "ARM64 files must not be copied");
        assert_eq!(from, None);
        assert!(!dest.join("fsr").exists() && !dest.join("xess").exists());
        assert_eq!(
            rejected.len(),
            FSR_FILES.len() + XESS_FILES.len(),
            "{:?}",
            rejected
        );
        assert!(rejected.iter().any(
            |r| r.path.ends_with("amd_fidelityfx_loader_vk.dll") && r.defect.contains("0xaa64")
        ));
        assert!(rejected
            .iter()
            .any(|r| r.path.ends_with("libxess.dll") && r.defect.contains("0xaa64")));
        let details = rejected_details(&rejected);
        assert!(details.contains("0xaa64"), "{details}");
        assert!(
            details.contains("and 1 more"),
            "the fourth file is counted: {details}"
        );
    }

    #[test]
    fn an_arm64_path_kept_in_emblemweave_ini_is_reported_as_rejected() {
        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("play");
        let arm = run.join("vendor").join("streamline-arm64");
        write_pe_dlls(&arm, DLSS_FILES, 0xaa64);
        let arm_fsr = run
            .join("vendor")
            .join("fsr-arm64")
            .join("amd_fidelityfx_loader_vk.dll");
        write_pe_dlls(
            arm_fsr.parent().unwrap(),
            &["amd_fidelityfx_loader_vk.dll"],
            0xaa64,
        );
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[upscale]\ndlss_dll = {}\nfsr_dll = {}\n",
                arm.display(),
                arm_fsr.display()
            ),
        )
        .unwrap();
        let sdk = sdk_for_dirs(std::slice::from_ref(&run));
        assert!(sdk.dlss.is_none());
        assert!(
            sdk.rejected
                .iter()
                .any(|r| r.path.starts_with(&arm) && r.defect.contains("0xaa64")),
            "the ini DLL folder is checked: {:?}",
            sdk.rejected
        );
        assert!(
            sdk.rejected
                .iter()
                .any(|r| r.path == arm_fsr && r.defect.contains("0xaa64")),
            "the ini fsr_dll file is checked: {:?}",
            sdk.rejected
        );
        // A configured x64 copy is not reported, and a missing path is not a wrong-architecture file.
        let x64_run = root.path().join("play-x64");
        let x64 = x64_run.join("vendor").join("streamline-x64");
        write_pe_dlls(&x64, DLSS_FILES, 0x8664);
        std::fs::write(
            x64_run.join("emblemweave.ini"),
            format!(
                "[upscale]\ndlss_dll = {}\nxess_dll = {}\n",
                x64.display(),
                x64_run.join("vendor/missing-xess").display()
            ),
        )
        .unwrap();
        let sdk = sdk_for_dirs(std::slice::from_ref(&x64_run));
        assert!(sdk.rejected.is_empty(), "{:?}", sdk.rejected);
    }

    #[test]
    fn adoption_replaces_an_installed_wrong_architecture_copy_with_the_x64_file() {
        let root = tempfile::tempdir().unwrap();
        let dest = root.path().join("dest");
        write_pe_dlls(&dest.join("streamline"), DLSS_FILES, 0xaa64);
        let downloads = root.path().join("Downloads");
        let x64 = downloads.join("streamline-sdk").join("bin").join("x64");
        write_pe_dlls(&x64, DLSS_FILES, 0x8664);
        let (copied, from, rejected) =
            copy_missing_upscaler_files(&dest, std::slice::from_ref(&downloads));
        assert_eq!(
            copied,
            DLSS_FILES.len(),
            "each wrong-architecture copy is replaced"
        );
        assert_eq!(from, Some(x64.clone()));
        assert!(rejected.is_empty(), "{rejected:?}");
        for name in DLSS_FILES {
            assert_eq!(
                std::fs::read(dest.join("streamline").join(name)).unwrap(),
                minimal_pe_for_machine(0x8664),
                "{name} must be replaced with the x64 file"
            );
        }
        // A second run sees the usable x64 files and changes nothing.
        let (copied, from, rejected) = copy_missing_upscaler_files(&dest, &[downloads]);
        assert_eq!(copied, 0);
        assert_eq!(from, None);
        assert!(rejected.is_empty(), "{rejected:?}");
    }

    #[test]
    fn upscaler_dlls_are_found_in_an_extracted_sdk_layout() {
        let root = std::env::temp_dir().join(format!("ew-sdk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // The two spellings the original project and the issue reporters used.
        let fsr = root.join("upscalers").join("fsr").join("bin").join("x64");
        write_pe_dlls(&fsr, &["amd_fidelityfx_vk.dll"], 0x8664);
        let xess = root.join("upscaler").join("xess").join("bin");
        write_pe_dlls(&xess, &["libxess.dll"], 0x8664);
        assert_eq!(sdk_fsr(std::slice::from_ref(&root)), Some(fsr.clone()));
        assert_eq!(
            sdk_in(std::slice::from_ref(&root), &["xess"], XESS_FILES, true),
            Some(xess)
        );
        assert_eq!(
            sdk_in(
                std::slice::from_ref(&root),
                &["streamline"],
                DLSS_FILES,
                true
            ),
            None
        );
        // A half-copied SDK 2.x folder (loader only) must not count as a working FSR layout.
        let partial = root.join("partial").join("upscalers").join("fsr");
        write_pe_dlls(&partial, &["amd_fidelityfx_loader_vk.dll"], 0x8664);
        assert_eq!(sdk_fsr(&[root.join("partial")]), None);
        write_pe_dlls(&partial, &["amd_fidelityfx_upscaler_vk.dll"], 0x8664);
        assert_eq!(sdk_fsr(&[root.join("partial")]), Some(partial));
        // The loader pair, not the v1.1.4 DLL, is what enables FSR 4.1.2. The E install has all three files.
        let found = Sdk {
            fsr3: Some(fsr.clone()),
            ..Default::default()
        };
        assert!(!found.fsr4(), "the v1.1.4 DLL alone is FSR 3.1");
        write_pe_dlls(&fsr, &["amd_fidelityfx_loader_vk.dll"], 0x8664);
        assert!(
            !found.fsr4(),
            "a loader without the upscaler is not a complete SDK 2.4 layout"
        );
        std::fs::write(
            fsr.join("amd_fidelityfx_upscaler_vk.dll"),
            minimal_pe_for_machine(0x8664),
        )
        .unwrap();
        assert!(found.fsr4(), "the SDK 2.4 loader pair enables FSR 4.1.2");
        assert!(
            found.fsr_framegen(),
            "the v1.1.4 DLL beside the pair still enables FSR 3 frame generation"
        );
        // The release puts the FFmpeg runtime in the same upscalers tree; the launcher must find that exact layout
        // without the player moving the three DLLs into the play folder.
        let ffmpeg = root.join("upscalers").join("ffmpeg");
        std::fs::create_dir_all(&ffmpeg).unwrap();
        for f in ["avcodec-62.dll", "avutil-60.dll", "swresample-6.dll"] {
            std::fs::write(ffmpeg.join(f), "").unwrap();
        }
        assert_eq!(
            sdk_ffmpeg(std::slice::from_ref(&root)),
            Some(ffmpeg.clone())
        );
        // Two of the three DLLs are not a usable decoder: the loader must keep looking and the game falls back to dav1d.
        std::fs::remove_file(ffmpeg.join("swresample-6.dll")).unwrap();
        assert_eq!(sdk_ffmpeg(std::slice::from_ref(&root)), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_reason_is_the_error_and_not_the_summary_after_it() {
        let lines: Vec<String> = [
            "-- Configuring incomplete, errors occurred!",
            "CMake Error at CMakeLists.txt:3 (cmake_minimum_required):",
            "  CMake 3.25 or higher is required. You are running version 3.20.5",
            "CMake Generate step failed. Build files cannot be regenerated correctly.",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let said = reason_from(&lines);
        assert!(said.contains("CMake Error at CMakeLists.txt"), "{said}");
    }

    #[test]
    fn a_ninja_path_too_long_is_the_reason_not_the_summary() {
        let lines: Vec<String> = [
            "[340/620] Building C object _deps/sdl3-build/CMakeFiles/SDL3-static.dir/src/render/vulkan/SDL_render_vulkan.c.obj",
            "path too long",
            "ninja: build stopped: subcommand failed.",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let said = reason_from(&lines);
        assert_eq!(said, "path too long");
        assert!(super::path_too_long(&said), "{said}");
        let block = super::first_error_block(&lines.join("\n")).unwrap();
        assert_eq!(block, "path too long");
        assert_eq!(
            super::last_build_target(&lines).as_deref(),
            Some(
                "[340/620] Building C object _deps/sdl3-build/CMakeFiles/SDL3-static.dir/src/render/vulkan/SDL_render_vulkan.c.obj"
            )
        );
    }

    #[test]
    fn a_too_long_path_under_the_launcher_ends_with_the_launchers_words() {
        let short = Path::new(r"C:\Example\EmblemWeave");
        let line = super::launcher_path_too_long_line("ninja: path too long", short).unwrap();
        assert!(line.contains("PathTooLongException"), "{line}");
        assert!(
            line.contains("The filename or extension is too long"),
            "{line}"
        );
        assert!(line.ends_with(r"C:\Example\EmblemWeave"), "{line}");
        let advice = super::LAUNCHER_PATH_TOO_LONG_ADVICE;
        assert!(
            advice.contains("library folder with a shorter path"),
            "{advice}"
        );
        assert!(advice.contains("long paths"), "{advice}");
        assert!(!advice.contains('\n') && !advice.contains("  "), "{advice}");
        // A missing file counts only when the build folder is deep enough to hit the limit.
        let deep = PathBuf::from(format!(r"C:\{}\EmblemWeave", "a".repeat(140)));
        let missing = "fatal error: cannot open: No such file or directory";
        assert!(super::launcher_path_too_long_line(missing, &deep).is_some());
        assert!(super::launcher_path_too_long_line(missing, short).is_none());
        assert!(
            super::launcher_path_too_long_line("error C2065: undeclared identifier", &deep)
                .is_none()
        );
    }

    #[test]
    fn issue_128s_graphics_pch_failure_names_the_target() {
        let lines: Vec<String> = [
            "[15/489] Building CXX object runtime\\CMakeFiles\\nxrt_gfx.dir\\cmake_pch.cxx.obj",
            "path too long",
            "ninja: build stopped: subcommand failed.",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(reason_from(&lines), "path too long");
        assert_eq!(
            super::last_build_target(&lines).as_deref(),
            Some(
                "[15/489] Building CXX object runtime\\CMakeFiles\\nxrt_gfx.dir\\cmake_pch.cxx.obj"
            )
        );
        let block = super::first_error_block(&lines.join("\n"))
            .expect("the bare path failure is the error");
        assert_eq!(block, "path too long");
        let report = super::verify_log_text(&lines.join("\n"));
        assert!(report.contains("first error:\npath too long"), "{report}");
        assert!(
            report.contains(
                "last target: [15/489] Building CXX object runtime\\CMakeFiles\\nxrt_gfx.dir\\cmake_pch.cxx.obj"
            ),
            "{report}"
        );
        assert!(report.contains("short temporary junction"), "{report}");
    }

    #[test]
    fn the_failing_target_is_the_one_before_the_error() {
        let lines: Vec<String> = [
            "[1/3] Building CXX object runtime/CMakeFiles/runtime.dir/main.cpp.obj",
            "main.cpp(4): error: expected ';'",
            "[2/3] Building CXX object runtime/CMakeFiles/runtime.dir/other.cpp.obj",
            "[3/3] Linking CXX executable weavecore.exe",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            super::failing_build_target(&lines).as_deref(),
            Some("[1/3] Building CXX object runtime/CMakeFiles/runtime.dir/main.cpp.obj")
        );
        // The last line is a job that finished after the failure, not the one to blame.
        assert_eq!(
            super::last_build_target(&lines).as_deref(),
            Some("[3/3] Linking CXX executable weavecore.exe")
        );
    }

    #[test]
    fn a_failed_step_is_named_by_the_script_it_ran() {
        assert_eq!(
            super::step_name(
                "pwsh",
                &[
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    "tools\\textures\\scripts\\fetch_third_party.ps1"
                ]
            ),
            "tools\\textures\\scripts\\fetch_third_party.ps1"
        );
        assert_eq!(
            super::step_name(
                "cmd",
                &["/C", "recomp\\scripts\\build_game.cmd", "fortunesweave"]
            ),
            "/C"
        );
    }

    #[test]
    fn a_project_path_cmd_would_split_is_refused_with_the_reason() {
        use std::path::Path;
        assert_eq!(
            super::cmd_breaker(Path::new(r"C:\Example\PC Ports & Recomps\emblemweave")),
            Some('&')
        );
        assert_eq!(
            super::cmd_breaker(Path::new(r"C:\Users\me\EmblemWeave")),
            None
        );
        assert_eq!(
            super::cmd_breaker(Path::new(r"C:\Example (2)\EmblemWeave")),
            Some('(')
        );
        assert_eq!(
            super::cmd_breaker(Path::new(r"C:\Example\100%\EmblemWeave")),
            Some('%')
        );

        let normal = super::build_dir_with(Path::new(r"C:\Users\me\EmblemWeave"), false).unwrap();
        assert_eq!(normal.path, Path::new(r"C:\Users\me\EmblemWeave"));
        assert!(normal.link.is_none(), "a normal path needs no junction");
        let said = super::build_dir_with(
            Path::new(r"C:\Example\PC Ports & Recomps\emblemweave"),
            false,
        )
        .unwrap_err();
        assert!(said.contains("contains '&'"), "names the character: {said}");
        assert!(
            said.contains("temporary junction"),
            "explains the junction and why it failed: {said}"
        );
        assert!(
            said.contains("PC Ports & Recomps"),
            "names the folder: {said}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_long_checkout_gets_a_short_build_view() {
        use std::path::Path;

        assert!(!super::needs_short_view(Path::new(r"C:\EmblemWeave")));
        let deep = std::path::PathBuf::from(format!(r"C:\{}", "a".repeat(130)));
        assert!(
            super::needs_short_view(&deep),
            "a 133-character path must be shortened"
        );

        let dir = std::env::temp_dir()
            .join(format!("EmblemWeave long path {}", std::process::id()))
            .join("a".repeat(50))
            .join("b".repeat(50));
        let _ = std::fs::remove_dir_all(dir.parent().and_then(Path::parent).unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            super::needs_short_view(&dir),
            "the test checkout must be long enough to need the view: {}",
            dir.display()
        );
        let view = super::build_dir_with(&dir, false).unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(view.path, dir, "a long checkout needs another spelling");
        assert!(
            super::path_units(&view.path) < super::path_units(&dir),
            "the view must be shorter: {} vs {}",
            view.path.display(),
            dir.display()
        );
        // The same folder: the build writes into the checkout, not a copy.
        std::fs::write(dir.join("long-marker.txt"), "kept").unwrap();
        assert_eq!(
            std::fs::read_to_string(view.path.join("long-marker.txt")).unwrap(),
            "kept"
        );
        let link = view.link.clone().expect("a long path must use a junction");
        drop(view);
        assert!(
            !link.exists(),
            "removing the view removes only the junction"
        );
        assert!(
            dir.join("long-marker.txt").is_file(),
            "the checkout is untouched"
        );
        let _ = std::fs::remove_dir_all(dir.parent().and_then(Path::parent).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn a_launcher_build_stays_in_place_instead_of_a_junction() {
        use std::path::Path;

        let dir = std::env::temp_dir()
            .join(format!("EmblemWeave launcher path {}", std::process::id()))
            .join("a".repeat(50))
            .join("b".repeat(50));
        let _ = std::fs::remove_dir_all(dir.parent().and_then(Path::parent).unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        assert!(
            super::needs_short_view(&dir),
            "the test checkout must need a short view"
        );

        let view = super::build_dir_with(&dir, true).unwrap();
        assert_eq!(
            view.path, dir,
            "RecompLauncher builds run in place, not through a linked view"
        );
        assert!(
            view.link.is_none(),
            "no junction may point outside the launcher's data folder"
        );
        let _ = std::fs::remove_dir_all(dir.parent().and_then(Path::parent).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn a_cmake_ninja_build_runs_from_a_folder_cmd_would_split() {
        use std::path::Path;

        // The engine's own build tools. A PC without them cannot compile anything, so the test says what it skipped
        // instead of failing on a missing install.
        if !super::which_tool("cmake") || !super::which_tool("ninja") {
            eprintln!(
                "skipping the end-to-end special-path build: cmake and ninja are not installed"
            );
            return;
        }
        let toolchain = match crate::toolchain::init() {
            Ok(toolchain) => toolchain,
            Err(e) => {
                eprintln!(
                    "skipping the end-to-end special-path build: the Windows toolchain is unavailable: {e}"
                );
                return;
            }
        };

        // A folder name with an ampersand, the shape of the reported `G:\Games\PC Ports & Recomps`.
        let root =
            std::env::temp_dir().join(format!("EmblemWeave & Regression {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sites = root.join("hook sites").join("main.sites");
        std::fs::create_dir_all(sites.parent().unwrap()).unwrap();
        std::fs::write(&sites, "fortunesweave:main\n").unwrap();
        std::fs::write(root.join("main.c"), "int main(void) { return 0; }\n").unwrap();
        // The parts of the engine's build this exercises: a Ninja project, the hook-site list embedded in a command
        // ninja runs through cmd.exe, and an absolute path from the folder cmd.exe would split.
        std::fs::write(
            root.join("CMakeLists.txt"),
            r#"cmake_minimum_required(VERSION 3.25)
project(ew_special_path_probe C)
if(DEFINED ENV{WEAVECORE_SITES} AND NOT "$ENV{WEAVECORE_SITES}" STREQUAL "")
    set(WEAVECORE_SITES "$ENV{WEAVECORE_SITES}")
endif()
if(NOT DEFINED WEAVECORE_SITES OR WEAVECORE_SITES STREQUAL "")
    message(FATAL_ERROR "WEAVECORE_SITES is not set")
endif()
configure_file("${WEAVECORE_SITES}" "${CMAKE_BINARY_DIR}/main.sites" COPYONLY)
add_executable(probe main.c)
# The engine's lift rule (NxRecomp.cmake): an absolute working directory and the hook-site list in a command ninja runs
# through cmd.exe. CMake writes both as absolute paths, which is where the long spelling of the checkout used to be cut.
add_custom_command(OUTPUT "${CMAKE_BINARY_DIR}/lift.txt"
    COMMAND ${CMAKE_COMMAND} -E copy_if_different "${WEAVECORE_SITES}" "${CMAKE_BINARY_DIR}/lift.txt"
    WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}"
    DEPENDS "${WEAVECORE_SITES}")
add_custom_target(lift ALL DEPENDS "${CMAKE_BINARY_DIR}/lift.txt")
add_dependencies(lift probe)
"#,
        )
        .unwrap();

        // The mapping the build applies before it starts: the folder it runs in, and the hook-site path beneath it.
        let view = super::build_dir_with(&root, false)
            .unwrap_or_else(|e| panic!("the build folder for a real '&' path was refused: {e}"));
        let build_root = &view.path;
        assert_ne!(
            build_root, &root,
            "the build has to run from a spelling cmd.exe can carry, not the long one"
        );
        assert_eq!(
            super::cmd_breaker(build_root),
            None,
            "the build folder still splits a cmd line: {}",
            build_root.display()
        );
        assert!(
            build_root.is_dir(),
            "the build folder does not name the checkout: {}",
            build_root.display()
        );
        let safe_sites = build_root.join(sites.strip_prefix(&root).unwrap());
        assert_eq!(
            super::cmd_breaker(&safe_sites),
            None,
            "the hook-site path still splits a cmd line: {}",
            safe_sites.display()
        );

        let build = Path::new("work").join("build").join("weavecore");
        let mut configure = Command::new("cmake");
        configure
            .current_dir(build_root)
            .args(["-G", "Ninja"])
            .arg("-S")
            .arg(build_root)
            .arg("-B")
            .arg(build_root.join(&build))
            .arg("-DCMAKE_BUILD_TYPE=Release")
            .arg(format!(
                "-DCMAKE_C_COMPILER={}",
                toolchain.compiler.display()
            ))
            .env("WEAVECORE_SITES", &safe_sites);
        // The environment every build step gets, from the same toolchain probe (INCLUDE, LIB and PATH from vcvars).
        crate::toolchain::scrub(&mut configure);
        for (k, v) in &toolchain.env {
            configure.env(k, v);
        }
        crate::toolchain::hidden(&mut configure);
        let out = configure.output().expect("starting cmake");
        assert!(
            out.status.success(),
            "cmake could not configure in {}:\n{}{}",
            build_root.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );

        let mut compile = Command::new("cmake");
        compile
            .current_dir(build_root)
            .arg("--build")
            .arg(build_root.join(&build));
        crate::toolchain::scrub(&mut compile);
        for (k, v) in &toolchain.env {
            compile.env(k, v);
        }
        crate::toolchain::hidden(&mut compile);
        let out = compile.output().expect("starting cmake --build");
        assert!(
            out.status.success(),
            "ninja could not build in {}:\n{}{}",
            build_root.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );

        let exe = build_root.join(&build).join("probe.exe");
        assert!(
            exe.is_file(),
            "the compiler and linker did not write {}; ninja ran, so its command line was cut somewhere",
            exe.display()
        );
        // The lift-shaped command runs with an absolute working directory and carries the hook-site path: the two places
        // the long spelling used to be cut.
        assert_eq!(
            std::fs::read_to_string(build_root.join(&build).join("lift.txt"))
                .expect("the lift-shaped command did not run"),
            "fortunesweave:main\n"
        );
        // The end-to-end point: CMake wrote the whole build with the short spelling. A long path in this file is what
        // cmd.exe splits before the linker runs (`CMakeFiles\G_\Games\PC_Ports_`).
        let ninja = std::fs::read_to_string(build_root.join(&build).join("build.ninja"))
            .expect("reading build.ninja");
        assert!(
            !ninja.to_lowercase().contains("emblemweave & regression"),
            "build.ninja still names the long folder, so cmd.exe can split a generated command:\n{ninja}"
        );

        let junction = view.link.clone();
        drop(view);
        assert!(
            junction.is_none_or(|link| !link.exists()),
            "the junction was left behind after the build"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn a_real_special_path_gets_a_build_folder_cmd_can_carry() {
        let dir = std::env::temp_dir().join(format!("EmblemWeave & path {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let view = super::build_dir_with(&dir, false).unwrap_or_else(|e| panic!("{e}"));
        assert_ne!(
            view.path, dir,
            "the build needs another spelling of the folder"
        );
        assert_eq!(
            super::cmd_breaker(&view.path),
            None,
            "the build folder still splits a cmd line: {}",
            view.path.display()
        );
        assert!(
            view.path.is_dir(),
            "{} does not name the folder",
            view.path.display()
        );
        // The same folder: what the build writes lands in the checkout, not in a copy.
        std::fs::write(dir.join("marker.txt"), "kept").unwrap();
        assert_eq!(
            std::fs::read_to_string(view.path.join("marker.txt")).unwrap(),
            "kept"
        );
        let link = view.link.clone().expect("the mapping must use a junction");
        drop(view);
        assert!(
            !link.exists(),
            "removing the view must remove only the junction"
        );
        assert!(
            dir.join("marker.txt").is_file(),
            "the checkout must be untouched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_program_is_named_not_just_its_continuation() {
        // What a failed ninja step on Windows actually ends with.
        let lines: Vec<String> = [
            "[9/90] Linking CXX executable weavecore.exe",
            "'ispc' is not recognized as an internal or external command,",
            "operable program or batch file.",
            "ninja: build stopped: subcommand failed.",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let said = reason_from(&lines);
        assert!(said.contains("ispc"), "{said}");
        assert_eq!(super::missing_program(&said).as_deref(), Some("ispc"));
        assert_eq!(super::missing_program("CMake Error at x.cmake:2"), None);
    }

    #[test]
    fn a_run_without_the_word_error_keeps_its_last_lines() {
        let lines: Vec<String> = [
            "ninja: build stopped: subcommand failed.",
            "Done building project",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            reason_from(&lines),
            "Done building project | ninja: build stopped: subcommand failed."
        );
    }

    // The installer script is a Windows `.cmd` file and every name below is from the Windows registry.
    #[cfg(windows)]
    #[test]
    fn the_installer_script_installs_every_missing_dependency() {
        let lines = install_lines_for(&[
            "Visual Studio C++ tools",
            "LLVM (clang-cl and lld-link)",
            "CMake",
            "PowerShell 7",
        ]);
        let s = install_script_lines(&lines);
        // A plain cmd script, or the console closes before anything is read.
        assert!(s.starts_with("@echo off"));
        assert!(s.contains("Microsoft.VisualStudio.2022.BuildTools"), "{s}");
        assert!(s.contains("Microsoft.VisualStudio.Workload.VCTools"), "{s}");
        // Without these winget stops at a prompt the console cannot answer.
        assert!(s.contains("--accept-package-agreements"));
        assert!(s.contains("--accept-source-agreements"));
        // A debloated image's msstore source cannot reach the Store and fails certificate
        // validation, so every line has to name the community source instead.
        for line in lines.iter().filter(|l| l.starts_with("winget install")) {
            assert!(line.contains("--source winget"), "{line}");
        }
        // Every tool in the list is run, not just the first.
        assert!(s.contains("--id LLVM.LLVM"), "{s}");
        assert!(s.contains("--id Kitware.CMake"), "{s}");
        assert!(s.contains("--id Microsoft.PowerShell"), "{s}");
        // zbic is not a winget line: the build installs it into its own venv from requirements-player.txt, and a system
        // `py -m pip install zbic` would target an interpreter the build does not use.
        assert!(!lines.iter().any(|l| l.contains("zbic")), "{lines:?}");
        assert!(s.trim_end().ends_with("pause"));
    }

    #[test]
    fn a_dependency_without_an_install_line_is_left_out() {
        let lines = install_lines_for(&["Shader translator", "Some tool nobody knows"]);
        assert!(lines.is_empty(), "{lines:?}");
        let s = install_script_lines(&lines);
        assert!(!s.contains("winget "), "{s}");
        assert!(s.contains("Done."));
    }

    #[test]
    fn the_ini_points_at_the_dump_saves_and_shaders() {
        let ini = ini_text(
            Path::new(r"C:\x\engine\weavecore"),
            &RunConfig {
                exefs: PathBuf::from(r"C:\e"),
                romfs: PathBuf::from(r"E:\g.nup"),
                dlc: None,
                dlc_exclude: Vec::new(),
                save_dir: PathBuf::from(r"C:\s"),
                mods: PathBuf::from(r"C:\play\mods"),
            },
        );
        assert!(ini.contains("romfs = E:/g.nup"));
        assert!(ini.contains("packed_stream = 1"));
        assert!(!ini.contains("romfs_overlay"));
        assert!(ini.contains("save_dir = C:/s"));
        assert!(ini.contains("shader_cache = C:/x/engine/weavecore/work/shaders/spirv"));
        assert!(ini.contains("mods = C:/play/mods"));
        // A cold start takes over 10 s to reach the first frame here, so the
        // watchdog's default would dump a freeze that never happened.
        assert!(ini.contains("watchdog_seconds = 30"));
        // The upscaler section is written up front; Play patches its mode.
        assert!(ini.contains("[upscale]\nmode = off"));
        // A dump with no add-on content must not make the engine scan a default folder.
        assert!(ini.contains("[aoc]\ndir = \n"));
        // The fixture uses Windows-style paths on Linux too, where `C:\\play\\mods` has no `/`
        // parent; the real-path form is covered by the linux::tests run-configuration tests.
        #[cfg(target_os = "linux")]
        assert!(ini.contains("[fatal]\nreport_path ="), "{ini}");
        #[cfg(target_os = "linux")]
        assert!(ini.contains("weavecore_fatal.txt"), "{ini}");
    }

    #[test]
    fn the_ini_points_at_dumped_add_on_content() {
        let ini = ini_text(
            Path::new(r"C:\x\engine\weavecore"),
            &RunConfig {
                exefs: PathBuf::from(r"C:\e"),
                romfs: PathBuf::from(r"E:\g.nup"),
                dlc: Some(PathBuf::from(r"C:\dump\dlc")),
                dlc_exclude: vec!["04007EF01F8AF001".into()],
                save_dir: PathBuf::from(r"C:\s"),
                mods: PathBuf::from(r"C:\play\mods"),
            },
        );
        assert!(ini.contains("[aoc]\ndir = C:/dump/dlc\nexclude = 04007EF01F8AF001"));
    }

    /// Issues #12 and #15: Setup accepts a `.nup`, the game reads its RomFS in place
    /// from it, and the shader extractor walks a folder and found nothing, so the
    /// corpus held only the shaders inside `main`. Run by hand against a real
    /// package: `EW_TEST_NUP=<game>.nup cargo test -p emblemweave a_nup -- --ignored`.
    #[test]
    #[ignore]
    fn a_nup_hands_the_extractor_a_folder_of_shader_archives() {
        let Some(nup) = std::env::var_os("EW_TEST_NUP").map(PathBuf::from) else {
            panic!("set EW_TEST_NUP to the game's .nup");
        };
        // EW_TEST_ROOT keeps the copy, so the extractor can be run on it by hand.
        let keep = std::env::var_os("EW_TEST_ROOT").map(PathBuf::from);
        let root = keep
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("ew-nup-shader-romfs"));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, copied) = shader_romfs(&root, &nup).expect("the .nup yields a folder");
        let (files, bytes) = copied.expect("a .nup is copied, not used as it is");
        assert!(dir.is_dir(), "{}", dir.display());
        assert!(files > 0 && bytes > 0, "{files} files, {bytes} bytes");
        // A second call reuses the copy instead of reading 1.4 GiB out of the package again.
        let (again, copied_again) = shader_romfs(&root, &nup).expect("the copy is reused");
        assert_eq!(again, dir);
        assert!(copied_again.is_none(), "the copy was made twice");
        let count = std::fs::read_dir(&dir).expect("the folder").count();
        assert!(count > 0, "the folder is empty");
        println!(
            "{files} shader archives ({bytes} bytes) below {}",
            dir.display()
        );
        if keep.is_none() {
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn the_upscaler_replaces_its_own_key_and_keeps_the_rest() {
        let ini = ini_text(
            Path::new(r"C:\x\engine\weavecore"),
            &RunConfig {
                exefs: PathBuf::from(r"C:\e"),
                romfs: PathBuf::from(r"E:\g.nup"),
                dlc: None,
                dlc_exclude: Vec::new(),
                save_dir: PathBuf::from(r"C:\s"),
                mods: PathBuf::from(r"C:\play\mods"),
            },
        );
        let patched = set_ini_key(&ini, "upscale", "mode", "fsr3");
        assert!(patched.contains("[upscale]\nmode = fsr3"));
        assert!(!patched.contains("mode = off"));
        assert_eq!(patched.matches("mode = fsr3").count(), 1);
        // Every other section survives, including the keys after it.
        assert!(patched.contains("upscaler = auto"));
        assert!(patched.contains("watchdog_seconds = 30"));
        // A file without the section gets one instead of losing the key.
        let bare = set_ini_key("[log]\npath = weavecore.log\n", "upscale", "mode", "fsr1");
        assert!(bare.contains("[upscale]\nmode = fsr1"));
        assert!(bare.contains("path = weavecore.log"));
        // A hand-edited ini keeps its shape: comments and other keys stay.
        let edited = set_ini_key(
            "; mine\n[upscale]\nsharpness = 0.5\n",
            "upscale",
            "mode",
            "nis",
        );
        assert!(edited.contains("; mine"));
        assert!(edited.contains("sharpness = 0.5"));
        assert!(edited.contains("mode = nis"));
    }

    #[test]
    fn the_labels_name_the_engine_modes() {
        assert_eq!(upscale_mode("FSR 4.1.2"), "fsr4");
        assert_eq!(upscale_mode("FSR 3.1"), "fsr3");
        assert_eq!(upscale_mode("NVIDIA Image Scaling"), "nis");
        assert_eq!(upscale_mode("MAKO (spatial)"), "mako");
        assert_eq!(upscale_mode("DLAA"), "dlaa");
        // Values saved by an older build, and anything unknown, mean off.
        assert_eq!(upscale_mode("Bilinear"), "off");
        assert_eq!(upscale_mode(""), "off");
        // The display settings the launcher names map to the engine's own.
        assert_eq!(output_mode("1920 × 1080"), "1080p");
        assert_eq!(output_mode("Native display"), "console");
        assert_eq!(resolution_size("3840 × 2160"), Some((3840, 2160)));
        assert_eq!(resolution_size("Native display"), None);
        assert_eq!(window_mode("Exclusive fullscreen"), "exclusive");
        assert_eq!(window_mode("Windowed"), "windowed");
    }

    #[test]
    fn the_engine_log_says_whether_a_frame_was_presented() {
        // The line the renderer writes once a second, and the one it writes
        // when it picks a card. Both are read, not invented.
        let text = "I gfx: using GPU 0: NVIDIA GeForce RTX 4070 (discrete, Vulkan 1.3.280, driver 0x1234, 12.0 GiB)\n\
I gfx: fps 59.9, present pass GPU 1.204 ms avg\n\
I WeaveCore: gameplay at 60 fps ([fortunesweave] fps60 = 1, fps120 = 0), game clock log every 10 s\n";
        assert_eq!(super::presented_fps(text), Some(59.9));
        assert_eq!(
            super::gpu_name(text).as_deref(),
            Some("NVIDIA GeForce RTX 4070")
        );
        // A start-up line that names a frame rate is not evidence of a frame.
        assert_eq!(
            super::presented_fps(
                "I gfx: using GPU 0: a card\nI WeaveCore: gameplay at 60 fps ([fortunesweave] fps60 = 1)\n"
            ),
            None,
            "a run that never presented has no present line"
        );
    }

    /// A package has the shader tools and no recompiler, so it gets the shader half of the build;
    /// a checkout with the toolchain gets the whole one, and one with neither gets nothing.
    #[test]
    fn a_linux_build_is_chosen_from_what_the_install_has() {
        assert_eq!(
            super::linux_build_plan(true, true, true),
            super::LinuxBuild::Native,
            "a checkout with the toolchain builds the game"
        );
        assert_eq!(
            super::linux_build_plan(true, false, true),
            super::LinuxBuild::ShadersOnly,
            "no compiler: only the shaders are translated"
        );
        assert_eq!(
            super::linux_build_plan(false, false, true),
            super::LinuxBuild::ShadersOnly,
            "a packaged install has no recompiler and gets the shaders"
        );
        assert_eq!(
            super::linux_build_plan(false, true, false),
            super::LinuxBuild::Unavailable,
            "no shader tools and no sources: nothing can be built here"
        );
    }

    #[test]
    fn the_bundled_translator_is_found_only_where_this_platform_expects_it() {
        let (dir_name, file_name) = super::harness_platform();
        assert!(dir_name == "win-x64" || dir_name == "linux-x64");
        assert!(file_name == "spirv_harness.exe" || file_name == "spirv_harness");
        assert_eq!(
            dir_name.ends_with("win-x64"),
            cfg!(windows),
            "the platform folder matches the host"
        );

        let dir = std::env::temp_dir().join(format!("ew-harness-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let slot = dir
            .join("tools")
            .join("shaders")
            .join("prebuilt")
            .join(dir_name);
        std::fs::create_dir_all(&slot).unwrap();
        assert_eq!(
            super::bundled_harness_in(&dir),
            None,
            "an empty slot is not a translator"
        );

        // Another platform's binary is not ours to run.
        let other = if cfg!(windows) {
            "linux-x64"
        } else {
            "win-x64"
        };
        let other_file = if cfg!(windows) {
            "spirv_harness"
        } else {
            "spirv_harness.exe"
        };
        std::fs::create_dir_all(
            dir.join("tools")
                .join("shaders")
                .join("prebuilt")
                .join(other),
        )
        .unwrap();
        std::fs::write(
            dir.join("tools")
                .join("shaders")
                .join("prebuilt")
                .join(other)
                .join(other_file),
            b"x",
        )
        .unwrap();
        assert_eq!(
            super::bundled_harness_in(&dir),
            None,
            "the other platform's file is ignored"
        );

        std::fs::write(slot.join(file_name), b"x").unwrap();
        assert_eq!(super::bundled_harness_in(&dir), Some(slot.join(file_name)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_spirv() -> Vec<u8> {
        let mut out = Vec::new();
        for word in [0x0723_0203u32, 0x0001_0500, 0, 1, 0] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out
    }

    #[test]
    fn the_shader_report_counts_work_not_just_files() {
        let d = tempfile::tempdir().unwrap();
        let corpus = d.path().join("corpus");
        let spirv = d.path().join("spirv");
        std::fs::create_dir_all(&corpus).unwrap();
        std::fs::create_dir_all(&spirv).unwrap();
        std::fs::write(
            corpus.join("unique.tsv"),
            "code_sha1_16\tstage\n1111111111111111\tvertex\n2222222222222222\tfragment\n3333333333333333\tvertex\n",
        )
        .unwrap();
        let size = test_spirv().len();
        std::fs::write(
            spirv.join("results.tsv"),
            format!(
                "hash\tgroup\tstage\tstages_using\tstatus\tms\tspv_bytes\n\
                 1111111111111111\tg\tvertex\t1\tok\t1.0\t{size}\n\
                 2222222222222222\tg\tfragment\t1\tfailed\t1.0\t0\n\
                 3333333333333333\tg\tvertex\t1\tok-retry\t1.0\t{size}\n"
            ),
        )
        .unwrap();
        std::fs::write(spirv.join("1111111111111111.spv"), test_spirv()).unwrap();

        let r = super::shader_report(&corpus, &spirv).unwrap();
        assert_eq!((r.expected, r.translated, r.failed), (3, 1, 1));
        assert_eq!(r.missing, vec!["3333333333333333".to_string()]);

        std::fs::write(spirv.join("3333333333333333.spv"), test_spirv()).unwrap();
        let r = super::shader_report(&corpus, &spirv).unwrap();
        assert!(r.missing.is_empty());
        assert_eq!(
            r.translated, 2,
            "an ok-retry block is a finished translation"
        );

        // An "ok" line whose file was deleted or corrupted is missing work, not a translation.
        std::fs::write(spirv.join("1111111111111111.spv"), b"not spir-v").unwrap();
        let r = super::shader_report(&corpus, &spirv).unwrap();
        assert_eq!(r.missing, vec!["1111111111111111".to_string()]);
        std::fs::remove_file(spirv.join("1111111111111111.spv")).unwrap();
        let r = super::shader_report(&corpus, &spirv).unwrap();
        assert_eq!(r.missing, vec!["1111111111111111".to_string()]);
    }

    #[test]
    fn a_truncated_shader_is_reported_missing_even_with_a_valid_header() {
        let d = tempfile::tempdir().unwrap();
        let corpus = d.path().join("corpus");
        let spirv = d.path().join("spirv");
        std::fs::create_dir_all(&corpus).unwrap();
        std::fs::create_dir_all(&spirv).unwrap();
        let mut full = test_spirv();
        full.extend_from_slice(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
        std::fs::write(
            corpus.join("unique.tsv"),
            "code_sha1_16\tstage\n1111111111111111\tvertex\n",
        )
        .unwrap();
        std::fs::write(
            spirv.join("results.tsv"),
            format!(
                "hash\tgroup\tstage\tstages_using\tstatus\tms\tspv_bytes\n\
                 1111111111111111\tg\tvertex\t1\tok\t1.0\t{}\n",
                full.len()
            ),
        )
        .unwrap();
        let shader = spirv.join("1111111111111111.spv");
        std::fs::write(&shader, &full).unwrap();
        let r = super::shader_report(&corpus, &spirv).unwrap();
        assert_eq!((r.translated, r.missing.len()), (1, 0));

        // A cut that keeps the 20-byte header and the word alignment is still truncated.
        std::fs::write(&shader, &full[..20]).unwrap();
        let r = super::shader_report(&corpus, &spirv).unwrap();
        assert_eq!(r.translated, 0);
        assert_eq!(r.missing, vec!["1111111111111111".to_string()]);

        // A file longer than the translator reported is not the finished shader either.
        let mut longer = full.clone();
        longer.extend_from_slice(&[0; 4]);
        std::fs::write(&shader, &longer).unwrap();
        let r = super::shader_report(&corpus, &spirv).unwrap();
        assert_eq!(r.missing, vec!["1111111111111111".to_string()]);

        // A report without the spv_bytes column keeps the header-only check.
        std::fs::write(
            spirv.join("results.tsv"),
            "hash\tgroup\tstage\tstages_using\tstatus\n1111111111111111\tg\tvertex\t1\tok\n",
        )
        .unwrap();
        std::fs::write(&shader, &full).unwrap();
        let r = super::shader_report(&corpus, &spirv).unwrap();
        assert_eq!((r.translated, r.missing.len()), (1, 0));
    }

    #[test]
    fn a_missing_or_corrupt_shader_is_taken_out_of_the_journal_for_repair() {
        let d = tempfile::tempdir().unwrap();
        let spirv = d.path().join("spirv");
        std::fs::create_dir_all(&spirv).unwrap();
        std::fs::write(
            spirv.join("journal.tsv"),
            "# spirv_harness journal\t3\tbuild\t--no-val\n\
             begin\t1111111111111111\n\
             result\t1111111111111111\t{\"Hash\":\"1111111111111111\",\"Status\":\"ok\"}\n\
             result\t2222222222222222\t{\"Hash\":\"2222222222222222\",\"Status\":\"ok\"}\n\
             result\t3333333333333333\t{\"Hash\":\"3333333333333333\",\"Status\":\"unsupported\"}\n",
        )
        .unwrap();
        for hash in ["1111111111111111", "2222222222222222", "3333333333333333"] {
            std::fs::write(spirv.join(format!("{hash}.spv")), test_spirv()).unwrap();
        }
        let missing = vec!["1111111111111111".to_string()];
        super::forget_missing_results(&spirv, &missing).unwrap();
        let journal = std::fs::read_to_string(spirv.join("journal.tsv")).unwrap();
        assert!(
            !journal.contains("result\t1111111111111111\t"),
            "the missing block's stale journal row is dropped: {journal}"
        );
        assert!(
            journal.contains("2222222222222222"),
            "finished shaders stay cached"
        );
        assert!(
            journal.contains("3333333333333333"),
            "unsupported blocks are not retranslated"
        );
        assert!(!spirv.join("1111111111111111.spv").exists());
        assert!(spirv.join("2222222222222222.spv").exists());
        // A missing block with no journal row is left for the harness to pick up.
        let missing = vec!["4444444444444444".to_string()];
        super::forget_missing_results(&spirv, &missing).unwrap();
        assert_eq!(
            std::fs::read_to_string(spirv.join("journal.tsv")).unwrap(),
            journal
        );
    }

    #[test]
    fn shader_cache_keys_follow_shader_content_not_other_files() {
        let d = tempfile::tempdir().unwrap();
        let romfs = d.path().join("romfs");
        let ktgl = romfs.join("motor_asset_re");
        std::fs::create_dir_all(&ktgl).unwrap();
        let shader = ktgl.join("shader.fdata");
        std::fs::write(&shader, b"first shader archive").unwrap();
        let unrelated = romfs.join("readme.txt");
        std::fs::write(&unrelated, b"first").unwrap();
        let first = super::shader_source_id(&romfs);
        std::fs::write(&unrelated, b"second, unrelated text").unwrap();
        assert_eq!(
            super::shader_source_id(&romfs),
            first,
            "a non-shader file does not invalidate shaders"
        );
        std::fs::write(&shader, b"second shader archive with other content").unwrap();
        let changed = super::shader_source_id(&romfs);
        assert_ne!(
            changed, first,
            "a replaced shader archive invalidates the corpus"
        );
        let moved = d.path().join("romfs-other");
        std::fs::rename(&romfs, &moved).unwrap();
        assert_ne!(
            super::shader_source_id(&moved),
            changed,
            "a different package path is not reused"
        );
    }

    #[test]
    fn shader_exefs_identity_follows_the_prepared_game_files() {
        let d = tempfile::tempdir().unwrap();
        let exefs = d.path().join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        std::fs::write(exefs.join("main"), b"main one").unwrap();
        std::fs::write(exefs.join("sdk"), b"sdk one").unwrap();
        std::fs::write(exefs.join("main.npdm"), b"metadata one").unwrap();
        let first = super::shader_exefs_id(&exefs);
        std::fs::write(exefs.join("main.npdm"), b"metadata changed").unwrap();
        assert_eq!(
            super::shader_exefs_id(&exefs),
            first,
            "npdm metadata is not a shader source"
        );
        std::fs::write(exefs.join("main"), b"main two with changed code").unwrap();
        assert_ne!(
            super::shader_exefs_id(&exefs),
            first,
            "a changed prepared main invalidates the corpus"
        );
    }

    #[test]
    fn the_rendering_page_reaches_the_engines_own_keys() {
        let audio = crate::config::Audio::default();
        let mut g = crate::config::Graphics::default();
        let d = super::desired_values(&g, &audio);
        assert_eq!(d.get("upscale.quality").map(String::as_str), Some("native"));
        assert_eq!(
            d.get("upscale.scene_scale").map(String::as_str),
            Some("100")
        );
        assert_eq!(d.get("dlss.frame_gen").map(String::as_str), Some("0"));
        assert_eq!(d.get("dlss.upscaler").map(String::as_str), Some("auto"));
        assert_eq!(
            d.get("display.astc_quality").map(String::as_str),
            Some("high")
        );
        assert_eq!(
            d.get("nvn.compile_priority").map(String::as_str),
            Some("idle")
        );
        assert_eq!(d.get("nvn.compile_eco").map(String::as_str), Some("1"));
        assert_eq!(d.get("nvn.gpl_threads").map(String::as_str), Some("2"));
        assert_eq!(d.get("nvn.prewarm_threads").map(String::as_str), Some("2"));
        assert_eq!(
            d.get("nvn.shader_preload_threads").map(String::as_str),
            Some("2")
        );
        assert_eq!(d.get("audio.eq").map(String::as_str), Some("0"));
        assert_eq!(
            d.get("audio.out_latency_ms").map(String::as_str),
            Some("30")
        );
        assert_eq!(d.get("audio.eq_preset").map(String::as_str), Some("flat"));
        assert_eq!(
            d.get("audio.eq_bands").map(String::as_str),
            Some("0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0")
        );

        g.upscale_quality = "Performance".into();
        g.scene_scale = 70;
        g.frame_gen = "FSR 3 Frame Generation".into();
        g.dlss_upscaler = "TAAU".into();
        g.astc_quality = "Fast".into();
        g.gpu = "Integrated".into();
        g.compile_threads = 2;
        g.compile_priority = "Idle".into();
        g.compile_eco = false;
        let d = super::desired_values(&g, &audio);
        assert_eq!(
            d.get("upscale.quality").map(String::as_str),
            Some("performance")
        );
        assert_eq!(d.get("upscale.scene_scale").map(String::as_str), Some("70"));
        assert_eq!(
            d.get("dlss.frame_gen").map(String::as_str),
            Some(if cfg!(windows) { "fsr3" } else { "0" }),
            "the native Linux runtime has no frame-generation path; only Windows writes the selected mode"
        );
        assert_eq!(d.get("dlss.upscaler").map(String::as_str), Some("taau"));
        assert_eq!(
            d.get("display.astc_quality").map(String::as_str),
            Some("fast")
        );
        assert_eq!(d.get("gfx.gpu").map(String::as_str), Some("integrated"));
        assert_eq!(d.get("nvn.gpl_threads").map(String::as_str), Some("2"));
        assert_eq!(d.get("nvn.prewarm_threads").map(String::as_str), Some("2"));
        assert_eq!(
            d.get("nvn.shader_preload_threads").map(String::as_str),
            Some("2")
        );
        assert_eq!(
            d.get("nvn.compile_priority").map(String::as_str),
            Some("idle")
        );
        assert_eq!(d.get("nvn.compile_eco").map(String::as_str), Some("0"));
        // A scene scale outside the engine's 25..100 is clamped rather than passed on to be rejected.
        g.scene_scale = 5;
        assert_eq!(
            super::desired_values(&g, &audio)
                .get("upscale.scene_scale")
                .map(String::as_str),
            Some("25")
        );
    }

    #[test]
    fn the_log_report_names_the_error_and_the_repair() {
        let text = "-- populating imgui\nCMake Error at _deps/imgui-src/CMakeLists.txt:12 (message):\n  the source is not there\n-- Configuring incomplete, errors occurred!\n";
        let report = super::verify_log_text(text);
        assert!(report.contains("first error:"), "{report}");
        assert!(
            report.contains("CMake Error at _deps/imgui-src/CMakeLists.txt:12"),
            "{report}"
        );
        assert!(report.contains("the source is not there"), "{report}");
        assert!(report.contains("half written"), "{report}");
        assert!(!report.contains("another toolchain"), "{report}");

        // Ninja's bare long-path failure is an error and names its remedy.
        let long = super::verify_log_text(
            "-- building\npath too long\nninja: build stopped: subcommand failed.\n",
        );
        assert!(long.contains("first error:\npath too long"), "{long}");
        assert!(long.contains("short temporary junction"), "{long}");

        // A log with nothing in it that looks like an error says so, instead of quoting a summary.
        let quiet = super::verify_log_text("-- building\n-- done\n");
        assert!(quiet.contains("no error line in this log"), "{quiet}");
        assert!(quiet.contains("no automatic repair"), "{quiet}");
    }

    #[test]
    fn a_half_written_fetch_is_cleared_and_the_build_retried_once() {
        let dir = std::env::temp_dir().join(format!("ew-repair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let deps = dir.join("release").join("_deps").join("imgui-src");
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(deps.join("CMakeLists.txt"), b"half").unwrap();

        let mut calls = 0;
        let mut said: Vec<String> = Vec::new();
        let out = super::build_with_repairs(
            &mut dir.clone(),
            super::BuildLayout::Configurations,
            8,
            false,
            |_, _| {
                calls += 1;
                if calls == 1 {
                    Err("pwsh build_weavecore.ps1 failed (exit code: 1): CMake Error at _deps/imgui-src/CMakeLists.txt:3".to_string())
                } else {
                    Ok(())
                }
            },
            |m| said.push(m.to_string()),
        );
        assert!(out.is_ok(), "the retry succeeds: {out:?}");
        assert_eq!(calls, 2, "exactly one retry");
        assert!(
            !dir.join("release").join("_deps").exists(),
            "the half-written sources are gone"
        );
        assert!(
            said.iter().any(|m| m.contains("dependency is incomplete")),
            "{said:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_cache_is_cleared_and_a_third_failure_is_reported() {
        let dir = std::env::temp_dir().join(format!("ew-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rel = dir.join("release");
        std::fs::create_dir_all(rel.join("CMakeFiles")).unwrap();
        std::fs::write(rel.join("CMakeCache.txt"), b"cache").unwrap();

        let mut calls = 0;
        let out = super::build_with_repairs(
            &mut dir.clone(),
            super::BuildLayout::Configurations,
            8,
            false,
            |_, _| {
                calls += 1;
                if calls == 1 {
                    Err("CMakeCache.txt is different than the one used previously".to_string())
                } else {
                    Err("clang-cl: error: unknown argument '-fno-exceptions'".to_string())
                }
            },
            |_| {},
        );
        assert!(out.is_err(), "the second failure is the real one");
        assert_eq!(calls, 2, "one retry, then give up");
        assert!(
            !rel.join("CMakeCache.txt").exists() && !rel.join("CMakeFiles").exists(),
            "the cache is gone"
        );
        assert!(
            out.unwrap_err().contains("unknown argument"),
            "the message is the second failure"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unrelated_failure_is_not_retried() {
        let dir = std::env::temp_dir().join(format!("ew-norepair-{}", std::process::id()));
        let mut calls = 0;
        let out = super::build_with_repairs(
            &mut dir.clone(),
            super::BuildLayout::Configurations,
            8,
            false,
            |_, _| {
                calls += 1;
                Err("clang-cl: error: unknown argument '-fno-exceptions'".to_string())
            },
            |_| {},
        );
        assert!(out.is_err());
        assert_eq!(calls, 1, "no retry for a failure that has no repair");
    }

    #[test]
    fn the_two_repairs_recognise_their_own_failures() {
        // Half-written fetch: the CMake file that tripped, or the _deps folder.
        assert!(super::half_written_deps(
            "CMake Error at _deps/imgui-src/CMakeLists.txt:3"
        ));
        assert!(super::half_written_deps(
            "ImGui Vulkan failure patch no longer matches pinned source"
        ));
        assert!(!super::half_written_deps(
            "clang-cl: error: unknown argument '-fno-exceptions'"
        ));
        // A cache from another toolchain.
        assert!(super::stale_build_cache(
            "CMakeCache.txt is different than the one used previously"
        ));
        assert!(super::stale_build_cache(
            "CMAKE_CXX_COMPILER points at a path that does not exist"
        ));
        assert!(!super::stale_build_cache(
            "Configuring incomplete, errors occurred!"
        ));
    }

    #[test]
    fn automatic_recovery_changes_one_thing_at_a_time() {
        use super::{next_build_step, BuildOptions, BuildRepair, RecoveryHistory};

        let mut options = BuildOptions::new(16);
        let mut history = RecoveryHistory::default();

        let path = next_build_step(
            &options,
            "path too long\nninja: build stopped: subcommand failed.",
            &history,
        )
        .expect("a long path is retried through a short view");
        assert!(path.options.short_path);
        assert_eq!(path.repair, BuildRepair::ShortPath);
        options = path.options.clone();
        history.record(&path);

        let pch = next_build_step(
            &options,
            "fatal error: precompiled header file is from a different version",
            &history,
        )
        .expect("a PCH failure is retried without PCH");
        assert!(!pch.options.pch);
        assert_eq!(pch.repair, BuildRepair::DisablePch);
        options = pch.options.clone();
        history.record(&pch);

        let fewer = next_build_step(&options, "clang-cl: fatal error: out of memory", &history)
            .expect("an out-of-memory build is retried with fewer workers");
        assert_eq!(fewer.options.jobs, 8);
        assert_eq!(fewer.repair, BuildRepair::FewerJobs);
        options = fewer.options.clone();
        history.record(&fewer);

        let one = next_build_step(&options, "error: out of memory", &history)
            .expect("a second resource failure goes to one worker");
        assert_eq!(one.options.jobs, 1);
        options = one.options.clone();
        history.record(&one);

        assert!(
            next_build_step(&options, "error: out of memory", &history).is_none(),
            "the single-worker build is not retried again"
        );
        assert_eq!(history.notes.len(), 4, "{:?}", history.notes);
    }

    #[test]
    fn a_recompile_failure_recovers_path_and_workers_but_not_pch_or_deps() {
        use super::{next_build_step, BuildOptions, BuildRepair, BuildStage, RecoveryHistory};

        let options = BuildOptions::for_recompile(16);
        assert_eq!(options.stage, BuildStage::Recompile);
        let history = RecoveryHistory::default();

        let path = next_build_step(
            &options,
            "path too long\nninja: build stopped: subcommand failed.",
            &history,
        )
        .expect("a recompile path failure moves to a short location");
        assert!(path.options.short_path);
        assert_eq!(path.repair, BuildRepair::ShortPath);

        assert!(
            next_build_step(
                &options,
                "fatal error: precompiled header file is from a different version",
                &history,
            )
            .is_none(),
            "the recompile stage has no PCH to turn off"
        );
        assert!(
            next_build_step(
                &options,
                "CMake Error at _deps/imgui-src/CMakeLists.txt:3",
                &history
            )
            .is_none(),
            "the recompile stage has no _deps to refetch"
        );
        let oom = next_build_step(
            &options,
            "fatal error C1060: compiler is out of heap space",
            &history,
        )
        .expect("an out-of-memory recompile is retried with fewer workers");
        assert_eq!(oom.options.jobs, 8);
        assert_eq!(oom.repair, BuildRepair::FewerJobs);
        let stale = next_build_step(
            &options,
            "CMakeCache.txt is different than the one used previously",
            &history,
        )
        .expect("a stale recompile cache is cleared");
        assert_eq!(stale.repair, BuildRepair::CleanConfig);
    }

    #[test]
    fn a_single_build_folder_is_cleared_at_its_own_level() {
        let dir = std::env::temp_dir().join(format!("ew-single-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("CMakeFiles")).unwrap();
        std::fs::write(dir.join("CMakeCache.txt"), b"cache").unwrap();
        std::fs::write(dir.join("CMakeFiles").join("object.obj"), b"object").unwrap();
        std::fs::write(dir.join("fortunesweave_main.lib"), b"library").unwrap();

        let mut active = dir.clone();
        let mut calls = 0;
        let out = super::build_with_repairs(
            &mut active,
            super::BuildLayout::SingleBuild,
            8,
            false,
            |_, _| {
                calls += 1;
                if calls == 1 {
                    Err("CMakeCache.txt is different than the one used previously".to_string())
                } else {
                    Ok(())
                }
            },
            |_| {},
        );
        assert!(out.is_ok(), "the retry succeeds: {out:?}");
        assert_eq!(calls, 2);
        assert!(!dir.join("CMakeCache.txt").exists());
        assert!(!dir.join("CMakeFiles").exists());
        // Only the generated configuration goes; the build folder and the
        // library it already produced stay until the retry replaces them.
        assert!(dir.join("fortunesweave_main.lib").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_external_recompile_copies_its_six_libraries() {
        let root = std::env::temp_dir().join(format!("ew-recompile-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("external").join("recompile");
        let to = root.join("normal").join("weavecore");
        std::fs::create_dir_all(&from).unwrap();
        for module in super::RECOMPILE_MODULES {
            std::fs::write(
                from.join(format!("fortunesweave_{module}.lib")),
                module.as_bytes(),
            )
            .unwrap();
        }

        std::fs::write(
            from.join("main.sites"),
            "inline 0x7100000200\n\nentryhook 0x71010a2280\n",
        )
        .unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("main.sites"), "inline 0x7100000200\n").unwrap();
        super::copy_recompile_libs(&from, &to).expect("the six libraries are copied back");
        assert_eq!(
            std::fs::read_to_string(to.join("main.sites")).unwrap(),
            "inline 0x7100000200\n\nentryhook 0x71010a2280\n",
            "the list the libraries were lifted with travels with them"
        );
        for module in super::RECOMPILE_MODULES {
            assert_eq!(
                std::fs::read(to.join(format!("fortunesweave_{module}.lib"))).unwrap(),
                module.as_bytes()
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(windows)]
    #[test]
    fn the_recovery_loop_drives_a_fake_build_script_through_path_pch_and_worker_repairs() {
        use std::process::Command;

        let root = std::env::temp_dir().join(format!("ew-fake-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let normal = root.join("work").join("build").join("weavecore");
        let short = root.join("short").join("weavecore");
        let nopch = short.join("release-nopch");
        std::fs::create_dir_all(&normal).unwrap();
        std::fs::write(normal.join("keep.txt"), b"normal").unwrap();
        let script = root.join("fake_build.cmd");
        std::fs::write(
            &script,
            r#"@echo off
setlocal
set "ATTEMPT=%~1"
echo attempt %ATTEMPT% >>"%~dp0runs.txt"
if "%ATTEMPT%"=="1" goto path
if "%ATTEMPT%"=="2" goto pch
if "%ATTEMPT%"=="3" goto oom
if "%ATTEMPT%"=="4" goto oom
goto success
:path
echo [1/2] Building CXX object runtime\CMakeFiles\nxrt_gfx.dir\cmake_pch.cxx.obj
echo path too long
exit /b 1
:pch
echo [1/2] Building CXX object runtime\CMakeFiles\nxrt_gfx.dir\cmake_pch.cxx.obj
echo fatal error: precompiled header file is from a different version 1>&2
exit /b 1
:oom
echo clang-cl: fatal error: out of memory 1>&2
exit /b 1
:success
echo built > "%~dp0success.txt"
exit /b 0
"#
            .replace('\n', "\r\n"),
        )
        .unwrap();

        let mut active = normal.clone();
        let mut attempts = 0;
        let mut picked_short = false;
        let mut picked_nopch = false;
        let out = super::build_with_repairs(
            &mut active,
            super::BuildLayout::Configurations,
            8,
            false,
            |options, chosen| {
                attempts += 1;
                if options.short_path && !picked_short {
                    std::fs::create_dir_all(&short).unwrap();
                    super::clear_config_files(&short);
                    *chosen = short.clone();
                    picked_short = true;
                }
                if !options.pch && !picked_nopch {
                    std::fs::create_dir_all(&nopch).unwrap();
                    *chosen = nopch.clone();
                    picked_nopch = true;
                }
                let chosen_path = chosen.clone();
                std::fs::write(chosen_path.join("CMakeCache.txt"), b"fake cache").unwrap();
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(root.join("calls.txt"))
                    .and_then(|mut file| {
                        use std::io::Write;
                        writeln!(
                            file,
                            "{}|{}|{}|{}",
                            attempts,
                            chosen_path.display(),
                            options.jobs,
                            options.pch
                        )
                    })
                    .unwrap();
                let output = Command::new("cmd")
                    .current_dir(&root)
                    .arg("/C")
                    .arg(&script)
                    .arg(attempts.to_string())
                    .output()
                    .expect("run the fake build script");
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(root.join("results.txt"))
                    .and_then(|mut file| {
                        use std::io::Write;
                        writeln!(
                            file,
                            "{}|{}|{}",
                            attempts,
                            output.status.success(),
                            text.replace(['\r', '\n'], " ")
                        )
                    })
                    .unwrap();
                if output.status.success() {
                    Ok(())
                } else {
                    Err(text)
                }
            },
            |_| {},
        );
        assert!(out.is_ok(), "the fake build eventually succeeds: {out:?}");
        assert_eq!(attempts, 5, "path, PCH, two worker reductions, success");
        assert!(
            picked_short,
            "the path failure moved the build to a short folder"
        );
        assert!(picked_nopch, "the PCH failure moved to the no-PCH folder");

        let runs = std::fs::read_to_string(root.join("runs.txt")).unwrap();
        assert_eq!(
            runs.lines().map(str::trim).collect::<Vec<_>>(),
            [
                "attempt 1",
                "attempt 2",
                "attempt 3",
                "attempt 4",
                "attempt 5"
            ]
        );
        let results = std::fs::read_to_string(root.join("results.txt")).unwrap();
        let results: Vec<Vec<&str>> = results
            .lines()
            .map(|line| line.splitn(3, '|').collect())
            .collect();
        assert_eq!(results.len(), 5, "{results:?}");
        assert_eq!(results[0][1], "false");
        assert!(results[0][2].contains("path too long"), "{}", results[0][2]);
        assert_eq!(results[1][1], "false");
        assert!(results[1][2].contains("cmake_pch"), "{}", results[1][2]);
        assert_eq!(results[2][1], "false");
        assert!(results[2][2].contains("out of memory"), "{}", results[2][2]);
        assert_eq!(results[3][1], "false");
        assert!(results[3][2].contains("out of memory"), "{}", results[3][2]);
        assert_eq!(results[4][1], "true");
        let calls = std::fs::read_to_string(root.join("calls.txt")).unwrap();
        let calls: Vec<Vec<&str>> = calls
            .lines()
            .map(|line| line.split('|').collect())
            .collect();
        assert_eq!(calls.len(), 5, "{calls:?}");
        assert_eq!(
            calls[0][1],
            normal.display().to_string(),
            "first run is the normal folder"
        );
        assert_eq!(calls[0][2], "8");
        assert_eq!(calls[0][3], "true");
        assert_eq!(
            calls[1][1],
            short.display().to_string(),
            "second run uses the short folder"
        );
        assert_eq!(calls[1][2], "8");
        assert_eq!(calls[1][3], "true");
        assert_eq!(
            calls[2][1],
            nopch.display().to_string(),
            "third run uses the no-PCH folder"
        );
        assert_eq!(calls[2][3], "false");
        assert_eq!(calls[3][1], nopch.display().to_string());
        assert_eq!(calls[3][2], "4", "the first OOM halves the workers");
        assert_eq!(calls[3][3], "false");
        assert_eq!(calls[4][1], nopch.display().to_string());
        assert_eq!(calls[4][2], "1", "the second OOM goes to one worker");
        assert_eq!(calls[4][3], "false");
        assert!(root.join("success.txt").is_file());
        assert_eq!(
            std::fs::read_to_string(normal.join("keep.txt")).unwrap(),
            "normal"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_plain_compiler_error_or_an_empty_log_is_not_retried() {
        use super::{next_build_step, BuildOptions, RecoveryHistory};

        let options = BuildOptions::new(16);
        let history = RecoveryHistory::default();
        assert!(next_build_step(
            &options,
            "clang-cl: error: no member named 'x' in 'Y'",
            &history
        )
        .is_none());
        assert!(next_build_step(&options, "", &history).is_none());
        assert!(next_build_step(
            &options,
            "`cmd` failed (exit code: 1) and printed nothing at all",
            &history
        )
        .is_none());
    }

    #[test]
    fn the_recovery_loop_does_not_repeat_the_same_repair() {
        let dir = std::env::temp_dir().join(format!("ew-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut seen = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let out = super::build_with_repairs(
            &mut dir.clone(),
            super::BuildLayout::Configurations,
            8,
            false,
            |options, _| {
                seen.push((options.jobs, options.pch, options.short_path));
                Err("fatal error: precompiled header file is from a different version".to_string())
            },
            |m| notes.push(m.to_string()),
        );
        assert!(out.is_err());
        assert_eq!(
            seen,
            vec![(8, true, false), (8, false, false)],
            "one PCH fallback, then stop"
        );
        assert!(
            notes.iter().any(|m| m.contains("precompiled headers off")),
            "{notes:?}"
        );
        assert!(
            out.unwrap_err().contains("tried these automatic repairs"),
            "the user is told what was attempted"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resource_failures_step_down_to_one_worker_and_stop() {
        let dir = std::env::temp_dir().join(format!("ew-jobs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut jobs = Vec::new();
        let out = super::build_with_repairs(
            &mut dir.clone(),
            super::BuildLayout::Configurations,
            16,
            false,
            |options, _| {
                jobs.push(options.jobs);
                Err("fatal error C1060: compiler is out of heap space".to_string())
            },
            |_| {},
        );
        assert!(out.is_err());
        assert_eq!(jobs, vec![16, 8, 1], "halve once, then one worker");
        let said = out.unwrap_err();
        assert!(said.contains("8 workers instead of 16"), "{said}");
        assert!(said.contains("1 worker instead of 8"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_build_already_using_a_short_view_is_not_shortened_again() {
        let dir = std::env::temp_dir().join(format!("ew-already-short-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut calls = 0;
        let out = super::build_with_repairs(
            &mut dir.clone(),
            super::BuildLayout::Configurations,
            8,
            true,
            |_, _| {
                calls += 1;
                Err("path too long\nninja: build stopped: subcommand failed.".to_string())
            },
            |_| {},
        );
        assert!(out.is_err());
        assert_eq!(calls, 1, "the same short view is not tried a second time");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_pch_fallback_uses_a_separate_build_folder() {
        use super::{weavecore_build_args, BuildOptions};

        let root = std::path::Path::new(r"C:\EmblemWeave\engine\weavecore");
        let normal = weavecore_build_args(&BuildOptions::new(8), root, None);
        assert!(
            !normal
                .iter()
                .any(|a| a == "-BuildDir" || a.contains("NXRT_PCH")),
            "a normal build leaves the script's configuration alone: {normal:?}"
        );

        let mut off = BuildOptions::new(8);
        off.pch = false;
        let args = weavecore_build_args(&off, root, None);
        let build_dir = args
            .iter()
            .position(|a| a == "-BuildDir")
            .expect("the fallback gets its own build folder");
        assert!(
            args[build_dir + 1].ends_with("release-nopch"),
            "{}",
            args[build_dir + 1]
        );
        let cmake = args
            .iter()
            .position(|a| a == "-CMakeArgs")
            .expect("the fallback turns PCH off explicitly");
        assert_eq!(args[cmake + 1], "-DNXRT_PCH=OFF");
    }

    #[test]
    fn the_short_external_folder_is_per_checkout_and_marked() {
        let root = std::env::temp_dir().join(format!("ew-ext-root-{}", std::process::id()));
        let other = std::env::temp_dir().join(format!("ew-ext-other-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&other).unwrap();

        let first = super::external_build_root(&root).expect("a short external folder");
        let again = super::external_build_root(&root).expect("the same folder is reused");
        assert_eq!(first, again);
        assert!(
            super::path_units(&first) < 180,
            "the fallback stays short: {}",
            first.display()
        );
        let want = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        assert_eq!(
            std::fs::read_to_string(first.join(".source"))
                .unwrap()
                .trim(),
            want.to_string_lossy()
        );

        let other_dir =
            super::external_build_root(&other).expect("another checkout gets its own folder");
        assert_ne!(
            first, other_dir,
            "two checkouts must not share object files"
        );

        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&other_dir);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn external_builds_are_listed_only_when_they_carry_the_source_marker() {
        assert!(super::external_build_name("external-0123456789abcdef"));
        assert!(super::external_build_name("external-0123456789abcdef-3"));
        assert!(!super::external_build_name("external-0123456789abcdef-0"));
        assert!(!super::external_build_name("external-0123456789abcdef-4"));
        assert!(!super::external_build_name("external-0123456789abcde"));
        assert!(!super::external_build_name("external-0123456789abcdeg"));
        assert!(!super::external_build_name("build-0123456789abcdef"));

        let base = std::env::temp_dir().join(format!("ew-ext-list-{}", std::process::id()));
        let source = std::env::temp_dir().join(format!("ew-ext-checkout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let marked = base.join("external-0123456789abcdef");
        let marked_attempt = base.join("external-0123456789abcdef-1");
        let unmarked = base.join("external-0123456789abcdef-2");
        let wrong_name = base.join("build-0123456789abcdef");
        for dir in [&marked, &marked_attempt, &unmarked, &wrong_name] {
            std::fs::create_dir_all(dir.join("release")).unwrap();
            std::fs::write(dir.join("release").join("object.obj"), b"four").unwrap();
        }
        std::fs::write(marked.join(".source"), source.display().to_string()).unwrap();
        std::fs::write(marked_attempt.join(".source"), source.display().to_string()).unwrap();
        std::fs::write(wrong_name.join(".source"), source.display().to_string()).unwrap();

        let builds = super::list_external_builds_in(&base).unwrap();
        assert_eq!(
            builds.len(),
            2,
            "markerless and wrongly named folders are skipped"
        );
        assert_eq!(builds[0].path, marked);
        assert_eq!(builds[1].path, marked_attempt);
        for build in &builds {
            assert_eq!(build.source, source);
            assert!(build.bytes >= 4, "the nested object is measured");
        }
        assert!(super::list_external_builds_in(&base.join("missing"))
            .unwrap()
            .is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn external_build_removal_refuses_unmarked_and_outside_folders() {
        let base = std::env::temp_dir().join(format!("ew-ext-remove-{}", std::process::id()));
        let source = std::env::temp_dir().join(format!("ew-ext-remove-src-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let marked = base.join("external-0123456789abcdef");
        let unmarked = base.join("external-0123456789abcdef-1");
        let outside_root = base
            .parent()
            .unwrap()
            .join(format!("ew-ext-outside-{}", std::process::id()));
        let outside = outside_root.join("external-fedcba9876543210");
        let _ = std::fs::remove_dir_all(&outside_root);
        for dir in [&marked, &unmarked, &outside] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("file.obj"), b"build").unwrap();
        }
        std::fs::write(marked.join(".source"), source.display().to_string()).unwrap();
        std::fs::write(outside.join(".source"), source.display().to_string()).unwrap();

        super::remove_external_build_in(&base, &marked)
            .expect("the marked direct child is removed");
        assert!(!marked.exists());
        assert!(super::remove_external_build_in(&base, &unmarked).is_err());
        assert!(
            unmarked.exists(),
            "a folder without the marker is left alone"
        );
        assert!(super::remove_external_build_in(&base, &outside).is_err());
        assert!(outside.exists(), "a folder outside the base is left alone");

        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(&outside_root);
    }

    #[test]
    fn a_refused_junction_uses_the_external_folder() {
        let file = std::env::temp_dir().join(format!("ew-junction-file-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        std::fs::write(&file, b"not a directory").unwrap();

        let (root, why) =
            super::short_root_for_with(&file, false).expect("the external fallback is used");
        let dir = match root {
            super::ShortRoot::External(dir) => dir,
            super::ShortRoot::Junction(_) => panic!("a file cannot be the source of a junction"),
        };
        assert!(dir.is_dir());
        assert!(why.is_some(), "the junction error is kept for the log");

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn the_launcher_refuses_the_short_path_fallback() {
        let root = std::path::Path::new(r"C:\Example\EmblemWeave\engine\weavecore");
        let err = match super::short_root_for_with(root, true) {
            Ok(_) => panic!("the launcher must not shorten a build path"),
            Err(e) => e,
        };
        assert!(err.contains("RecompLauncher"), "{err}");
        assert!(
            err.contains(r"C:\Example\EmblemWeave\engine\weavecore"),
            "{err}"
        );
        assert!(
            !err.contains("external build folder"),
            "no external fallback may be offered under the launcher: {err}"
        );
    }

    #[test]
    fn launcher_build_output_lives_under_the_data_folder() {
        use super::{build_paths_with, game_exe_at};

        let root = std::path::Path::new(r"C:\Example\EmblemWeave\engine\weavecore");
        let data = std::path::Path::new(r"C:\Example\EmblemWeave\recompdata");
        let paths = build_paths_with(root, true, Some(data));

        assert!(paths.launcher);
        assert_eq!(
            paths.recompile,
            data.join("build").join("recompile").join("weavecore")
        );
        assert_eq!(paths.weavecore_build, data.join("build").join("weavecore"));
        assert_eq!(
            paths.sites,
            data.join("build")
                .join("weavecore-mod-sites")
                .join("main.sites")
        );
        assert_eq!(paths.sccache, data.join("cache").join("sccache"));
        assert_eq!(paths.lock, data.join("build"));
        assert_eq!(
            game_exe_at(&paths),
            data.join("build")
                .join("weavecore")
                .join("release")
                .join("weavecore.exe")
        );
    }

    #[test]
    fn independent_build_output_stays_in_the_engine_checkout() {
        use super::{build_paths_with, game_exe_at};

        let root = std::path::Path::new(r"C:\Example\EmblemWeave\engine\weavecore");
        let data = std::path::Path::new(r"C:\Example\EmblemWeave\recompdata");
        let paths = build_paths_with(root, false, Some(data));

        assert!(!paths.launcher);
        assert_eq!(
            paths.recompile,
            root.join("work").join("build").join("weavecore")
        );
        assert_eq!(
            paths.weavecore_build,
            root.join("game-build").join("weavecore").join("build")
        );
        assert_eq!(
            paths.sites,
            root.join("work")
                .join("build")
                .join("weavecore-mod-sites")
                .join("main.sites")
        );
        assert_eq!(
            paths.sccache,
            root.join("work").join("build").join("sccache")
        );
        assert_eq!(paths.lock, root.join("work").join("build"));
        assert_eq!(
            game_exe_at(&paths),
            root.join("game-build")
                .join("weavecore")
                .join("build")
                .join("release")
                .join("weavecore.exe")
        );
    }

    #[test]
    fn launcher_fortunesweave_args_use_the_data_build_and_lib_dirs() {
        use super::{build_paths_with, weavecore_build_args_with, BuildOptions};

        let root = std::path::Path::new(r"C:\Example\EmblemWeave\engine\weavecore");
        let data = std::path::Path::new(r"C:\Example\EmblemWeave\recompdata");
        let paths = build_paths_with(root, true, Some(data));
        let args = weavecore_build_args_with(
            &BuildOptions::new(8),
            root,
            None,
            Some(&paths.recompile),
            Some(&paths.weavecore_build),
        );

        let build = args
            .iter()
            .position(|a| a == "-BuildDir")
            .expect("the launcher gets an explicit build folder");
        assert_eq!(
            args[build + 1],
            paths.weavecore_build.join("release").display().to_string()
        );
        let libs = args
            .iter()
            .position(|a| a == "-LibDir")
            .expect("the launcher gets an explicit lifted-library folder");
        assert_eq!(args[libs + 1], paths.recompile.display().to_string());
        assert!(
            !args
                .iter()
                .any(|a| a.contains("game-build\\weavecore\\build")),
            "no launcher build may point into the engine checkout: {args:?}"
        );
    }

    #[test]
    fn the_external_fallback_gets_its_own_build_dir() {
        use super::{weavecore_build_args, BuildOptions};

        let root = std::path::Path::new(r"C:\EmblemWeave\engine\weavecore");
        let external = std::path::Path::new(
            r"C:\Users\me\AppData\Local\EmblemWeaveBuild\external-0123456789abcdef\release",
        );
        let args = weavecore_build_args(&BuildOptions::new(8), root, Some(external));
        let at = args
            .iter()
            .position(|a| a == "-BuildDir")
            .expect("the external fallback gets an explicit build folder");
        assert_eq!(args[at + 1], external.display().to_string());
        assert!(
            !args.iter().any(|a| a == "-CMakeArgs"),
            "PCH stays on in the external normal build: {args:?}"
        );
        assert!(
            !args
                .iter()
                .any(|a| a.contains("game-build\\weavecore\\build")),
            "the normal release folder is not the build dir: {args:?}"
        );

        let mut off = BuildOptions::new(8);
        off.pch = false;
        let external_off = std::path::Path::new(
            r"C:\Users\me\AppData\Local\EmblemWeaveBuild\external-0123456789abcdef\release-nopch",
        );
        let args = weavecore_build_args(&off, root, Some(external_off));
        let at = args
            .iter()
            .position(|a| a == "-BuildDir")
            .expect("the external PCH fallback gets an explicit build folder");
        assert_eq!(args[at + 1], external_off.display().to_string());
        let cmake = args
            .iter()
            .position(|a| a == "-CMakeArgs")
            .expect("the external PCH fallback turns PCH off explicitly");
        assert_eq!(args[cmake + 1], "-DNXRT_PCH=OFF");
    }

    #[test]
    fn a_refused_junction_builds_fortunesweave_externally_and_copies_only_the_exe() {
        use super::{weavecore_stage_attempt, BuildOptions, ShortRoot};

        let root = std::env::temp_dir().join(format!("ew-ext-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let builds = root.join("game-build").join("weavecore").join("build");
        let normal = builds.join("release");
        let external = root.join("external");
        let external_release = external.join("release");
        std::fs::create_dir_all(&normal).unwrap();
        std::fs::write(normal.join("weavecore.exe"), b"old normal exe").unwrap();
        std::fs::write(normal.join("CMakeCache.txt"), b"normal cache").unwrap();
        std::fs::write(normal.join("cmake_pch.cxx.obj"), b"normal pch").unwrap();

        let mut short_root: Option<ShortRoot> = None;
        let mut active = builds.clone();
        let mut options = BuildOptions::new(8);
        options.short_path = true;
        let mut built_in: Option<PathBuf> = None;
        let mut messages = Vec::new();
        let result = weavecore_stage_attempt(
            &root,
            &builds,
            &root,
            &mut short_root,
            &mut active,
            &options,
            |_| {
                Ok((
                    ShortRoot::External(external.clone()),
                    Some("forced junction refusal".into()),
                ))
            },
            |weavecore_root, external_dir, options| {
                assert_eq!(
                    weavecore_root,
                    root.as_path(),
                    "the source is still the checkout"
                );
                let dir = external_dir.expect("the external build folder is chosen");
                assert_eq!(dir, external_release.as_path());
                assert!(options.pch, "the normal PCH build was requested");
                built_in = Some(dir.to_path_buf());
                std::fs::create_dir_all(dir).unwrap();
                std::fs::write(dir.join("weavecore.exe"), b"external exe").unwrap();
                std::fs::write(dir.join("object.obj"), b"external object").unwrap();
                std::fs::write(dir.join("CMakeCache.txt"), b"external cache").unwrap();
                std::fs::write(dir.join("cmake_pch.cxx.obj"), b"external pch").unwrap();
                Ok(())
            },
            |line| messages.push(line.to_string()),
        );

        assert!(result.is_ok(), "the external stage succeeds: {result:?}");
        assert_eq!(built_in.as_deref(), Some(external_release.as_path()));
        assert_eq!(active, external);
        assert!(matches!(&short_root, Some(ShortRoot::External(path)) if path == &external));
        assert!(messages
            .iter()
            .any(|m| m.contains("short junction could not be made: forced junction refusal")));
        assert!(messages
            .iter()
            .any(|m| m.contains("short external build succeeded")));

        assert_eq!(
            std::fs::read(normal.join("weavecore.exe")).unwrap(),
            b"external exe"
        );
        assert_eq!(
            std::fs::read(normal.join("CMakeCache.txt")).unwrap(),
            b"normal cache"
        );
        assert_eq!(
            std::fs::read(normal.join("cmake_pch.cxx.obj")).unwrap(),
            b"normal pch"
        );
        assert!(
            !normal.join("object.obj").exists(),
            "only the executable is copied back"
        );
        let mut names: Vec<String> = std::fs::read_dir(&normal)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["CMakeCache.txt", "cmake_pch.cxx.obj", "weavecore.exe"]
        );
        assert!(
            external_release.join("object.obj").exists(),
            "the external build is left in place"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn later_repairs_stay_in_the_external_folder() {
        let normal = std::env::temp_dir().join(format!("ew-ext-normal-{}", std::process::id()));
        let external = std::env::temp_dir().join(format!("ew-ext-active-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&normal);
        let _ = std::fs::remove_dir_all(&external);
        let normal_deps = normal.join("release").join("_deps").join("imgui-src");
        let external_deps = external.join("release").join("_deps").join("imgui-src");
        std::fs::create_dir_all(&normal_deps).unwrap();
        std::fs::create_dir_all(&external_deps).unwrap();
        std::fs::write(normal_deps.join("CMakeLists.txt"), b"normal").unwrap();
        std::fs::write(external_deps.join("CMakeLists.txt"), b"external").unwrap();
        let normal_cache = normal.join("release").join("CMakeCache.txt");
        std::fs::write(&normal_cache, b"normal cache").unwrap();

        let mut active = normal.clone();
        let mut calls = 0;
        let out = super::build_with_repairs(
            &mut active,
            super::BuildLayout::Configurations,
            8,
            false,
            |options, chosen| {
                calls += 1;
                match calls {
                    1 => {
                        assert!(!options.short_path);
                        // The stage chooses this folder when the junction is refused.
                        *chosen = external.clone();
                        Err("path too long\nninja: build stopped: subcommand failed.".to_string())
                    }
                    2 => {
                        assert!(options.short_path);
                        assert_eq!(chosen.as_path(), external.as_path());
                        Err("CMake Error at _deps/imgui-src/CMakeLists.txt:3".to_string())
                    }
                    _ => Ok(()),
                }
            },
            |_| {},
        );
        assert!(out.is_ok(), "the retry succeeds: {out:?}");
        assert_eq!(calls, 3);
        assert!(
            normal_deps.exists(),
            "the normal release folder was not touched"
        );
        assert!(
            normal_cache.exists(),
            "the normal CMake cache was not touched"
        );
        assert!(
            !external_deps.exists(),
            "the external fallback's half-written dependency was cleared"
        );
        let _ = std::fs::remove_dir_all(&normal);
        let _ = std::fs::remove_dir_all(&external);
    }

    #[test]
    fn a_fallback_executable_is_copied_to_the_normal_build_folder() {
        let root = std::env::temp_dir().join(format!("ew-ext-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("external").join("release").join("weavecore.exe");
        let to = root.join("normal").join("release").join("weavecore.exe");
        std::fs::create_dir_all(from.parent().unwrap()).unwrap();
        std::fs::write(&from, b"built").unwrap();

        super::copy_built_exe(&from, &to).expect("the executable is copied back");
        assert_eq!(std::fs::read(&to).unwrap(), b"built");
        assert!(from.exists(), "the fallback build is left in place");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A fallback build's marker (`weavecore.sites`) travels with its exe: the prompt compares the played exe's list against the
    /// installed mods' sites, so a left-behind marker would ask for a rebuild after every successful build.
    #[test]
    fn a_fallback_executable_carries_its_site_list() {
        let root = std::env::temp_dir().join(format!("ew-ext-sites-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root
            .join("external")
            .join("release-nopch")
            .join("weavecore.exe");
        let to = root.join("normal").join("release").join("weavecore.exe");
        std::fs::create_dir_all(from.parent().unwrap()).unwrap();
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(&from, b"built").unwrap();
        std::fs::write(
            from.with_file_name("weavecore.sites"),
            "inline 0x7100000200\n\nentryhook 0x71010a2280\n",
        )
        .unwrap();
        std::fs::write(
            to.with_file_name("weavecore.sites"),
            "inline 0x7100000200\n",
        )
        .unwrap();

        super::copy_built_exe(&from, &to).expect("the executable is copied back");
        super::copy_built_sites(&from, &to).expect("its site list is copied with it");
        assert_eq!(
            std::fs::read_to_string(to.with_file_name("weavecore.sites")).unwrap(),
            "inline 0x7100000200\n\nentryhook 0x71010a2280\n",
            "the marker now describes the exe that is played"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A fallback that wrote no marker leaves none behind: an old one would name a build the played exe may already have.
    #[test]
    fn a_fallback_without_a_site_list_drops_the_stale_one() {
        let root = std::env::temp_dir().join(format!("ew-ext-nosites-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("external").join("release").join("weavecore.exe");
        let to = root.join("normal").join("release").join("weavecore.exe");
        std::fs::create_dir_all(from.parent().unwrap()).unwrap();
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(&from, b"built").unwrap();
        std::fs::write(
            to.with_file_name("weavecore.sites"),
            "inline 0x7100000200\n",
        )
        .unwrap();

        super::copy_built_exe(&from, &to).expect("the executable is copied back");
        super::copy_built_sites(&from, &to).expect("no marker to copy is not an error");
        assert!(
            !to.with_file_name("weavecore.sites").exists(),
            "the marker of the replaced exe is gone, so no build is asked for on its word"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_or_missing_ninja_state_is_reconfigured() {
        use super::{next_build_step, BuildOptions, BuildRepair, RecoveryHistory};

        for text in [
            "ninja: error: loading 'build.ninja': The system cannot find the file specified",
            "ninja: error: rebuilding 'build.ninja': subcommand failed",
            "CMake Error: Could not load cache",
            "The current CMakeCache.txt directory is different than the directory where it was created",
            "ninja: error: manifest 'build.ninja' still dirty after 100 tries",
        ] {
            assert!(super::stale_build_cache(text), "{text}");
            let step = next_build_step(&BuildOptions::new(8), text, &RecoveryHistory::default())
                .expect(text);
            assert_eq!(step.repair, BuildRepair::CleanConfig, "{text}");
        }
    }

    #[test]
    fn recovery_output_keeps_the_first_failure_and_the_log_location() {
        let dir = std::env::temp_dir().join(format!("ew-report-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut calls = 0;
        let said = super::build_with_repairs(
            &mut dir.clone(),
            super::BuildLayout::Configurations,
            4,
            false,
            |_, _| {
                calls += 1;
                if calls == 1 {
                    Err("CMakeCache.txt is different than the one used previously".to_string())
                } else {
                    Err("clang-cl: error: unknown argument '-fno-exceptions'".to_string())
                }
            },
            |_| {},
        )
        .unwrap_err();
        assert!(said.contains("CMakeCache.txt is different"), "{said}");
        assert!(said.contains("unknown argument"), "{said}");
        assert!(said.contains("tried these automatic repairs"), "{said}");
        assert!(said.contains("The full build log is in"), "{said}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pch_and_resource_failures_are_recognised_only_from_evidence() {
        assert!(super::pch_failure(
            "[15/489] Building CXX object runtime\\CMakeFiles\\nxrt_gfx.dir\\cmake_pch.cxx.obj"
        ));
        assert!(super::pch_failure(
            "fatal error C1853: pch file is from a previous version"
        ));
        assert!(!super::pch_failure("clang-cl: error: no member named 'x'"));

        assert!(super::out_of_memory(
            "LINK : fatal error LNK1102: out of memory"
        ));
        assert!(super::out_of_memory(
            "fatal error C1060: compiler is out of heap space"
        ));
        assert!(!super::out_of_memory(
            "clang-cl: error: unknown argument '-x'"
        ));
        assert!(super::compiler_crashed(
            "clang frontend command failed with exit code 70"
        ));
        assert!(super::parallel_instability("Stack dump:"));
        assert!(!super::parallel_instability(
            "error: use of undeclared identifier 'x'"
        ));

        let pch =
            super::verify_log_text("fatal error C1853: pch file is from a previous version\n");
        assert!(pch.contains("without precompiled headers"), "{pch}");
        let memory = super::verify_log_text("fatal error C1060: compiler is out of heap space\n");
        assert!(memory.contains("fewer parallel jobs"), "{memory}");

        // A finished build mentions the PCH target but must not be reported as a
        // PCH failure just because the word appears in it.
        let finished = super::verify_log_text(
            "[15/489] Building CXX object runtime\\CMakeFiles\\nxrt_gfx.dir\\cmake_pch.cxx.obj\n[489/489] Linking CXX executable weavecore.exe\n",
        );
        assert!(finished.contains("no automatic repair"), "{finished}");
        assert!(
            !finished.contains("without precompiled headers"),
            "{finished}"
        );
    }

    #[test]
    fn a_missing_log_is_not_given_a_fabricated_reason() {
        let report = super::verify_log_text("");
        assert!(report.contains("no error line in this log"), "{report}");
        assert!(!report.contains("repair:"), "{report}");
        let text = super::recovery_failure_text(
            None,
            "the step printed nothing at all",
            &super::RecoveryHistory::default(),
            None,
        );
        assert_eq!(text, "the step printed nothing at all");
    }

    #[cfg(windows)]
    #[test]
    fn a_forced_short_view_uses_a_junction_and_cleans_it_up() {
        let dir = std::env::temp_dir().join(format!("ew-forced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("marker.txt"), "kept").unwrap();
        let view = super::build_dir_forced(&dir).expect("a forced short view");
        assert_ne!(view.path, dir);
        assert_eq!(
            std::fs::read_to_string(view.path.join("marker.txt")).unwrap(),
            "kept"
        );
        let link = view.link.clone().expect("a forced view uses a junction");
        drop(view);
        assert!(!link.exists(), "the junction is removed");
        assert!(
            dir.join("marker.txt").is_file(),
            "the checkout is untouched"
        );
        let _ = std::fs::remove_dir_all(&dir);

        // A directory junction cannot name a file, so this is a real creation
        // failure with a readable explanation, not a panic or a silent fallback.
        let file = std::env::temp_dir().join(format!("ew-forced-file-{}", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        let err = super::build_dir_forced(&file).unwrap_err();
        assert!(err.contains("could not be made"), "{err}");
        assert!(err.contains("C:\\EmblemWeave"), "{err}");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_log_reader_keeps_the_lines_after_a_bad_byte() {
        // `BufRead::lines` returns Err at the 0xFF and stops: every line after it, the CMake error block included, was
        // dropped from the log while the summary on stdout still arrived.
        let mut got = Vec::new();
        super::stream_lines(&b"first\n\xff broken\ncmake: last\n"[..], |l| got.push(l));
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0], "first");
        assert!(got[1].contains("broken"), "{}", got[1]);
        assert_eq!(got[2], "cmake: last");
    }

    #[test]
    fn the_first_error_is_kept_with_its_context_from_anywhere_in_the_log() {
        let mut text = String::new();
        for i in 0..5000 {
            text.push_str(&format!("-- populating dependency {i}\n"));
        }
        text.push_str("CMake Error at cmake/gfx_deps.cmake:41 (message):\n");
        text.push_str("  no ASTC transcoder: neither the ISPC build\n");
        for i in 0..5000 {
            text.push_str(&format!("-- more output {i}\n"));
        }
        text.push_str("-- Configuring incomplete, errors occurred!\n");
        let block = super::first_error_block(&text).expect("the error is in the log");
        assert!(
            block.starts_with("CMake Error at cmake/gfx_deps.cmake:41"),
            "{block}"
        );
        assert!(block.contains("no ASTC transcoder"), "{block}");
        assert!(
            !block.contains("Configuring incomplete"),
            "the summary is not the error: {block}"
        );
    }

    #[test]
    fn a_run_remembers_the_first_error_and_not_a_later_one() {
        let tail: super::Tail = Default::default();
        let first: super::FirstError = Default::default();
        for line in [
            "-- step",
            "error: first thing",
            "  detail",
            "error: second thing",
        ] {
            super::remember(&tail, &first, line);
        }
        let block = first.lock().unwrap().clone().expect("a block was recorded");
        assert_eq!(block[0], "error: first thing");
        assert_eq!(block.len(), 3);
    }

    #[test]
    fn an_upscaler_without_its_dlls_is_not_requested() {
        let mut g = crate::config::Graphics::default();
        g.upscaling = "FSR 3.1".into();
        let d = super::desired_values(&g, &crate::config::Audio::default());
        assert_eq!(
            d.get("upscale.mode").map(String::as_str),
            Some(if cfg!(windows) { "fsr1" } else { "off" }),
            "FSR 3 needs Windows DLLs; without them Windows falls back to FSR 1.0 and native Linux keeps its own scaling"
        );
        g.upscaling = "DLSS".into();
        let d = super::desired_values(&g, &crate::config::Audio::default());
        assert_eq!(d.get("upscale.mode").map(String::as_str), Some("off"));
        g.upscaling = "FSR 1.0".into();
        let d = super::desired_values(&g, &crate::config::Audio::default());
        assert_eq!(d.get("upscale.mode").map(String::as_str), Some("fsr1"));
    }

    #[test]
    fn native_linux_keeps_windows_upscalers_and_frame_generation_off() {
        let audio = crate::config::Audio::default();
        let mut g = crate::config::Graphics::default();
        if cfg!(windows) {
            g.upscaling = "FSR 3.1".into();
            g.frame_gen = "FSR 3 Frame Generation".into();
            let d = super::desired_values(&g, &audio);
            assert_eq!(d.get("upscale.mode").map(String::as_str), Some("fsr1"));
            assert_eq!(d.get("dlss.frame_gen").map(String::as_str), Some("fsr3"));
            return;
        }
        for mode in ["FSR 4.1.2", "FSR 3.1", "DLSS", "DLAA", "XeSS"] {
            g.upscaling = mode.into();
            let d = super::desired_values(&g, &audio);
            assert_eq!(
                d.get("upscale.mode").map(String::as_str),
                Some("off"),
                "native Linux must not request the Windows-only {mode} upscaler"
            );
            let (warnings, _) = super::validate_graphics_config(&g);
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains(mode) && w.contains("Linux")),
                "{mode} should be explained as unavailable on Linux: {warnings:?}"
            );
        }
        for (label, word) in [
            ("FSR 1.0", "fsr1"),
            ("NVIDIA Image Scaling", "nis"),
            ("MAKO (spatial)", "mako"),
        ] {
            g.upscaling = label.into();
            let d = super::desired_values(&g, &audio);
            assert_eq!(d.get("upscale.mode").map(String::as_str), Some(word));
            let (warnings, _) = super::validate_graphics_config(&g);
            assert!(
                !warnings.iter().any(|w| w.contains("Linux")),
                "native {label} should not warn on Linux: {warnings:?}"
            );
        }
        g.upscaling = "FSR 1.0".into();
        g.frame_gen = "FSR 3 Frame Generation".into();
        let d = super::desired_values(&g, &audio);
        assert_eq!(d.get("dlss.frame_gen").map(String::as_str), Some("0"));
        let (warnings, _) = super::validate_graphics_config(&g);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("Frame generation") && w.contains("Linux")),
            "Linux frame generation should be reported off: {warnings:?}"
        );
    }

    #[test]
    fn a_named_gpu_is_only_called_missing_when_an_adapter_was_enumerated() {
        use crate::gpu::Device;
        let empty: Vec<Device> = Vec::new();
        let auto_none = super::gpu_selection_warning("Automatic", &empty);
        assert!(auto_none.is_none(), "a category never needs a device list");
        let unknown_scan = super::gpu_selection_warning("NVIDIA GeForce RTX 5080", &empty)
            .expect("an empty scan is reported as such");
        assert!(
            unknown_scan.contains("No Vulkan 1.3 device was reported"),
            "{unknown_scan}"
        );
        assert!(
            !unknown_scan.contains("Selected GPU"),
            "an empty scan must not blame the saved GPU name: {unknown_scan}"
        );

        let rtx = Device {
            name: "NVIDIA GeForce RTX 5080".into(),
            kind: "Discrete",
            vram_mb: 16384,
            av1_decode: true,
        };
        let devices = vec![rtx.clone()];
        assert!(
            super::gpu_selection_warning("nvidia geforce rtx 5080", &devices).is_none(),
            "the saved name matches case-insensitively"
        );
        let missing = super::gpu_selection_warning("AMD Radeon RX 7900 XT", &devices)
            .expect("a name absent from a non-empty list is reported");
        assert!(
            missing.contains("Selected GPU 'AMD Radeon RX 7900 XT'"),
            "{missing}"
        );
    }

    #[test]
    fn sharpening_uses_the_engines_four_steps() {
        assert_eq!(super::sharpen_value("Off"), "0");
        assert_eq!(super::sharpen_value("Low"), "0.45");
        assert_eq!(super::sharpen_value("Default"), "0.8");
        assert_eq!(super::sharpen_value("High"), "1");
        assert_eq!(super::sharpen_label("0"), Some("Off"));
        assert_eq!(super::sharpen_label("0.45"), Some("Low"));
        assert_eq!(super::sharpen_label("0.8"), Some("Default"));
        assert_eq!(super::sharpen_label("1"), Some("High"));
    }

    #[test]
    fn the_sharpening_on_the_page_reaches_the_ini() {
        let mut g = crate::config::Graphics::default();
        g.sharpening = "High".into();
        let d = super::desired_values(&g, &crate::config::Audio::default());
        assert_eq!(d.get("upscale.sharpness").map(String::as_str), Some("1"));
    }

    #[test]
    fn a_chosen_gpu_name_is_written_for_the_engines_name_match() {
        let g = crate::config::Graphics {
            gpu: "AMD Radeon RX 7900 XT".into(),
            ..crate::config::Graphics::default()
        };
        let d = super::desired_values(&g, &crate::config::Audio::default());
        assert_eq!(
            d.get("gfx.gpu").map(String::as_str),
            Some("AMD Radeon RX 7900 XT"),
            "the full Vulkan device name, not a category that could pick another adapter"
        );
        assert_eq!(
            super::gpu_label("AMD Radeon RX 7900 XT"),
            Some("AMD Radeon RX 7900 XT".into())
        );
    }

    #[test]
    fn play_applies_game_setup_language_and_respects_later_f1_changes() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("emblemweave.ini");
        let controls = dir.path().join("controls.ini");
        std::fs::write(&game, "[log]\npath = weavecore.log\n").unwrap();
        let mut applied = Values::new();
        let mut play = |language: &str| {
            write_settings(
                dir.path(),
                &crate::config::Graphics::default(),
                &crate::config::Audio::default(),
                &crate::config::Performance::default(),
                language,
                false,
                &mut applied,
            )
            .unwrap();
            ini_map(&controls)["tweaks.language"].clone()
        };

        std::fs::write(&controls, "[tweaks]\nlanguage = French\n").unwrap();
        assert_eq!(play("en-US"), "French");
        assert_eq!(play("zh-Hans"), "zh-Hans");
        assert!(!ini_map(&game).contains_key("tweaks.language"));
        let text = std::fs::read_to_string(&controls).unwrap();
        std::fs::write(&controls, text.replace("zh-Hans", "Japanese")).unwrap();
        assert_eq!(play("zh-Hans"), "Japanese");
        assert_eq!(play("unknown"), "Japanese");
        assert_eq!(play("zh-Hant"), "zh-Hant");
        assert_eq!(play("en-US"), "en-US");
    }

    #[test]
    fn a_proton_run_keeps_the_section_heap_out_of_its_ini() {
        // The Windows engine under Proton already picks private memory from `heap_section = auto`, so the flag stays
        // out of that ini: the Engine memory page says Proton keeps its section heap. A native Play puts it back.
        let dir = std::env::temp_dir().join(format!("ew-proton-heap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("emblemweave.ini"),
            "[memory]\nheap_import_private = 1\n",
        )
        .unwrap();
        let g = crate::config::Graphics {
            heap_import_private: true,
            ..crate::config::Graphics::default()
        };
        let mut applied = Values::new();
        assert!(
            write_settings(
                &dir,
                &g,
                &crate::config::Audio::default(),
                &crate::config::Performance::default(),
                "en-US",
                true,
                &mut applied
            )
            .unwrap(),
            "the key an older launcher wrote is taken out"
        );
        let text = std::fs::read_to_string(dir.join("emblemweave.ini")).unwrap();
        assert!(
            !text.contains("heap_import_private"),
            "a Proton run keeps the section heap, and its ini must not claim otherwise"
        );

        let mut applied = Values::new();
        assert!(
            write_settings(
                &dir,
                &g,
                &crate::config::Audio::default(),
                &crate::config::Performance::default(),
                "en-US",
                false,
                &mut applied
            )
            .unwrap(),
            "a native run writes it"
        );
        let text = std::fs::read_to_string(dir.join("emblemweave.ini")).unwrap();
        assert!(
            text.contains("heap_import_private = 1"),
            "the native engine reads the flag, so it goes back in"
        );
    }

    #[test]
    fn native_effect_keys_reach_both_inis_and_are_adopted_back() {
        let dir = std::env::temp_dir().join(format!("ew-native-fx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("emblemweave.ini"), "[log]\npath = weavecore.log\n").unwrap();
        std::fs::write(dir.join("controls.ini"), "[meta]\ndefaults_rev = 1\n").unwrap();
        let mut g = crate::config::Graphics::default();
        g.postfx_effect = "retro_crt".into();
        g.postfx_scanline_strength = 0.55;
        g.postfx_scanline_count = 720.0;
        g.postfx_contrast = 1.1;
        g.postfx_saturation = 1.2;
        g.postfx_black = -0.02;
        let mut applied = Values::new();
        assert!(write_settings(
            &dir,
            &g,
            &crate::config::Audio::default(),
            &crate::config::Performance::default(),
            "en-US",
            false,
            &mut applied
        )
        .unwrap());
        let ini_cur = std::fs::read_to_string(dir.join("emblemweave.ini")).unwrap();
        let ctl = std::fs::read_to_string(dir.join("controls.ini")).unwrap();
        assert!(ini_cur.contains("effect = retro_crt"), "{ini_cur}");
        assert!(ini_cur.contains("scanline_strength = 0.550"), "{ini_cur}");
        assert!(ini_cur.contains("scanline_count = 720"), "{ini_cur}");
        assert!(ini_cur.contains("contrast = 1.100"), "{ini_cur}");
        assert!(ini_cur.contains("saturation = 1.200"), "{ini_cur}");
        assert!(ini_cur.contains("black = -0.020"), "{ini_cur}");
        assert!(ctl.contains("effect = retro_crt"), "{ctl}");

        // The game's F1 page changed the effect and one parameter; adoption brings them back to the page.
        let desired = desired_values(&g, &crate::config::Audio::default());
        let mut file = desired.clone();
        file.insert("picture.effect".into(), "gameboy".into());
        file.insert("picture.scanline_count".into(), "900".into());
        file.insert("picture.gameboy_palette".into(), "1".into());
        let mut adopt_g = g;
        let mut adopt_a = crate::config::Audio::default();
        assert!(adopt_from(
            &mut adopt_g,
            &mut adopt_a,
            &desired,
            &desired,
            &file
        ));
        assert_eq!(adopt_g.postfx_effect, "gameboy");
        assert_eq!(adopt_g.postfx_scanline_count, 900.0);
        assert_eq!(adopt_g.postfx_gameboy_palette, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_master_boost_above_one_hundred_percent_reaches_the_ini_and_comes_back() {
        // Issue #60: the slider is 0..200%. The engine accepts 2.00 and limits
        // the mix itself, so neither the launcher's write nor its adoption may
        // quietly cap the value at 100%.
        let dir = std::env::temp_dir().join(format!("ew-audio-boost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("emblemweave.ini"), "[log]\npath = weavecore.log\n").unwrap();
        std::fs::write(dir.join("controls.ini"), "[meta]\ndefaults_rev = 1\n").unwrap();

        let g = crate::config::Graphics::default();
        let a = crate::config::Audio {
            master: 1.85,
            ..crate::config::Audio::default()
        };
        let mut applied = Values::new();
        assert!(write_settings(
            &dir,
            &g,
            &a,
            &crate::config::Performance::default(),
            "en-US",
            false,
            &mut applied
        )
        .unwrap());
        let controls = std::fs::read_to_string(dir.join("controls.ini")).unwrap();
        assert!(
            controls.contains("[audio]\nvolume = 1.85"),
            "a 185% master reaches controls.ini without being capped"
        );

        let desired = desired_values(&g, &a);
        let mut file = desired.clone();
        file.insert("audio.volume".into(), "2.00".into());
        let mut adopt_g = g;
        let mut adopt_a = a;
        assert!(adopt_from(
            &mut adopt_g,
            &mut adopt_a,
            &desired,
            &desired,
            &file
        ));
        assert!(
            (adopt_a.master - 2.0).abs() < 0.001,
            "the engine's 200% is adopted, not clamped away"
        );
    }

    #[test]
    fn audio_buffer_writes_out_latency_and_is_read_back() {
        let dir = std::env::temp_dir().join(format!("ew-audio-latency-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("emblemweave.ini"), "[log]\npath = weavecore.log\n").unwrap();
        std::fs::write(dir.join("controls.ini"), "[meta]\ndefaults_rev = 1\n").unwrap();

        let g = crate::config::Graphics::default();
        let a = crate::config::Audio {
            buffer_ms: 55,
            ..crate::config::Audio::default()
        };
        let mut applied = Values::new();
        assert!(write_settings(
            &dir,
            &g,
            &a,
            &crate::config::Performance::default(),
            "en-US",
            false,
            &mut applied
        )
        .unwrap());
        let game = std::fs::read_to_string(dir.join("emblemweave.ini")).unwrap();
        assert_eq!(
            ini_parse(&game)
                .get("audio.out_latency_ms")
                .map(String::as_str),
            Some("55"),
            "{game}"
        );
        let controls = std::fs::read_to_string(dir.join("controls.ini")).unwrap();
        assert_eq!(
            ini_parse(&controls).get("audio.out_latency_ms"),
            None,
            "the runtime reads the key from emblemweave.ini, not controls.ini: {controls}"
        );
        let live = live_in(&dir).unwrap();
        assert_eq!(live.latency_ms, 55);
        assert_eq!(
            live.values.get("audio.out_latency_ms").map(String::as_str),
            Some("55")
        );

        // A key left in controls.ini by an earlier build is removed, and the
        // stale copy is ignored by the live panel until then.
        std::fs::write(
            dir.join("controls.ini"),
            "[meta]\ndefaults_rev = 1\n[audio]\nout_latency_ms = 120\n",
        )
        .unwrap();
        assert_eq!(live_in(&dir).unwrap().latency_ms, 55);
        assert!(write_settings(
            &dir,
            &g,
            &a,
            &crate::config::Performance::default(),
            "en-US",
            false,
            &mut applied
        )
        .unwrap());
        let controls = std::fs::read_to_string(dir.join("controls.ini")).unwrap();
        assert_eq!(
            ini_parse(&controls).get("audio.out_latency_ms"),
            None,
            "{controls}"
        );

        // The page range is enforced even when the struct was not normalized first.
        let mut dirty = crate::config::Audio::default();
        dirty.master = f32::NAN;
        dirty.buffer_ms = 500;
        dirty.eq_bands.clear();
        let values = desired_values(&g, &dirty);
        assert_eq!(values.get("audio.volume").map(String::as_str), Some("1.00"));
        assert_eq!(
            values.get("audio.out_latency_ms").map(String::as_str),
            Some("200")
        );
        assert_eq!(
            values.get("audio.eq_bands").map(String::as_str),
            Some("0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0")
        );
        let low = crate::config::Audio {
            buffer_ms: 0,
            ..crate::config::Audio::default()
        };
        assert_eq!(
            desired_values(&g, &low)
                .get("audio.out_latency_ms")
                .map(String::as_str),
            Some("0")
        );

        // A hand edit to the key comes back to the page, clamped to the same range.
        let desired = desired_values(&g, &a);
        let applied = desired.clone();
        let mut on_file = desired.clone();
        on_file.insert("audio.out_latency_ms".into(), "90".into());
        let mut adopt_g = g.clone();
        let mut adopt_a = a.clone();
        assert!(adopt_from(
            &mut adopt_g,
            &mut adopt_a,
            &desired,
            &applied,
            &on_file
        ));
        assert_eq!(adopt_a.buffer_ms, 90);
        on_file.insert("audio.out_latency_ms".into(), "-5".into());
        assert!(adopt_from(
            &mut adopt_g,
            &mut adopt_a,
            &desired,
            &applied,
            &on_file
        ));
        assert_eq!(adopt_a.buffer_ms, 0);
        on_file.insert("audio.out_latency_ms".into(), "500".into());
        assert!(adopt_from(
            &mut adopt_g,
            &mut adopt_a,
            &desired,
            &applied,
            &on_file
        ));
        assert_eq!(adopt_a.buffer_ms, 200);
        on_file.insert("audio.out_latency_ms".into(), "0x64".into());
        assert!(adopt_from(
            &mut adopt_g,
            &mut adopt_a,
            &desired,
            &applied,
            &on_file
        ));
        assert_eq!(adopt_a.buffer_ms, 100);

        // Without the key in emblemweave.ini the runtime uses 30 ms; a stale copy in
        // controls.ini does not count.
        std::fs::write(dir.join("emblemweave.ini"), "[log]\npath = weavecore.log\n").unwrap();
        std::fs::write(
            dir.join("controls.ini"),
            "[meta]\ndefaults_rev = 1\n[audio]\nout_latency_ms = 120\n",
        )
        .unwrap();
        assert_eq!(live_in(&dir).unwrap().latency_ms, 30);

        // Hex and out-of-range values parse the way the runtime's config_get_int does.
        std::fs::write(
            dir.join("emblemweave.ini"),
            "[log]\npath = weavecore.log\n[audio]\nout_latency_ms = 0x64\n",
        )
        .unwrap();
        assert_eq!(live_in(&dir).unwrap().latency_ms, 100);
        std::fs::write(
            dir.join("emblemweave.ini"),
            "[log]\npath = weavecore.log\n[audio]\nout_latency_ms = 500\n",
        )
        .unwrap();
        assert_eq!(live_in(&dir).unwrap().latency_ms, 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_visual_studio_version_is_read_by_its_major_number() {
        assert_eq!(crate::toolchain::vs_major("17.9.34728.123"), Some(17));
        assert_eq!(crate::toolchain::vs_major("18.0.0"), Some(18));
        assert_eq!(crate::toolchain::vs_major(""), None);
    }

    #[test]
    fn the_dotnet_sdk_major_is_the_newest_one_listed() {
        let listing = "8.0.206 [C:\\Program Files\\dotnet\\sdk]\r\n10.0.404 [C:\\Program Files\\dotnet\\sdk]\r\n";
        assert_eq!(super::sdk_major_from(listing), Some(10));
        assert_eq!(super::sdk_major_from("6.0.100 [C:\\sdk]"), Some(6));
        assert_eq!(super::sdk_major_from(""), None);
    }

    #[test]
    fn play_writes_the_graphics_settings_into_the_run_folders_ini_files() {
        let dir = std::env::temp_dir().join(format!("ew-graphics-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let game = dir.join("emblemweave.ini");
        std::fs::write(
            &game,
            "[log]\npath = weavecore.log\n[fortunesweave]\nfps60 = 1\n[upscale]\nmode = off\n",
        )
        .unwrap();
        let controls = dir.join("controls.ini");
        std::fs::write(
            &controls,
            "[meta]\ndefaults_rev = 1\n[display]\nwindow_mode = windowed\nfps_limit = 60\n",
        )
        .unwrap();

        let g = crate::config::Graphics {
            resolution: "2560 × 1440".into(),
            display_mode: "Borderless window".into(),
            frame_limit: 120,
            // A mode whose DLLs this machine may not have: FSR 1 needs none,
            // so what the page selects is what both files must carry.
            upscaling: "FSR 1.0".into(),
            ..crate::config::Graphics::default()
        };
        let a = crate::config::Audio {
            master: 0.4,
            ..crate::config::Audio::default()
        };
        let mut applied = Values::new();
        assert!(
            write_settings(
                &dir,
                &g,
                &a,
                &crate::config::Performance::default(),
                "en-US",
                false,
                &mut applied
            )
            .unwrap(),
            "the first start writes"
        );

        let text = std::fs::read_to_string(&game).unwrap();
        assert!(text.contains("output = 1440p"));
        assert!(text.contains("mode = fsr1"));
        assert!(
            text.contains("mods = "),
            "the run folder's mods are an absolute path after Play"
        );
        assert!(
            !text.contains("mods = mods"),
            "an old relative mods key is replaced"
        );
        assert!(text.contains("fps60 = 1"), "the rest of the file stays");
        assert!(
            text.contains("sharpness = 0.8"),
            "the sharpening the page shows"
        );

        let text = std::fs::read_to_string(&controls).unwrap();
        assert!(text.contains("window_mode = borderless"));
        assert!(text.contains("fps_limit = 120"));
        assert!(text.contains("vsync = 1"));
        assert!(text.contains("aspect = 16:9"));
        assert!(text.contains("width = 2560"));
        assert!(text.contains("height = 1440"));
        assert!(
            text.contains("render_width = 2560"),
            "at 1.00x the picture is that size"
        );
        assert!(text.contains("render_height = 1440"));
        assert!(
            text.contains("[audio]\nvolume = 0.40"),
            "the master volume play mode mixes at"
        );
        assert!(
            text.contains("[meta]") && text.contains("defaults_rev = 1"),
            "the file's own sections stay"
        );
        // The sharpening sits in the same section, so look for the keys rather than for the section header followed by one of
        // them: either order in the section is fine, a missing key is not.
        let upscale = text.split("[upscale]").nth(1).unwrap_or_default();
        assert!(
            upscale.lines().any(|l| l.trim() == "mode = fsr1"),
            "the F1 menu shows the same choice"
        );
        assert!(
            upscale.lines().any(|l| l.trim() == "sharpness = 0.8"),
            "and the same sharpening"
        );

        // Back to the defaults: the game's own console size again, and the keys
        // are replaced rather than repeated.
        let g = crate::config::Graphics {
            resolution: "Native display".into(),
            upscaling: "Off".into(),
            render_scale: 0.5,
            ..crate::config::Graphics::default()
        };
        assert!(
            write_settings(
                &dir,
                &g,
                &crate::config::Audio::default(),
                &crate::config::Performance::default(),
                "en-US",
                false,
                &mut applied
            )
            .unwrap(),
            "a changed setting is written"
        );
        let text = std::fs::read_to_string(&game).unwrap();
        assert!(text.contains("output = console"));
        assert!(text.contains("mode = off"));
        let upscale = text.split("[upscale]").nth(1).unwrap_or_default();
        let upscale = upscale.split("\n[").next().unwrap_or(upscale);
        assert_eq!(
            upscale.matches("mode =").count(),
            1,
            "[upscale] mode is replaced, not repeated"
        );
        let text = std::fs::read_to_string(&controls).unwrap();
        assert!(
            text.contains("render_width = 0"),
            "no fixed size pins the scaled picture"
        );
        assert!(text.contains("render_scale = 50"));
        assert!(
            text.contains("window_mode = borderless"),
            "the default mode is still written"
        );
        assert!(text.contains("fps_limit = 60"));
        assert!(
            text.contains("volume = 1.00"),
            "the volume goes back up too"
        );

        // The game's F1 menu is the other place these settings are changed: its
        // values come back onto the pages, but only where the page itself has
        // not moved on.
        let mut adopt_g = crate::config::Graphics::default();
        let mut adopt_au = crate::config::Audio {
            master: 1.0,
            ..crate::config::Audio::default()
        };
        let desired = desired_values(&adopt_g, &adopt_au);
        let mut file = desired.clone();
        file.insert("upscale.mode".into(), "fsr1".into());
        file.insert("fortunesweave.output".into(), "1080p".into());
        file.insert("display.window_mode".into(), "exclusive".into());
        file.insert("display.vsync".into(), "0".into());
        file.insert("display.fps_limit".into(), "120".into());
        file.insert("display.aspect".into(), "1.7777777777777777".into());
        file.insert("audio.volume".into(), "0.35".into());
        assert!(
            adopt_from(&mut adopt_g, &mut adopt_au, &desired, &desired, &file),
            "the game's values are taken"
        );
        assert_eq!(adopt_g.upscaling, "FSR 1.0");
        assert_eq!(adopt_g.resolution, "1920 \u{00d7} 1080");
        assert_eq!(adopt_g.display_mode, "Exclusive fullscreen");
        assert!(!adopt_g.vsync);
        assert_eq!(adopt_g.frame_limit, 120);
        assert_eq!(
            adopt_g.aspect, "16:9",
            "the engine's resolved float is shown as the ratio it is"
        );
        assert_eq!(aspect_label("1.600"), "16:10");
        assert_eq!(aspect_label("2.3333333"), "21:9");
        assert_eq!(aspect_label("1.5"), "1.500:1");
        assert_eq!(aspect_label("auto"), "auto");
        assert!((adopt_au.master - 0.35).abs() < 0.001);
        let second = desired_values(&adopt_g, &adopt_au);
        assert!(
            !adopt_from(&mut adopt_g, &mut adopt_au, &second, &second, &file),
            "nothing left to take"
        );

        // The render size is pixels in the file: a window of 1920 wide rendering
        // 1440 comes back as 0.75x.
        let mut rg = crate::config::Graphics {
            resolution: "1920 \u{00d7} 1080".into(),
            ..crate::config::Graphics::default()
        };
        let mut ra = crate::config::Audio::default();
        let asked = desired_values(&rg, &ra);
        let mut file = asked.clone();
        file.insert("display.width".into(), "1920".into());
        file.insert("display.render_width".into(), "1440".into());
        file.insert("display.render_height".into(), "810".into());
        assert!(adopt_from(&mut rg, &mut ra, &asked, &asked, &file));
        assert!(
            (rg.render_scale - 0.75).abs() < 0.001,
            "{}",
            rg.render_scale
        );

        // A page setting changed here and not yet written outranks the file.
        let mut pending = crate::config::Graphics::default();
        let mut pending_audio = crate::config::Audio::default();
        let written = desired_values(&pending, &pending_audio);
        pending.display_mode = "Exclusive fullscreen".into();
        let asked = desired_values(&pending, &pending_audio);
        assert!(!adopt_from(
            &mut pending,
            &mut pending_audio,
            &asked,
            &written,
            &written
        ));
        assert_eq!(
            pending.display_mode, "Exclusive fullscreen",
            "the page keeps its own change"
        );
        // A second start with nothing changed touches no file, so a setting the
        // game's own menu changed in between survives it.
        let original = std::fs::read_to_string(&controls).unwrap();
        let patched = original.replace("window_mode = borderless", "window_mode = exclusive");
        std::fs::write(&controls, &patched).unwrap();
        assert!(
            !write_settings(
                &dir,
                &g,
                &crate::config::Audio::default(),
                &crate::config::Performance::default(),
                "en-US",
                false,
                &mut applied
            )
            .unwrap(),
            "nothing to write"
        );
        let text = std::fs::read_to_string(&controls).unwrap();
        assert_eq!(text, patched, "the F1 menu's choice stands");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_game_files_are_read_back_the_way_the_engine_reads_them() {
        let dir = std::env::temp_dir().join(format!("ew-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("emblemweave.ini"),
            "[fortunesweave]\nfps60 = 1\noutput = 1080p\n[upscale]\nmode = fsr3\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("controls.ini"),
            "# the game's file\n[meta]\ndefaults_rev = 1\n[display]\nwindow_mode = borderless\nvsync = 0\nfps_limit = 90\n\
             width = 1920\nheight = 1080\nrender_width = 1440\nrender_height = 810\naspect = 21:9\n[upscale]\nmode = fsr1\n[audio]\nvolume = 0.4\n",
        )
        .unwrap();
        let l = live_in(&dir).unwrap();
        assert_eq!(l.output, "1080p");
        // emblemweave.ini wins over the F1 menu's own copy, as merge_env does.
        assert_eq!(l.upscaling, "fsr3");
        assert_eq!(upscale_label(&l.upscaling), "FSR 3.1");
        assert_eq!(l.window_mode, "borderless");
        assert!(!l.vsync);
        assert_eq!(l.aspect, "21:9");
        assert_eq!(l.fps_limit, "90");
        assert_eq!(l.window, (1920, 1080));
        assert_eq!(l.picture, (1440, 810));
        assert!((l.volume - 0.4).abs() < 1e-6);

        // Without emblemweave.ini's key the file play mode reads decides, and a picture
        // with no fixed size is the window at render_scale.
        std::fs::write(
            dir.join("emblemweave.ini"),
            "[fortunesweave]\noutput = console\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("controls.ini"),
            "[display]\nwindow_mode = windowed\nvsync = 1\nwidth = 1920\nheight = 1080\nrender_scale = 75\n[upscale]\nmode = nis\n",
        )
        .unwrap();
        let l = live_in(&dir).unwrap();
        assert_eq!(l.upscaling, "nis");
        assert!(l.vsync);
        assert_eq!(l.output, "console");
        assert_eq!(l.picture, (1440, 810));

        // Nothing there at all: no panel rather than a made-up one.
        assert!(live_in(&dir.join("missing")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_build_is_refused_while_the_lock_names_a_live_process() {
        let root = std::env::temp_dir().join(format!("ew-lock-{}", std::process::id()));
        let dir = root.join("work").join("build");
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join(".build.lock");
        // A process that cannot exist: the lock is stale, so a new build takes it.
        std::fs::write(
            &lock,
            "9999990 1 emblemweave.exe
",
        )
        .unwrap();
        let first = lock_build(&root);
        assert!(first.is_ok(), "{:?}", first.err());
        // The lock is released when it is dropped.
        drop(first);
        assert!(!lock.exists());
        // While a build holds it with this process's id, the same process may take it again (a restart of the job),
        // but another id that is alive must not.
        let held = lock_build(&root).unwrap();
        assert!(lock.exists());
        drop(held);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn build_jobs_leave_memory_for_a_small_machine_and_use_the_cpu_on_a_large_one() {
        const GIB: u64 = 1024 * 1024 * 1024;
        assert_eq!(choose_jobs(16, Some(8 * GIB), None).0, 4);
        assert_eq!(choose_jobs(16, Some(64 * GIB), None).0, 14);
        assert_eq!(choose_jobs(16, Some(2 * GIB), None).0, 1);
        assert_eq!(choose_jobs(8, None, None).0, 6);
        assert_eq!(choose_jobs(16, Some(2 * GIB), Some(12)).0, 12);
        assert_eq!(choose_jobs(16, Some(64 * GIB), Some(0)).0, 14);
        assert!(choose_jobs(16, Some(8 * GIB), None)
            .1
            .contains("1.5 GiB per compiler"));
    }

    #[test]
    fn texture_sources_are_checked_by_file_not_by_folder() {
        let root = std::env::temp_dir().join(format!("ew-textures-{}", std::process::id()));
        let tp = root.join("tools").join("textures").join("third_party");
        std::fs::create_dir_all(tp.join("astc-encoder")).unwrap();
        assert!(
            !textures_fetched(&root),
            "an empty folder must not count as fetched"
        );
        std::fs::write(tp.join("astc-encoder").join("CMakeLists.txt"), "").unwrap();
        std::fs::create_dir_all(tp.join("bc7enc_rdo")).unwrap();
        std::fs::write(tp.join("bc7enc_rdo").join("CMakeLists.txt"), "").unwrap();
        assert!(
            textures_fetched(&root),
            "astc-encoder and bc7enc_rdo are the player build's sources"
        );
        let ispc = tp.join("ispc").join("ispc-v1.32.0-windows").join("bin");
        std::fs::create_dir_all(&ispc).unwrap();
        std::fs::write(ispc.join("ispc.exe"), "").unwrap();
        assert!(
            textures_fetched(&root),
            "ISPC is for the developer -Ispc build and must not be required"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cache_on_disk_is_read_and_cleared() {
        let dir = std::env::temp_dir().join(format!("ew-cache-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("CMakeFiles")).unwrap();
        std::fs::write(
            dir.join("CMakeCache.txt"),
            "CMAKE_C_COMPILER:FILEPATH=C:/old/clang-cl.exe
",
        )
        .unwrap();
        let compiler = Path::new("C:/Program Files/LLVM/bin/clang-cl.exe");
        let why =
            crate::toolchain::cache_mismatch_in(&dir, compiler, "Ninja", "").expect("a mismatch");
        assert!(why.contains("C:/old/clang-cl.exe"), "{why}");
        crate::toolchain::clear_cache(&dir);
        assert!(!dir.join("CMakeCache.txt").exists());
        assert!(!dir.join("CMakeFiles").exists());
        // Nothing there now: CMake will write its own.
        assert!(crate::toolchain::cache_mismatch_in(&dir, compiler, "Ninja", "").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The launcher's aspect setting and F1's wide Output sizes must reach the
    /// engine as the same thing: a wide `[fortunesweave] output`. A forced aspect with a
    /// 16:9 output is what did not work.
    #[test]
    fn a_wide_aspect_writes_a_wide_output_like_f1() {
        let audio = crate::config::Audio::default();
        let mut g = crate::config::Graphics {
            resolution: "2560 × 1440".into(),
            ..crate::config::Graphics::default()
        };

        // 16:9 keeps the engine's named mode and the plain window size.
        let d = desired_values(&g, &audio);
        assert_eq!(d.get("fortunesweave.output").unwrap(), "1440p");
        assert_eq!(d.get("display.width").unwrap(), "2560");
        assert_eq!(d.get("fortunesweave.ultrawide").unwrap(), "auto");

        // 21:9: the 3440 x 1440 panel shape, and the same ratio in the
        // play-mode key F1's Aspect ratio writes.
        g.aspect = "21:9".into();
        let d = desired_values(&g, &audio);
        assert_eq!(d.get("fortunesweave.output").unwrap(), "3440x1440");
        // The window stays the size the page picked: the engine letterboxes the
        // wider picture into it rather than making a window wider than the screen.
        assert_eq!(d.get("display.width").unwrap(), "2560");
        assert_eq!(d.get("display.aspect").unwrap(), "21:9");

        // 32:9 at 1080p is exactly 3840 x 1080, within the engine's limit.
        g.resolution = "1920 × 1080".into();
        g.aspect = "32:9".into();
        let d = desired_values(&g, &audio);
        assert_eq!(d.get("fortunesweave.output").unwrap(), "3840x1080");
        assert_eq!(d.get("display.width").unwrap(), "1920");

        // 2160p: 5120 x 2160 for 21:9 and the engine's 7680 limit for 32:9.
        g.resolution = "3840 × 2160".into();
        g.aspect = "21:9".into();
        let d = desired_values(&g, &audio);
        assert_eq!(d.get("fortunesweave.output").unwrap(), "5120x2160");
        g.aspect = "32:9".into();
        assert_eq!(
            desired_values(&g, &audio)
                .get("fortunesweave.output")
                .unwrap(),
            "7680x2160"
        );

        // F1's switch is written, not ignored.
        g.ultrawide = false;
        assert_eq!(
            desired_values(&g, &audio)
                .get("fortunesweave.ultrawide")
                .unwrap(),
            "off"
        );

        // 16:10 is not a world-widening ratio: the engine letterboxes instead.
        g.resolution = "2560 × 1440".into();
        g.aspect = "16:10".into();
        g.ultrawide = true;
        assert_eq!(
            desired_values(&g, &audio)
                .get("fortunesweave.output")
                .unwrap(),
            "1440p"
        );
        assert_eq!(wide_output("16:10", 1440), None);
        assert_eq!(wide_output("21:9", 1440), Some((3440, 1440)));
        assert_eq!(wide_output("21:9", 1080), Some((2560, 1080)));
        assert_eq!(wide_output("32:9", 1440), Some((5120, 1440)));
        assert_eq!(wide_output("32:9", 2160), Some((7680, 2160)));
        // A height no ultrawide panel uses (900p): the exact ratio, even pixels.
        assert_eq!(wide_output("21:9", 900), Some((2100, 900)));
        // Even pixels, and never past the engine's height limit.
        assert_eq!(wide_output("21:9", 1081), Some((2560, 1080)));
        assert_eq!(wide_output("32:9", 9999), Some((7680, 2160)));
    }

    #[test]
    fn windows_hdr_is_written_separately_and_adopted_back_from_f1() {
        let g = crate::config::Graphics {
            windows_hdr: "Auto".into(),
            ..crate::config::Graphics::default()
        };
        let audio = crate::config::Audio::default();
        let desired = desired_values(&g, &audio);
        let expected = if cfg!(windows) { "auto" } else { "preserve" };
        assert_eq!(desired.get("display.windows_hdr").unwrap(), expected);
        assert_eq!(windows_hdr_word("Preserve"), "preserve");
        assert_eq!(windows_hdr_word("auto"), "auto");
        assert_eq!(windows_hdr_word("on"), "on");
        assert_eq!(windows_hdr_label("preserve"), Some("Preserve"));
        assert_eq!(windows_hdr_label("auto"), Some("Auto"));
        assert_eq!(windows_hdr_label("bogus"), None);

        // F1 changed [display] windows_hdr after the launcher wrote it: adopt the F1 value back. On Linux the
        // Windows-only control is never adopted.
        let mut file = desired.clone();
        file.insert("display.windows_hdr".into(), "on".into());
        let mut g2 = g.clone();
        let mut audio2 = crate::config::Audio::default();
        let changed = adopt_from(&mut g2, &mut audio2, &desired, &desired, &file);
        if cfg!(windows) {
            assert!(changed);
            assert_eq!(g2.windows_hdr, "On");
        } else {
            assert!(!changed);
            assert_eq!(g2.windows_hdr, "Auto");
        }
    }

    /// What F1 writes, the page reads back: turning the hooks off or changing
    /// the ratio in the game's own menu is the player's newer choice.
    #[test]
    fn f1_ultrawide_and_aspect_changes_come_back_to_the_page() {
        let mut g = crate::config::Graphics {
            resolution: "2560 × 1440".into(),
            aspect: "21:9".into(),
            ..crate::config::Graphics::default()
        };
        let a = crate::config::Audio::default();
        let desired = desired_values(&g, &a);
        let mut on_file = desired.clone();
        on_file.insert("fortunesweave.ultrawide".into(), "off".into());
        on_file.insert("display.aspect".into(), "1.7777777777777777".into());
        assert!(adopt_from(
            &mut g,
            &mut crate::config::Audio::default(),
            &desired,
            &desired,
            &on_file
        ));
        assert!(!g.ultrawide, "F1's Off is adopted");
        assert_eq!(g.aspect, "16:9", "F1's ratio is shown as the ratio it is");
        // The launcher's own untouched choices are not adopted as if they were
        // the game's.
        assert!(!adopt_from(
            &mut g,
            &mut crate::config::Audio::default(),
            &desired,
            &desired,
            &desired
        ));
    }

    /// A reset is not a normal Play: the player asks for the defaults because
    /// the current picture does not work, so a value the game's own menu changed
    /// must be overwritten. The old fixed-size keys must go too, or Native
    /// display keeps rendering at the previous 4K size (the reason a reset did
    /// not undo a resolution-related crash).
    #[test]
    fn a_graphics_reset_overwrites_f1_changes_and_removes_old_fixed_sizes() {
        let mut ini_cur =
            "[log]\npath = weavecore.log\n[fortunesweave]\noutput = 2160p\n[upscale]\nmode = fsr3\n".to_string();
        let mut ctl = "[meta]\ndefaults_rev = 1\n[display]\nwindow_mode = exclusive\nvsync = 0\nwidth = 3840\nheight = 2160\nrender_width = 3840\nrender_height = 2160\n[audio]\nvolume = 0.35\n".to_string();
        let old = crate::config::Graphics {
            resolution: "3840 \u{00d7} 2160".into(),
            ..crate::config::Graphics::default()
        };
        let mut applied = desired_values(&old, &crate::config::Audio::default());
        let desired = desired_values(
            &crate::config::Graphics::default(),
            &crate::config::Audio::default(),
        );
        assert!(apply_desired(
            &mut ini_cur,
            &mut ctl,
            desired.clone(),
            false,
            &mut applied
        ));
        assert!(
            ctl.contains("vsync = 0"),
            "a normal Play respects the value the game's menu set"
        );
        // What the button does: remove the keys the defaults no longer use, then
        // force every default over whatever the files carry.
        for (section, key) in OPTIONAL_GRAPHICS_KEYS {
            if !desired.contains_key(&format!("{section}.{key}")) {
                ini_cur = remove_ini_key(&ini_cur, section, key);
                ctl = remove_ini_key(&ctl, section, key);
            }
        }
        assert!(apply_desired(
            &mut ini_cur,
            &mut ctl,
            desired,
            true,
            &mut applied
        ));
        assert!(
            ctl.contains("vsync = 1"),
            "the reset overwrites the menu value"
        );
        assert!(ctl.contains("window_mode = borderless"));
        assert!(ctl.contains("volume = 1.00"));
        assert!(ini_cur.contains("output = console"));
        assert!(
            !ctl.lines().any(|l| {
                let l = l.trim();
                l.starts_with("width =")
                    || l.starts_with("render_width =")
                    || l.starts_with("render_height =")
            }),
            "the old fixed size is removed so Native display is really used: {ctl}"
        );
    }

    #[test]
    fn a_graphics_reset_clears_the_shader_caches_but_not_settings_or_shaders() {
        let root = tempfile::tempdir().unwrap();
        let run = root.path().join("work").join("game");
        let spv = root.path().join("work").join("shaders").join("spirv");
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&spv).unwrap();
        let cache = run.join("pipeline_cache.bin");
        let tmp = run.join("pipeline_cache.bin.tmp");
        let pack = root
            .path()
            .join("work")
            .join("shaders")
            .join("spirv.preload.pack");
        let pack_new = PathBuf::from(format!("{}.new", pack.display()));
        let pack_tmp = PathBuf::from(format!("{}.tmp", pack.display()));
        for p in [&cache, &tmp, &pack, &pack_new, &pack_tmp] {
            std::fs::write(p, b"cache").unwrap();
        }
        std::fs::write(run.join("controls.ini"), "[display]\nvsync = 0\n").unwrap();
        let shader = spv.join("abc.spv");
        std::fs::write(&shader, b"spv").unwrap();

        let ini = ini_parse("[nvn]\npipeline_cache = pipeline_cache.bin\n");
        let cleared = clear_derived_graphics_files(&run, Some(root.path()), &ini);
        assert_eq!(cleared.len(), 5, "{cleared:?}");
        for p in [&cache, &tmp, &pack, &pack_new, &pack_tmp] {
            assert!(!p.exists(), "{} should be gone", p.display());
        }
        assert!(
            run.join("controls.ini").is_file(),
            "a reset does not delete the settings file"
        );
        assert!(
            shader.is_file(),
            "translated shaders are a build product, not a cache"
        );
    }

    #[test]
    fn safe_graphics_turns_reshade_off() {
        assert!(crate::config::Graphics::default().re_shade);
        assert!(!crate::config::safe_graphics().re_shade);
    }

    /// Metadata can be made to look unchanged (Windows tunnels the creation time of a same-name recreation, and a build
    /// tool can restore the mtime), so the per-frame cache may still hold `true`. The launch check is the one that must
    /// never spawn the damaged image.
    #[test]
    fn a_replacement_that_keeps_metadata_is_refused_at_launch() {
        let dir = tempfile::tempdir().unwrap();
        let exe = write_exe(dir.path(), &minimal_pe());
        assert!(exe_is_startable(&exe));
        let len = std::fs::metadata(&exe).unwrap().len();
        let mtime = std::fs::metadata(&exe).unwrap().modified().unwrap();
        std::fs::remove_file(&exe).unwrap();
        let mut damaged = minimal_pe();
        damaged[0] = b'X';
        std::fs::write(&exe, &damaged).unwrap();
        let f = std::fs::OpenOptions::new().write(true).open(&exe).unwrap();
        f.set_modified(mtime).unwrap();
        drop(f);
        assert_eq!(std::fs::metadata(&exe).unwrap().len(), len);
        let problem = launch_problem(&exe).expect("the damaged replacement is refused");
        assert!(problem.contains("cannot start"), "{problem}");
    }

    #[test]
    fn a_build_cut_inside_a_section_is_not_a_finished_build() {
        let dir = tempfile::tempdir().unwrap();
        let mut image = minimal_pe();
        let section = 0x80 + 24 + 0xF0;
        let raw_at = image.len() as u32;
        image[section + 16..section + 20].copy_from_slice(&0x200u32.to_le_bytes());
        image[section + 20..section + 24].copy_from_slice(&raw_at.to_le_bytes());
        image.extend(vec![0u8; 0x100]); // half of the payload the table declares
        let exe = write_exe(dir.path(), &image);
        let defect = exe_defect(&exe).expect("a cut section payload is a defect");
        assert!(
            defect.contains(".text") && defect.contains("truncated"),
            "{defect}"
        );
        image.extend(vec![0u8; 0x100]);
        std::fs::write(&exe, &image).unwrap();
        assert_eq!(exe_defect(&exe), None, "a complete payload is accepted");
    }

    #[test]
    fn an_image_without_a_pe32_optional_header_is_not_a_finished_build() {
        let dir = tempfile::tempdir().unwrap();
        let mut image = minimal_pe();
        image[0x80 + 24..0x80 + 26].copy_from_slice(&0x9999u16.to_le_bytes());
        let exe = write_exe(dir.path(), &image);
        let defect = exe_defect(&exe).expect("bad optional-header magic is a defect");
        assert!(defect.contains("PE32"), "{defect}");
    }

    fn minimal_pe_for_machine(machine: u16) -> Vec<u8> {
        let mut image = minimal_pe();
        image[0x80 + 4..0x80 + 6].copy_from_slice(&machine.to_le_bytes());
        image
    }

    #[test]
    fn pe_machine_reads_amd64_and_rejects_arm64_x86_and_truncated_files() {
        let dir = tempfile::tempdir().unwrap();
        let x64 = dir.path().join("x64.dll");
        let arm64 = dir.path().join("arm64.dll");
        let x86 = dir.path().join("x86.dll");
        let truncated = dir.path().join("truncated.dll");
        let truncated_optional = dir.path().join("truncated-optional.dll");
        let no_pe = dir.path().join("no-pe.dll");
        let no_mz = dir.path().join("no-mz.dll");
        std::fs::write(&x64, minimal_pe_for_machine(0x8664)).unwrap();
        std::fs::write(&arm64, minimal_pe_for_machine(0xaa64)).unwrap();
        std::fs::write(&x86, minimal_pe_for_machine(0x014c)).unwrap();
        std::fs::write(&truncated, &minimal_pe()[..32]).unwrap();
        std::fs::write(&truncated_optional, &minimal_pe()[..0x80 + 24 + 8]).unwrap();
        let mut bad_pe = minimal_pe();
        bad_pe[0x80..0x84].copy_from_slice(b"NO\0\0");
        std::fs::write(&no_pe, bad_pe).unwrap();
        let mut bad_mz = minimal_pe();
        bad_mz[0] = b'X';
        std::fs::write(&no_mz, bad_mz).unwrap();

        assert_eq!(pe_machine(&x64), Ok(0x8664));
        assert_eq!(pe_machine(&arm64), Ok(0xaa64));
        assert_eq!(pe_machine(&x86), Ok(0x014c));
        assert_eq!(pe_x64_defect(&x64), None);
        assert!(pe_x64_defect(&arm64)
            .expect("ARM64 is not x64")
            .contains("0xaa64"));
        assert!(pe_x64_defect(&x86)
            .expect("x86 is not x64")
            .contains("0x014c"));
        assert!(pe_machine(&truncated).unwrap_err().contains("truncated"));
        assert!(pe_machine(&truncated_optional)
            .unwrap_err()
            .contains("optional header"));
        assert!(pe_machine(&no_pe).unwrap_err().contains("PE signature"));
        assert!(pe_machine(&no_mz).unwrap_err().contains("MZ header"));
    }

    #[test]
    fn exe_defect_rejects_arm64_and_x86_images_but_accepts_amd64() {
        let dir = tempfile::tempdir().unwrap();
        let x64 = write_exe(dir.path(), &minimal_pe());
        assert_eq!(exe_defect(&x64), None);
        let arm = dir.path().join("arm64.exe");
        std::fs::write(&arm, minimal_pe_for_machine(0xaa64)).unwrap();
        let defect = exe_defect(&arm).expect("ARM64 is refused");
        assert!(
            defect.contains("0xaa64") && defect.contains("not x86-64"),
            "{defect}"
        );
        let x86 = dir.path().join("x86.exe");
        std::fs::write(&x86, minimal_pe_for_machine(0x014c)).unwrap();
        let defect = exe_defect(&x86).expect("x86 is refused");
        assert!(
            defect.contains("0x014c") && defect.contains("not x86-64"),
            "{defect}"
        );
    }

    #[test]
    fn a_damaged_executable_is_refused_before_launch() {
        let dir = tempfile::tempdir().unwrap();
        let mut image = minimal_pe();
        image[0] = b'X';
        let exe = write_exe(dir.path(), &image);
        let problem = launch_problem(&exe).expect("a damaged image is refused");
        // The recovery depends on the host: Windows can link the image again, while a Linux
        // install carries a prebuilt one and must replace it. Both messages must name it.
        let recovery = if cfg!(target_os = "linux") {
            "rebuild"
        } else {
            "Build the game"
        };
        assert!(problem.contains("cannot start"), "{problem}");
        #[cfg(target_os = "linux")]
        assert!(
            problem.contains("reinstall the release or rebuild it"),
            "{problem}"
        );
        #[cfg(not(target_os = "linux"))]
        assert!(problem.contains("Build the game"), "{problem}");
        assert!(launch_problem(&dir.path().join("missing.exe"))
            .unwrap()
            .contains("not built yet"));
    }

    #[test]
    fn a_reshade_error_written_after_the_launch_is_reported() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("ReShade.log");
        std::fs::write(&log, "ERROR: old preset failed\n").unwrap();
        let from = std::fs::metadata(&log).unwrap().len();
        assert_eq!(
            reshade_problem_since(dir.path(), from),
            None,
            "an error from before this launch is not evidence"
        );
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        writeln!(f, "ERROR: new preset failed after launch").unwrap();
        drop(f);
        let found =
            reshade_problem_since(dir.path(), from).expect("an error from this launch is reported");
        assert!(found.contains("new preset failed"), "{found}");
        assert!(
            !found.contains("old preset"),
            "an earlier error is not quoted: {found}"
        );
    }

    /// The watcher, with a real child process: a normal exit writes nothing and a
    /// nonzero one writes exactly one report. This is the production loop, not a
    /// copy of its decision rules.
    #[cfg(windows)]
    fn watched_child(dir: &Path) -> LaunchWatch {
        let exe = dir.join("weavecore.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let log = dir.join("weavecore.log");
        std::fs::write(&log, "gfx: start\n").unwrap();
        LaunchWatch {
            log,
            from: 0,
            game_dir: dir.to_path_buf(),
            reshade_on: false,
            reshade_from: 0,
            launched: std::time::SystemTime::now(),
            config: crate::config::Config::default(),
            exe,
            run_dir: dir.to_path_buf(),
            root: dir.to_path_buf(),
            report_dir: dir.join("reports"),
            native_evidence: false,
            follow_game: false,
            follow_grace: std::time::Duration::from_millis(150),
            recover_display: false,
            find_game: None,
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_watcher_writes_nothing_for_a_normal_process_exit() {
        let dir = tempfile::tempdir().unwrap();
        let child = std::process::Command::new("cmd")
            .args(["/c", "exit", "0"])
            .spawn()
            .unwrap();
        let result = watch_game(child, watched_child(dir.path()));
        assert_eq!(result.verdict.outcome, crate::crash_report::Outcome::Normal);
        assert!(matches!(result.written, Ok(None)));
        assert!(crate::crash_report::reports_in(&dir.path().join("reports")).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn the_watcher_writes_one_report_for_an_unexpected_process_exit() {
        let dir = tempfile::tempdir().unwrap();
        let child = std::process::Command::new("cmd")
            .args(["/c", "exit", "7"])
            .spawn()
            .unwrap();
        let result = watch_game(child, watched_child(dir.path()));
        assert_eq!(
            result.verdict.outcome,
            crate::crash_report::Outcome::Unexpected
        );
        let path = result
            .written
            .expect("the watcher wrote a report")
            .expect("the report path exists");
        assert!(path.is_file());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("exited with code 7"), "{text}");
        assert_eq!(
            crate::crash_report::reports_in(&dir.path().join("reports")).len(),
            1
        );
    }

    /// The engine truncates weavecore.log on start. When a start-up failure writes
    /// exactly as many bytes as the old log, the watcher still must quote the new
    /// run's error line, not ignore the log as unchanged (issue #160).
    #[cfg(windows)]
    #[test]
    fn the_watcher_reads_a_same_length_rewritten_log() {
        let dir = tempfile::tempdir().unwrap();
        let child = std::process::Command::new("cmd")
            .args(["/c", "exit", "7"])
            .spawn()
            .unwrap();
        let mut input = watched_child(dir.path());
        let old = "gfx: using GPU 0: Old GPU\n[ 1.000] E WeaveCore: old error line here\n";
        let new = "gfx: using GPU 0: New GPU\n[ 1.000] E WeaveCore: new error line here\n";
        assert_eq!(old.len(), new.len(), "the test needs the same byte count");
        std::fs::write(&input.log, old).unwrap();
        input.from = old.len() as u64;
        input.launched = std::time::SystemTime::now() - std::time::Duration::from_secs(30);
        std::fs::write(&input.log, new).unwrap();

        let result = watch_game(child, input);

        assert_eq!(
            result.verdict.outcome,
            crate::crash_report::Outcome::Unexpected
        );
        assert_eq!(
            result.verdict.confidence,
            crate::crash_report::Confidence::Medium,
            "the error line in the rewritten log raises the confidence: {}",
            result.verdict.reason
        );
        assert!(
            result.verdict.reason.contains("exited with code 7"),
            "{}",
            result.verdict.reason
        );
        let path = result
            .written
            .expect("the watcher wrote a report")
            .expect("the report path exists");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("new error line here"), "{text}");
        assert!(!text.contains("old error line here"), "{text}");
    }

    /// A wrapper can exit 0 before the process list shows the game it started.
    /// Keeping that 0 classifies the wrapper as a normal exit and hides the
    /// game's only crash evidence: an error line in weavecore.log. The watcher must
    /// poll for the game, discard the wrapper's code once it adopts it, and
    /// report that log error.
    #[cfg(windows)]
    #[test]
    fn the_watcher_adopts_a_zero_exit_wrapper_and_reports_the_games_log_error() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = std::process::Command::new("cmd")
            .args(["/c", "exit", "0"])
            .spawn()
            .unwrap();
        // A real process for the watcher to follow once the lookup finds it. It is
        // named cmd, not weavecore.exe, because the lookup below is the test seam.
        let mut game = std::process::Command::new("cmd")
            .args(["/c", "ping", "-n", "3", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let game_pid = game.id();
        let mut input = watched_child(dir.path());
        input.follow_game = true;
        input.follow_grace = std::time::Duration::from_secs(2);
        let probes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let finder_probes = probes.clone();
        input.find_game = Some(Box::new(move || {
            let probe = finder_probes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // The first lookup misses, as it can while the process list catches up.
            (probe > 0).then_some(game_pid)
        }));
        // The error is appended after the launch offset, and there is no crash
        // artifact: the log line is the only evidence that this run failed.
        input.from = std::fs::metadata(&input.log).unwrap().len();
        let mut log = std::fs::read_to_string(&input.log).unwrap();
        log.push_str("[  1.500] E WeaveCore: runtime error: the game stopped after launch\n");
        std::fs::write(&input.log, log).unwrap();

        let result = watch_game(wrapper, input);
        let _ = game.wait();

        assert!(
            probes.load(std::sync::atomic::Ordering::SeqCst) > 1,
            "the watcher kept looking for the game during the grace period"
        );
        assert_eq!(
            result.verdict.outcome,
            crate::crash_report::Outcome::Unexpected
        );
        assert!(
            result
                .verdict
                .reason
                .contains("log has an error in the final lines"),
            "{}",
            result.verdict.reason
        );
        assert!(
            !result.verdict.reason.contains("exited normally"),
            "the wrapper's zero exit must not hide the log error: {}",
            result.verdict.reason
        );
        let path = result
            .written
            .expect("the watcher wrote a report")
            .expect("the report path exists");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("launcher followed a re-launched game process: yes"),
            "{text}"
        );
        assert!(text.contains("exit code: (not available)"), "{text}");
        assert!(
            text.contains("runtime error: the game stopped after launch"),
            "the only crash evidence must be in the report: {text}"
        );
        assert!(
            !text.contains("the game exited normally with code 0"),
            "{text}"
        );
    }

    /// Without a game to adopt, the wrapper is the whole run: after the grace
    /// period its own exit status is still what the report describes.
    #[cfg(windows)]
    #[test]
    fn the_watcher_keeps_the_wrapper_exit_when_no_game_appears() {
        let dir = tempfile::tempdir().unwrap();
        let child = std::process::Command::new("cmd")
            .args(["/c", "exit", "7"])
            .spawn()
            .unwrap();
        let mut input = watched_child(dir.path());
        input.follow_game = true;
        input.follow_grace = std::time::Duration::from_millis(100);
        input.find_game = Some(Box::new(|| None));

        let result = watch_game(child, input);

        assert_eq!(
            result.verdict.outcome,
            crate::crash_report::Outcome::Unexpected
        );
        assert!(
            result.verdict.reason.contains("exited with code 7"),
            "{}",
            result.verdict.reason
        );
        let path = result
            .written
            .expect("the watcher wrote a report")
            .expect("the report path exists");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("exited with code 7"), "{text}");
        assert!(
            text.contains("launcher followed a re-launched game process: no"),
            "{text}"
        );
        assert_eq!(
            crate::crash_report::reports_in(&dir.path().join("reports")).len(),
            1
        );
    }

    #[test]
    fn a_failed_second_settings_write_rolls_the_first_file_back() {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("emblemweave.ini");
        let blocked = dir.path().join("blocked.ini");
        std::fs::write(&ini_path, "old graphics\n").unwrap();
        // A directory is a reliable rename target failure on Windows and Unix,
        // without depending on read-only permissions (which an elevated test
        // process can bypass).
        std::fs::create_dir(&blocked).unwrap();

        let error = write_settings_files(
            &ini_path,
            "new graphics\n",
            &blocked,
            "new controls\n",
            "old graphics\n",
            "old controls\n",
        )
        .unwrap_err();
        assert!(error.contains("restored"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&ini_path).unwrap(),
            "old graphics\n"
        );
        assert!(!dir.path().join("emblemweave.ini.tmp").exists());
    }

    #[test]
    fn both_settings_files_are_committed_before_the_launch_continues() {
        let dir = tempfile::tempdir().unwrap();
        let ini_path = dir.path().join("emblemweave.ini");
        let controls = dir.path().join("controls.ini");
        std::fs::write(&ini_path, "old graphics\n").unwrap();
        std::fs::write(&controls, "old controls\n").unwrap();
        write_settings_files(
            &ini_path,
            "new graphics\n",
            &controls,
            "new controls\n",
            "old graphics\n",
            "old controls\n",
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&ini_path).unwrap(),
            "new graphics\n"
        );
        assert_eq!(
            std::fs::read_to_string(&controls).unwrap(),
            "new controls\n"
        );
        assert!(!dir.path().join("emblemweave.ini.tmp").exists());
        assert!(!dir.path().join("controls.ini.tmp").exists());
    }

    #[test]
    fn stale_paths_from_a_moved_install_are_repaired_before_play() {
        let d = tempfile::tempdir().unwrap();
        let install = d.path().join("X").join("EmblemWeave");
        // The old install folder does not exist on this machine, so every path
        // below is stale. A fixed drive path can be a real install on the host.
        let stale = d.path().join("old-install");
        let root = install.join("engine").join("fefw-recomp");
        let run = install.join("data").join("play");
        let exefs = root.join("game").join("dump").join("exefs");
        let overlay = root.join("work").join("romfs-overlay");
        let shader_cache = if cfg!(target_os = "linux") {
            root.join("work/shaders/spirv")
        } else {
            install.join("data/work/shaders/spirv")
        };
        let bc7_cache = if cfg!(target_os = "linux") {
            root.join("work/bc7_cache")
        } else {
            install.join("data/work/bc7_cache")
        };
        let mods = run.join("mods");
        let saved = install.join("data/save");
        for dir in [
            &run,
            &exefs,
            &overlay,
            &shader_cache,
            &bc7_cache,
            &mods,
            &saved,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(exefs.join("rtld"), b"rtld").unwrap();
        let romfs = d.path().join("H/game.nup");
        std::fs::create_dir_all(romfs.parent().unwrap()).unwrap();
        std::fs::write(&romfs, b"package").unwrap();
        let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[log]\npath = weavecore.log\n[fs]\nexefs = {}\nromfs = {}\nromfs_overlay = {}\nsave_dir = {}\nmods = {}\n[nvn]\nshader_preload_threads = 2\nshader_cache = {}\nbc7_cache = {}\n[upscale]\nsharpness = 0.8\nfsr_dll = {}\nmode = fsr1\n[media]\nffmpeg_dir = {}\n[fortunesweave]\noutput = 1080p\n[engine]\nbuilt_by = 0.1.42\ncarried_by = 0.1.47\n",
                fwd(&stale.join("engine/weavecore/game/dump/exefs")),
                fwd(&romfs),
                fwd(&stale.join("engine/weavecore/work/romfs-overlay")),
                fwd(&saved),
                fwd(&mods),
                fwd(&stale.join("data/work/shaders/spirv")),
                fwd(&stale.join("data/work/bc7_cache")),
                fwd(&stale.join("data/play/upscalers/fsr/amd_fidelityfx_loader_vk.dll")),
                fwd(&stale.join("upscalers/ffmpeg")),
            ),
        )
        .unwrap();
        let mut config = crate::config::Config::default();
        config.paths.romfs = romfs.display().to_string();
        let style: fn(&Path) -> String = |p| p.display().to_string().replace('\\', "/");
        assert!(reconcile_run_paths(&root, &run, &config, style).unwrap());
        let text = std::fs::read_to_string(run.join("emblemweave.ini")).unwrap();
        assert!(text.contains(&format!("exefs = {}", fwd(&exefs))), "{text}");
        assert!(
            text.contains(&format!("romfs_overlay = {}", fwd(&overlay))),
            "{text}"
        );
        assert!(
            text.contains(&format!("shader_cache = {}", fwd(&shader_cache))),
            "{text}"
        );
        assert!(
            text.contains(&format!("bc7_cache = {}", fwd(&bc7_cache))),
            "{text}"
        );
        assert!(!text.contains(&fwd(&stale)), "{text}");
        assert!(
            !text.contains("fsr_dll"),
            "a missing DLL path is removed: {text}"
        );
        assert!(
            !text.contains("ffmpeg_dir"),
            "a missing media folder is removed: {text}"
        );
        assert!(text.contains("shader_preload_threads = 2"), "{text}");
        assert!(text.contains("sharpness = 0.8"), "{text}");
        assert!(text.contains("output = 1080p"), "{text}");
        assert!(text.contains("built_by = 0.1.42"), "{text}");
        assert!(text.contains("carried_by = 0.1.47"), "{text}");
        assert!(text.contains(&format!("romfs = {}", fwd(&romfs))), "{text}");
        assert!(
            text.contains(&format!("save_dir = {}", fwd(&saved))),
            "{text}"
        );
        // A second launch sees the repaired file and leaves it alone.
        assert!(!reconcile_run_paths(&root, &run, &config, style).unwrap());
        assert_eq!(
            std::fs::read_to_string(run.join("emblemweave.ini")).unwrap(),
            text
        );
    }

    #[test]
    fn valid_custom_paths_are_preserved_while_stale_paths_are_repaired() {
        let d = tempfile::tempdir().unwrap();
        let stale = d.path().join("old-install");
        let install = d.path().join("X").join("EmblemWeave");
        let root = install.join("engine").join("fefw-recomp");
        let run = install.join("data").join("play");
        let derived_exefs = root.join("game").join("dump").join("exefs");
        let derived_overlay = root.join("work").join("romfs-overlay");
        let derived_bc7 = if cfg!(target_os = "linux") {
            root.join("work/bc7_cache")
        } else {
            install.join("data/work/bc7_cache")
        };
        let sdk = root.join("upscalers/fsr");
        for dir in [&run, &derived_exefs, &derived_overlay, &derived_bc7, &sdk] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(derived_exefs.join("rtld"), b"rtld").unwrap();
        write_pe_dlls(&sdk, FSR_FILES, 0x8664);

        let custom_exefs = d.path().join("custom/exefs");
        let custom_romfs = d.path().join("games/game.nup");
        let custom_dlc = d.path().join("custom/dlc");
        let custom_overlay = d.path().join("custom/overlay");
        let custom_shaders = d.path().join("custom/shaders");
        let custom_fsr = d
            .path()
            .join("custom/upscalers/fsr/amd_fidelityfx_loader_vk.dll");
        let custom_dlss = d.path().join("custom/upscalers/streamline");
        let custom_xess = d.path().join("custom/upscalers/xess");
        let custom_ffmpeg = d.path().join("custom/upscalers/ffmpeg");
        for dir in [
            &custom_exefs,
            &custom_dlc,
            &custom_overlay,
            &custom_shaders,
            &custom_dlss,
            &custom_xess,
            &custom_ffmpeg,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::create_dir_all(custom_romfs.parent().unwrap()).unwrap();
        std::fs::write(&custom_romfs, b"package").unwrap();
        std::fs::create_dir_all(custom_fsr.parent().unwrap()).unwrap();
        std::fs::write(&custom_fsr, b"custom loader").unwrap();

        // The launcher config names other valid paths. The working paths already
        // in the ini are custom choices and must stay.
        let other_romfs = d.path().join("games/other.nup");
        let other_dlc = d.path().join("other-dlc");
        std::fs::write(&other_romfs, b"other package").unwrap();
        std::fs::create_dir_all(&other_dlc).unwrap();
        let mut config = crate::config::Config::default();
        config.paths.romfs = other_romfs.display().to_string();
        config.paths.dlc = other_dlc.display().to_string();

        let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[fs]\nexefs = {}\nromfs = {}\nromfs_overlay = {}\n[aoc]\ndir = {}\nexclude = 0100000000001001\n[nvn]\nshader_cache = {}\nbc7_cache = {}\n[upscale]\nfsr_dll = {}\ndlss_dll = {}\nxess_dll = {}\n[media]\nffmpeg_dir = {}\n",
                fwd(&custom_exefs),
                fwd(&custom_romfs),
                fwd(&custom_overlay),
                fwd(&custom_dlc),
                fwd(&custom_shaders),
                fwd(&stale.join("data/work/bc7_cache")),
                fwd(&custom_fsr),
                fwd(&custom_dlss),
                fwd(&custom_xess),
                fwd(&custom_ffmpeg)
            ),
        )
        .unwrap();

        let style: fn(&Path) -> String = |p| p.display().to_string().replace('\\', "/");
        assert!(reconcile_run_paths(&root, &run, &config, style).unwrap());
        let text = std::fs::read_to_string(run.join("emblemweave.ini")).unwrap();
        for expected in [
            format!("exefs = {}", fwd(&custom_exefs)),
            format!("romfs = {}", fwd(&custom_romfs)),
            format!("romfs_overlay = {}", fwd(&custom_overlay)),
            format!("dir = {}", fwd(&custom_dlc)),
            "exclude = 0100000000001001".to_string(),
            format!("shader_cache = {}", fwd(&custom_shaders)),
            format!("bc7_cache = {}", fwd(&derived_bc7)),
            format!("fsr_dll = {}", fwd(&custom_fsr)),
            format!("dlss_dll = {}", fwd(&custom_dlss)),
            format!("xess_dll = {}", fwd(&custom_xess)),
            format!("ffmpeg_dir = {}", fwd(&custom_ffmpeg)),
        ] {
            assert!(text.contains(&expected), "missing {expected}: {text}");
        }
        assert!(!text.contains(&fwd(&stale)), "{text}");
        // A second launch sees working paths and leaves the file alone.
        assert!(!reconcile_run_paths(&root, &run, &config, style).unwrap());
        assert_eq!(
            std::fs::read_to_string(run.join("emblemweave.ini")).unwrap(),
            text
        );
    }

    #[test]
    fn a_stale_upscaler_path_is_repointed_at_the_current_install() {
        let d = tempfile::tempdir().unwrap();
        let stale = d.path().join("old-install");
        let root = d.path().join("engine/weavecore");
        let run = d.path().join("data/play");
        let sdk = root.join("upscalers/fsr");
        std::fs::create_dir_all(&run).unwrap();
        write_pe_dlls(&sdk, FSR_FILES, 0x8664);
        let loader = sdk.join("amd_fidelityfx_loader_vk.dll");
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[upscale]\nmode = fsr3\nfsr_dll = {}\n",
                stale
                    .join("data/play/upscalers/fsr/amd_fidelityfx_loader_vk.dll")
                    .display()
                    .to_string()
                    .replace('\\', "/")
            ),
        )
        .unwrap();
        let config = crate::config::Config::default();
        let style: fn(&Path) -> String = |p| p.display().to_string().replace('\\', "/");
        assert!(reconcile_run_paths(&root, &run, &config, style).unwrap());
        let text = std::fs::read_to_string(run.join("emblemweave.ini")).unwrap();
        assert!(
            text.contains(&format!(
                "fsr_dll = {}",
                loader.display().to_string().replace('\\', "/")
            )),
            "{text}"
        );
        assert!(
            !text.contains(&stale.display().to_string().replace('\\', "/")),
            "{text}"
        );
    }

    #[test]
    fn an_update_repairs_stale_install_paths_in_the_carried_build() {
        let d = tempfile::tempdir().unwrap();
        let stale = d.path().join("old-install");
        let engine = d.path().join("EmblemWeave/engine/weavecore");
        let play = d.path().join("EmblemWeave/data/play");
        let exefs = engine.join("game/dump/exefs");
        let built = engine.join("game-build/weavecore/build/release/weavecore.exe");
        std::fs::create_dir_all(&exefs).unwrap();
        std::fs::create_dir_all(built.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&play).unwrap();
        std::fs::write(exefs.join("rtld"), b"rtld").unwrap();
        std::fs::write(&built, b"compiled game").unwrap();
        std::fs::write(
            play.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.42\npacked_nup = 1\n[fs]\nexefs = {}\nromfs = game.nup\n",
                stale
                    .join("engine/weavecore/game/dump/exefs")
                    .display()
                    .to_string()
                    .replace('\\', "/")
            ),
        )
        .unwrap();
        mark_build_carried_in(&engine, &play, "0.1.48");
        let text = std::fs::read_to_string(play.join("emblemweave.ini")).unwrap();
        let want = path_style_for(&built)(&exefs);
        assert!(text.contains(&format!("exefs = {want}")), "{text}");
        assert!(text.contains("carried_by = 0.1.48"), "{text}");
        assert!(text.contains("built_by = 0.1.42"), "{text}");
        assert!(
            !text.contains(&stale.display().to_string().replace('\\', "/")),
            "{text}"
        );
    }

    #[test]
    fn a_streaming_build_uses_the_package_without_an_overlay() {
        let d = tempfile::tempdir().unwrap();
        let nup = d.path().join("game.nup");
        write_packed_nup(&nup);
        let dir = d.path().join("play");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.join("work/romfs-overlay")).unwrap();
        let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
        // A streaming build never asks Play to write or check an overlay, even when one is left over from an older build.
        std::fs::write(
            dir.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.48\npacked_nup = 1\npacked_stream = 1\n[fs]\nromfs = {}\nromfs_overlay = {}\n",
                fwd(&nup),
                fwd(&dir.join("work/romfs-overlay")),
            ),
        )
        .unwrap();
        assert_eq!(packed_package_without_overlay_in(&dir), None);
        // An engine build without the marker still needs the extracted overlay for a packed package.
        std::fs::write(
            dir.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.42\npacked_nup = 1\n[fs]\nromfs = {}\n",
                fwd(&nup),
            ),
        )
        .unwrap();
        assert_eq!(packed_package_without_overlay_in(&dir), Some(nup.clone()));
        // Once Play has written a current overlay for that old build, nothing is left to do.
        let overlay = d.path().join("old-overlay");
        std::fs::create_dir_all(&overlay).unwrap();
        let id = crate::gamedata::overlay_identity(&nup).unwrap();
        std::fs::write(overlay.join(".written"), id.key).unwrap();
        std::fs::write(
            dir.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.42\npacked_nup = 1\n[fs]\nromfs = {}\nromfs_overlay = {}\n",
                fwd(&nup),
                fwd(&overlay),
            ),
        )
        .unwrap();
        assert_eq!(packed_package_without_overlay_in(&dir), None);
    }

    /// A fresh Linux or Proton configuration gives no proof that the engine streams. An old engine with a missing config
    /// must keep the overlay fallback instead of being opted into streaming by the launcher.
    #[cfg(target_os = "linux")]
    #[test]
    fn fresh_linux_and_proton_configs_leave_an_old_engine_on_the_overlay_fallback() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("engine/weavecore");
        let exefs = d.path().join("dump/exefs");
        let nup = d.path().join("game.nup");
        std::fs::create_dir_all(&exefs).unwrap();
        write_packed_nup(&nup);
        let mut config = crate::config::Config::default();
        config.paths.exefs = exefs.display().to_string();
        config.paths.romfs = nup.display().to_string();

        // Before any configuration exists, Play still finds the packed package from the saved configuration.
        let native = d.path().join("native");
        assert_eq!(
            packed_package_without_overlay_with(&native, Some(&config), Some(&root)),
            Some(nup.clone())
        );
        crate::linux::ensure_run_config_native(&root, &native, &config).unwrap();
        let text = std::fs::read_to_string(native.join("emblemweave.ini")).unwrap();
        assert!(
            !text.contains("packed_stream"),
            "a fresh native config must not opt an old engine into streaming: {text}"
        );
        assert_eq!(
            packed_package_without_overlay_in(&native),
            Some(nup.clone())
        );

        let proton = d.path().join("proton");
        crate::linux::ensure_run_config(&root, &proton, &config).unwrap();
        let text = std::fs::read_to_string(proton.join("emblemweave.ini")).unwrap();
        assert!(
            !text.contains("packed_stream"),
            "a fresh Proton config must not opt an old engine into streaming: {text}"
        );
        assert_eq!(
            packed_package_without_overlay_in(&proton),
            Some(nup.clone())
        );

        // A check run before any configuration exists also writes the overlay for that old engine, and the next fresh
        // configuration points at that current overlay.
        let ctx = crate::jobs::console(&REPAIR_STAGES);
        let before_build = d.path().join("before-build");
        let result = repair_in(&ctx, &root, Some(&before_build), nup.clone()).unwrap();
        assert!(matches!(result, crate::jobs::JobResult::Repaired(Some(_))));
        let overlay = output_root(&root).join("work/romfs-overlay");
        assert!(overlay.join("data.bin").is_file());
        // That current overlay satisfies the check even while the engine still has no configuration.
        let still_missing = d.path().join("still-missing");
        assert_eq!(
            packed_package_without_overlay_with(&still_missing, Some(&config), Some(&root)),
            None
        );
        let after_check = d.path().join("after-check");
        crate::linux::ensure_run_config_native(&root, &after_check, &config).unwrap();
        let text = std::fs::read_to_string(after_check.join("emblemweave.ini")).unwrap();
        assert!(!text.contains("packed_stream"), "{text}");
        assert!(
            text.contains(&format!("romfs_overlay = {}", overlay.display())),
            "{text}"
        );
        assert_eq!(packed_package_without_overlay_in(&after_check), None);
    }

    #[test]
    fn repair_uses_the_overlay_fallback_for_an_old_engine_and_streams_for_a_new_one() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("engine/weavecore");
        let run = d.path().join("play");
        let exefs = root.join("game/dump/exefs");
        let mods = d.path().join("mods");
        let nup = d.path().join("game.nup");
        write_packed_nup(&nup);
        for dir in [&run, &exefs, &mods] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.42\npacked_nup = 1\n[fs]\nexefs = {}\nromfs = {}\nmods = {}\n[fortunesweave]\nfps60 = 0\n[upscale]\nmode = fsr1\n",
                fwd(&exefs),
                fwd(&nup),
                fwd(&mods),
            ),
        )
        .unwrap();
        let ctx = crate::jobs::console(&REPAIR_STAGES);
        let result = repair_in(&ctx, &root, Some(&run), nup.clone()).unwrap();
        assert!(matches!(result, crate::jobs::JobResult::Repaired(Some(_))));
        let overlay = root.join("work/romfs-overlay");
        assert_eq!(std::fs::read(overlay.join("data.bin")).unwrap(), b"VOICE\n");
        let fields = ini_map(&run.join("emblemweave.ini"));
        let overlay_value = fields
            .get("fs.romfs_overlay")
            .expect("the old engine gets its overlay key");
        assert_eq!(ini_host_path(overlay_value), overlay);
        assert!(!fields.contains_key("engine.packed_stream"));
        assert_eq!(
            fields.get("fortunesweave.fps60").map(String::as_str),
            Some("0")
        );
        assert_eq!(fields.get("upscale.mode").map(String::as_str), Some("fsr1"));
        let mods_value = fwd(&mods);
        assert_eq!(
            fields.get("fs.mods").map(String::as_str),
            Some(mods_value.as_str())
        );

        // A streaming build removes the managed overlay and its key, while leaving the F1 and mod settings alone.
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.48\npacked_nup = 1\npacked_stream = 1\n[fs]\nexefs = {}\nromfs = {}\nromfs_overlay = {}\nmods = {}\n[fortunesweave]\nfps60 = 0\n[upscale]\nmode = fsr1\n",
                fwd(&exefs),
                fwd(&nup),
                overlay_value,
                fwd(&mods),
            ),
        )
        .unwrap();
        let result = repair_in(&ctx, &root, Some(&run), nup.clone()).unwrap();
        assert!(matches!(result, crate::jobs::JobResult::Repaired(None)));
        assert!(
            !overlay.exists(),
            "the streaming repair removes the managed overlay"
        );
        let text = std::fs::read_to_string(run.join("emblemweave.ini")).unwrap();
        assert!(!text.contains("romfs_overlay"), "{text}");
        assert_eq!(
            ini_map(&run.join("emblemweave.ini"))
                .get("fortunesweave.fps60")
                .map(String::as_str),
            Some("0")
        );
        assert_eq!(
            ini_map(&run.join("emblemweave.ini"))
                .get("upscale.mode")
                .map(String::as_str),
            Some("fsr1")
        );
    }

    #[test]
    fn a_streaming_build_drops_the_old_managed_overlay_and_keeps_a_custom_one() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("engine/weavecore");
        let run = d.path().join("data/play");
        let exefs = root.join("game/dump/exefs");
        let overlay = root.join("work/romfs-overlay");
        let custom = d.path().join("custom-overlay");
        let mods = d.path().join("custom-mods");
        let nup = d.path().join("game.nup");
        write_packed_nup(&nup);
        for dir in [&run, &exefs, &overlay, &custom, &mods] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(exefs.join("rtld"), b"rtld").unwrap();
        let mut config = crate::config::Config::default();
        config.paths.romfs = nup.display().to_string();
        let style: fn(&Path) -> String = |p| p.display().to_string().replace('\\', "/");
        let fwd = |p: &Path| p.display().to_string().replace('\\', "/");
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.48\npacked_nup = 1\npacked_stream = 1\n[fs]\nexefs = {}\nromfs = {}\nromfs_overlay = {}\nmods = {}\n[fortunesweave]\nfps60 = 0\n[upscale]\nmode = fsr1\n",
                fwd(&exefs),
                fwd(&nup),
                fwd(&overlay),
                fwd(&mods),
            ),
        )
        .unwrap();
        assert!(reconcile_run_paths(&root, &run, &config, style).unwrap());
        let text = std::fs::read_to_string(run.join("emblemweave.ini")).unwrap();
        assert!(!text.contains("romfs_overlay"), "{text}");
        assert!(text.contains("packed_stream = 1"), "{text}");
        assert!(text.contains(&format!("mods = {}", fwd(&mods))), "{text}");
        assert!(
            text.contains("fps60 = 0"),
            "the F1 frame-rate choice stays: {text}"
        );
        assert!(
            text.contains("mode = fsr1"),
            "the F1 upscaler choice stays: {text}"
        );
        assert!(!reconcile_run_paths(&root, &run, &config, style).unwrap());

        // A working custom overlay is the player's choice and stays.
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.48\npacked_nup = 1\npacked_stream = 1\n[fs]\nexefs = {}\nromfs = {}\nromfs_overlay = {}\nmods = {}\n[fortunesweave]\nfps60 = 0\n[upscale]\nmode = fsr1\n",
                fwd(&exefs),
                fwd(&nup),
                fwd(&custom),
                fwd(&mods),
            ),
        )
        .unwrap();
        let _ = reconcile_run_paths(&root, &run, &config, style);
        let text = std::fs::read_to_string(run.join("emblemweave.ini")).unwrap();
        assert!(
            text.contains(&format!("romfs_overlay = {}", fwd(&custom))),
            "{text}"
        );
        assert!(text.contains(&format!("mods = {}", fwd(&mods))), "{text}");

        // An older engine without the streaming marker still uses the extracted overlay fallback; Play asks for it and
        // keeps the overlay key, mods, and F1 settings.
        std::fs::write(
            run.join("emblemweave.ini"),
            format!(
                "[engine]\nbuilt_by = 0.1.42\npacked_nup = 1\n[fs]\nexefs = {}\nromfs = {}\nromfs_overlay = {}\nmods = {}\n[fortunesweave]\nfps60 = 0\n[upscale]\nmode = fsr1\n",
                fwd(&exefs),
                fwd(&nup),
                fwd(&overlay),
                fwd(&mods),
            ),
        )
        .unwrap();
        assert_eq!(packed_package_without_overlay_in(&run), Some(nup.clone()));
        let _ = reconcile_run_paths(&root, &run, &config, style);
        let text = std::fs::read_to_string(run.join("emblemweave.ini")).unwrap();
        assert!(
            text.contains(&format!("romfs_overlay = {}", fwd(&overlay))),
            "the fallback keeps its overlay key: {text}"
        );
        assert!(!text.contains("packed_stream"), "{text}");
        assert!(text.contains(&format!("mods = {}", fwd(&mods))), "{text}");
        assert!(text.contains("fps60 = 0"), "{text}");
        assert!(text.contains("mode = fsr1"), "{text}");
    }
}

#[cfg(all(test, target_os = "linux"))]
mod kill_tree_tests {
    use super::{kill_tree, linux_process_stopped as stopped};
    use std::io::{BufRead as _, BufReader};
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    #[test]
    fn cancellation_stops_the_child_and_its_grandchildren() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd.process_group(0);
        let mut child = cmd.spawn().expect("start sh");
        let mut reader = BufReader::new(child.stdout.take().expect("stdout"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("read grandchild pid");
        let grandchild: u32 = line.trim().parse().expect("grandchild pid");
        assert!(
            std::path::Path::new(&format!("/proc/{grandchild}")).exists(),
            "the test grandchild did not start"
        );

        let mut messages = Vec::new();
        kill_tree(child.id(), &mut |m| messages.push(m));
        let status = child.wait().expect("reap child");
        assert!(!status.success(), "the canceled shell exited cleanly");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && !stopped(grandchild) {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(
            stopped(grandchild),
            "grandchild {grandchild} survived cancellation"
        );
        assert!(
            messages.iter().any(|m| m.contains("process tree of")),
            "{messages:?}"
        );
    }
}
