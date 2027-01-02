//! Mods: the installed RomFS mods, importing archives and folders, and
//! browsing, installing and updating from GameBanana.

use crate::mods::{self, GbFile, GbMod, Installed, Mod, Prepared};
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui::{self, RichText};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type Slot<T> = Arc<Mutex<Option<Result<T, String>>>>;

/// What a background download ends with.
enum Step {
    Done(Installed),
    /// The download offers several variants: the user picks.
    Choose(Box<Prepared>),
}

/// A download, install or update running in the background.
struct Job {
    name: String,
    /// The GameBanana mod it is for, so that mod's buttons wait for it.
    gb: Option<u64>,
    /// The installed mod it replaces, for an update.
    update: Option<Mod>,
    /// The GameBanana file an update is downloading: one download of a file at a time.
    file: Option<u64>,
    slot: Slot<Step>,
    /// Files of the same mod (one family) ticked with this one, started
    /// one after another once it has ended (`start_next`).
    then: Later,
}

/// Files waiting for an install of the same mod to end: the name each
/// install goes by, its mod and file.
type Later = Vec<(String, GbMod, GbFile)>;

/// Updates that download at once; the rest wait in `Ui::queued`.
const UPDATES_AT_ONCE: usize = 3;

/// A question for the user. They come one at a time, oldest first, so
/// answering one never throws another away.
enum Ask {
    /// Which of a GameBanana mod's files to download: any number, each
    /// installed by its own job into its own folder. `installed` marks the
    /// files whose family is installed already. For an update (`update`)
    /// exactly one, the upload that replaces the installed copy.
    File {
        m: GbMod,
        files: Vec<GbFile>,
        all: bool,
        picked: Vec<bool>,
        installed: Vec<bool>,
        update: Option<Mod>,
    },
    /// Which variants of a download to install; `then` waits for the install.
    /// `title` is the name the mod is installed under, which the user can change.
    Variant {
        name: String,
        title: String,
        p: Prepared,
        picked: Vec<bool>,
        update: Option<Mod>,
        then: Later,
    },
}

impl Ask {
    fn gb(&self) -> Option<u64> {
        match self {
            Ask::File { m, .. } => Some(m.id),
            Ask::Variant { p, .. } => p.info.gamebanana_id,
        }
    }
}

type Remote = HashMap<u64, (GbMod, Vec<GbFile>)>;

#[derive(Default)]
pub struct Ui {
    link: String,
    // GameBanana browser query controls and cached metadata.
    gb_search: String,
    gb_search_applied: String,
    gb_search_due: Option<std::time::Instant>,
    gb_kind: mods::GbType,
    gb_category: Option<u64>,
    gb_subcategory: Option<u64>,
    gb_sort: mods::GbSort,
    gb_updated: mods::GbUpdatedWithin,
    gb_featured: bool,
    gb_meta: Option<mods::GbMeta>,
    gb_meta_loading: Option<Slot<mods::GbMeta>>,
    gb_meta_error: Option<String>,
    gb_subcats: HashMap<u64, Vec<mods::GbSubcategory>>,
    gb_sub_loading: Option<(u64, Slot<(u64, Vec<mods::GbSubcategory>)>)>,
    gb_sub_error: Option<(u64, String)>,
    browse: Vec<GbMod>,
    /// All matches from a locally filtered GameBanana scan, so More pages
    /// through them without repeating the same API requests.
    gb_local_matches: Option<Vec<GbMod>>,
    /// The GameBanana mod whose Install again was pressed once: the next
    /// press installs a second copy.
    again: Option<Again>,
    /// The egui pass the page was last drawn in, to tell when it was left.
    drawn: u64,
    page: u32,
    listing: Option<Slot<(u64, u32, Result<mods::GbPage, String>)>>,
    /// Bumped whenever a new list request starts, so a late answer from an
    /// older filter or page never replaces the current results.
    gb_gen: u64,
    gb_total: Option<usize>,
    gb_has_more: bool,
    gb_notice: Option<String>,
    gb_error: Option<String>,
    gb_loaded: bool,
    /// GameBanana mods whose file lists are being read.
    fetching: Vec<(u64, Slot<(GbMod, Vec<GbFile>)>)>,
    /// The GameBanana pages read so far, by mod id: a row whose page has
    /// several current files offers Install another file. The list itself
    /// carries no files.
    pages: HashMap<u64, (GbMod, Vec<GbFile>)>,
    jobs: Vec<Job>,
    /// Mods being moved to mods-removed (name, title, where to), off the UI
    /// thread: a held folder is retried for a moment.
    removing: Vec<(String, String, Slot<PathBuf>)>,
    /// Updates waiting for a free download slot (Update all), oldest first.
    queued: VecDeque<(Mod, GbMod, GbFile)>,
    asks: VecDeque<Ask>,
    /// Paths dropped on another page: the Mods page installs them on its next
    /// frame, through the same review as a drop on the page itself.
    pub(crate) pending_drop: Vec<PathBuf>,
    /// The name typed into the save-as-profile box.
    profile_name: String,
    /// The installed mods' GameBanana pages, from the last update check.
    remote: Remote,
    /// The check running: the ids it reads, what it found, what failed.
    checking: Option<Slot<(Vec<u64>, Remote, Vec<String>)>>,
    checked: Option<std::time::SystemTime>,
    /// Mods the last check could not read.
    check_failed: Vec<String>,
    /// The page has been shown once: old downloads cleaned, updates checked.
    started: bool,
    /// The installed list and its conflict scan, kept briefly. Both walk every
    /// mod tree; recomputing them on every scroll frame cost more than drawing
    /// the page.
    scan: Option<Scan>,
    deep: Option<Deep>,
    /// The periodic rescan running off the UI thread, with the generation it
    /// was started in: an action on the page bumps `scan_gen`, so a rescan
    /// that began before it is thrown away rather than shown. `Err` is a
    /// rescan that panicked.
    rescan: Option<(u64, Slot<(Scan, Deep)>)>,
    scan_gen: u64,
    /// A periodic rescan panicked: no more until the next synchronous scan,
    /// so a scan that always panics does not write a crash report every second.
    rescan_failed: bool,
    /// GameBanana page details for installed mods, by mod id. `None` is not
    /// stored: an absent entry means "not read yet", so a failed read can be
    /// retried on the next visit without erasing a working card.
    info: HashMap<u64, GbMod>,
    info_loading: Vec<(u64, Slot<GbMod>)>,
    info_failed: HashMap<u64, String>,
    /// A page read was started this session. Stale cache entries show at once
    /// and are refreshed once, not on every frame.
    info_attempted: std::collections::HashSet<u64>,
    /// What a row says about itself before its page has been read, by mod id.
    /// A GameBanana listing carries the title, author, version, kind and page
    /// link but no summary or preview image; an installed mod's own record
    /// names the page it came from. The panel shows these while the page read
    /// runs, and keeps showing them when it cannot run at all (offline).
    fallback: HashMap<u64, GbMod>,
    /// Thumbnail downloads, decoded on the UI thread after the bytes arrive.
    thumbs: HashMap<u64, Slot<Vec<u8>>>,
    textures: HashMap<u64, egui::TextureHandle>,
    hover: Option<HoverCard>,
    /// The engine's mods report from the last run, and when it was last looked for.
    runtime: Option<(PathBuf, crate::runtime_report::Report)>,
    runtime_read: Option<std::time::Instant>,
    /// The set of shared files and mod copies the compositions below belong
    /// to: a mod replaced, switched or edited changes it, and they run again.
    weave_key: Option<String>,
    /// Compositions in flight, by file inside the RomFS.
    weaving: Vec<(String, Slot<crate::modweave::Outcome>)>,
    /// What trinity-modweave answered for each shared file, by the same path.
    woven: HashMap<String, crate::modweave::Outcome>,
    /// Trinity's compatibility report for each folder the page asked about, by
    /// folder path. Asked once per folder, and asked again when the folder
    /// changes: the page keeps no classification of its own.
    compat: HashMap<PathBuf, CompatEntry>,
    /// The game build the compatibility question needs, read at most every
    /// [`BUILD_ID_TTL`] rather than on every frame.
    build_id: Option<(std::time::Instant, Option<String>)>,
}

/// One folder's compatibility question: the folder's stamp when it was asked,
/// the job, and Trinity's answer once it arrives.
struct CompatEntry {
    stamp: Option<std::time::SystemTime>,
    slot: Slot<crate::compat::Report>,
    report: Option<Result<crate::compat::Report, String>>,
}

/// What the page shows for one folder. Owned, so a row can draw it while the
/// page keeps its own state.
#[derive(Clone, Debug, PartialEq)]
struct CompatReady {
    label: String,
    /// The compatibility state on this host (compatible, requires rebuild,
    /// unsupported on this host, ...), not the host-agnostic class alone.
    state: String,
    summary: String,
    reasons: Vec<String>,
    unsupported: Vec<String>,
    /// Selected `exefs` DLLs whose import table names `weavecore.dll`, which
    /// this single-executable build does not ship. Their code cannot load.
    runtime_dll: Vec<String>,
    /// Dependencies the package declares, when the report lists them.
    dependencies: Vec<String>,
    /// Capabilities the package declares, when the report lists them.
    capabilities: Vec<String>,
    /// The selected native artifact, empty when the package has none.
    selected: String,
    /// The host platform/arch Trinity selected artifacts for, when it says.
    host: String,
    /// One line per inspected native module: format, arch, portability and why.
    portability: Vec<String>,
    /// Per-binary actions and unsupported imports, including rebuild hints.
    binary_notes: Vec<String>,
    /// "runtime" or "tool": who answered, so a wrong report is easy to trace.
    source: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
enum CompatLine {
    /// The question is running.
    Pending,
    /// Trinity answered: the class, the summary, and the reason each part gives.
    Ready(Box<CompatReady>),
    /// The tool is missing or failed. The page says so instead of guessing.
    Failed(String),
}

/// How long a read game build id is reused.
const BUILD_ID_TTL: std::time::Duration = std::time::Duration::from_secs(30);

/// How long the pointer (or keyboard focus) rests on a title before its card
/// shows, so passing over a list does not flash cards.
const SHOW_DELAY: std::time::Duration = std::time::Duration::from_millis(320);

/// How long a card stays after the pointer and focus both leave it: enough to
/// cross the gap from the title into the card.
const GRACE: std::time::Duration = std::time::Duration::from_millis(220);

/// GameBanana page reads allowed at once. A card asks for one only after it has
/// stayed up, and sweeping the pointer across a long list must not leave a
/// download behind for every row it passed.
const INFO_LOADS_AT_ONCE: usize = 2;

/// The contextual card the pointer is over (or was, within the grace period).
struct HoverCard {
    id: u64,
    anchor: egui::Rect,
    since: std::time::Instant,
    seen: std::time::Instant,
    area: Option<egui::Rect>,
    /// The height the card last drew at. It depends on the wrapped text, so
    /// the on-screen clamp uses the measured height rather than a guess.
    height: f32,
    /// The title's widget id. Keyboard focus on it is read every frame, so a
    /// card opened by the keyboard closes once focus tabs away instead of
    /// staying open forever.
    title: egui::Id,
    /// Where a card that does not hug its anchor opens; `None` hugs the anchor.
    /// A listing card takes [`Beside`], which also carries the list's own
    /// rectangle, so the card stays level with its row and off the note under
    /// the list.
    beside: Option<Beside>,
}

/// Where a listing card opens: `x` is just past the controls of the row that
/// opened it, `top` is that row's own top (the taller of its title and
/// controls), and `rows` is that list's rectangle. The card is kept inside the
/// rows vertically, so a tall one cannot straddle the note printed below them.
#[derive(Clone, Copy, Debug)]
struct Beside {
    x: f32,
    top: f32,
    rows: egui::Rect,
}

impl HoverCard {
    /// Whether the pointer, the card, or the title's keyboard focus holds the
    /// card open this frame.
    fn held(&self, ctx: &egui::Context, pointer: Option<egui::Pos2>) -> bool {
        pointer.is_some_and(|pos| self.anchor.contains(pos))
            || pointer
                .zip(self.area)
                .is_some_and(|(pos, area)| area.contains(pos))
            || ctx.memory(|m| m.has_focus(self.title))
    }

    /// The pointer has rested on the title long enough to show the card.
    fn ready(&self, now: std::time::Instant) -> bool {
        now.duration_since(self.since) >= SHOW_DELAY
    }

    /// Nothing has held the card for the grace period: it goes.
    fn expired(&self, now: std::time::Instant) -> bool {
        now.duration_since(self.seen) > GRACE
    }
}

/// A pending Install again: which mod, and how much background work had
/// started when it was pressed (`STARTED`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Again {
    id: u64,
    started: u64,
}

/// Background work started so far (`spawn`): reading a page or the list,
/// downloading, installing.
static STARTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct Scan {
    at: std::time::Instant,
    installed: Vec<mods::Mod>,
    conflicts: Vec<mods::Conflict>,
    /// The UNBURGER retranslation, when a copy is recognized
    /// (`retranslation::findings`): both variants on, another game build, or
    /// the release's code patch missing.
    retranslation: Vec<crate::retranslation::Finding>,
    /// Code mods switched on together that ship a library of the same name.
    code_clashes: Vec<mods::Conflict>,
    /// The build's view of code mods, computed with the scan. These checks read
    /// the game's build ID and every mod's `.sites` files, so leaving them in
    /// the draw path was as expensive as the scan they depend on.
    site_problem: Option<String>,
    site_stale: bool,
    /// Each code mod and how many of its hook sites the built game lacks: the
    /// row says what a build would add, not only that one is needed.
    missing_code: Vec<(String, usize)>,
    /// Each mod's settings files (`mods::settings_of`), by folder: its
    /// Settings button opens them. Read with the scan, never per frame.
    settings: HashMap<PathBuf, Vec<String>>,
    /// The game is running (read with the scan, not on every frame): updates
    /// wait, and code mods, whose libraries it holds, stay as they are.
    running: bool,
}

/// What the scan reads inside each mod's folder, kept while the mod folders
/// stay the same: the rescan every `SCAN_TTL` would otherwise walk every mod
/// for them again.
struct Deep {
    /// Each mod folder with its own and its `exefs` folder's modification
    /// times, sorted: a mod added, removed, switched, replaced or given a new
    /// file there changes it.
    key: Vec<(
        PathBuf,
        Option<std::time::SystemTime>,
        Option<std::time::SystemTime>,
    )>,
    code_clashes: Vec<mods::Conflict>,
    settings: HashMap<PathBuf, Vec<String>>,
}

/// Long enough that scrolling does not trigger a rescan; a folder
/// dropped in from Explorer appears on the next redraw. Actions on the page
/// invalidate the scan immediately.
const SCAN_TTL: std::time::Duration = std::time::Duration::from_secs(30);

impl Ui {
    /// A question is open: the page behind it takes no typing.
    fn asking(&self) -> bool {
        !self.asks.is_empty()
    }

    /// Something is running or waiting for this GameBanana mod.
    fn working_on(&self, id: u64) -> bool {
        self.fetching.iter().any(|(i, _)| *i == id)
            || self.jobs.iter().any(|j| j.gb == Some(id))
            || self.asks.iter().any(|a| a.gb() == Some(id))
    }

    /// The update check's result: what was checked is replaced, so a mod that
    /// failed this time shows no stale update, and the file lists it read
    /// replace the pages read before (`pages`), which may be older.
    fn take_check(&mut self, checked: &[u64], remote: Remote, failed: Vec<String>) {
        for id in checked {
            self.remote.remove(id);
        }
        for (id, page) in &remote {
            self.pages.insert(*id, page.clone());
        }
        self.remote.extend(remote);
        self.check_failed = failed;
    }

    /// Forget a pending Install again once the rows may have moved under it:
    /// the page was left (`pass` does not follow the last one drawn), work
    /// started since (`started`: a fetch, an install, a list reload), or that
    /// mod is no longer installed.
    fn forget_again(&mut self, pass: u64, started: u64, installed: &[Mod]) {
        let left = pass > self.drawn + 1;
        self.drawn = pass;
        if self.again.is_some_and(|a| {
            left || a.started != started
                || !installed.iter().any(|m| m.info.gamebanana_id == Some(a.id))
        }) {
            self.again = None;
        }
    }

    /// An update of this mod is running or waiting for an answer. Matched by
    /// name: switching the mod on or off renames its folder.
    fn updating(&self, m: &Mod) -> bool {
        self.jobs.iter().any(|j| {
            j.update
                .as_ref()
                .is_some_and(|u| u.name.eq_ignore_ascii_case(&m.name))
        }) || self
            .queued
            .iter()
            .any(|(u, _, _)| u.name.eq_ignore_ascii_case(&m.name))
            || self.asks.iter().any(|a| match a {
                Ask::Variant {
                    update: Some(u), ..
                }
                | Ask::File {
                    update: Some(u), ..
                } => u.name.eq_ignore_ascii_case(&m.name),
                _ => false,
            })
    }

    /// This mod is being moved to mods-removed.
    fn removing(&self, m: &Mod) -> bool {
        self.removing
            .iter()
            .any(|(n, _, _)| n.eq_ignore_ascii_case(&m.name))
    }

    /// Keep the scan fresh. The first scan, the one after an action on the
    /// page (`invalidate_scan`) and the one on coming back to the page run
    /// here, so the page never draws an empty or out-of-date list; the
    /// periodic rescan every `SCAN_TTL` runs on a thread, because walking
    /// every mod on the UI thread showed as a hitch once a second while
    /// scrolling. `pass` is the frame number, as in `forget_again`.
    fn refresh_scan(&mut self, dir: &std::path::Path, ctx: &egui::Context, pass: u64) {
        // Back from another page: a build, the game starting or a folder
        // changed in Explorer may have changed what the scan says.
        if pass > self.drawn + 1 && self.scan.is_some() {
            self.invalidate_scan();
        }
        if let Some((gen, slot)) = &self.rescan {
            let done = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(r) = done {
                let current = *gen == self.scan_gen;
                self.rescan = None;
                match r {
                    // Started before an action on the page: out of date.
                    _ if !current => {}
                    Ok((scan, deep)) => {
                        self.scan = Some(scan);
                        self.deep = Some(deep);
                    }
                    // Panicked (the crash hook saved a report): keep showing the
                    // last scan, and rescan only after the next action on the
                    // page or the next visit to it.
                    Err(_) => self.rescan_failed = true,
                }
            }
        }
        match &self.scan {
            None => {
                let (scan, deep) = compute_scan(dir, self.deep.take());
                self.scan = Some(scan);
                self.deep = Some(deep);
                self.rescan_failed = false;
            }
            Some(s)
                if s.at.elapsed() >= SCAN_TTL && self.rescan.is_none() && !self.rescan_failed =>
            {
                // Not `spawn`: that counts as work started (`STARTED`), which
                // would drop a pending Install again every second.
                let slot: Slot<(Scan, Deep)> = Arc::new(Mutex::new(None));
                let out = slot.clone();
                let (dir, deep, ctx) = (dir.to_path_buf(), self.deep.take(), ctx.clone());
                std::thread::spawn(move || {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        compute_scan(&dir, deep)
                    }))
                    .map_err(|_| "the scan panicked".to_string());
                    *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
                    ctx.request_repaint();
                });
                self.rescan = Some((self.scan_gen, slot));
            }
            _ => {}
        }
    }

    fn invalidate_scan(&mut self) {
        self.scan = None;
        self.deep = None;
        self.scan_gen += 1;
    }
}

/// One scan of the mods folder: the installed list, its conflicts, the code
/// mods' hook-site state and each mod's settings files. `deep` is the last
/// scan's per-folder part, reused while the mod folders are unchanged.
fn compute_scan(dir: &std::path::Path, deep: Option<Deep>) -> (Scan, Deep) {
    let installed = mods::list(dir);
    let conflicts = mods::conflicts(&installed);
    let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut key: Vec<_> = installed
        .iter()
        .map(|m| {
            (
                m.path.clone(),
                modified(&m.path),
                modified(&m.path.join("exefs")),
            )
        })
        .collect();
    key.sort();
    let deep = match deep {
        Some(d) if d.key == key => d,
        _ => {
            let code_clashes = mods::code_clashes(&installed);
            let settings = installed
                .iter()
                .map(|m| (m.path.clone(), mods::settings_of(&m.path)))
                .filter(|(_, files)| !files.is_empty())
                .collect();
            Deep {
                key,
                code_clashes,
                settings,
            }
        }
    };
    let (code_clashes, settings) = (deep.code_clashes.clone(), deep.settings.clone());
    let engine = crate::engine::root();
    let code = installed.iter().any(|m| m.has_code);
    let site_problem = code
        .then(|| {
            engine
                .as_deref()
                .and_then(|root| crate::sites::problem_for(root, &installed))
        })
        .flatten();
    let site_stale = code
        && engine
            .as_deref()
            .and_then(|root| crate::sites::stale_for(root, &installed))
            == Some(true);
    let game_build = engine.as_deref().and_then(|root| {
        crate::patches::main_build_id(&root.join("game").join("dump").join("exefs").join("main"))
    });
    let retranslation = crate::retranslation::findings(&installed, game_build.as_deref());
    let missing_code: Vec<(String, usize)> = installed
        .iter()
        .filter(|m| m.has_code)
        .filter_map(|m| {
            let root = engine.as_deref()?;
            let sites = crate::sites::missing_for(root, &m.path).len();
            (sites > 0).then(|| (m.name.clone(), sites))
        })
        .collect();
    let scan = Scan {
        at: std::time::Instant::now(),
        installed,
        conflicts,
        retranslation,
        code_clashes,
        site_problem,
        site_stale,
        missing_code,
        settings,
        running: crate::platform::game_running(),
    };
    (scan, deep)
}

/// The game build the compatibility question compares a patch against, read
/// from the player's own dump and reused for [`BUILD_ID_TTL`].
fn host_build(ui: &mut Ui) -> Option<String> {
    if let Some((at, value)) = &ui.build_id {
        if at.elapsed() < BUILD_ID_TTL {
            return value.clone();
        }
    }
    let value = crate::engine::root().and_then(|root| {
        crate::patches::main_build_id(&root.join("game").join("dump").join("exefs").join("main"))
    });
    ui.build_id = Some((std::time::Instant::now(), value.clone()));
    value
}

/// Trinity's answer for one folder. The question runs off the UI thread, is
/// asked once per folder, and is asked again when the folder changes.
fn compat_line(ui: &mut Ui, path: &Path, build: Option<&str>) -> CompatLine {
    let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let stale = ui
        .compat
        .get(path)
        .map(|e| e.stamp != stamp)
        .unwrap_or(true);
    if stale {
        let folder = path.to_path_buf();
        let build = build.map(str::to_string);
        let slot = spawn(move || crate::compat::analyze(&folder, build.as_deref()));
        ui.compat.insert(
            path.to_path_buf(),
            CompatEntry {
                stamp,
                slot,
                report: None,
            },
        );
    }
    let entry = ui
        .compat
        .get_mut(path)
        .expect("the entry was just inserted");
    if entry.report.is_none() {
        if let Some(done) = entry.slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
            entry.report = Some(done);
        }
    }
    match &entry.report {
        None => CompatLine::Pending,
        Some(Err(e)) => CompatLine::Failed(e.clone()),
        Some(Ok(report)) => CompatLine::Ready(Box::new(CompatReady {
            label: report.label().to_string(),
            state: report.state_label().to_string(),
            summary: report.summary.clone(),
            reasons: report
                .components
                .iter()
                .map(|c| c.reason.clone())
                .filter(|r| !r.is_empty())
                .collect(),
            unsupported: report.unsupported.clone(),
            runtime_dll: report
                .unshipped_runtime_dlls()
                .into_iter()
                .map(str::to_string)
                .collect(),
            dependencies: report.dependencies.clone(),
            capabilities: report.capabilities.clone(),
            selected: report.selected_artifact.clone(),
            host: if report.host_platform.is_empty() {
                String::new()
            } else {
                format!("{}/{}", report.host_platform, report.host_arch)
            },
            portability: report
                .components
                .iter()
                .filter(|c| !c.binary_format.is_empty())
                .map(|c| {
                    let mut line = match c.files.first() {
                        Some(f) => format!("{f}: "),
                        None => String::new(),
                    };
                    line.push_str(&format!("{} {} {}", c.binary_format, c.arch, c.portability));
                    if c.selected {
                        line.push_str(" (selected)");
                    }
                    let why = if c.portability_reason.is_empty() {
                        &c.reason
                    } else {
                        &c.portability_reason
                    };
                    if !why.is_empty() {
                        line.push_str(&format!(" — {why}"));
                    }
                    line
                })
                .collect(),
            binary_notes: report
                .binaries
                .iter()
                .filter(|b| !b.actions.is_empty() || !b.unsupported.is_empty())
                .map(|b| {
                    let mut line = format!("{}: ", b.file);
                    if !b.actions.is_empty() {
                        line.push_str(&format!("actions: {}", b.actions.join(", ")));
                    }
                    if !b.unsupported.is_empty() {
                        if !b.actions.is_empty() {
                            line.push_str("; ");
                        }
                        line.push_str(&format!("unsupported: {}", b.unsupported.join(", ")));
                    }
                    line
                })
                .collect(),
            source: report.source.label(),
        })),
    }
}

fn spawn<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Slot<T> {
    STARTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let slot: Slot<T> = Arc::new(Mutex::new(None));
    let s = slot.clone();
    std::thread::spawn(move || {
        // A panic still ends the job, so its mod's buttons do not wait forever.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| {
            Err("internal error; a crash report was saved, and the launcher keeps running".into())
        });
        *s.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
    });
    slot
}

/// The archive kinds the picker offers and the drop target accepts: the ones `tar.exe` unpacks, which is what
/// `mods::prepare` reads.
const MOD_ARCHIVES: [&str; 6] = ["zip", "7z", "rar", "tar", "gz", "tgz"];

/// What the file pickers offer: the archives above, plus the patch formats a
/// single file may be, so browsing accepts what a drop accepts.
const MOD_FILES: [&str; 9] = [
    "zip", "7z", "rar", "tar", "gz", "tgz", "ips", "ips32", "pchtxt",
];

/// Whether a path dropped on the page is something `mods::prepare` can look at: one of [`MOD_ARCHIVES`] (`.tar.gz`
/// ends in `.gz`), or a folder, which is a mod unzipped by hand.
/// The order the installed list is drawn in. The scan's own order is by folder name; a sort only chooses the
/// order of the rows drawn, never the mods themselves, so a toggle keeps addressing the row it was drawn for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Name,
    Newest,
    Oldest,
}

const SORTS: &[(&str, Sort)] = &[
    ("Name (A-Z)", Sort::Name),
    ("Newest first", Sort::Newest),
    ("Oldest first", Sort::Oldest),
];

/// The kind filter's choices. `kind_group` maps the scan's seven kinds onto these five, because a player thinks
/// in "code mods" and "content", not in "RomFS + code" and "metadata only".
const INSTALLED_KINDS: &[&str] = &["All", "Code", "RomFS", "Patches", "Other"];

/// The group a row answers to in the kind filter: a combined mod is code, and the runtime component, an emptied
/// folder and a metadata-only folder are all "Other".
fn kind_group(k: mods::Kind) -> &'static str {
    match k {
        mods::Kind::Code | mods::Kind::Combined => "Code",
        mods::Kind::RomFs => "RomFS",
        mods::Kind::Patch => "Patches",
        _ => "Other",
    }
}

/// Whether a row answers the search: its title, folder, author, version, kind or API, case-insensitively. A blank
/// search matches every row, so an untouched box filters nothing.
fn matches(m: &Mod, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    [
        m.info.title.as_str(),
        m.name.as_str(),
        m.info.author.as_str(),
        m.info.version.as_str(),
        kind_group(m.kind),
        m.api.label(),
    ]
    .iter()
    .any(|field| field.to_lowercase().contains(&q))
}

/// The rows to draw, in the chosen order. Ties fall back to the title so two mods installed in the same second
/// keep a stable order instead of swapping between passes.
fn visible<'a>(list: &'a [Mod], query: &str, kind: &str, sort: Sort) -> Vec<&'a Mod> {
    let mut out: Vec<&Mod> = list
        .iter()
        .filter(|m| (kind == "All" || kind_group(m.kind) == kind) && matches(m, query))
        .collect();
    let by_title = |a: &Mod, b: &Mod| {
        a.info
            .title
            .to_lowercase()
            .cmp(&b.info.title.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    };
    match sort {
        Sort::Name => out.sort_by(|a, b| by_title(a, b)),
        Sort::Newest => out.sort_by(|a, b| {
            b.installed_at
                .cmp(&a.installed_at)
                .then_with(|| by_title(a, b))
        }),
        Sort::Oldest => out.sort_by(|a, b| {
            a.installed_at
                .cmp(&b.installed_at)
                .then_with(|| by_title(a, b))
        }),
    }
    out
}

/// A small picker for the list controls; the Graphics page's combo takes a translated label, these are launcher
/// nouns with no translation entry.
fn pick(ui: &mut egui::Ui, id: &str, value: &mut String, options: &[&str]) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(value.clone())
        .width(130.0)
        .show_ui(ui, |ui| {
            for o in options {
                ui.selectable_value(value, o.to_string(), *o);
            }
        });
}

fn installable(path: &std::path::Path) -> bool {
    if path.is_dir() {
        return true;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    MOD_ARCHIVES
        .iter()
        .any(|e| name.ends_with(&format!(".{e}")))
        || crate::modclass::PATCH_EXTENSIONS.contains(&ext)
}

/// The files dropped on the launcher this frame. egui reports a drop once, for
/// the window; the page reads it where its target is drawn.
fn dropped_paths(ctx: &egui::Context) -> Vec<PathBuf> {
    ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    })
}

/// Look at an archive or folder the user picked or dropped, off the UI thread, and install it: one choice installs
/// straight away, several open the variant dialog (`Step::Choose`). This is the one place an archive from this PC is
/// installed, so a pick, a folder pick and a drop behave the same, and their build-state handling is `mods::finish`'s.
pub(crate) fn install_from_path(app: &mut App, path: PathBuf) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    // Unpacking, reading the folder and listing its structure all walk files: off the UI thread. The package is
    // always reviewed before it is copied in (`Ask::Variant`), so a dropped archive is never installed sight unseen.
    let slot = spawn(move || {
        let p = mods::prepare(&path, mods::Info::default())?;
        Ok(Step::Choose(Box::new(p)))
    });
    app.mods_ui.jobs.push(Job {
        name,
        gb: None,
        update: None,
        file: None,
        slot,
        then: Vec::new(),
    });
}

/// A file whose being installed asks for a build: hook sites, or ExeFS patches.
fn is_hook_file(path: &str) -> bool {
    let l = path.to_lowercase();
    l.ends_with(".sites") || l.ends_with(".ips") || l.ends_with(".ips32") || l.ends_with(".pchtxt")
}

/// The install review's warning for a code mod whose DLL imports the runtime
/// DLL this build does not ship. It sits directly under the Trinity line so
/// the reason is in view even when the package lists many unsupported files.
fn runtime_block_note(runtime_dll: &[String]) -> Option<String> {
    if runtime_dll.is_empty() {
        return None;
    }
    let verb = if runtime_dll.len() == 1 {
        "imports"
    } else {
        "import"
    };
    Some(format!(
        "cannot load: {} {verb} {}, which this build does not ship (the runtime is inside weavecore.exe): building the game will not make the mod work",
        runtime_dll.join(", "),
        crate::compat::UNSHIPPED_RUNTIME_DLL
    ))
}

/// The install review's line for a choice that adds hook sites or patches. A
/// code mod whose DLL imports the runtime DLL this build does not ship cannot
/// run, so the review must not tell the player that a build will help it.
fn hook_review_note(has_hooks: bool, runtime_dll: &[String]) -> Option<String> {
    if !has_hooks {
        return None;
    }
    if runtime_dll.is_empty() {
        return Some(
            "adds hook sites or patches: the game needs building again after the install".into(),
        );
    }
    Some(
        "adds hook sites or patches, but its code cannot load: building the game will not make the mod work"
            .into(),
    )
}

fn take<T>(slot: &Option<Slot<T>>) -> Option<Result<T, String>> {
    slot.as_ref().and_then(|s| s.lock().unwrap().take())
}

fn trinity_info() -> GbMod {
    GbMod {
        id: 0,
        kind: "Runtime".into(),
        name: "Trinity Core".into(),
        author: "XiØN".into(),
        author_url: "https://github.com/XiONDiGiTaL".into(),
        version: String::new(),
        description: "A unified code-mod plugin for EmblemWeave, fefw-recomp, and ObeliskChamber."
            .into(),
        thumbnail: String::new(),
        images: Vec::new(),
        likes: 0,
        url: "https://github.com/XiONDiGiTaL/Trinity".into(),
        ..GbMod::default()
    }
}

fn ensure_info(app: &mut App, id: u64) {
    if app
        .mods_ui
        .info_loading
        .iter()
        .any(|(loading, _)| *loading == id)
    {
        return;
    }
    let fresh = mods::cached_info(id, false);
    let cached = fresh.clone().or_else(|| mods::cached_info(id, true));
    if let Some(cached) = cached {
        ensure_thumb(app, &cached);
        app.mods_ui.info.entry(id).or_insert(cached);
    }
    if fresh.is_some()
        || app.mods_ui.info_attempted.contains(&id)
        || app.mods_ui.info_failed.contains_key(&id)
    {
        return;
    }
    if app.mods_ui.info_loading.len() >= INFO_LOADS_AT_ONCE {
        // Every slot is busy. The id is not marked as attempted, so the row
        // asks again on a later frame, once a read has ended.
        return;
    }
    app.mods_ui.info_attempted.insert(id);
    app.mods_ui
        .info_loading
        .push((id, spawn(move || mods::gb_info(id))));
}

fn ensure_thumb(app: &mut App, m: &GbMod) {
    if m.thumbnail.is_empty()
        || app.mods_ui.thumbs.contains_key(&m.id)
        || app.mods_ui.textures.contains_key(&m.id)
    {
        return;
    }
    let url = m.thumbnail.clone();
    app.mods_ui
        .thumbs
        .insert(m.id, spawn(move || mods::fetch_image(&url)));
}

fn poll_info(app: &mut App) {
    let mut ready = Vec::new();
    app.mods_ui.info_loading.retain(|(id, slot)| {
        match slot.lock().ok().and_then(|mut slot| slot.take()) {
            Some(result) => {
                ready.push((*id, result));
                false
            }
            None => true,
        }
    });
    for (id, result) in ready {
        match result {
            Ok(m) => {
                mods::remember_info(&m);
                ensure_thumb(app, &m);
                app.mods_ui.info.insert(id, m);
                app.mods_ui.fallback.remove(&id);
                app.mods_ui.info_failed.remove(&id);
            }
            Err(e) => {
                app.mods_ui.info_failed.insert(id, e);
                // A stale card is more useful than nothing when the network is
                // down; a later visit retries because no fresh entry exists.
                if let Some(stale) = mods::cached_info(id, true) {
                    ensure_thumb(app, &stale);
                    app.mods_ui.info.insert(id, stale);
                }
            }
        }
    }
}

fn poll_thumbs(app: &mut App, ctx: &egui::Context) {
    let mut ready = Vec::new();
    app.mods_ui.thumbs.retain(
        |id, slot| match slot.lock().ok().and_then(|mut slot| slot.take()) {
            Some(result) => {
                ready.push((*id, result));
                false
            }
            None => true,
        },
    );
    for (id, result) in ready {
        let Ok(bytes) = result else { continue };
        let Ok(decoded) = image::load_from_memory(&bytes) else {
            continue;
        };
        let decoded = decoded.to_rgba8();
        let size = [decoded.width() as usize, decoded.height() as usize];
        // The engine's Mods tab draws the same preview (raw RGBA, see `mods::remember_thumb`).
        mods::remember_thumb(id, decoded.width(), decoded.height(), decoded.as_raw());
        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, decoded.as_raw());
        let texture = ctx.load_texture(
            format!("mod-preview-{id}"),
            pixels,
            egui::TextureOptions::LINEAR,
        );
        app.mods_ui.textures.insert(id, texture);
    }
}

fn card_for(app: &App, id: u64) -> Option<(GbMod, bool)> {
    if id == 0 {
        return Some((trinity_info(), true));
    }
    app.mods_ui
        .info
        .get(&id)
        .or_else(|| app.mods_ui.fallback.get(&id))
        .cloned()
        .map(|m| (m, false))
}

/// A listing row as the panel can show it before its page is read: the feed
/// carries no summary or preview image, so the panel opens on the title,
/// author, version, kind and page link, and the read fills in the rest.
fn card_seed(m: &GbMod) -> GbMod {
    let mut seed = m.clone();
    if seed.url.is_empty() && seed.id != 0 {
        seed.url = format!("https://gamebanana.com/mods/{}", seed.id);
    }
    seed
}

/// The same for an installed mod, from what the install recorded: the name,
/// author and version on its row, and the page its mod id names.
fn installed_seed(m: &Mod, id: u64) -> GbMod {
    GbMod {
        id,
        kind: "Mod".into(),
        name: m.info.title.clone(),
        author: m.info.author.clone(),
        version: m.info.version.clone(),
        url: format!("https://gamebanana.com/mods/{id}"),
        ..GbMod::default()
    }
}

/// Point the shared preview panel at `id`, anchored on the row's title. The
/// card keeps its start time, measured height and own rectangle while the same
/// row holds it, so it neither flickers nor re-clamps as it redraws.
fn aim_card(
    app: &mut App,
    id: u64,
    anchor: egui::Rect,
    title: egui::Id,
    seed: Option<GbMod>,
    beside: Option<Beside>,
) {
    let now = std::time::Instant::now();
    let (since, area, height) = app
        .mods_ui
        .hover
        .as_ref()
        .filter(|card| card.id == id)
        .map(|card| (card.since, card.area, card.height))
        .unwrap_or((now, None, 0.0));
    if let Some(seed) = seed {
        app.mods_ui.fallback.entry(id).or_insert(seed);
    }
    app.mods_ui.hover = Some(HoverCard {
        id,
        anchor,
        since,
        seen: now,
        area,
        height,
        title,
        beside,
    });
}

/// A mod's title, focusable so its information card can be opened from the
/// keyboard. It wraps instead of running past the row: a long name used to be
/// clipped at the window's edge.
fn title_label(ui: &mut egui::Ui, text: RichText) -> egui::Response {
    ui.add(egui::Label::new(text).sense(egui::Sense::click()).wrap())
}

/// The card's copy of a page description: a long one ends with an ellipsis at a
/// word boundary rather than inside a word, so the cut reads as a cut.
fn summary(text: &str) -> String {
    const LIMIT: usize = 420;
    if text.chars().count() <= LIMIT {
        return text.to_string();
    }
    // The longest word worth backing out of: a space further back than this
    // begins a run, not a word this cut landed inside.
    const WORD: usize = 60;
    let mut head: String = text.chars().take(LIMIT - 1).collect();
    // A cut through a word (“…react positively)he…”) is not a shorter sentence:
    // back up to the space before it. Text with no spaces keeps the plain cut,
    // and so does one unbroken run whose only space sits far behind the cut (a
    // bare URL): backing up to it would leave just “…” instead of a summary.
    if text
        .chars()
        .nth(LIMIT - 1)
        .is_some_and(|c| !c.is_whitespace())
    {
        if let Some(at) = head.rfind(char::is_whitespace) {
            if head[at..].chars().count() <= WORD {
                head.truncate(at);
            }
        }
    }
    // The space that ended the sentence goes with the cut, and a word kept whole
    // should not carry the punctuation that followed it into the ellipsis.
    let head = head
        .trim_end()
        .trim_end_matches(|c: char| ",;:-—()".contains(c))
        .trim_end();
    format!("{head}…")
}

/// A card's version line: `Version 1.1`, but `v1.3` as the author wrote it rather
/// than `Version v1.3`. Half the pages carry their own v.
fn version_line(version: &str) -> String {
    let v = version.trim();
    let own_v = v.len() > 1
        && matches!(v.as_bytes()[0], b'v' | b'V')
        && v[1..].starts_with(|c: char| c.is_ascii_digit());
    if own_v {
        v.to_string()
    } else {
        format!("Version {v}")
    }
}

/// The card is interactive: `Order::Tooltip` areas get empty egui responses,
/// so clicks never reach the hyperlinks inside them. The foreground layer
/// draws above the page and still delivers clicks to its links.
fn info_card_order() -> egui::Order {
    egui::Order::Foreground
}

fn draw_hover_card(app: &mut App, ctx: &egui::Context, p: &theme::Palette) {
    let Some(mut hover) = app.mods_ui.hover.take() else {
        return;
    };
    let now = std::time::Instant::now();
    if hover.held(ctx, ctx.pointer_hover_pos()) {
        hover.seen = now;
    } else {
        // Nothing else redraws an idle window: wake once the grace is over so
        // a card the keyboard left closes even if no input follows.
        ctx.request_repaint_after(GRACE.saturating_sub(now.duration_since(hover.seen)));
    }
    if hover.expired(now) {
        return;
    }
    if !hover.ready(now) {
        ctx.request_repaint_after(std::time::Duration::from_millis(60));
        app.mods_ui.hover = Some(hover);
        return;
    }
    // The card has stayed up: read the page behind it once, so the summary and
    // preview arrive while it is open. Until then, and if the read fails, the
    // panel keeps the fields the row brought with it.
    if hover.id != 0
        && !app.mods_ui.info.contains_key(&hover.id)
        && !app.mods_ui.info_attempted.contains(&hover.id)
        && !app.mods_ui.info_failed.contains_key(&hover.id)
        && !app
            .mods_ui
            .info_loading
            .iter()
            .any(|(loading, _)| *loading == hover.id)
    {
        ensure_info(app, hover.id);
    }
    let Some((m, trinity)) = card_for(app, hover.id) else {
        return;
    };
    let screen = ctx.content_rect();
    // A listing card lines up with its row, not merely with the title's own
    // label: the row's controls can be taller than its text.
    let row_top = hover.beside.map(|b| b.top).unwrap_or(hover.anchor.top());
    let mut pos = egui::pos2(
        hover
            .beside
            .map(|b| b.x)
            .unwrap_or(hover.anchor.right() + 10.0),
        row_top,
    );
    if pos.x + 330.0 > screen.right() - 8.0 {
        if hover.beside.is_some() {
            // A listing row's title starts at the page column's left edge,
            // so there is never room to open its card on the other side of
            // the title: the column is narrower than the card and the row's
            // controls together. Slide the card left just enough to fit
            // instead, so it keeps sitting beside the row it belongs to. It
            // used to drop to the column's left edge, hundreds of points
            // from the row's controls and over the names of the rows above.
            pos.x = (screen.right() - 8.0 - 330.0).max(screen.left() + 8.0);
        } else {
            // No room beside the title: put the card under it rather than
            // over it (a long title at a narrow window).
            pos.x = hover
                .anchor
                .left()
                .min(screen.right() - 338.0)
                .max(screen.left() + 8.0);
            pos.y = hover.anchor.bottom() + 8.0;
            if hover.height > 0.0 && pos.y + hover.height > screen.bottom() - 8.0 {
                let above = hover.anchor.top() - 8.0 - hover.height;
                if above >= screen.top() + 8.0 {
                    pos.y = above;
                }
            }
        }
    }
    // Lift the card by as much of its own measured height as hangs below the
    // window. A fixed allowance cut a tall card (a long description, the
    // Trinity logo) off at the bottom of a 720-high window.
    if hover.height > 0.0 {
        let lift = ((pos.y + hover.height) - (screen.bottom() - 8.0)).max(0.0);
        pos.y = (pos.y - lift).max(screen.top() + 8.0);
        // A listing card belongs to its row but not to the note under the list.
        // It used to be lifted over the row it describes to clear that note,
        // which buried the row at narrow widths. Open it upward from the row
        // instead, so the row stays readable and the note stays whole.
        if let Some(beside) = hover.beside {
            let bottom = beside.rows.bottom() - 6.0;
            if row_top + hover.height > bottom {
                let above = row_top - 8.0 - hover.height;
                pos.y = if above >= screen.top() + 8.0 {
                    above
                } else {
                    (bottom - hover.height).max(screen.top() + 8.0)
                };
            }
        }
    }
    let texture = app.mods_ui.textures.get(&hover.id).cloned();
    let trinity_logo = if trinity {
        crate::pages::trinity::logo_texture(ctx)
    } else {
        None
    };
    let frame = egui::Frame::new()
        .fill(p.surface)
        .stroke(egui::Stroke::new(1.0_f32, p.line_strong))
        .corner_radius(theme::CARD)
        .inner_margin(egui::Margin::same(12))
        .shadow(egui::epaint::Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 0,
            color: egui::Color32::from_black_alpha(170),
        });
    let shown = egui::Area::new(egui::Id::new(("mod-info-card", hover.id)))
        .fixed_pos(pos)
        .order(info_card_order())
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(306.0);
                if trinity {
                    if let Some(logo) = &trinity_logo {
                        let width = 180.0_f32.min(ui.available_width());
                        let height = width * logo.size()[1] as f32 / logo.size()[0].max(1) as f32;
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
                        ui.painter().image(
                            logo.id(),
                            rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }
                } else if let Some(texture) = &texture {
                    let iw = texture.size()[0].max(1) as f32;
                    let ih = texture.size()[1].max(1) as f32;
                    let height = (306.0 * ih / iw).min(172.0);
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(306.0, height), egui::Sense::hover());
                    ui.painter().image(
                        texture.id(),
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(&m.name)
                        .font(theme::semibold(14.5))
                        .color(p.ink),
                );
                if !m.author.is_empty() {
                    if m.author_url.starts_with("https://") {
                        ui.hyperlink_to(format!("by {}", m.author), &m.author_url);
                    } else {
                        ui.label(
                            RichText::new(format!("by {}", m.author))
                                .size(12.0)
                                .color(p.muted),
                        );
                    }
                }
                if !m.version.is_empty() {
                    ui.label(
                        RichText::new(version_line(&m.version))
                            .size(11.5)
                            .color(p.muted),
                    );
                }
                let mut bits = Vec::new();
                if !m.kind.is_empty() && m.kind != "Mod" {
                    bits.push(m.kind.clone());
                }
                if m.likes > 0 {
                    bits.push(format!("♥ {}", m.likes));
                }
                if !bits.is_empty() {
                    ui.label(RichText::new(bits.join(" · ")).size(11.5).color(p.muted));
                }
                if !m.description.is_empty() {
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new(summary(&m.description))
                            .size(12.0)
                            .color(p.body),
                    );
                }
                if !trinity && m.url.starts_with("https://") {
                    ui.add_space(4.0);
                    ui.hyperlink_to("View on GameBanana", &m.url);
                }
                if trinity {
                    ui.add_space(4.0);
                    ui.hyperlink_to("Trinity on GitHub", &m.url);
                }
            });
        });
    hover.area = Some(shown.response.rect);
    hover.height = shown.response.rect.height();
    if app.capture_enter && !app.capture_entered {
        app.capture_entered = true;
        app.capture_pointer = Some(shown.response.rect.center());
    }
    if shown.response.hovered() {
        hover.seen = now;
    }
    app.mods_ui.hover = Some(hover);
}

fn installed_message(what: &str, r: Result<Installed, String>) -> (String, Tone) {
    match r {
        Ok(i) if i.mods.is_empty() => (
            format!("{what} only patches the game's code (exefs), which cannot apply to a recompiled game. Nothing was installed."),
            Tone::Warn,
        ),
        Ok(Installed { replaced: Some((old, kept)), ref mods, needs_build, ref merged, ref new_beside, ref dropped, .. }) => {
            let i = Installed { mods: mods.clone(), exefs_only: false, patch_only: false, needs_build, parts: false, replaced: None, merged: Vec::new(), new_beside: Vec::new(), dropped: Vec::new(), off_for: None, off_reason: None };
            let mut kept = if kept == 0 { String::new() } else { format!(" Your settings were kept ({kept} file{}).", if kept == 1 { "" } else { "s" }) };
            for (file, added) in merged {
                kept.push_str(&format!(
                    " {file}: {} new entr{} added ({}).",
                    added.len(),
                    if added.len() == 1 { "y" } else { "ies" },
                    added.join(", ")
                ));
            }
            for file in new_beside {
                let name = file.rsplit('/').next().unwrap_or(file);
                kept.push_str(&format!(" {file}: the new version's default is beside it as {name}.new."));
            }
            if !dropped.is_empty() {
                kept.push_str(&format!(
                    " {} no longer ships {}; your cop{} kept in the mod folder.",
                    mods.join(", "),
                    dropped.join(", "),
                    if dropped.len() == 1 { "y was" } else { "ies were" }
                ));
            }
            let build = if i.needs_build { " It brings hook sites: press Build the game before playing." } else { "" };
            (
                format!("Updated {}.{kept}{build} The old copy is in {}.", i.mods.join(", "), old.display()),
                if i.needs_build { Tone::Warn } else { Tone::Ok },
            )
        }
        Ok(Installed { off_reason: Some(reason), ref mods, .. }) => (
            format!(
                "Installed {} switched off: {reason}.",
                mods.join(", ")
            ),
            Tone::Warn,
        ),
        Ok(Installed { off_for: Some(on), ref mods, needs_build, .. }) => {
            let build = if needs_build { " It adds hook sites to the game's code: press Build the game before playing it." } else { "" };
            (
                format!("Installed {} switched off: {on} is already on, and two copies switched on would both load.{build}", mods.join(", ")),
                Tone::Warn,
            )
        }
        Ok(i) if i.needs_build => (
            format!("Installed {}. It adds hook sites to the game's code: press Build the game before playing, or its code mod cannot work.", i.mods.join(", ")),
            Tone::Warn,
        ),
        Ok(i) if i.mods.len() > 1 && i.parts => (format!("Installed {what} as {} parts, all switched on: {}", i.mods.len(), i.mods.join(", ")), Tone::Ok),
        Ok(i) if i.mods.len() > 1 => (format!("Installed {what} as {} variants; only {} is switched on: {}", i.mods.len(), i.mods[0], i.mods.join(", ")), Tone::Ok),
        Ok(i) => (format!("Installed {}", i.mods.join(", ")), Tone::Ok),
        Err(e) => (format!("Could not install {what}: {e}"), Tone::Bad),
    }
}

/// The shared files the page lists one by one. A file two translation
/// variants both replace is not one of them: the warning and its switch answer
/// it once, for all of them.
fn listed_conflicts<'a>(
    shared: &'a [mods::Conflict],
    variants: &[(String, String)],
) -> Vec<&'a mods::Conflict> {
    shared
        .iter()
        .filter(|c| !crate::retranslation::variant_shared(c, variants))
        .collect()
}

/// Composes the shared files again when the set or a mod's copy of one
/// changes, and takes the results as they arrive. One run per file, off the UI
/// thread: the tool reads the whole baseline and every mod's version of it, and
/// a table can be megabytes.
fn weave_shared(
    app: &mut App,
    shared: &[mods::Conflict],
    installed: &[Mod],
    variants: &[(String, String)],
) {
    let romfs = crate::pages::saves::romfs_dir(app);
    let key = weave_key(shared, installed, romfs.as_deref(), variants);
    if app.mods_ui.weave_key.as_deref() != Some(key.as_str()) {
        app.mods_ui.weave_key = Some(key);
        app.mods_ui.woven.clear();
        app.mods_ui.weaving.clear();
        for c in shared {
            // Two variants of one translation ship the same hundreds of files
            // with different text: no composition can merge them, so one run
            // per file would only say what the warning above already says.
            if crate::retranslation::variant_shared(c, variants) {
                app.mods_ui.woven.insert(
                    c.file.clone(),
                    crate::modweave::Outcome::Unavailable(
                        "both copies are variants of one translation and replace this file with different text; switch one off"
                            .to_string(),
                    ),
                );
                continue;
            }
            match romfs
                .as_deref()
                .and_then(|romfs| start_weave(c, installed, romfs))
            {
                Some(run) => app.mods_ui.weaving.push(run),
                // A file nothing can be composed from is answered now, with the
                // reason, instead of leaving the page saying it is composing.
                None => {
                    let why = match &romfs {
                        None => "the game's own copy could not be found: point the launcher at the game data on the Game data page".to_string(),
                        Some(_) => format!("a switched-on mod's copy of {} could not be found", c.file),
                    };
                    app.mods_ui
                        .woven
                        .insert(c.file.clone(), crate::modweave::Outcome::Unavailable(why));
                }
            }
        }
    }
    let mut done = Vec::new();
    app.mods_ui.weaving.retain(
        |(file, slot)| match slot.lock().ok().and_then(|mut s| s.take()) {
            Some(Ok(outcome)) => {
                done.push((file.clone(), outcome));
                false
            }
            Some(Err(why)) => {
                done.push((file.clone(), crate::modweave::Outcome::Unavailable(why)));
                false
            }
            None => true,
        },
    );
    for (file, outcome) in done {
        app.mods_ui.woven.insert(file, outcome);
    }
}

/// One file's composition: the game's own copy as the baseline, and every
/// switched-on mod's copy of it. A copy that cannot be found leaves the file to
/// the old warning: composing a subset would answer a different question.
fn start_weave(
    c: &mods::Conflict,
    installed: &[Mod],
    romfs: &Path,
) -> Option<(String, Slot<crate::modweave::Outcome>)> {
    let base = crate::modweave::resolve_ci(romfs, &c.file)?;
    let mut inputs = Vec::new();
    for name in &c.mods {
        let root = installed
            .iter()
            .find(|m| m.info.title == *name)
            .and_then(mods::romfs_root)?;
        let file = crate::modweave::resolve_ci(&root, &c.file)?;
        inputs.push((name.clone(), file));
    }
    let cache = crate::modweave::cache_dir();
    let asset = c.file.clone();
    let slot = spawn(move || {
        Ok(crate::modweave::compose(
            &base,
            &asset,
            &inputs,
            cache.as_deref(),
        ))
    });
    Some((c.file.clone(), slot))
}

/// The set the compositions belong to: each shared file with the baseline's and
/// every mod's copy of it as size and modification time. The same bytes compose
/// to the same answer, so the page only runs when this changes.
fn weave_key(
    shared: &[mods::Conflict],
    installed: &[Mod],
    romfs: Option<&Path>,
    variants: &[(String, String)],
) -> String {
    let mut key = String::new();
    for c in shared {
        key.push_str(&c.file);
        key.push('|');
        // A file two translation variants both replace is never composed: its
        // entry is fixed, so looking up three paths for it every frame to notice
        // an edit would only make the page slow. With 521 of them that lookup
        // alone took over a second a frame.
        if crate::retranslation::variant_shared(c, variants) {
            key.push_str("variants\n");
            continue;
        }
        if let Some(base) = romfs.and_then(|r| crate::modweave::resolve_ci(r, &c.file)) {
            key.push_str(&stamp(&base));
        }
        for name in &c.mods {
            let file = installed
                .iter()
                .find(|m| m.info.title == *name)
                .and_then(mods::romfs_root)
                .and_then(|root| crate::modweave::resolve_ci(&root, &c.file));
            key.push('|');
            key.push_str(name);
            key.push('=');
            key.push_str(
                &file
                    .as_deref()
                    .map(stamp)
                    .unwrap_or_else(|| "missing".to_string()),
            );
        }
        key.push('\n');
    }
    key
}

/// A file's size and modification time: what changes when a mod is reinstalled
/// or edited in place.
fn stamp(path: &Path) -> String {
    match std::fs::metadata(path) {
        Ok(m) => format!(
            "{}-{}",
            m.len(),
            m.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0)
        ),
        Err(_) => "missing".to_string(),
    }
}

/// A file inside a mod, from its `/`-separated path into the mod folder.
fn mod_file(m: &Mod, rel: &str) -> PathBuf {
    rel.split('/').fold(m.path.clone(), |p, part| p.join(part))
}

/// How often the Mods page looks for a newer engine report.
const RUNTIME_TTL: std::time::Duration = std::time::Duration::from_secs(2);

/// Refresh the last-run report before installed rows draw, so a fresh page
/// shows each mod's last-run status on its first frame instead of waiting for
/// the Runtime section at the bottom to run.
fn refresh_runtime(app: &mut App) {
    if app
        .mods_ui
        .runtime_read
        .map_or(true, |at| at.elapsed() >= RUNTIME_TTL)
    {
        app.mods_ui.runtime = crate::runtime_report::latest();
        app.mods_ui.runtime_read = Some(std::time::Instant::now());
    }
}

/// The engine's per-mod status from the last run (the runtime's mods report,
/// written beside its log): whether each code mod loaded, ran `nxmod_init`,
/// hooked anything, added a panel, and lacks hook sites in this build.
fn runtime_section(app: &mut App, ui: &mut egui::Ui, p: &theme::Palette) {
    use crate::runtime_report::State;
    refresh_runtime(app);
    let Some((path, report)) = &app.mods_ui.runtime else {
        ui.label(
            RichText::new("No runtime report yet. Start the game once: the engine writes one beside its log, and it shows here what each code mod did.")
                .size(12.5)
                .color(p.muted),
        );
        return;
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("the last run");
    widgets::status_line(
        ui,
        p,
        Tone::Neutral,
        "Last run",
        &format!(
            "{name}{}",
            if report.phase == "loaded" {
                ": nxmod_init had not run yet"
            } else {
                ""
            }
        ),
    );
    widgets::status_line(
        ui,
        p,
        Tone::Neutral,
        "Runtime capabilities",
        &report.capabilities_line(),
    );
    widgets::status_line(
        ui,
        p,
        if report.game_build.is_empty() {
            Tone::Warn
        } else {
            Tone::Neutral
        },
        "Game build",
        &report.game_identity_line(),
    );
    if let Some(other) = report.platform_mismatch() {
        widgets::status_line(
            ui,
            p,
            Tone::Warn,
            "Report from another platform",
            &format!(
                "This report was written on {other}; this launcher runs on {}. Load, init and notice results may differ here.",
                std::env::consts::OS
            ),
        );
    }
    let code_mods = crate::engine::code_mod_paths();
    if !report.dll_mods {
        let detail = if app.config.mod_safe_mode {
            format!("Mod safe mode is on: the runtime loaded no code mod ({code_mods}), including Trinity Core.")
        } else {
            format!("Mod safe mode or [fs] dll_mods = false stopped every code mod ({code_mods}) in that run.")
        };
        widgets::status_line(ui, p, Tone::Warn, "Code mods were off in that run", &detail);
    } else if report.mods.is_empty() {
        ui.label(
            RichText::new(format!(
                "No code mods ({code_mods}) were loaded in that run."
            ))
            .size(12.5)
            .color(p.muted),
        );
    }
    if !report.discovered.is_empty() {
        let stages = report
            .discovered_stage_counts()
            .map(|(validated, eligible, rejected)| {
                format!(
                    " {validated} validated, {eligible} eligible to load, {rejected} rejected by compatibility enforcement."
                )
            })
            .unwrap_or_default();
        widgets::status_line(
            ui,
            p,
            Tone::Neutral,
            "Discovered in that run",
            &format!(
                "{} mod folder(s): {} enabled, {} disabled. A disabled folder is discovered but not offered to the code loader or the RomFS overlays.{stages}",
                report.discovered.len(),
                report.discovered_enabled(),
                report.discovered_disabled()
            ),
        );
    }
    for m in &report.mods {
        let (tone, status) = match m.state() {
            State::Operational => (Tone::Ok, "loaded, initialized and operational".to_string()),
            State::Initialized => (
                Tone::Warn,
                "loaded and initialized, but not operational: no runnable hooks, panels, file edits or frame callbacks were reported (the mod may still patch code in ways the report cannot see)".to_string(),
            ),
            State::Loaded => (Tone::Warn, "loaded, not initialized: nxmod_init has not run".to_string()),
            State::Declined { ref reason, .. } => (
                Tone::Bad,
                format!("loaded, but initialization was declined: {reason}"),
            ),
            State::DeclinedAtLoad { ref reason, .. } => (Tone::Bad, format!("declined at load: {reason}")),
            State::Failed(ref why) => {
                if why.contains("Windows DLL") && cfg!(not(windows)) {
                    (Tone::Bad, format!("unsupported on this platform: {why}"))
                } else {
                    (Tone::Bad, format!("failed to load: {why}"))
                }
            }
            State::Rejected { ref reasons } => (
                Tone::Bad,
                if reasons.is_empty() {
                    "rejected by compatibility check: not applied".to_string()
                } else {
                    format!(
                        "rejected by compatibility check: not applied ({})",
                        reasons.join("; ")
                    )
                },
            ),
            State::Unknown(ref s) => (Tone::Warn, format!("unrecognized runtime status: {s}")),
        };
        let hooks = m.hooks.total();
        let live = m.live_hooks();
        let mut detail = format!(
            "{status} · {live} runnable hook{} of {hooks} registered ({} inline, {} midhook, {} entryhook)",
            if live == 1 { "" } else { "s" },
            m.hooks.inline,
            m.hooks.midhook,
            m.hooks.entryhook
        );
        if m.hooks_missing > 0 {
            detail += &format!(
                " · {} registration(s) have no site in this build",
                m.hooks_missing
            );
        }
        if m.panels > 0 {
            detail += &format!(
                " · {} panel{}",
                m.panels,
                if m.panels == 1 { "" } else { "s" }
            );
        }
        if m.edits > 0 {
            detail += &format!(
                " · {} registered file edit{}",
                m.edits,
                if m.edits == 1 { "" } else { "s" }
            );
        }
        if m.frames > 0 {
            detail += &format!(
                " · {} frame callback{}",
                m.frames,
                if m.frames == 1 { "" } else { "s" }
            );
        }
        if !m.id.is_empty() || !m.version.is_empty() {
            detail += &format!(
                " · {}{}",
                m.id,
                if m.version.is_empty() {
                    String::new()
                } else {
                    format!(" v{}", m.version)
                }
            );
        }
        if m.order > 0 {
            detail += &format!(" · load order {}", m.order);
        }
        widgets::status_line(ui, p, tone, &m.folder, &detail);
        if m.callback_errors > 0 {
            widgets::status_line(
                ui,
                p,
                Tone::Warn,
                "Callback errors caught",
                &format!(
                    "{} callback exception(s) were caught for this mod and isolated; repeated failures disable the callback.",
                    m.callback_errors
                ),
            );
        }
        if !m.manifest_error.is_empty() {
            widgets::status_line(ui, p, Tone::Warn, "Manifest problem", &m.manifest_error);
        }
        for e in &m.compatibility_errors {
            widgets::status_line(ui, p, Tone::Bad, "Compatibility", e);
        }
        for w in &m.compatibility_warnings {
            widgets::status_line(ui, p, Tone::Warn, "Compatibility note", w);
        }
        if m.missing_sites > 0 {
            widgets::status_line(
                ui,
                p,
                Tone::Warn,
                "Hook sites missing",
                &format!(
                    "{} of this mod's hook sites are not in this build: rebuild the game so its hooks are lifted in.",
                    m.missing_sites
                ),
            );
        }
        if m.hooks_missing > 0 {
            widgets::status_line(
                ui,
                p,
                Tone::Warn,
                "Hook registrations without a site",
                &format!(
                    "{} hook registration(s) of this mod point at a site this build was not lifted with: they never run. Rebuild the game to lift them in.",
                    m.hooks_missing
                ),
            );
        }
    }
    if report.sites_known {
        ui.label(
            RichText::new(format!(
                "This build was lifted with {} hook sites.",
                report.sites
            ))
            .size(12.0)
            .color(p.muted),
        );
    } else {
        ui.label(
            RichText::new(format!(
                "This build has no site list beside {}: hook sites were not checked.",
                crate::engine::engine_exe_name()
            ))
            .size(12.0)
            .color(p.muted),
        );
    }
}

/// The Settings button of a mod with settings files: Trinity Core opens the
/// launcher's native settings dialog; every other mod keeps the file menu, so
/// one file opens in its default app and several list them and the folder.
fn settings_button(ui: &mut egui::Ui, p: &theme::Palette, m: &Mod, files: &[String]) {
    if m.is_trinity_core() {
        if widgets::button(ui, p, "Trinity Settings", true)
            .on_hover_text(crate::i18n::tr(
                "Configure Trinity Core in EmblemWeave and inspect its runtime status",
            ))
            .clicked()
        {
            crate::trinity_settings::open_for(ui.ctx(), m);
        }
        return;
    }
    if let [only] = files {
        if widgets::button(ui, p, "Settings", true)
            .on_hover_text(format!("Opens {only} in its default app"))
            .clicked()
        {
            let _ = crate::platform::open_path(&mod_file(m, only));
        }
        return;
    }
    let id = ui.make_persistent_id(("mod-settings", &m.path));
    let b = widgets::button(ui, p, "Settings", true)
        .on_hover_text(crate::i18n::tr("This mod's settings files"));
    egui::Popup::from_toggle_button_response(&b)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        // The same layout and width the old helper set, so the menu keeps its size.
        .layout(egui::Layout::top_down_justified(egui::Align::LEFT))
        .width(b.rect.width())
        .show(|ui| {
            ui.set_min_width(200.0);
            // One line per path, however long.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            for f in files {
                // `settings_of` puts a new default right under its file.
                let new_default = f.strip_suffix(".new").is_some_and(|base| files.iter().any(|x| x == base));
                let (label, tip) = if new_default {
                    (
                        format!("{f} (new default)"),
                        crate::i18n::tr("The new version's default, put beside your file by an update: opens it in its default app"),
                    )
                } else {
                    (f.clone(), crate::i18n::tr("Opens it in its default app"))
                };
                if ui.button(RichText::new(label).font(theme::mono(12.0))).on_hover_text(tip).clicked() {
                    let _ = crate::platform::open_path(&mod_file(m, f));
                }
            }
            ui.separator();
            if ui.button(crate::i18n::tr("Open mod folder")).clicked() {
                let _ = crate::platform::open_path(&m.path);
            }
        });
}

/// A launcher button's hover text. `widgets::button` drawn disabled is still
/// enabled for egui, so `on_disabled_hover_text` never shows on it: the text
/// is picked here by the state the button is drawn in.
fn hover(b: egui::Response, enabled: bool, on: &str, off: &str) -> egui::Response {
    b.on_hover_text(if enabled { on } else { off })
}

fn day(ts: u64) -> String {
    jiff::Timestamp::from_second(ts as i64)
        .map(|d| {
            d.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

/// How long typing in the GameBanana search box rests before the list reloads.
const GB_SEARCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(350);

fn gb_query_from_ui(ui: &Ui) -> mods::GbQuery {
    mods::GbQuery {
        kind: ui.gb_kind,
        page: ui.page,
        category: ui.gb_category,
        subcategory: ui.gb_subcategory,
        search: ui.gb_search_applied.clone(),
        sort: ui.gb_sort,
        updated: ui.gb_updated,
        featured: ui.gb_featured,
    }
}

fn start_gb_request(ui: &mut Ui) {
    ui.gb_gen = ui.gb_gen.wrapping_add(1);
    let gen = ui.gb_gen;
    let page = ui.page.max(1);
    let query = gb_query_from_ui(ui);
    ui.gb_error = None;
    ui.listing = Some(spawn(move || Ok((gen, page, mods::gb_query(&query)))));
}

fn restart_gb_listing(ui: &mut Ui) {
    ui.page = 1;
    ui.browse.clear();
    ui.gb_local_matches = None;
    ui.gb_total = None;
    ui.gb_has_more = false;
    ui.gb_notice = None;
    start_gb_request(ui);
}

/// Apply the current search text and reload page 1 with every active filter.
fn reload_gb_filters(ui: &mut Ui) {
    ui.gb_search_applied = ui.gb_search.trim().to_string();
    ui.gb_search_due = None;
    restart_gb_listing(ui);
}

fn reset_gb_filters(ui: &mut Ui) {
    ui.page = 1;
    ui.gb_search.clear();
    ui.gb_search_applied.clear();
    ui.gb_search_due = None;
    ui.gb_kind = mods::GbType::Mod;
    ui.gb_category = None;
    ui.gb_subcategory = None;
    ui.gb_sort = mods::GbSort::Newest;
    ui.gb_updated = mods::GbUpdatedWithin::Any;
    ui.gb_featured = false;
    ui.gb_sub_error = None;
    ui.gb_sub_loading = None;
}

fn gb_filters_active(ui: &Ui) -> bool {
    !ui.gb_search_applied.trim().is_empty()
        || ui.gb_kind != mods::GbType::Mod
        || ui.gb_category.is_some()
        || ui.gb_subcategory.is_some()
        || ui.gb_updated != mods::GbUpdatedWithin::Any
        || ui.gb_featured
        || ui.gb_sort != mods::GbSort::Newest
}

fn gb_active_summary(ui: &Ui) -> Vec<String> {
    let mut bits = Vec::new();
    if !ui.gb_search_applied.trim().is_empty() {
        bits.push(format!("search \"{}\"", ui.gb_search_applied.trim()));
    }
    if ui.gb_kind != mods::GbType::Mod {
        bits.push(ui.gb_kind.label().to_string());
    }
    if let Some(cat_id) = ui.gb_category {
        let name = ui
            .gb_meta
            .as_ref()
            .and_then(|m| m.categories.iter().find(|c| c.id == cat_id))
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("category {cat_id}"));
        bits.push(name);
    }
    if let Some(sub_id) = ui.gb_subcategory {
        let name = ui
            .gb_category
            .and_then(|cat| ui.gb_subcats.get(&cat))
            .and_then(|list| list.iter().find(|s| s.id == sub_id))
            .map(|s| s.name.clone())
            .unwrap_or_else(|| format!("subcategory {sub_id}"));
        bits.push(name);
    }
    if ui.gb_updated != mods::GbUpdatedWithin::Any {
        bits.push(ui.gb_updated.label().to_string());
    }
    if ui.gb_featured {
        bits.push("Featured only".to_string());
    }
    if ui.gb_sort != mods::GbSort::Newest {
        bits.push(format!("Sort: {}", ui.gb_sort.label()));
    }
    bits
}

fn adopt_gb_meta(ui: &mut Ui, meta: mods::GbMeta) {
    let subcats: HashMap<u64, Vec<mods::GbSubcategory>> = meta
        .subcategories
        .iter()
        .map(|(id, cache)| (*id, cache.items.clone()))
        .collect();
    let has_kind = meta.types.iter().any(|t| t.kind == ui.gb_kind);
    let first_kind = meta
        .types
        .first()
        .map(|t| t.kind)
        .unwrap_or(mods::GbType::Mod);
    let categories = meta.categories.clone();
    ui.gb_meta = Some(meta);
    ui.gb_subcats = subcats;
    ui.gb_meta_error = None;
    ui.gb_sub_error = None;
    if !has_kind {
        ui.gb_kind = first_kind;
        ui.gb_category = None;
        ui.gb_subcategory = None;
    } else if let Some(cat) = ui.gb_category {
        if !categories.iter().any(|c| c.id == cat) {
            ui.gb_category = None;
            ui.gb_subcategory = None;
        } else if let Some(sub) = ui.gb_subcategory {
            let valid = ui
                .gb_subcats
                .get(&cat)
                .is_some_and(|list| list.iter().any(|s| s.id == sub));
            if !valid {
                ui.gb_subcategory = None;
            }
        }
    }
}

fn ensure_gb_meta_load(ui: &mut Ui) {
    if ui.gb_meta_loading.is_some() {
        return;
    }
    if ui.gb_meta.is_none() {
        if let Some(meta) = mods::cached_gb_meta(mods::GAMEBANANA_GAME, true) {
            let fresh = meta.is_fresh();
            adopt_gb_meta(ui, meta);
            if fresh {
                return;
            }
        } else if ui.gb_meta_error.is_none() {
            ui.gb_meta_loading = Some(spawn(|| mods::fetch_gb_meta(mods::GAMEBANANA_GAME)));
            return;
        }
        if ui.gb_meta.is_some() && ui.gb_meta_error.is_none() {
            ui.gb_meta_loading = Some(spawn(|| mods::fetch_gb_meta(mods::GAMEBANANA_GAME)));
        }
    } else if ui.gb_meta_error.is_none() && !ui.gb_meta.as_ref().is_some_and(|m| m.is_fresh()) {
        ui.gb_meta_loading = Some(spawn(|| mods::fetch_gb_meta(mods::GAMEBANANA_GAME)));
    }
}

fn ensure_gb_subcategories(ui: &mut Ui) {
    if ui.gb_kind != mods::GbType::Mod {
        return;
    }
    let Some(cat_id) = ui.gb_category else {
        return;
    };
    let needs = ui
        .gb_meta
        .as_ref()
        .and_then(|m| m.categories.iter().find(|c| c.id == cat_id))
        .is_some_and(|c| c.subcategory_count > 0);
    if !needs || ui.gb_subcats.contains_key(&cat_id) {
        return;
    }
    if ui
        .gb_sub_loading
        .as_ref()
        .is_some_and(|(id, _)| *id == cat_id)
        || ui
            .gb_sub_error
            .as_ref()
            .is_some_and(|(id, _)| *id == cat_id)
    {
        return;
    }
    ui.gb_sub_loading = Some((
        cat_id,
        spawn(move || Ok((cat_id, mods::gb_subcategories(cat_id, false)?))),
    ));
}

fn refresh_gb_meta(ui: &mut Ui) {
    if ui.gb_meta_loading.is_some() {
        return;
    }
    ui.gb_meta_error = None;
    ui.gb_meta_loading = Some(spawn(|| mods::fetch_gb_meta(mods::GAMEBANANA_GAME)));
}

/// Start loading the game's GameBanana list (the tour uses it too).
pub fn load_gamebanana(app: &mut App) {
    app.mods_ui.gb_search_applied = app.mods_ui.gb_search.trim().to_string();
    app.mods_ui.gb_search_due = None;
    restart_gb_listing(&mut app.mods_ui);
}

/// Read the GameBanana page of every installed mod that came from there.
fn check_updates(ui: &mut Ui, installed: &[Mod]) {
    let mut ids: Vec<(u64, String)> = installed
        .iter()
        .filter(|m| !m.info.no_updates)
        .filter_map(|m| Some((m.info.gamebanana_id?, m.info.title.clone())))
        .collect();
    ids.sort();
    ids.dedup_by_key(|x| x.0);
    let checked: Vec<u64> = ids.iter().map(|x| x.0).collect();
    ui.checking = Some(spawn(move || {
        let found = Mutex::new((Remote::new(), Vec::new()));
        // A few at a time: one slow page should not hold up the rest.
        for chunk in ids.chunks(4) {
            std::thread::scope(|s| {
                for (id, title) in chunk {
                    let found = &found;
                    s.spawn(move || {
                        let r = std::panic::catch_unwind(|| mods::gb_mod(*id))
                            .unwrap_or_else(|_| Err("internal error".into()));
                        let mut f = found.lock().unwrap_or_else(|e| e.into_inner());
                        match r {
                            Ok(x) => {
                                f.0.insert(*id, x);
                            }
                            Err(e) => f.1.push((title.clone(), e)),
                        }
                    });
                }
            });
        }
        let (remote, failed) = found.into_inner().unwrap_or_else(|e| e.into_inner());
        // Every mod failed (offline, or GameBanana down): say it once.
        let failed: Vec<String> = if !failed.is_empty() && remote.is_empty() {
            vec!["GameBanana could not be reached".to_string()]
        } else {
            failed
                .into_iter()
                .map(|(t, e)| format!("{t}: {e}"))
                .collect()
        };
        Ok((checked, remote, failed))
    }));
}

/// The newer upload for an installed mod, from the last check.
fn update_of<'a>(remote: &'a Remote, m: &Mod) -> Option<(&'a GbMod, GbFile)> {
    let (gm, files) = remote.get(&m.info.gamebanana_id?)?;
    mods::update_for(m, files).map(|f| (gm, f))
}

fn update_label(m: &Mod, gm: &GbMod, f: &GbFile) -> String {
    let to = if !f.version.is_empty() {
        f.version.clone()
    } else {
        gm.version.clone()
    };
    let from = &m.info.version;
    if !to.is_empty() && !from.is_empty() && !to.eq_ignore_ascii_case(from) {
        format!("Update: {from} → {to}")
    } else if !to.is_empty() && from.is_empty() {
        format!("Update: {to}")
    } else {
        format!("Update: new upload {}", day(f.date))
    }
}

fn start_install(ui: &mut Ui, name: String, m: GbMod, f: GbFile, dir: PathBuf, then: Later) {
    let id = m.id;
    let slot = spawn(move || {
        let p = mods::gb_prepare(&m, &f)?;
        // Several choices, or a patch that failed the install-time preflight,
        // open the review so that warning is shown before anything is copied.
        if p.choices.len() > 1 || p.choices.iter().any(|c| !c.patch_issues.is_empty()) {
            return Ok(Step::Choose(Box::new(p)));
        }
        let picks: Vec<usize> = (0..p.choices.len()).collect();
        let r = mods::finish(&p, &picks, &dir);
        p.discard();
        r.map(Step::Done)
    });
    ui.jobs.push(Job {
        name,
        gb: Some(id),
        update: None,
        file: None,
        slot,
        then,
    });
}

/// Start the first of the files that waited for an install of the same mod,
/// the rest waiting for it in turn: each comes in after the one before, so
/// the one that fits this PC build is on and the others, second copies, off
/// (`mods::finish`), whichever download is quicker.
fn start_next(ui: &mut Ui, mut then: Later, dir: &std::path::Path) {
    if !then.is_empty() {
        let (name, m, f) = then.remove(0);
        start_install(ui, name, m, f, dir.to_path_buf(), then);
    }
}

/// Update an installed mod: straight to the new file, or ask which file when
/// the page holds more than one mod and the installed file is unknown.
fn request_update(ui: &mut Ui, old: Mod, m: GbMod, f: GbFile) {
    let files = ui
        .remote
        .get(&m.id)
        .map(|(_, f)| f.clone())
        .unwrap_or_default();
    if mods::update_needs_choice(&old, &files) {
        // One file: an update replaces one copy, so nothing is ticked and nothing marked.
        let n = files.len();
        ui.asks.push_back(Ask::File {
            m,
            files,
            all: false,
            picked: vec![false; n],
            installed: vec![false; n],
            update: Some(old),
        });
    } else {
        start_update(ui, old, m, f);
    }
}

/// Queue an update; `pump_updates` starts it when a download slot is free.
fn start_update(ui: &mut Ui, old: Mod, m: GbMod, f: GbFile) {
    ui.queued.push_back((old, m, f));
}

/// Start queued updates: at most `UPDATES_AT_ONCE` downloads at a time, and
/// one at a time per GameBanana file, so two variants installed from one
/// file do not download it twice at once.
fn pump_updates(ui: &mut Ui) {
    let mut i = 0;
    while i < ui.queued.len() {
        if ui.jobs.iter().filter(|j| j.file.is_some()).count() >= UPDATES_AT_ONCE {
            return;
        }
        let file = ui.queued[i].2.id;
        if ui.jobs.iter().any(|j| j.file == Some(file)) {
            i += 1;
            continue;
        }
        let (old, m, f) = ui.queued.remove(i).expect("in range");
        let (name, id) = (old.info.title.clone(), m.id);
        let target = old.clone();
        let slot = spawn(move || {
            // The game holds its code mods' libraries: nothing can be replaced while it runs.
            if crate::platform::game_running() {
                return Err("Close the game to update".into());
            }
            let p = mods::gb_prepare(&m, &f)?;
            if p.choices.is_empty() {
                p.discard();
                return Err("the new download has nothing this engine can use".into());
            }
            match p.same_variant(&target.info) {
                Some(i) => {
                    let r = mods::finish_update(&p, i, &target);
                    p.discard();
                    r.map(Step::Done)
                }
                None => Ok(Step::Choose(Box::new(p))),
            }
        });
        ui.jobs.push(Job {
            name,
            gb: Some(id),
            update: Some(old),
            file: Some(file),
            slot,
            then: Vec::new(),
        });
    }
}

/// The families (`mods::family`) of a GameBanana page's files installed
/// already. A copy whose file is not recorded tells nothing.
fn installed_families(installed: &[Mod], id: u64) -> Vec<String> {
    let mut fams: Vec<String> = installed
        .iter()
        .filter(|m| m.info.gamebanana_id == Some(id))
        .map(|m| mods::family(&m.info.file_name))
        .filter(|f| !f.is_empty())
        .collect();
    fams.sort();
    fams.dedup();
    fams
}

/// The ticked files in the order they are installed: page order, except that
/// the files of one family (`mods::family`, one mod in several builds) come
/// together, the one that fits this PC build best (`mods::pick` within the
/// family) first.
fn install_order(files: &[GbFile], picked: &[bool]) -> Vec<usize> {
    let ticked: Vec<usize> = (0..files.len())
        .filter(|&i| picked.get(i).copied().unwrap_or(false))
        .collect();
    let fams: Vec<String> = ticked
        .iter()
        .map(|&i| mods::family(&files[i].name))
        .collect();
    let mut order: Vec<(usize, bool, usize)> = ticked
        .iter()
        .enumerate()
        .map(|(n, &i)| {
            let first = fams.iter().position(|f| *f == fams[n]).unwrap_or(n);
            (first, mods::pick(files, &files[i].name) != Some(i), i)
        })
        .collect();
    order.sort();
    order.into_iter().map(|(_, _, i)| i).collect()
}

/// The file question for a mod's page: the recommended file ticked, unless
/// its family is installed already; files of an installed family are marked
/// and left unticked (picking one installs a second copy).
fn file_ask(m: GbMod, files: Vec<GbFile>, installed: &[Mod]) -> Ask {
    let fams = installed_families(installed, m.id);
    let marks: Vec<bool> = files
        .iter()
        .map(|f| fams.contains(&mods::family(&f.name)))
        .collect();
    let rec = mods::pick(&files, "");
    let picked = (0..files.len())
        .map(|i| Some(i) == rec && !marks[i])
        .collect();
    let all = !files.iter().any(|f| f.playable());
    Ask::File {
        m,
        files,
        all,
        picked,
        installed: marks,
        update: None,
    }
}

/// The ticked files in `install_order`, by family: each family is one job
/// started at once, its first file (the one that fits this PC build) first
/// and the others waiting for it (`Job::then`), so that one comes in
/// switched on and the others as second copies, switched off. Each comes
/// with the name its install goes by (with several, the file's name follows
/// the mod's) and the mod it installs as (`titled`, by the families ticked
/// and `installed`).
fn picked_files(m: &GbMod, files: &[GbFile], picked: &[bool], installed: &[String]) -> Vec<Later> {
    let order = install_order(files, picked);
    let mut fams: Vec<String> = installed.to_vec();
    fams.extend(order.iter().map(|&i| mods::family(&files[i].name)));
    let several = order.len() > 1;
    let mut groups: Vec<Later> = Vec::new();
    let mut last: Option<String> = None;
    for i in order {
        let f = &files[i];
        let fam = mods::family(&f.name);
        let name = if several {
            format!("{} ({})", m.name, f.name)
        } else {
            m.name.clone()
        };
        let item = (name, titled(m, f, &fams), f.clone());
        match groups.last_mut() {
            Some(g) if last.as_deref() == Some(fam.as_str()) => g.push(item),
            _ => groups.push(vec![item]),
        }
        last = Some(fam);
    }
    groups
}

/// The mod a file installs as: when the page's files installed or ticked
/// span more than one family (a page that holds two mods), the title names
/// the file's family too (`Two Mods - manualstacking`), so their folders
/// tell them apart; one family keeps the plain title.
fn titled(m: &GbMod, f: &GbFile, families: &[String]) -> GbMod {
    let fam = mods::family(&f.name);
    let mut all: Vec<&str> = families
        .iter()
        .map(String::as_str)
        .filter(|x| !x.is_empty())
        .collect();
    all.push(&fam);
    all.sort();
    all.dedup();
    let mut m = m.clone();
    if all.len() > 1 && !fam.is_empty() {
        let short = fam
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        m.name = format!("{} - {short}", m.name);
    }
    m
}

/// Ticked files of one family, by name: only the first comes in switched on,
/// or none when that family is installed (`installed` marks it).
fn same_mod_warning(files: &[GbFile], picked: &[bool], installed: &[bool]) -> Vec<String> {
    let order = install_order(files, picked);
    let mut out = Vec::new();
    let mut at = 0;
    while at < order.len() {
        let fam = mods::family(&files[order[at]].name);
        let end = (at..order.len())
            .find(|&k| mods::family(&files[order[k]].name) != fam)
            .unwrap_or(order.len());
        if end - at > 1 {
            let names: Vec<&str> = order[at..end]
                .iter()
                .map(|&i| files[i].name.as_str())
                .collect();
            let (last, head) = names.split_last().expect("two or more");
            if order[at..end]
                .iter()
                .any(|&i| installed.get(i).copied().unwrap_or(false))
            {
                out.push(format!("{} and {last} are the same mod as one you have: each comes in as a second copy, switched off while that one is on.", head.join(", ")));
            } else {
                let rest = if names.len() > 2 {
                    "the others come in as second copies"
                } else {
                    "the other comes in as a second copy"
                };
                out.push(format!("{} and {last} are the same mod: only one comes in switched on, {}; {rest}, switched off.", head.join(", "), names[0]));
            }
        }
        at = end;
    }
    out
}

/// A GameBanana row's button for a mod already installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// Its page (once read) has several current files: the file picker asks.
    Another,
    /// Install again, which asks first, as it installs a second copy.
    Again,
}

impl Row {
    fn of(files: Option<&[GbFile]>) -> Row {
        if files.is_some_and(|f| f.iter().filter(|f| f.playable()).count() > 1) {
            Row::Another
        } else {
            Row::Again
        }
    }

    fn label(self) -> &'static str {
        match self {
            Row::Another => "Install another file",
            Row::Again => "Install again",
        }
    }
}

/// A file's description line: version, size, upload day and the author's note.
fn file_meta(f: &GbFile) -> String {
    let mut bits = Vec::new();
    if !f.version.is_empty() {
        bits.push(f.version.clone());
    }
    bits.push(if f.size >= 1_000_000 {
        format!("{:.1} MB", f.size as f64 / 1e6)
    } else {
        format!("{} KB", (f.size + 999) / 1000)
    });
    if f.date > 0 {
        bits.push(format!("uploaded {}", day(f.date)));
    }
    if !f.description.trim().is_empty() {
        bits.push(f.description.trim().to_string());
    }
    bits.join("  ·  ")
}

/// The question at the front of the queue, as a dialog.
fn ask_modal(app: &mut App, ctx: &egui::Context, dir: &std::path::Path) -> Option<(String, Tone)> {
    let p = app.config.theme.palette();
    let waiting = app.mods_ui.asks.len().saturating_sub(1);
    let more = if waiting == 0 {
        String::new()
    } else {
        format!(
            "{waiting} more question{} after this one.",
            if waiting == 1 { "" } else { "s" }
        )
    };
    let mut message = None;
    let mut done = false;
    let mut after: Later = Vec::new();
    // The installed list, for the review's duplicate and conflict lines.
    let installed = app
        .mods_ui
        .scan
        .as_ref()
        .map(|s| s.installed.clone())
        .unwrap_or_default();
    // Trinity's answer for each choice of the question at the front, asked
    // before the question is borrowed mutably below.
    let review_compat: Vec<CompatLine> = {
        let roots: Vec<Option<PathBuf>> = match app.mods_ui.asks.front() {
            Some(Ask::Variant { p, .. }) => p
                .choices
                .iter()
                .map(|c| {
                    c.romfs
                        .as_deref()
                        .or(c.exefs.as_deref())
                        .and_then(|p| p.parent())
                        .map(Path::to_path_buf)
                })
                .collect(),
            _ => Vec::new(),
        };
        let build = host_build(&mut app.mods_ui);
        roots
            .into_iter()
            .map(|root| match root {
                Some(root) => compat_line(&mut app.mods_ui, &root, build.as_deref()),
                None => CompatLine::Failed("the choice has no folder to read".into()),
            })
            .collect()
    };
    match app.mods_ui.asks.front_mut()? {
        Ask::File {
            m,
            files,
            all,
            picked,
            installed,
            update,
        } => {
            // An update recommends the file that follows the installed one.
            let rec = mods::pick(
                files,
                update
                    .as_ref()
                    .map(|u| u.info.file_name.as_str())
                    .unwrap_or(""),
            );
            let hidden = files.iter().filter(|f| !f.playable()).count();
            let n_picked = picked.iter().filter(|x| **x).count();
            let mut go = false;
            let mut chosen: Option<GbFile> = None;
            let modal = widgets::modal(
                ctx,
                &p,
                "mods-pick-file",
                &if update.is_some() {
                    format!("Which file updates {}?", m.name)
                } else {
                    format!("Which files of {}?", m.name)
                },
                if update.is_some() {
                    "The mod's page offers several downloads. Old versions and source code are hidden; the recommended one fits this PC build."
                } else {
                    "The mod's page offers several downloads. Old versions and source code are hidden; the recommended one fits this PC build. Each file you tick is installed into its own folder."
                },
                640.0,
                |ui| {
                    for (i, f) in files.iter().enumerate() {
                        if !*all && !f.playable() {
                            continue;
                        }
                        ui.horizontal(|ui| {
                            let mut on = picked[i];
                            if update.is_none() && widgets::toggle(ui, &p, &mut on).changed() {
                                picked[i] = on;
                            }
                            ui.vertical(|ui| {
                                if update.is_some() {
                                    ui.set_width((ui.available_width() - 110.0).max(200.0));
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(&f.name)
                                            .font(theme::mono(13.0))
                                            .color(if f.playable() { p.ink } else { p.muted }),
                                    );
                                    if installed[i] && update.is_none() {
                                        ui.label(
                                            RichText::new("(installed)").size(12.5).color(p.muted),
                                        );
                                    }
                                    if Some(i) == rec {
                                        widgets::pill(ui, &p, "Recommended", Tone::Accent);
                                    }
                                    if f.archived {
                                        widgets::pill(ui, &p, "Old version", Tone::Warn);
                                    }
                                    if f.source_only() {
                                        widgets::pill(ui, &p, "Source code", Tone::Neutral);
                                    } else if f.fit() < 0 {
                                        widgets::pill(ui, &p, "Console / emulator", Tone::Warn);
                                    }
                                });
                                ui.label(RichText::new(file_meta(f)).size(12.0).color(p.muted));
                            });
                            // An update replaces one copy: one file, by its own button.
                            if update.is_some() {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let b = if Some(i) == rec {
                                            widgets::primary_button(ui, &p, "Update", true)
                                        } else {
                                            widgets::button(ui, &p, "Update", true)
                                        };
                                        if b.clicked() {
                                            chosen = Some(f.clone());
                                        }
                                    },
                                );
                            }
                        });
                        ui.add_space(6.0);
                    }
                    if hidden > 0 && hidden < files.len() {
                        let label = if *all {
                            "Hide old versions and source code".to_string()
                        } else {
                            format!(
                                "Show {hidden} old version{} and source code",
                                if hidden == 1 { "" } else { "s" }
                            )
                        };
                        if ui.link(RichText::new(label).size(12.5)).clicked() {
                            *all = !*all;
                        }
                    }
                    for w in if update.is_none() {
                        same_mod_warning(files, picked, installed)
                    } else {
                        Vec::new()
                    } {
                        ui.label(RichText::new(w).size(12.0).color(p.warn));
                    }
                    if update.is_none() && (0..files.len()).any(|i| picked[i] && installed[i]) {
                        ui.label(
                            RichText::new("A file marked (installed) is of a mod you have: it comes in as a second copy, switched off while the other is on.")
                                .size(12.0)
                                .color(p.warn),
                        );
                    }
                },
                |ui| {
                    ui.horizontal(|ui| {
                        let label = if n_picked > 1 {
                            format!("Install {n_picked}")
                        } else {
                            "Install".to_string()
                        };
                        if update.is_none()
                            && widgets::primary_button(ui, &p, &label, n_picked > 0).clicked()
                        {
                            go = true;
                        }
                        if widgets::button(ui, &p, "Cancel", true).clicked() {
                            done = true;
                        }
                        ui.hyperlink_to("Open the mod's page", &m.url);
                        if !more.is_empty() {
                            ui.label(RichText::new(&more).size(12.0).color(p.muted));
                        }
                    });
                },
            );
            // Cancelled or closed: an update says it did not happen.
            if chosen.is_none() && (done || modal.close) {
                if let Some(u) = update.as_ref() {
                    message = Some((format!("{} was not updated", u.info.title), Tone::Neutral));
                }
            }
            if let (Some(f), Some(old)) = (chosen, update.clone()) {
                let m = m.clone();
                done = true;
                // The front is still this question; it goes below.
                start_update(&mut app.mods_ui, old, m, f);
            } else if go && n_picked > 0 && update.is_none() {
                done = true;
                // Each family is its own job, side by side; the front is still this question, it goes below.
                let have = app
                    .mods_ui
                    .scan
                    .as_ref()
                    .map(|s| installed_families(&s.installed, m.id))
                    .unwrap_or_default();
                for group in picked_files(m, files, picked, &have) {
                    start_next(&mut app.mods_ui, group, dir);
                }
            } else if modal.close {
                done = true;
            }
        }
        Ask::Variant {
            name,
            title: mod_title,
            p: prep,
            picked,
            update,
            then,
        } => {
            let single = update.is_some();
            let mut go = false;
            let heading = if single {
                format!("Which version of {name} to update to?")
            } else {
                format!("What to install from {name}?")
            };
            let builds = prep.platform_builds();
            let sub = if single {
                "The new download holds several versions; pick the one that replaces your copy."
            } else if builds {
                "The download holds several versions of the mod, one per platform. Only the ones you pick are installed; the recommended one fits this PC build."
            } else {
                "The download holds several parts of the mod. Only the ones you pick are installed."
            };
            let rec = prep.recommended();
            let n_picked = picked.iter().filter(|x| **x).count();
            let modal = widgets::modal(
                ctx,
                &p,
                "mods-pick-variant",
                &heading,
                sub,
                640.0,
                |ui| {
                    // What the package says it is, and where it is going: the review before anything is copied in.
                    let mut about: Vec<String> = Vec::new();
                    if !prep.info.version.trim().is_empty() {
                        about.push(format!("version {}", prep.info.version.trim()));
                    }
                    if !prep.info.author.trim().is_empty() {
                        about.push(format!("by {}", prep.info.author.trim()));
                    }
                    if about.is_empty() {
                        about.push("the package states no version or author".into());
                    }
                    ui.label(RichText::new(about.join("  ·  ")).size(12.0).color(p.muted));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Name").size(12.0).color(p.muted));
                        ui.add(egui::TextEdit::singleline(mod_title).desired_width(320.0));
                    });
                    ui.label(
                        RichText::new(format!("Installs into {}", dir.display()))
                            .font(theme::mono(11.5))
                            .color(p.muted),
                    );
                    ui.add_space(theme::SPACE_S);
                    for (i, c) in prep.choices.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let mut on = picked[i];
                            if widgets::toggle(ui, &p, &mut on).changed() {
                                // An update takes exactly one.
                                if single && on {
                                    picked.iter_mut().for_each(|x| *x = false);
                                }
                                picked[i] = on;
                            }
                            ui.vertical(|ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(&c.label).font(theme::semibold(13.5)).color(p.ink));
                                    if i == rec && c.fit > 0 {
                                        widgets::pill(ui, &p, "Recommended", Tone::Accent);
                                    }
                                    if c.fit < 0 {
                                        widgets::pill(ui, &p, "Console / emulator", Tone::Warn);
                                    }
                                });
                                // Trinity's answer for this choice's folder: the
                                // same report the installed row shows.
                                let compat = review_compat
                                    .get(i)
                                    .cloned()
                                    .unwrap_or(CompatLine::Pending);
                                match &compat {
                                    CompatLine::Pending => {
                                        ui.label(
                                            RichText::new("Trinity: checking…")
                                                .size(12.0)
                                                .color(p.muted),
                                        );
                                    }
                                    CompatLine::Failed(e) => {
                                        ui.label(
                                            RichText::new(format!("Trinity: unavailable ({e})"))
                                                .size(12.0)
                                                .color(p.warn),
                                        );
                                    }
                                    CompatLine::Ready(info) => {
                                        let CompatReady {
                                            label,
                                            state,
                                            summary,
                                            reasons,
                                            unsupported,
                                            dependencies,
                                            capabilities,
                                            selected,
                                            host,
                                            portability,
                                            binary_notes,
                                            source,
                                            runtime_dll,
                                        } = &**info;
                                        let host_note = if host.is_empty() {
                                            String::new()
                                        } else {
                                            format!("  ·  for {host}")
                                        };
                                        let selected_note = if selected.is_empty() {
                                            String::new()
                                        } else {
                                            format!("  ·  uses {selected}")
                                        };
                                        ui.label(
                                            RichText::new(format!(
                                                "Trinity: {state}  ·  {label}  ·  {summary}{host_note}{selected_note}  ·  from the {source}"
                                            ))
                                            .size(12.0)
                                            .color(p.muted),
                                        );
                                        if let Some(note) = runtime_block_note(runtime_dll) {
                                            ui.label(RichText::new(note).size(12.0).color(p.warn));
                                        }
                                        if !dependencies.is_empty() {
                                            ui.label(
                                                RichText::new(format!(
                                                    "dependencies: {}",
                                                    dependencies.join(", ")
                                                ))
                                                .size(11.5)
                                                .color(p.muted),
                                            );
                                        }
                                        if !capabilities.is_empty() {
                                            ui.label(
                                                RichText::new(format!(
                                                    "declared capabilities: {}",
                                                    capabilities.join(", ")
                                                ))
                                                .size(11.5)
                                                .color(p.muted),
                                            );
                                        }
                                        for r in reasons {
                                            ui.label(RichText::new(r.clone()).size(11.5).color(p.muted));
                                        }
                                        for line in portability {
                                            ui.label(RichText::new(line.clone()).size(11.0).color(p.muted));
                                        }
                                        for line in binary_notes {
                                            ui.label(RichText::new(line.clone()).size(11.0).color(p.muted));
                                        }
                                        for u in unsupported {
                                            ui.label(
                                                RichText::new(format!("not usable: {u}"))
                                                    .size(11.5)
                                                    .color(p.warn),
                                            );
                                        }
                                    }
                                }
                                for issue in &c.patch_issues {
                                    ui.label(
                                        RichText::new(format!("patch problem: {issue}"))
                                            .size(11.5)
                                            .color(p.bad),
                                    );
                                }
                                for (m, n) in mods::shared_with(c, &installed) {
                                    ui.label(
                                        RichText::new(format!(
                                            "replaces {n} file{} of {m}, which is on",
                                            if n == 1 { "" } else { "s" }
                                        ))
                                        .size(11.5)
                                        .color(p.warn),
                                    );
                                }
                                let runtime_dll: &[String] = match &compat {
                                    CompatLine::Ready(info) => &info.runtime_dll,
                                    _ => &[],
                                };
                                if let Some(note) = hook_review_note(
                                    c.paths.iter().any(|f| is_hook_file(f)),
                                    runtime_dll,
                                ) {
                                    ui.label(RichText::new(note).size(11.5).color(p.warn));
                                }
                            });
                        });
                        ui.add_space(4.0);
                    }
                    // A package installed under the name of an installed mod replaces
                    // that copy: a re-import updates it instead of adding a second one.
                    // The name is the one in the field, which the user can change.
                    let dup = if single {
                        None
                    } else {
                        mods::existing_by_name(mod_title.as_str(), &installed)
                    };
                    if let Some(m) = &dup {
                        ui.label(
                            RichText::new(format!(
                                "{} is installed already: installing replaces that copy and keeps its settings.",
                                m.name
                            ))
                            .size(12.0)
                            .color(p.warn),
                        );
                    }
                    let n = picked.iter().filter(|x| **x).count();
                    let ticked: Vec<usize> = (0..picked.len()).filter(|&i| picked[i]).collect();
                    if !single && n > 1 && prep.exclusive(&ticked) {
                        // As `mods::finish` decides: the recommended one when picked, else the first picked.
                        let on = if picked[rec] {
                            rec
                        } else {
                            picked.iter().position(|x| *x).unwrap_or(0)
                        };
                        let why = if on != rec {
                            ", the first picked,"
                        } else if prep.choices[rec].fit > 0 {
                            ", the recommended one,"
                        } else {
                            ""
                        };
                        let what = if builds {
                            "Several picked"
                        } else {
                            "Several picked replace the same files"
                        };
                        let text = format!("{what}: {}{why} is switched on; the others are installed switched off.", prep.choices[on].label);
                        ui.label(RichText::new(text).size(12.0).color(p.warn));
                    } else if n > 1 {
                        ui.label(RichText::new("Several picked: each is installed into its own folder, all switched on.").size(12.0).color(p.muted));
                    }
                },
                |ui| {
                    ui.horizontal(|ui| {
                        let n = n_picked;
                        let label = if single {
                            "Update".to_string()
                        } else if n > 1 {
                            format!("Install {n}")
                        } else {
                            "Install".to_string()
                        };
                        if widgets::primary_button(ui, &p, &label, n > 0).clicked() {
                            go = true;
                        }
                        if widgets::button(ui, &p, "Cancel", true).clicked() {
                            done = true;
                        }
                        if !more.is_empty() {
                            ui.label(RichText::new(&more).size(12.0).color(p.muted));
                        }
                    });
                },
            );
            if go {
                let picks: Vec<usize> = (0..picked.len()).filter(|&i| picked[i]).collect();
                if picks.is_empty() {
                    return None;
                }
                let mut prep = prep.clone();
                // The name the user gave it is the folder and the title it installs under.
                if !mod_title.trim().is_empty() {
                    prep.info.title = mod_title.trim().to_string();
                }
                let d = dir.to_path_buf();
                // The match is the edited name's, not the package's own.
                let target = update
                    .clone()
                    .or_else(|| mods::existing_by_name(&prep.info.title, &installed));
                let name = prep.info.title.clone();
                let gb = prep.info.gamebanana_id;
                let then = std::mem::take(then);
                let slot = spawn(move || {
                    let r = match &target {
                        Some(old) => mods::finish_update(&prep, picks[0], old),
                        None => mods::finish(&prep, &picks, &d),
                    };
                    prep.discard();
                    r.map(Step::Done)
                });
                app.mods_ui.jobs.push(Job {
                    name,
                    gb,
                    update: update.clone(),
                    file: None,
                    slot,
                    then,
                });
                // The job owns the unpacked copy now: drop the question without discarding it.
                app.mods_ui.asks.pop_front();
                return None;
            }
            // A stray click beside the dialog does not throw the download away.
            if (modal.close && !modal.veil) || done {
                prep.discard();
                done = true;
                // Nothing of it installed: the files of the same mod waiting for it go ahead.
                after = std::mem::take(then);
                message = Some(if single {
                    (format!("{name} was not updated"), Tone::Neutral)
                } else {
                    (format!("Nothing installed from {name}"), Tone::Neutral)
                });
            }
        }
    }
    if done {
        app.mods_ui.asks.pop_front();
    }
    start_next(&mut app.mods_ui, after, dir);
    message
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    refresh_runtime(app);
    let p = app.config.theme.palette();
    widgets::page_header(ui, &p, "Mods", "RomFS and code mods for the game, from an archive, a folder or GameBanana, kept up to date from GameBanana.");
    let Some(dir) = mods::dir() else { return };
    let mut messages: Vec<(String, Tone)> = Vec::new();
    app.mods_ui
        .refresh_scan(&dir, ui.ctx(), ui.ctx().cumulative_pass_nr());
    let installed = app
        .mods_ui
        .scan
        .as_ref()
        .map(|scan| scan.installed.clone())
        .unwrap_or_default();
    poll_info(app);
    poll_thumbs(app, ui.ctx());
    let info_ids: Vec<u64> = installed
        .iter()
        .filter_map(|m| m.info.gamebanana_id)
        .collect();
    for id in info_ids {
        ensure_info(app, id);
    }
    // ReWeaver's own section exists only while its files validate; the
    // GameBanana section carries the install offer when they do not.
    let reweaver_present = app.reweaver_ui.present();
    let shared = app
        .mods_ui
        .scan
        .as_ref()
        .map(|scan| scan.conflicts.clone())
        .unwrap_or_default();
    // A code mod the last run failed to load, or that declined at load, also loses its RomFS overlay: the runtime
    // applies only active code mods' files. The conflict list still counts it as switched on, so name the mods whose
    // files the runtime left out in the last run.
    let inactive_overlays: Vec<(String, String)> = match &app.mods_ui.runtime {
        Some((_, report)) => {
            let mut by_title = std::collections::BTreeMap::new();
            for c in &shared {
                for title in &c.mods {
                    let Some(m) = installed.iter().find(|m| &m.info.title == title) else {
                        continue;
                    };
                    let Some(row) = report.row(&m.name) else {
                        continue;
                    };
                    match row.state() {
                        crate::runtime_report::State::Failed(why) => {
                            by_title.insert(title.clone(), why);
                        }
                        crate::runtime_report::State::DeclinedAtLoad { reason, .. } => {
                            by_title.insert(title.clone(), reason);
                        }
                        crate::runtime_report::State::Rejected { reasons } => {
                            by_title.insert(
                                title.clone(),
                                format!("rejected by compatibility check: {}", reasons.join("; ")),
                            );
                        }
                        _ => {}
                    }
                }
            }
            by_title.into_iter().collect()
        }
        None => Vec::new(),
    };
    let clashes = app
        .mods_ui
        .scan
        .as_ref()
        .map(|scan| scan.code_clashes.clone())
        .unwrap_or_default();
    let retranslation = app
        .mods_ui
        .scan
        .as_ref()
        .map(|scan| scan.retranslation.clone())
        .unwrap_or_default();
    let variants = crate::retranslation::variant_pairs(&retranslation);
    weave_shared(app, &shared, &installed, &variants);
    let site_problem = app
        .mods_ui
        .scan
        .as_ref()
        .and_then(|scan| scan.site_problem.clone());
    let site_stale = app
        .mods_ui
        .scan
        .as_ref()
        .is_some_and(|scan| scan.site_stale);
    let missing_code = app
        .mods_ui
        .scan
        .as_ref()
        .map(|scan| scan.missing_code.clone())
        .unwrap_or_default();
    app.mods_ui.forget_again(
        ui.ctx().cumulative_pass_nr(),
        STARTED.load(std::sync::atomic::Ordering::Relaxed),
        &installed,
    );
    if !app.mods_ui.started {
        app.mods_ui.started = true;
        // It walks folders: never on the UI thread.
        std::thread::spawn(mods::clean_incoming);
        if app.config.updates.mods && installed.iter().any(|m| m.info.gamebanana_id.is_some()) {
            check_updates(&mut app.mods_ui, &installed);
        }
    }
    let settings = app
        .mods_ui
        .scan
        .as_ref()
        .map(|scan| scan.settings.clone())
        .unwrap_or_default();
    let running = app.mods_ui.scan.as_ref().is_some_and(|scan| scan.running);
    let busy = !app.mods_ui.jobs.is_empty()
        || !app.mods_ui.removing.is_empty()
        || !app.mods_ui.queued.is_empty()
        || !app.mods_ui.fetching.is_empty()
        || app.mods_ui.listing.is_some()
        || app.mods_ui.gb_meta_loading.is_some()
        || app.mods_ui.gb_sub_loading.is_some()
        || app.mods_ui.gb_search_due.is_some()
        || app.mods_ui.checking.is_some()
        || !app.mods_ui.info_loading.is_empty()
        || !app.mods_ui.weaving.is_empty()
        || !app.mods_ui.thumbs.is_empty();
    if busy {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }

    // Results from background work.
    if let Some(slot) = &app.mods_ui.gb_meta_loading {
        let result = slot.lock().ok().and_then(|mut s| s.take());
        if let Some(result) = result {
            app.mods_ui.gb_meta_loading = None;
            match result {
                Ok(meta) => {
                    let before = (
                        app.mods_ui.gb_kind,
                        app.mods_ui.gb_category,
                        app.mods_ui.gb_subcategory,
                    );
                    adopt_gb_meta(&mut app.mods_ui, meta);
                    let after = (
                        app.mods_ui.gb_kind,
                        app.mods_ui.gb_category,
                        app.mods_ui.gb_subcategory,
                    );
                    if app.mods_ui.gb_loaded || before != after || app.mods_ui.page > 1 {
                        restart_gb_listing(&mut app.mods_ui);
                    }
                    ensure_gb_subcategories(&mut app.mods_ui);
                }
                Err(e) => app.mods_ui.gb_meta_error = Some(e),
            }
        }
    }
    let mut sub_selection_cleared = false;
    if let Some((loading_cat, _)) = &app.mods_ui.gb_sub_loading {
        let loading_cat = *loading_cat;
        let result = app
            .mods_ui
            .gb_sub_loading
            .as_ref()
            .and_then(|(_, slot)| slot.lock().ok().and_then(|mut s| s.take()));
        if let Some(result) = result {
            app.mods_ui.gb_sub_loading = None;
            match result {
                Ok((cat, items)) => {
                    app.mods_ui.gb_subcats.insert(cat, items);
                    if app
                        .mods_ui
                        .gb_sub_error
                        .as_ref()
                        .is_some_and(|(id, _)| *id == cat)
                    {
                        app.mods_ui.gb_sub_error = None;
                    }
                    if app.mods_ui.gb_category == Some(cat) {
                        if let Some(sub) = app.mods_ui.gb_subcategory {
                            let valid = app
                                .mods_ui
                                .gb_subcats
                                .get(&cat)
                                .is_some_and(|list| list.iter().any(|s| s.id == sub));
                            if !valid {
                                app.mods_ui.gb_subcategory = None;
                                sub_selection_cleared = true;
                            }
                        }
                    }
                }
                Err(e) => app.mods_ui.gb_sub_error = Some((loading_cat, e)),
            }
        }
    }
    if sub_selection_cleared {
        restart_gb_listing(&mut app.mods_ui);
    }
    let listing_result = app
        .mods_ui
        .listing
        .as_ref()
        .and_then(|slot| slot.lock().ok().and_then(|mut s| s.take()));
    if let Some(result) = listing_result {
        app.mods_ui.listing = None;
        match result {
            Ok((gen, requested_page, outcome)) if gen == app.mods_ui.gb_gen => {
                // The rows change: a pending Install again may point at another one now.
                app.mods_ui.again = None;
                match outcome {
                    Ok(page_data) => {
                        let total = page_data.total;
                        let notice = page_data.notice;
                        let all = page_data.all_matches;
                        let mods = page_data.mods;
                        let mut has_more = page_data.has_more;
                        if requested_page <= 1 {
                            app.mods_ui.page = 1;
                            if let Some(all) = all {
                                let len = all.len();
                                app.mods_ui.browse = all
                                    .iter()
                                    .take(mods::GB_LIST_PER_PAGE as usize)
                                    .cloned()
                                    .collect();
                                app.mods_ui.gb_local_matches = Some(all);
                                has_more = app.mods_ui.browse.len() < len;
                            } else {
                                app.mods_ui.gb_local_matches = None;
                                app.mods_ui.browse = mods;
                            }
                        } else {
                            app.mods_ui.page = requested_page;
                            app.mods_ui.browse.extend(mods);
                        }
                        app.mods_ui.gb_total = total;
                        app.mods_ui.gb_has_more = has_more;
                        app.mods_ui.gb_notice = notice;
                        app.mods_ui.gb_error = None;
                        app.mods_ui.gb_loaded = true;
                    }
                    Err(e) => {
                        app.mods_ui.page = if requested_page > 1 {
                            requested_page - 1
                        } else {
                            1
                        };
                        app.mods_ui.gb_error = Some(e.clone());
                        app.mods_ui.gb_loaded = true;
                        messages.push((format!("GameBanana: {e}"), Tone::Bad));
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                app.mods_ui.page = if app.mods_ui.page > 1 {
                    app.mods_ui.page - 1
                } else {
                    1
                };
                app.mods_ui.gb_error = Some(e.clone());
                app.mods_ui.gb_loaded = true;
                messages.push((format!("GameBanana: {e}"), Tone::Bad));
            }
        }
    }
    if let Some(due) = app.mods_ui.gb_search_due {
        let now = std::time::Instant::now();
        if now >= due {
            app.mods_ui.gb_search_due = None;
            if app.mods_ui.gb_search.trim() != app.mods_ui.gb_search_applied.trim() {
                reload_gb_filters(&mut app.mods_ui);
            }
        } else {
            ui.ctx().request_repaint_after(due - now);
        }
    }
    let mut fetched = Vec::new();
    app.mods_ui
        .fetching
        .retain(|(_, slot)| match slot.lock().unwrap().take() {
            Some(r) => {
                fetched.push(r);
                false
            }
            None => true,
        });
    for r in fetched {
        if let Ok((m, files)) = &r {
            app.mods_ui.pages.insert(m.id, (m.clone(), files.clone()));
        }
        match r {
            Ok((m, files)) if files.is_empty() => {
                messages.push((format!("{} has no files to download", m.name), Tone::Warn))
            }
            Ok((m, files)) => {
                let playable: Vec<&GbFile> = files.iter().filter(|f| f.playable()).collect();
                if playable.len() == 1 && playable[0].fit() >= 0 {
                    let f = playable[0].clone();
                    let mm = titled(&m, &f, &installed_families(&installed, m.id));
                    start_install(
                        &mut app.mods_ui,
                        m.name.clone(),
                        mm,
                        f,
                        dir.clone(),
                        Vec::new(),
                    );
                } else {
                    app.mods_ui.asks.push_back(file_ask(m, files, &installed));
                }
            }
            Err(e) => messages.push((format!("GameBanana: {e}"), Tone::Bad)),
        }
    }
    let mut finished = Vec::new();
    app.mods_ui
        .jobs
        .retain_mut(|j| match j.slot.lock().unwrap().take() {
            Some(r) => {
                finished.push((
                    j.name.clone(),
                    j.update.clone(),
                    r,
                    std::mem::take(&mut j.then),
                ));
                false
            }
            None => true,
        });
    if !finished.is_empty() {
        // An install or update changed the mods folder, even one that failed partway.
        app.mods_ui.invalidate_scan();
    }
    let mut removed = Vec::new();
    app.mods_ui
        .removing
        .retain(|(_, title, slot)| match slot.lock().unwrap().take() {
            Some(r) => {
                removed.push((title.clone(), r));
                false
            }
            None => true,
        });
    if !removed.is_empty() {
        app.mods_ui.invalidate_scan();
    }
    for (title, r) in removed {
        messages.push(match r {
            Ok(to) => (format!("Moved {title} to {}", to.display()), Tone::Ok),
            Err(e) => (e, Tone::Bad),
        });
    }
    for (name, update, r, then) in finished {
        match r {
            Ok(Step::Done(i)) => {
                messages.push(installed_message(&name, Ok(i)));
                start_next(&mut app.mods_ui, then, &dir);
            }
            Ok(Step::Choose(prep)) => {
                let rec = prep.recommended();
                let picked = (0..prep.choices.len()).map(|i| i == rec).collect();
                mods::keep_stage(&prep);
                // The files waiting for it wait for the variant question too.
                let title = prep.info.title.clone();
                app.mods_ui.asks.push_back(Ask::Variant {
                    name,
                    title,
                    p: *prep,
                    picked,
                    update,
                    then,
                });
            }
            Err(e) if update.is_some() => {
                messages.push((format!("Could not update {name}: {e}"), Tone::Bad))
            }
            Err(e) => {
                messages.push(installed_message(&name, Err(e)));
                start_next(&mut app.mods_ui, then, &dir);
            }
        }
    }
    if let Some(r) = take(&app.mods_ui.checking) {
        app.mods_ui.checking = None;
        app.mods_ui.checked = Some(std::time::SystemTime::now());
        match r {
            Ok((checked, remote, failed)) => app.mods_ui.take_check(&checked, remote, failed),
            Err(e) => app.mods_ui.check_failed = vec![e],
        }
    }
    let ctx = ui.ctx().clone();
    if let Some(m) = ask_modal(app, &ctx, &dir) {
        messages.push(m);
    }
    pump_updates(&mut app.mods_ui);

    let safe_code_mods = mods::safe_mode_skips(&installed).len();
    let code_mod_paths = crate::engine::code_mod_paths();
    widgets::section(ui, &p, "Launch mode", |ui| {
        let mut safe = app.config.mod_safe_mode;
        ui.horizontal_wrapped(|ui| {
            let changed = widgets::toggle(ui, &p, &mut safe)
                .on_hover_text(format!(
                    "Starts the game with no code mods loaded ({code_mod_paths}, including Trinity Core). RomFS mods, built patches and mod folders are not changed."
                ))
                .changed();
            ui.label(RichText::new("Mod safe mode").font(theme::semibold(13.5)).color(p.ink));
            widgets::pill(
                ui,
                &p,
                if app.config.mod_safe_mode { "Safe mode: ON" } else { "Normal mode" },
                if app.config.mod_safe_mode { Tone::Warn } else { Tone::Neutral },
            );
            if changed {
                app.config.mod_safe_mode = safe;
                messages.push((
                    if safe {
                        format!(
                            "Mod safe mode is on: the next Play loads no code mods ({safe_code_mods} enabled code mod{} skipped).",
                            if safe_code_mods == 1 { "" } else { "s" }
                        )
                    } else {
                        "Mod safe mode is off: enabled code mods load again on the next Play.".to_string()
                    },
                    if safe { Tone::Warn } else { Tone::Ok },
                ));
            }
        });
        ui.label(
            RichText::new(if app.config.mod_safe_mode {
                format!(
                    "Mod safe mode is on. The next Play loads no code mods ({safe_code_mods} enabled code mod{} skipped, including Trinity Core). RomFS mods and built patches stay active. No mod folder is renamed, switched off or reordered; turn this off to load code mods again.",
                    if safe_code_mods == 1 { "" } else { "s" }
                )
            } else {
                "Mod safe mode is off. Enabled code mods load when the game starts. Turn it on to launch without code mods when a mod may be causing a crash.".to_string()
            })
            .size(12.5)
            .color(if app.config.mod_safe_mode { p.warn } else { p.muted }),
        );
    });

    widgets::section(ui, &p, "Installed", |ui| {
        let list = &installed;
        if list.is_empty() {
            ui.label(RichText::new("No mods installed.").color(p.muted));
        }
        // Search, kind and order for the rows below. They live in the context, not in the scan: the scan is thrown
        // away whenever a mod changes, and a query the player typed should survive that.
        let query_id = egui::Id::new("mods-query");
        let kind_id = egui::Id::new("mods-kind");
        let sort_id = egui::Id::new("mods-sort");
        let mut query = ui
            .ctx()
            .data(|d| d.get_temp::<String>(query_id).unwrap_or_default());
        let mut kind = ui.ctx().data(|d| {
            d.get_temp::<String>(kind_id)
                .unwrap_or_else(|| "All".to_string())
        });
        let mut sort_label = ui.ctx().data(|d| {
            d.get_temp::<String>(sort_id)
                .unwrap_or_else(|| SORTS[0].0.to_string())
        });
        if list.len() > 1 || !query.is_empty() || kind != "All" {
            let sort = SORTS
                .iter()
                .find(|(label, _)| *label == sort_label)
                .map(|(_, s)| *s)
                .unwrap_or(Sort::Name);
            let shown = visible(list, &query, &kind, sort).len();
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut query)
                        .hint_text(crate::i18n::tr("Search mods"))
                        .desired_width(190.0),
                );
                pick(ui, "mods-kind", &mut kind, INSTALLED_KINDS);
                let labels: Vec<&str> = SORTS.iter().map(|(l, _)| *l).collect();
                pick(ui, "mods-sort", &mut sort_label, &labels);
                ui.label(
                    RichText::new(format!("{shown} of {}", list.len()))
                        .size(12.0)
                        .color(p.muted),
                );
            });
            ui.ctx().data_mut(|d| {
                d.insert_temp(query_id, query.clone());
                d.insert_temp(kind_id, kind.clone());
                d.insert_temp(sort_id, sort_label.clone());
            });
            ui.add_space(theme::SPACE_S);
        }
        // Updates from GameBanana: the check, and the button that takes them all.
        let updates: Vec<(Mod, GbMod, GbFile)> = list
            .iter()
            .filter(|m| !app.mods_ui.updating(m))
            .filter_map(|m| {
                update_of(&app.mods_ui.remote, m).map(|(g, f)| (m.clone(), g.clone(), f))
            })
            .collect();
        let from_gb = list
            .iter()
            .filter(|m| m.info.gamebanana_id.is_some() && !m.info.no_updates)
            .count();
        if from_gb > 0 {
            ui.horizontal(|ui| {
                if app.mods_ui.checking.is_some() {
                    ui.spinner();
                    ui.label(RichText::new("Checking GameBanana for updates…").size(12.5).color(p.muted));
                } else {
                    let (tone, label) = match updates.len() {
                        0 => (Tone::Ok, "Up to date".to_string()),
                        1 => (Tone::Accent, "1 update".to_string()),
                        n => (Tone::Accent, format!("{n} updates")),
                    };
                    if app.mods_ui.checked.is_some() {
                        widgets::status_line(
                            ui,
                            &p,
                            tone,
                            &label,
                            &format!("{from_gb} mods from GameBanana, checked {}.", crate::pages::saves::ago(app.mods_ui.checked)),
                        );
                    } else {
                        widgets::status_line(ui, &p, Tone::Neutral, "Not checked", &format!("{from_gb} mods from GameBanana. Press Check for updates to ask GameBanana."));
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if updates.len() > 1
                        && hover(
                            widgets::primary_button(ui, &p, &format!("Update all ({})", updates.len()), !running),
                            !running,
                            "Updates every mod listed with an update, three downloads at a time",
                            "Close the game to update",
                        )
                        .clicked()
                    {
                        for (m, g, f) in updates.clone() {
                            request_update(&mut app.mods_ui, m, g, f);
                        }
                    }
                    if widgets::button(ui, &p, "Check for updates", app.mods_ui.checking.is_none()).clicked() {
                        check_updates(&mut app.mods_ui, list);
                    }
                });
            });
            ui.horizontal(|ui| {
                let mut auto = app.config.updates.mods;
                if widgets::toggle(ui, &p, &mut auto).changed() {
                    app.config.updates.mods = auto;
                }
                ui.label(RichText::new("Check automatically when this page opens (asks GameBanana once per launcher start)").size(12.5).color(p.muted));
            });
            if !app.mods_ui.check_failed.is_empty() && app.mods_ui.checking.is_none() {
                ui.label(
                    RichText::new(format!(
                        "Could not read: {}",
                        app.mods_ui.check_failed.join("; ")
                    ))
                    .size(12.0)
                    .color(p.warn),
                );
            }
            ui.add_space(theme::SPACE_S);
        }
        // Code mods whose hook sites the built game lacks (installed or updated since the last build).
        // A problem in a .sites file stops the build: say which file and line before it is pressed.
        if let Some(e) = site_problem.as_deref() {
            ui.label(
                RichText::new(format!("A code mod's hook sites cannot be used: {e}"))
                    .size(12.5)
                    .color(p.bad),
            );
        }
        let stale = site_stale;
        if stale {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Code mods bring hook sites the built game does not have yet: build the game again, or their code will not run.")
                        .size(12.5)
                        .color(p.warn),
                );
                if widgets::button(ui, &p, "Build the game now", !app.busy())
                    .on_disabled_hover_text(crate::i18n::tr("Wait for the current job to finish"))
                    .clicked()
                {
                    app.start(crate::jobs::JobKind::Engine);
                }
            });
        }
        let mut do_update: Option<(Mod, GbMod, GbFile)> = None;
        let mut skip: Option<(Mod, u64)> = None;
        let sort = SORTS
            .iter()
            .find(|(label, _)| *label == sort_label)
            .map(|(_, s)| *s)
            .unwrap_or(Sort::Name);
        for m in visible(list, &query, &kind, sort) {
            let update = updates.iter().find(|(u, _, _)| u.path == m.path);
            let updating = app.mods_ui.updating(m);
            let removing = app.mods_ui.removing(m);
            // The running game holds a switched-on code mod's library: its folder cannot be renamed or
            // moved. One switched on now would only load when the game starts again.
            let held = running && m.has_code;
            // The activation chain for this row: discovered and enabled are the launcher's state now; the stages after that
            // are what the last runtime report said for the same folder.
            let activation = {
                let runtime = app.mods_ui.runtime.as_ref().map(|(_, r)| r);
                let row = runtime.and_then(|r| r.row(&m.name));
                (m.has_code || row.is_some()).then(|| {
                    crate::runtime_report::activation_line(
                        m.enabled,
                        m.has_code,
                        m.has_romfs,
                        row,
                        runtime,
                    )
                })
            };
            // Trinity Core is the bundled runtime component: switching it off
            // would break every mod that uses its bridge, so it is not an
            // ordinary removable mod.
            let runtime = m.kind == mods::Kind::Runtime;
            // A remove click is handled after both columns are drawn: the
            // right column must not borrow the launcher state while the left
            // column still uses it.
            let mut remove_now = false;
            // The action column is laid out first; the text column is limited
            // to what is left of the row, so long compatibility notes wrap
            // beside the buttons instead of running under them.
            egui::Sides::new().shrink_left().wrap().show(
                ui,
                |ui| {
                    ui.horizontal_top(|ui| {
                    let mut on = m.enabled;
                    let toggled = ui
                        .add_enabled_ui(!updating && !removing && !held && !runtime, |ui| widgets::toggle(ui, &p, &mut on))
                        .inner
                        .on_disabled_hover_text(if updating {
                            "Wait for the update to finish"
                        } else if removing {
                            "It is being moved to mods-removed"
                        } else if runtime {
                            "Trinity Core ships with EmblemWeave and stays loaded for the code mods that use it"
                        } else if m.enabled {
                            "Close the game first: it holds this code mod's library"
                        } else {
                            "Close the game first: code mods load when the game starts"
                        })
                        .changed();
                    if toggled && !updating && !removing && !held && !runtime {
                        match mods::set_enabled(m, on) {
                            Ok(_) => app.mods_ui.invalidate_scan(),
                            Err(e) => messages.push((e, Tone::Bad)),
                        }
                    }
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            let title = title_label(
                                ui,
                                RichText::new(&m.info.title)
                                    .font(theme::semibold(14.0))
                                    .color(if m.enabled { p.ink } else { p.muted }),
                            );
                            // A capture run can put the pointer on this title, so
                            // its card is drawn in a screenshot without a mouse.
                            if !app.capture_entered
                                && app
                                    .capture_hover
                                    .as_deref()
                                    .is_some_and(|want| want.eq_ignore_ascii_case(m.info.title.trim()))
                            {
                                app.capture_pointer = Some(title.rect.center());
                            }
                            // Trinity Core is bundled; every other card is the
                            // GameBanana page this install came from, which the
                            // install recorded, so the panel opens without waiting
                            // for a page read.
                            let card = if m.is_trinity_core() {
                                Some((0u64, None))
                            } else {
                                m.info.gamebanana_id.map(|id| (id, Some(installed_seed(m, id))))
                            };
                            if let Some((id, seed)) = card {
                                if title.hovered() || title.has_focus() {
                                    aim_card(app, id, title.rect, title.id, seed, None);
                                }
                            }
                            if let Some((_, g, f)) = update {
                                widgets::pill(ui, &p, &update_label(m, g, f), Tone::Accent).on_hover_text(format!("{}\n{}", f.name, file_meta(f)));
                            }
                        });
                        let mut bits = vec![
                            format!("{} files", m.files),
                            if m.enabled { "enabled".into() } else { "disabled".into() },
                        ];
                        if !m.info.author.is_empty() {
                            bits.push(format!("by {}", m.info.author));
                        }
                        if !m.info.version.is_empty() {
                            bits.push(m.info.version.clone());
                        }
                        if !m.info.variant.is_empty() {
                            bits.push(m.info.variant.clone());
                        }
                        if m.info.gamebanana_id.is_some() && m.installed_at > 0 {
                            bits.push(format!("installed {}", day(m.installed_at)));
                        }
                        if m.info.no_updates && m.info.gamebanana_id.is_some() {
                            bits.push("updates not checked".into());
                        }
                        // Trinity's answer, not the page's own guess: the class and
                        // the reason each part gives. A missing tool is said out
                        // loud rather than replaced by a second opinion.
                        let build = host_build(&mut app.mods_ui);
                        let compat = compat_line(&mut app.mods_ui, &m.path, build.as_deref());
                        match &compat {
                            CompatLine::Pending => bits.push("Trinity: checking…".into()),
                            CompatLine::Failed(e) => bits.push(format!("Trinity: unavailable ({e})")),
                            CompatLine::Ready(info) => {
                                let CompatReady {
                                    label,
                                    state,
                                    source,
                                    host,
                                    selected,
                                    ..
                                } = &**info;
                                let on = if host.is_empty() {
                                    String::new()
                                } else {
                                    format!(" on {host}")
                                };
                                let mut line = format!(
                                    "Trinity: {state} ({label}){on} (from the {source})"
                                );
                                if !selected.is_empty() {
                                    line.push_str(&format!("  ·  {selected}"));
                                }
                                bits.push(line);
                            }
                        }
                        // A code mod whose hook sites the built game lacks still needs
                        // a build: that is a build fact, not a compatibility class.
                        let missing = missing_code
                            .iter()
                            .find(|(name, _)| name == &m.name)
                            .map(|(_, n)| *n);
                        if let Some(n) = missing {
                            bits.push(format!(
                                "needs Build the game ({n} hook site{})",
                                if n == 1 { "" } else { "s" }
                            ));
                        }
                        if m.has_code && !m.is_trinity_core() && m.api == mods::Api::Trinity {
                            bits.push("Trinity / NXP".into());
                        }
                        ui.label(RichText::new(bits.join("  ·  ")).size(12.5).color(p.muted));
                        if let Some(line) = &activation {
                            ui.label(RichText::new(line).size(11.5).color(p.muted)).on_hover_text(
                                "Activation chain: discovered → enabled → loaded → initialized → operational. Discovered and enabled are the launcher's state now (a switch applies at the next start); loaded, initialized and operational are what the runtime reported for the last run.",
                            );
                        }
                        if let CompatLine::Ready(info) = &compat {
                            let CompatReady {
                                reasons,
                                unsupported,
                                dependencies,
                                capabilities,
                                portability,
                                binary_notes,
                                ..
                            } = &**info;
                            let mut why: Vec<String> = Vec::new();
                            for u in unsupported {
                                why.push(format!("not usable: {u}"));
                            }
                            why.extend(reasons.iter().cloned());
                            if !dependencies.is_empty() {
                                why.push(format!("dependencies: {}", dependencies.join(", ")));
                            }
                            if !capabilities.is_empty() {
                                why.push(format!("declared capabilities: {}", capabilities.join(", ")));
                            }
                            for line in portability {
                                why.push(line.clone());
                            }
                            for line in binary_notes {
                                why.push(line.clone());
                            }
                            if !why.is_empty() {
                                ui.label(RichText::new(why.join("  ·  ")).size(11.5).color(p.muted));
                            }
                        }
                    });
                });
                },
                |ui| {
                    // A switched-off code mod is not loaded, so it can go while the game runs.
                    let locked = (held && m.enabled) || runtime;
                    let can_remove = !updating && !removing && !locked;
                    if hover(
                        widgets::button(ui, &p, "Remove", can_remove),
                        can_remove,
                        "Moves the mod to the mods-removed folder",
                        if updating {
                            "Wait for the update to finish"
                        } else if removing {
                            "It is being moved to mods-removed"
                        } else if runtime {
                            "Trinity Core is part of EmblemWeave; it is restored on every start rather than removed"
                        } else {
                            "Close the game first: it holds this code mod's library"
                        },
                    )
                    .clicked()
                    {
                        remove_now = true;
                    }
                    if widgets::button(ui, &p, "Folder", true).clicked() {
                        let _ = crate::platform::open_path(&m.path);
                    }
                    if m.is_trinity_core() {
                        // Trinity Core keeps its two settings in an INI file that might not exist
                        // yet; the native dialog opens defaults either way.
                        settings_button(ui, &p, m, &[]);
                    } else if let Some(files) = settings.get(&m.path) {
                        settings_button(ui, &p, m, files);
                    }
                    if !m.info.source.is_empty() && m.info.source.starts_with("http") {
                        ui.hyperlink_to("Page", &m.info.source);
                    }
                    if removing {
                        ui.spinner();
                        ui.label(RichText::new("Removing…").size(12.5).color(p.muted));
                    } else if updating {
                        ui.spinner();
                        ui.label(RichText::new("Updating…").size(12.5).color(p.muted));
                    } else if let Some((_, g, f)) = update {
                        if widgets::button(ui, &p, "Skip", true)
                            .on_hover_text(crate::i18n::tr("Don't offer this upload again; a newer one will still be offered"))
                            .clicked()
                        {
                            skip = Some((m.clone(), f.date));
                        }
                        if hover(
                            widgets::primary_button(ui, &p, "Update", !running),
                            !running,
                            "Downloads the new version and puts it in this mod's place. Your settings files are kept and the old copy goes to mods-removed.",
                            "Close the game to update",
                        )
                        .clicked()
                        {
                            do_update = Some((m.clone(), g.clone(), f.clone()));
                        }
                    }
                },
            );
            if remove_now {
                // A held folder is retried for a moment: never on the UI thread.
                let gone = m.clone();
                let slot = spawn(move || mods::remove(&gone));
                app.mods_ui
                    .removing
                    .push((m.name.clone(), m.info.title.clone(), slot));
            }
            ui.add_space(4.0);
        }
        if let Some((m, g, f)) = do_update {
            request_update(&mut app.mods_ui, m, g, f);
        }
        if let Some((m, date)) = skip {
            let mut info = m.info.clone();
            info.skip_update = date;
            // Keep the install date: an old copy is dated by this file, which is about to change.
            if info.installed == 0 {
                info.installed = m.installed_at;
            }
            match mods::write_info(&m.path, &info) {
                // The skipped upload must stop showing as an update.
                Ok(_) => app.mods_ui.invalidate_scan(),
                Err(e) => messages.push((e, Tone::Bad)),
            }
        }
        ui.add_space(6.0);
        ui.label(crate::i18n::text(format!(
            "Changes apply the next time the game starts. When two mods change the same file, the one later in the list wins. A code mod is {} that runs inside the game with the game's own rights: install only mods you trust. Close the game before updating a code mod: the running game keeps its library loaded.",
            crate::engine::code_mod_library()
        )).size(12.5).color(p.muted));
    });

    widgets::section(ui, &p, "Runtime", |ui| runtime_section(app, ui, &p));

    // Trinity's information belongs to the Mods page, not to a page of its own:
    // folded, so the installed mods stay the subject of the page.
    crate::pages::trinity::section(
        ui,
        &p,
        &installed,
        &mut app.trinity_ui,
        &mut app.config.updates,
    );
    if app.trinity_ui.take_refresh() {
        app.mods_ui.invalidate_scan();
    }
    if reweaver_present {
        crate::pages::reweaver::section(ui, &p, &mut app.reweaver_ui);
    }

    widgets::section(ui, &p, "Conflicts", |ui| {
        let on = installed.iter().filter(|m| m.enabled).count();
        // A recognized translation patch: its two variants replace the same
        // files, and the release's code patch is tied to one game build.
        for f in &retranslation {
            let (label, detail) = f.message();
            widgets::status_line(ui, &p, Tone::Warn, &label, &detail);
        }
        if retranslation
            .iter()
            .any(|f| matches!(f, crate::retranslation::Finding::BothVariants { .. }))
        {
            // Switching is a rename of each copy's own folder, so the version
            // that is off contributes no file and no code patch.
            let mut pick = None;
            ui.horizontal(|ui| {
                if widgets::button(ui, &p, "Use Honorifics", true).clicked() {
                    pick = Some(crate::retranslation::Variant::Honorifics);
                }
                if widgets::button(ui, &p, "Use No Honorifics", true).clicked() {
                    pick = Some(crate::retranslation::Variant::NoHonorifics);
                }
            });
            if let Some(to) = pick {
                match crate::retranslation::switch(&installed, to) {
                    Ok(_) => {
                        app.mods_ui.invalidate_scan();
                        messages.push((
                            format!("The translation now uses the {} version.", to.label()),
                            Tone::Ok,
                        ));
                    }
                    Err(e) => messages.push((e, Tone::Bad)),
                }
            }
        }
        if !retranslation.is_empty() {
            ui.add_space(theme::SPACE_S);
        }
        if !clashes.is_empty() {
            widgets::status_line(
                ui,
                &p,
                Tone::Warn,
                &format!("{} code mod librar{} loaded twice", clashes.len(), if clashes.len() == 1 { "y" } else { "ies" }),
                "These switched-on code mods ship a library of the same name, most likely two copies of one mod, and both load. Switch one off.",
            );
            egui::Grid::new("code-clash-grid")
                .num_columns(2)
                .spacing([20.0, 6.0])
                .striped(true)
                .show(ui, |ui| {
                    for c in &clashes {
                        ui.label(RichText::new(&c.file).font(theme::mono(11.5)).color(p.body));
                        ui.label(RichText::new(c.mods.join("  ·  ")).size(12.0).color(p.warn));
                        ui.end_row();
                    }
                });
            ui.add_space(theme::SPACE_S);
        }
        // A pair of translation variants shares hundreds of files. The warning
        // above already names both copies and offers the switch, so listing
        // every file again would repeat one sentence hundreds of times and make
        // the page crawl. Only the other shared files are listed and composed.
        let listed = listed_conflicts(&shared, &variants);
        for (title, why) in &inactive_overlays {
            widgets::status_line(
                ui,
                &p,
                Tone::Warn,
                &format!("{}: its RomFS overlay was left out in the last run", title),
                &format!("Its code mod is not active ({why}), so the runtime applied none of its files; the collisions below may not happen until it loads again."),
            );
        }
        if !inactive_overlays.is_empty() {
            ui.add_space(theme::SPACE_S);
        }
        if !shared.is_empty() && listed.is_empty() {
            return;
        }
        if shared.is_empty() {
            widgets::status_line(
                ui,
                &p,
                Tone::Ok,
                "No file is replaced twice",
                &format!("{on} mods are on and none of them ships a file another one ships."),
            );
            return;
        }
        // What the shared files come to, instead of only that name order
        // decides them: the same composition Trinity's ModWeave performs, run
        // once per file against the player's own copy of it.
        let mut composed = 0;
        let mut refused = 0;
        for c in &listed {
            match app.mods_ui.woven.get(&c.file) {
                Some(crate::modweave::Outcome::Composed { .. }) => composed += 1,
                Some(crate::modweave::Outcome::Refused { .. }) => refused += 1,
                _ => {}
            }
        }
        let files = format!(
            "{} shared file{}",
            listed.len(),
            if listed.len() == 1 { "" } else { "s" }
        );
        if composed + refused == 0 {
            // No composition ran: the tool, the game's own copy or a mod's copy
            // is missing. The page says which, and keeps the warning it can
            // stand behind until there is a result.
            let why = listed
                .iter()
                .find_map(|c| match app.mods_ui.woven.get(&c.file) {
                    Some(crate::modweave::Outcome::Unavailable(why)) => Some(why.clone()),
                    _ => None,
                });
            let detail = match why {
                Some(why) => format!("The game loads its mods in name order, so for these files the last mod wins. The launcher did not compose them: {why}."),
                None => "The game loads its mods in name order, so for these files the last mod wins. Composing them with Trinity's ModWeave now…".to_string(),
            };
            widgets::status_line(ui, &p, Tone::Warn, &files, &detail);
        } else if refused == 0 {
            widgets::status_line(
                ui,
                &p,
                Tone::Ok,
                &files,
                "Every mod's changes fit together: trinity-modweave composed each file, so none of them is decided by name order.",
            );
        } else if composed == 0 {
            widgets::status_line(
                ui,
                &p,
                Tone::Warn,
                &files,
                &if refused == 1 {
                    "trinity-modweave refused the shared file: the mods cannot be applied together as they are, and the reason is under it. Switch one off to decide it yourself.".to_string()
                } else {
                    format!("trinity-modweave refused {refused} shared files: the mods cannot be applied together as they are, and the reason is under each file. Switch one off to decide it yourself.")
                },
            );
        } else {
            widgets::status_line(
                ui,
                &p,
                Tone::Warn,
                &files,
                &format!("trinity-modweave composed {composed} and refused {refused}: the reason is under each refused file. Switch one off to decide it yourself."),
            );
        }
        ui.add_space(theme::SPACE_S);
        egui::ScrollArea::vertical().id_salt("conflicts").max_height(crate::widgets::list_height(ui, 0.3)).show(ui, |ui| {
            for c in &listed {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&c.file).font(theme::mono(11.5)).color(p.body));
                    ui.label(RichText::new(c.mods.join("  ›  ")).size(11.5).color(p.muted));
                });
                match app.mods_ui.woven.get(&c.file) {
                    Some(crate::modweave::Outcome::Composed { mods, applied, .. }) => {
                        ui.label(
                            RichText::new(format!(
                                "Composed: {} change{} from {}",
                                applied.len(),
                                if applied.len() == 1 { "" } else { "s" },
                                mods.join(", ")
                            ))
                            .size(12.0)
                            .color(p.ok),
                        );
                        for line in crate::modweave::summary(applied) {
                            ui.label(RichText::new(line).size(11.5).color(p.muted));
                        }
                    }
                    Some(crate::modweave::Outcome::Refused { reason, conflicts, applied }) => {
                        // The outcome belongs in the refusal's own sentence: the file
                        // is decided by name order again, and saying so here keeps the
                        // answer in one place the reader cannot miss.
                        // The engine's sentence has no closing stop of its own, so one
                        // is added unless it already ends in punctuation.
                        let reason = reason.trim_end();
                        let stop = if reason.ends_with('.') || reason.ends_with('!') || reason.ends_with('?') { "" } else { "." };
                        let tail = if applied.is_empty() {
                            " No mod's changes are applied: the file keeps the copy the last mod in name order ships.".to_string()
                        } else {
                            format!(" {} change{} would still apply.", applied.len(), if applied.len() == 1 { "" } else { "s" })
                        };
                        ui.label(RichText::new(format!("Refused: {reason}{stop}{tail}")).size(12.0).color(p.bad));
                        for note in conflicts.iter().filter(|n| !n.detail.is_empty() && n.detail != *reason).take(3) {
                            ui.label(RichText::new(format!("{}: {}", note.kind, note.detail)).size(11.5).color(p.muted));
                        }
                        for line in crate::modweave::summary(applied) {
                            ui.label(RichText::new(line).size(11.5).color(p.muted));
                        }
                    }
                    Some(crate::modweave::Outcome::Unavailable(why)) => {
                        ui.label(RichText::new(format!("Not composed: {why}")).size(11.5).color(p.muted));
                    }
                    None => {
                        ui.label(RichText::new("Composing…").size(11.5).color(p.muted));
                    }
                }
                ui.add_space(6.0);
            }
        });
    });

    widgets::section(ui, &p, "Profiles", |ui| {
        ui.label(
            RichText::new("A profile is a set of mods to switch on together, so a whole setup can be swapped without touching each mod.")
                .size(12.5)
                .color(p.muted),
        );
        ui.add_space(theme::SPACE_S);
        let mut apply = None;
        let mut overwrite = None;
        let mut delete = None;
        for (i, prof) in app.config.profiles.iter().enumerate() {
            let on = prof
                .enabled
                .iter()
                .filter(|n| {
                    installed
                        .iter()
                        .any(|m| m.name.eq_ignore_ascii_case(n) && m.enabled)
                })
                .count();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&prof.name)
                        .font(theme::semibold(13.5))
                        .color(p.ink),
                );
                ui.label(
                    RichText::new(format!("{on} of {} mods on", installed.len()))
                        .size(12.0)
                        .color(p.muted),
                );
                if app.config.profile.eq_ignore_ascii_case(&prof.name) {
                    widgets::pill(ui, &p, "applied", Tone::Accent);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(ui, &p, "Delete", true).clicked() {
                        delete = Some(i);
                    }
                    if widgets::button(ui, &p, "Update", true)
                        .on_hover_text(crate::i18n::tr(
                            "Save the mods that are on now into this profile",
                        ))
                        .clicked()
                    {
                        overwrite = Some(i);
                    }
                    if widgets::button(ui, &p, "Apply", true).clicked() {
                        apply = Some(i);
                    }
                });
            });
            ui.add_space(2.0);
        }
        if app.config.profiles.is_empty() {
            ui.label(RichText::new("No profiles yet.").size(12.5).color(p.muted));
        }
        ui.add_space(theme::SPACE_S);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut app.mods_ui.profile_name)
                    .hint_text(crate::i18n::tr("Profile name"))
                    .desired_width(220.0),
            );
            let named = !app.mods_ui.profile_name.trim().is_empty();
            if widgets::button(ui, &p, "Save the mods that are on", named).clicked() {
                let name = app.mods_ui.profile_name.trim().to_string();
                // The bundled runtime component is always on; a profile does not
                // need to name it (and loading an older profile must not switch it).
                let enabled: Vec<String> = installed
                    .iter()
                    .filter(|m| m.enabled && m.kind != mods::Kind::Runtime)
                    .map(|m| m.name.clone())
                    .collect();
                match app
                    .config
                    .profiles
                    .iter_mut()
                    .find(|x| x.name.eq_ignore_ascii_case(&name))
                {
                    Some(existing) => existing.enabled = enabled,
                    None => app.config.profiles.push(crate::config::ModProfile {
                        name: name.clone(),
                        enabled,
                    }),
                }
                app.config.profile = name.clone();
                app.mods_ui.profile_name.clear();
                messages.push((format!("Saved the mods that are on as {name}"), Tone::Ok));
            }
        });

        if let Some(i) = apply {
            let want = app.config.profiles[i].enabled.clone();
            let wanted = |m: &Mod| want.iter().any(|w| w.eq_ignore_ascii_case(&m.name));
            // A mod being updated or removed keeps its state until that is done, and while the
            // game runs no code mod is switched: it holds a switched-on one's library, and one
            // switched on would only load when the game starts again.
            let busy = |m: &Mod| app.mods_ui.updating(m) || app.mods_ui.removing(m);
            let updating = installed
                .iter()
                .filter(|m| busy(m) && wanted(m) != m.enabled)
                .count();
            let held = installed
                .iter()
                .filter(|m| !busy(m) && running && m.has_code && wanted(m) != m.enabled)
                .count();
            let free: Vec<Mod> = installed
                .iter()
                .filter(|m| !busy(m) && !(running && m.has_code))
                .cloned()
                .collect();
            let (n, failed) = mods::apply_profile(&free, &want);
            app.mods_ui.invalidate_scan();
            let mut left = Vec::new();
            if updating > 0 {
                left.push(format!("{updating} being updated or removed"));
            }
            if held > 0 {
                left.push(format!(
                    "{held} code mod{} (close the game first)",
                    if held == 1 { "" } else { "s" }
                ));
            }
            let partial = !left.is_empty() || !failed.is_empty();
            let left = if left.is_empty() {
                String::new()
            } else {
                format!(" ({} left as they are)", left.join(", "))
            };
            let name = app.config.profiles[i].name.clone();
            if !partial {
                app.config.profile = name.clone();
                messages.push((format!("Applied {name}: {n} mods changed"), Tone::Ok));
            } else {
                // Only a profile that is wholly on is shown as applied.
                let failed = if failed.is_empty() {
                    String::new()
                } else {
                    format!("; could not switch: {}", failed.join("; "))
                };
                messages.push((format!("{name} applied in part, so it is not marked as applied: {n} mods changed{left}{failed}"), Tone::Warn));
            }
        }
        if let Some(i) = overwrite {
            let enabled: Vec<String> = installed
                .iter()
                .filter(|m| m.enabled)
                .map(|m| m.name.clone())
                .collect();
            app.config.profiles[i].enabled = enabled;
            messages.push((format!("Updated {}", app.config.profiles[i].name), Tone::Ok));
        }
        if let Some(i) = delete {
            let gone = app.config.profiles.remove(i);
            if app.config.profile.eq_ignore_ascii_case(&gone.name) {
                app.config.profile.clear();
            }
            messages.push((format!("Removed {}", gone.name), Tone::Ok));
        }
    });

    widgets::section(ui, &p, "Add a mod", |ui| {
        // Drag and drop. egui reports the drag for the window, not for a widget, and only the page on screen draws,
        // so this page is the target: a file dragged from Explorer lands here. The drop is read once, in this closure.
        let hovering = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        let mut dropped: Vec<PathBuf> = std::mem::take(&mut app.mods_ui.pending_drop);
        dropped.extend(dropped_paths(ui.ctx()));
        let mut browse = false;
        let target = egui::Frame::new()
            .fill(if hovering { theme::alpha(p.accent, 20) } else { p.panel_hi })
            .stroke(egui::Stroke::new(1.0_f32, if hovering { p.accent } else { p.line }))
            .corner_radius(egui::CornerRadius::same(theme::RADIUS_S))
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(if hovering { "Drop to install" } else { "Drop mod archives here" })
                            .font(theme::semibold(13.0))
                            .color(if hovering { p.accent } else { p.ink }),
                    );
                    ui.label(
                        RichText::new("ZIP, 7z, RAR, TAR, TAR.GZ, a folder, or an IPS, IPS32 or PCHTXT patch. Several at once install one after another.")
                            .size(11.5)
                            .color(p.muted),
                    );
                });
                ui.add_space(2.0);
                ui.label(
                    RichText::new("Click here to choose one instead; the buttons below do the same, and take the keyboard.")
                        .size(11.0)
                        .color(p.muted),
                );
            });
        if target
            .response
            .interact(egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            browse = true;
        }
        if browse {
            if let Some(f) = crate::pickers::FileDialog::new()
                .add_filter("Mod archive or patch", &MOD_FILES)
                .pick_file()
            {
                install_from_path(app, f);
            }
        }
        for path in dropped {
            if installable(&path) {
                install_from_path(app, path);
            } else {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                messages.push((
                    format!("{name} is not a mod archive: drop a ZIP, 7z, RAR, TAR or TAR.GZ, or a folder, or choose one with the button"),
                    Tone::Warn,
                ));
            }
        }
        ui.add_space(theme::SPACE_S);
        ui.horizontal(|ui| {
            if widgets::button(ui, &p, "From archive…", true).clicked() {
                if let Some(f) = crate::pickers::FileDialog::new()
                    .add_filter("Mod archive or patch", &MOD_FILES)
                    .pick_file()
                {
                    install_from_path(app, f);
                }
            }
            if widgets::button(ui, &p, "From folder…", true).clicked() {
                if let Some(f) = crate::pickers::FileDialog::new().pick_folder() {
                    install_from_path(app, f);
                }
            }
            if widgets::button(ui, &p, "Open mods folder", true).clicked() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = crate::platform::open_folder(&dir);
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            // While a question is open, keys go to the dialog, not to this field behind it.
            ui.add_enabled(
                !app.mods_ui.asking(),
                egui::TextEdit::singleline(&mut app.mods_ui.link)
                    .hint_text(crate::i18n::tr("https://gamebanana.com/mods/…"))
                    .desired_width(320.0),
            );
            let id = mods::gb_id(&app.mods_ui.link);
            if widgets::button(
                ui,
                &p,
                "Install from GameBanana",
                id.is_some_and(|i| !app.mods_ui.working_on(i)),
            )
            .clicked()
            {
                let id = id.unwrap();
                app.mods_ui
                    .fetching
                    .push((id, spawn(move || mods::gb_mod(id))));
                app.mods_ui.link.clear();
            }
        });
        let fetching = app.mods_ui.fetching.len();
        if fetching > 0 {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "Reading {fetching} mod page{} on GameBanana…",
                    if fetching == 1 { "" } else { "s" }
                ));
            });
        }
        for j in &app.mods_ui.jobs {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if j.update.is_some() {
                    format!("Updating {}…", j.name)
                } else {
                    format!("Installing {}…", j.name)
                });
            });
        }
        for (m, _, _) in &app.mods_ui.queued {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new(format!("Waiting to update {}…", m.info.title)).color(p.muted),
                );
            });
        }
        if !app.mods_ui.asks.is_empty() {
            ui.label(
                RichText::new(format!(
                    "{} waiting for your choice.",
                    app.mods_ui.asks.len()
                ))
                .size(12.5)
                .color(p.warn),
            );
        }
    });

    widgets::section(ui, &p, "GameBanana", |ui| {
        crate::pages::reweaver::install_row(ui, &p, &mut app.reweaver_ui);
        ui.add_space(theme::SPACE_S);
        ensure_gb_meta_load(&mut app.mods_ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Fire Emblem: Fortune's Weave community submissions.").color(p.body),
            );
            if widgets::button(
                ui,
                &p,
                if app.mods_ui.gb_loaded {
                    "Refresh"
                } else {
                    "Load list"
                },
                app.mods_ui.listing.is_none(),
            )
            .clicked()
            {
                // The file lists read before may be out of date: read them again when needed.
                app.mods_ui.pages.clear();
                reload_gb_filters(&mut app.mods_ui);
            }
            if widgets::button(
                ui,
                &p,
                "Refresh categories",
                app.mods_ui.gb_meta_loading.is_none(),
            )
            .clicked()
            {
                refresh_gb_meta(&mut app.mods_ui);
            }
            ui.hyperlink_to(
                "Open on gamebanana.com",
                format!(
                    "https://gamebanana.com/mods/games/{}",
                    mods::GAMEBANANA_GAME
                ),
            );
        });
        if app.mods_ui.gb_meta_loading.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Loading GameBanana categories…")
                        .size(12.0)
                        .color(p.muted),
                );
            });
        }
        if let Some(err) = app.mods_ui.gb_meta_error.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("GameBanana categories: {err}"))
                        .size(12.0)
                        .color(p.warn),
                );
                if widgets::button(ui, &p, "Retry", app.mods_ui.gb_meta_loading.is_none()).clicked()
                {
                    refresh_gb_meta(&mut app.mods_ui);
                }
            });
        }
        let mut search = app.mods_ui.gb_search.clone();
        let mut kind = app.mods_ui.gb_kind;
        let mut category = app.mods_ui.gb_category;
        let mut subcategory = app.mods_ui.gb_subcategory;
        let mut sort = app.mods_ui.gb_sort;
        let mut updated = app.mods_ui.gb_updated;
        let mut featured = app.mods_ui.gb_featured;
        let meta_categories = app
            .mods_ui
            .gb_meta
            .as_ref()
            .map(|m| m.categories.clone())
            .unwrap_or_default();
        let meta_types = app
            .mods_ui
            .gb_meta
            .as_ref()
            .map(|m| m.types.clone())
            .unwrap_or_else(|| {
                vec![mods::GbTypeInfo {
                    kind: mods::GbType::Mod,
                    item_count: 0,
                }]
            });
        let subcats = category
            .and_then(|id| app.mods_ui.gb_subcats.get(&id).cloned())
            .unwrap_or_default();
        let mut search_enter = false;
        let mut clear_clicked = false;
        let active_before = gb_filters_active(&app.mods_ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Search").size(12.0).color(p.muted));
            let res = ui.add_enabled(
                !app.mods_ui.asking(),
                egui::TextEdit::singleline(&mut search)
                    .hint_text(crate::i18n::tr("Title, author, category"))
                    .desired_width(210.0),
            );
            if res.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                search_enter = true;
            }
            ui.label(RichText::new("Type").size(12.0).color(p.muted));
            egui::ComboBox::from_id_salt("gb-type")
                .selected_text(kind.label())
                .width(100.0)
                .show_ui(ui, |ui| {
                    for info in &meta_types {
                        let label = if info.item_count > 0 {
                            format!("{} ({})", info.kind.label(), info.item_count)
                        } else {
                            info.kind.label().to_string()
                        };
                        ui.selectable_value(&mut kind, info.kind, label);
                    }
                });
            if kind == mods::GbType::Mod {
                ui.label(RichText::new("Category").size(12.0).color(p.muted));
                let cat_text = category
                    .and_then(|id| meta_categories.iter().find(|c| c.id == id))
                    .map(|c| {
                        if c.item_count > 0 {
                            format!("{} ({})", c.name, c.item_count)
                        } else {
                            c.name.clone()
                        }
                    })
                    .unwrap_or_else(|| "All categories".into());
                egui::ComboBox::from_id_salt("gb-category")
                    .selected_text(cat_text)
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut category, None, "All categories");
                        for c in &meta_categories {
                            let label = if c.item_count > 0 {
                                format!("{} ({})", c.name, c.item_count)
                            } else {
                                c.name.clone()
                            };
                            ui.selectable_value(&mut category, Some(c.id), label);
                        }
                    });
                ui.label(RichText::new("Subcategory").size(12.0).color(p.muted));
                let cat_info = category.and_then(|id| meta_categories.iter().find(|c| c.id == id));
                let sub_enabled =
                    cat_info.is_some_and(|c| c.subcategory_count > 0) && !subcats.is_empty();
                let sub_text = subcategory
                    .and_then(|id| subcats.iter().find(|s| s.id == id))
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| "All subcategories".into());
                ui.add_enabled_ui(sub_enabled, |ui| {
                    egui::ComboBox::from_id_salt("gb-subcategory")
                        .selected_text(sub_text)
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut subcategory, None, "All subcategories");
                            for s in &subcats {
                                let label = if s.item_count > 0 {
                                    format!("{} ({})", s.name, s.item_count)
                                } else {
                                    s.name.clone()
                                };
                                ui.selectable_value(&mut subcategory, Some(s.id), label);
                            }
                        });
                });
                if let Some(c) = cat_info {
                    if c.subcategory_count > 0 {
                        if app
                            .mods_ui
                            .gb_sub_loading
                            .as_ref()
                            .is_some_and(|(id, _)| *id == c.id)
                        {
                            ui.spinner();
                        } else if let Some((_, err)) = app
                            .mods_ui
                            .gb_sub_error
                            .as_ref()
                            .filter(|(id, _)| *id == c.id)
                        {
                            ui.label(
                                RichText::new(format!("Subcategories unavailable: {err}"))
                                    .size(11.5)
                                    .color(p.warn),
                            );
                            if widgets::button(ui, &p, "Retry", true).clicked() {
                                app.mods_ui.gb_sub_error = None;
                                ensure_gb_subcategories(&mut app.mods_ui);
                            }
                        }
                    } else {
                        ui.label(
                            RichText::new("No subcategories in this category")
                                .size(11.5)
                                .color(p.muted),
                        );
                    }
                }
            }
            ui.label(RichText::new("Last updated").size(12.0).color(p.muted));
            egui::ComboBox::from_id_salt("gb-updated")
                .selected_text(updated.label())
                .width(145.0)
                .show_ui(ui, |ui| {
                    for u in mods::GbUpdatedWithin::ALL {
                        ui.selectable_value(&mut updated, u, u.label());
                    }
                });
            ui.label(RichText::new("Sort").size(12.0).color(p.muted));
            egui::ComboBox::from_id_salt("gb-sort")
                .selected_text(sort.label())
                .width(150.0)
                .show_ui(ui, |ui| {
                    for s in mods::GbSort::ALL {
                        ui.selectable_value(&mut sort, s, s.label());
                    }
                });
            ui.add_enabled_ui(!app.mods_ui.asking(), |ui| {
                ui.checkbox(&mut featured, "Featured only");
            });
            if widgets::button(ui, &p, "Clear filters", active_before).clicked() {
                clear_clicked = true;
            }
        });
        let old_kind = app.mods_ui.gb_kind;
        let mut filters_changed = false;
        let mut kind_changed = false;
        let mut category_changed = false;
        if kind != old_kind {
            app.mods_ui.gb_kind = kind;
            app.mods_ui.gb_category = None;
            app.mods_ui.gb_subcategory = None;
            app.mods_ui.gb_sub_error = None;
            filters_changed = true;
            kind_changed = true;
        } else if category != app.mods_ui.gb_category {
            app.mods_ui.gb_category = category;
            app.mods_ui.gb_subcategory = None;
            app.mods_ui.gb_sub_error = None;
            filters_changed = true;
            category_changed = true;
        } else if subcategory != app.mods_ui.gb_subcategory {
            app.mods_ui.gb_subcategory = subcategory;
            filters_changed = true;
        }
        if sort != app.mods_ui.gb_sort {
            app.mods_ui.gb_sort = sort;
            filters_changed = true;
        }
        if updated != app.mods_ui.gb_updated {
            app.mods_ui.gb_updated = updated;
            filters_changed = true;
        }
        if featured != app.mods_ui.gb_featured {
            app.mods_ui.gb_featured = featured;
            filters_changed = true;
        }
        if clear_clicked {
            reset_gb_filters(&mut app.mods_ui);
            filters_changed = true;
            kind_changed = false;
            category_changed = false;
        } else if search != app.mods_ui.gb_search {
            app.mods_ui.gb_search = search;
            if search_enter {
                reload_gb_filters(&mut app.mods_ui);
                filters_changed = false;
            } else {
                app.mods_ui.gb_search_due = Some(std::time::Instant::now() + GB_SEARCH_DEBOUNCE);
                ui.ctx().request_repaint_after(GB_SEARCH_DEBOUNCE);
            }
        }
        if filters_changed {
            if app.mods_ui.gb_kind != mods::GbType::Mod {
                app.mods_ui.gb_category = None;
                app.mods_ui.gb_subcategory = None;
            }
            reload_gb_filters(&mut app.mods_ui);
        }
        if kind_changed || category_changed || clear_clicked || app.mods_ui.gb_category.is_some() {
            ensure_gb_subcategories(&mut app.mods_ui);
        }
        if gb_filters_active(&app.mods_ui) {
            let summary = gb_active_summary(&app.mods_ui);
            ui.label(
                RichText::new(format!("Active filters: {}", summary.join(" · ")))
                    .size(12.0)
                    .color(p.muted),
            );
        } else if app
            .mods_ui
            .gb_meta
            .as_ref()
            .is_some_and(|m| m.categories.is_empty())
        {
            ui.label(
                RichText::new("GameBanana returned no categories for this game.")
                    .size(12.0)
                    .color(p.muted),
            );
        }
        if app.mods_ui.listing.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Loading GameBanana…")
                        .size(12.5)
                        .color(p.muted),
                );
            });
        }
        if let Some(err) = app.mods_ui.gb_error.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("GameBanana could not load this list: {err}"))
                        .size(12.0)
                        .color(p.bad),
                );
                if widgets::button(ui, &p, "Retry", app.mods_ui.listing.is_none()).clicked() {
                    start_gb_request(&mut app.mods_ui);
                }
            });
        }
        if app.mods_ui.gb_loaded && app.mods_ui.listing.is_none() && app.mods_ui.gb_error.is_none()
        {
            if let Some(total) = app.mods_ui.gb_total {
                let shown = app.mods_ui.browse.len();
                let count = if shown < total {
                    format!(
                        "{shown} of {total} GameBanana result{} shown",
                        if total == 1 { "" } else { "s" }
                    )
                } else {
                    format!(
                        "{total} GameBanana result{}",
                        if total == 1 { "" } else { "s" }
                    )
                };
                ui.label(RichText::new(count).size(12.5).color(p.muted));
            } else {
                ui.label(
                    RichText::new(format!(
                        "{} shown · complete result count unavailable",
                        app.mods_ui.browse.len()
                    ))
                    .size(12.5)
                    .color(p.muted),
                );
            }
            if let Some(notice) = app.mods_ui.gb_notice.clone() {
                ui.label(RichText::new(notice).size(12.0).color(p.warn));
            }
            if app.mods_ui.browse.is_empty() {
                ui.label(
                    RichText::new(if gb_filters_active(&app.mods_ui) {
                        "No GameBanana submissions match these filters."
                    } else {
                        "No GameBanana submissions were found for this game."
                    })
                    .size(12.5)
                    .color(p.muted),
                );
            }
        }
        let mut fetch: Option<u64> = None;
        let mut update: Option<(Mod, GbMod, GbFile)> = None;
        let mut another: Option<u64> = None;
        let mut again = app.mods_ui.again;
        let mut card: Option<(GbMod, egui::Rect, egui::Id)> = None;
        // Just past the controls of the row that opened the card. Measured on
        // that row alone: the widest row on the page (the "Install a second
        // copy?" prompt) used to decide it for every row, which opened short
        // rows' cards far to their right.
        let mut card_x: Option<f32> = None;
        // The same row's top: a card opening upward clears the whole row,
        // controls included, not just the title's own line.
        let mut card_top: Option<f32> = None;
        let mut capture_at: Option<egui::Pos2> = None;
        // Where the rows begin, so the card can be kept inside them once the
        // grid has drawn.
        let rows_top = ui.cursor().top();
        egui::Grid::new("gb").num_columns(4).spacing([14.0, 6.0]).striped(true).show(ui, |ui| {
            for m in &app.mods_ui.browse {
                // Set by the title cell, read by the control cell: whether this
                // is the row the card belongs to.
                let mut hovered = false;
                ui.vertical(|ui| {
                    ui.set_min_width(460.0);
                    // The link color every other link on the page uses, so a
                    // listing's name reads as something that opens.
                    let title = ui.hyperlink_to(
                        RichText::new(&m.name).font(theme::semibold(13.5)).color(p.accent_hi),
                        &m.url,
                    );
                    // A capture run can rest the pointer on a listing row's name,
                    // so its card is drawn in a screenshot without a mouse.
                    if !app.capture_entered
                        && app.capture_hover.as_deref().is_some_and(|want| want.eq_ignore_ascii_case(m.name.trim()))
                    {
                        capture_at = Some(title.rect.center());
                    }
                    // The same preview panel an installed row uses: resting on
                    // the name opens it with what the feed already says, and
                    // the page read fills in the summary and preview image.
                    if m.id != 0 && (title.hovered() || title.has_focus()) {
                        card = Some((card_seed(m), title.rect, title.id));
                        hovered = true;
                    }
                    let mut meta_line = format!(
                        "{} by {}{}",
                        m.kind,
                        m.author,
                        if m.version.is_empty() {
                            String::new()
                        } else {
                            format!(", {}", m.version)
                        }
                    );
                    let mut bits = Vec::new();
                    if m.featured {
                        bits.push("Featured".to_string());
                    }
                    if let Some(ts) = m.updated_at {
                        bits.push(format!("Updated {}", day(ts)));
                    }
                    if !m.category.is_empty() {
                        if !m.subcategory.is_empty() {
                            bits.push(format!("{} / {}", m.category, m.subcategory));
                        } else {
                            bits.push(m.category.clone());
                        }
                    }
                    if !bits.is_empty() {
                        meta_line.push_str(" · ");
                        meta_line.push_str(&bits.join(" · "));
                    }
                    ui.label(RichText::new(meta_line).size(12.0).color(p.muted));
                });
                // The card hides a count it does not have, and the GameBanana feed omits
                // `_nLikeCount` for some entries: the row agrees with the card instead of
                // claiming ♥ 0 for a mod the feed did not count.
                ui.label(RichText::new(if m.likes > 0 { format!("♥ {}", m.likes) } else { String::new() }).color(p.muted));
                let mine: Vec<&Mod> = installed.iter().filter(|x| x.info.gamebanana_id == Some(m.id)).collect();
                let newer = mine.iter().filter(|x| !app.mods_ui.updating(x)).find_map(|x| update_of(&app.mods_ui.remote, x).map(|(g, f)| ((*x).clone(), g.clone(), f)));
                let working = app.mods_ui.working_on(m.id);
                // A capture run can show this row's "Install a second copy?"
                // prompt without a click: `--confirm` names the row, and asking
                // here keeps the prompt up for as long as the run needs it.
                if app.capture_confirm.as_deref().is_some_and(|want| want.eq_ignore_ascii_case(m.name.trim())) {
                    again = Some(Again { id: m.id, started: STARTED.load(std::sync::atomic::Ordering::Relaxed) });
                }
                if newer.is_some() {
                    widgets::pill(ui, &p, "Update available", Tone::Accent);
                } else if !mine.is_empty() {
                    widgets::pill(ui, &p, "Installed", Tone::Ok);
                } else {
                    ui.label("");
                }
                // The control cell is drawn in its own child ui so its rectangle
                // is this row's alone.
                let control = ui.scope(|ui| {
                if working {
                    ui.spinner();
                } else if let Some(u) = newer {
                    if hover(widgets::primary_button(ui, &p, "Update", !running), !running, "Downloads the new version and puts it in the installed copy's place", "Close the game to update").clicked() {
                        update = Some(u);
                    }
                } else if m.kind == "Mod" {
                    let row = Row::of(app.mods_ui.pages.get(&m.id).map(|(_, f)| f.as_slice()));
                    if mine.is_empty() {
                        if widgets::button(ui, &p, "Install", true).clicked() {
                            fetch = Some(m.id);
                        }
                    } else if row == Row::Another {
                        // Its page has several current files: the file picker asks, marking the installed ones.
                        if widgets::button(ui, &p, row.label(), true)
                            .on_hover_text(crate::i18n::tr("Choose more files of this mod's page; the ones you have are marked (installed)"))
                            .clicked()
                        {
                            another = Some(m.id);
                            if again.is_some_and(|a| a.id == m.id) {
                                again = None;
                            }
                        }
                    } else if again.is_some_and(|a| a.id == m.id) {
                        // Asked first: the rows move when an install ends, and one click
                        // meant for another row must not install a second copy.
                        ui.horizontal(|ui| {
                            if widgets::primary_button(ui, &p, "Install a second copy?", true)
                                .on_hover_text(crate::i18n::tr("Installs another copy or another file of this mod beside the one you have. A copy of a mod that is on comes in switched off."))
                                .clicked()
                            {
                                fetch = Some(m.id);
                                again = None;
                            }
                            if widgets::button(ui, &p, "No", true).clicked() {
                                again = None;
                            }
                        });
                    } else if widgets::button(ui, &p, row.label(), true)
                        .on_hover_text(crate::i18n::tr("Installs another copy or another file of this mod beside the one you have; asks first"))
                        .clicked()
                    {
                        again = Some(Again { id: m.id, started: STARTED.load(std::sync::atomic::Ordering::Relaxed) });
                    }
                } else {
                    ui.label(RichText::new("a tool, not a mod").size(12.0).color(p.muted));
                }
                });
                // The card opens just past the controls of the row that holds
                // it, so it sits beside that row rather than beside the widest
                // one on the page.
                if hovered {
                    card_x = Some(control.response.rect.right() + 10.0);
                    let title_top = card.as_ref().map(|c| c.1.top()).unwrap_or(f32::INFINITY);
                    card_top = Some(control.response.rect.top().min(title_top));
                }
                ui.end_row();
            }
        });
        // The list's own rectangle: from where the grid began to where it
        // ended, before the More button and the note under the rows.
        let rows = egui::Rect::from_min_max(
            egui::pos2(ui.min_rect().left(), rows_top),
            egui::pos2(ui.min_rect().right(), ui.min_rect().bottom()),
        );
        app.mods_ui.again = again;
        if let Some(at) = capture_at {
            app.capture_pointer = Some(at);
        }
        if let Some((m, anchor, title)) = card {
            let x = card_x.unwrap_or_else(|| anchor.right() + 10.0);
            let top = card_top.unwrap_or(anchor.top());
            aim_card(
                app,
                m.id,
                anchor,
                title,
                Some(m),
                Some(Beside { x, top, rows }),
            );
        }
        if let Some((m, files)) = another.and_then(|id| app.mods_ui.pages.get(&id).cloned()) {
            app.mods_ui.asks.push_back(file_ask(m, files, &installed));
        }
        if let Some(id) = fetch {
            app.mods_ui
                .fetching
                .push((id, spawn(move || mods::gb_mod(id))));
        }
        if let Some((m, g, f)) = update {
            request_update(&mut app.mods_ui, m, g, f);
        }
        if app.mods_ui.gb_has_more
            && widgets::button(ui, &p, "More", app.mods_ui.listing.is_none()).clicked()
        {
            if let Some(all) = app.mods_ui.gb_local_matches.clone() {
                let next_page = app.mods_ui.page.saturating_add(1);
                let page_size = mods::GB_LIST_PER_PAGE as usize;
                let start = (next_page.saturating_sub(1) as usize).saturating_mul(page_size);
                let more: Vec<GbMod> = all.iter().skip(start).take(page_size).cloned().collect();
                app.mods_ui.page = next_page;
                app.mods_ui.browse.extend(more);
                app.mods_ui.gb_has_more = app.mods_ui.browse.len() < all.len();
            } else {
                app.mods_ui.page = app.mods_ui.page.saturating_add(1);
                start_gb_request(&mut app.mods_ui);
            }
        }
        ui.add_space(4.0);
        ui.label(RichText::new(format!(
            "Mods are made by their authors and installed as they are; code mods made for this engine ({}) load at start, but .ips / .pchtxt patches cannot apply.",
            crate::engine::code_mod_example()
        )).size(12.5).color(p.muted));
    });

    // After every row on the page: a card opened from the GameBanana list is
    // anchored and drawn in the same frame as the row that opened it, and its
    // 320 ms wait requests the repaint that shows it once the pointer rests.
    draw_hover_card(app, ui.ctx(), &p);
    crate::trinity_settings::show(app, ui.ctx(), &p);

    for (text, tone) in messages {
        app.notify(text, tone);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(id: u64) -> Mod {
        Mod {
            path: PathBuf::from("x"),
            name: "x".into(),
            enabled: true,
            info: mods::Info {
                title: "x".into(),
                gamebanana_id: Some(id),
                ..mods::Info::default()
            },
            files: 1,
            has_romfs: true,
            has_exefs: false,
            has_code: false,
            has_patches: false,
            plugin: None,
            kind: mods::Kind::RomFs,
            api: mods::Api::Unknown,
            has_plugin_manifest: false,
            has_mod_manifest: false,
            installed_at: 0,
        }
    }

    /// A row built for the list tests: its title, what the scan found and when it was installed are what the
    /// controls look at.
    fn row(title: &str, author: &str, kind: mods::Kind, at: u64) -> Mod {
        let mut m = installed(1);
        m.info.title = title.into();
        m.info.author = author.into();
        m.name = title.into();
        m.kind = kind;
        m.installed_at = at;
        m
    }

    /// The search reads the facts a player knows, and a word that appears in none of them matches nothing.
    #[test]
    fn the_search_reads_title_author_version_and_kind() {
        let m = row("Turn Control", "Mikel", mods::Kind::Code, 10);
        assert!(matches(&m, ""));
        assert!(matches(&m, "   "), "a blank box filters nothing");
        assert!(matches(&m, "turn"));
        assert!(matches(&m, "MIKEL"), "case does not matter");
        assert!(matches(&m, "code"), "the kind is searchable");
        assert!(!matches(&m, "romfs"));
        assert!(!matches(&m, "inventory"));
    }

    /// The kind filter groups the scan's seven kinds, and the sort orders the rows it kept without dropping one.
    #[test]
    fn the_kind_filter_and_the_sort_choose_rows_without_losing_one() {
        let list = vec![
            row("Bust Slider", "saere", mods::Kind::Code, 30),
            row("PS Prompts", "Dallon", mods::Kind::RomFs, 20),
            row("Skill Limit", "dg^", mods::Kind::Combined, 10),
            row("Old Patch", "someone", mods::Kind::Patch, 40),
            row("Trinity Core", "XiONDiGiTaL", mods::Kind::Runtime, 1),
        ];
        assert_eq!(visible(&list, "", "All", Sort::Name).len(), 5);
        let code = visible(&list, "", "Code", Sort::Name);
        assert_eq!(
            code.iter()
                .map(|m| m.info.title.as_str())
                .collect::<Vec<_>>(),
            vec!["Bust Slider", "Skill Limit"]
        );
        assert_eq!(visible(&list, "", "RomFS", Sort::Name).len(), 1);
        assert_eq!(visible(&list, "", "Patches", Sort::Name).len(), 1);
        assert_eq!(visible(&list, "", "Other", Sort::Name).len(), 1);
        let newest = visible(&list, "", "All", Sort::Newest);
        assert_eq!(newest.first().map(|m| m.installed_at), Some(40));
        assert_eq!(newest.last().map(|m| m.installed_at), Some(1));
        assert_eq!(
            visible(&list, "", "All", Sort::Oldest)
                .first()
                .map(|m| m.installed_at),
            Some(1)
        );
        // A search and a filter narrow together.
        assert_eq!(
            visible(&list, "mikel", "All", Sort::Name).len(),
            0,
            "no author by that name here"
        );
        assert_eq!(visible(&list, "skill", "Code", Sort::Name).len(), 1);
        assert_eq!(visible(&list, "skill", "RomFS", Sort::Name).len(), 0);
    }

    /// A pending Install again lasts only while nothing moved under it.
    #[test]
    fn install_again_is_forgotten_when_things_change() {
        let mine = vec![installed(7)];
        let mut ui = Ui {
            drawn: 10,
            ..Ui::default()
        };
        ui.again = Some(Again { id: 7, started: 3 });
        ui.forget_again(11, 3, &mine);
        assert_eq!(
            ui.again,
            Some(Again { id: 7, started: 3 }),
            "drawn again, nothing changed"
        );
        // Something started in the background.
        ui.forget_again(12, 4, &mine);
        assert_eq!(ui.again, None);
        // The page was left and came back.
        ui.again = Some(Again { id: 7, started: 4 });
        ui.forget_again(20, 4, &mine);
        assert_eq!(ui.again, None);
        // That mod was removed.
        ui.again = Some(Again { id: 7, started: 4 });
        ui.forget_again(21, 4, &[installed(8)]);
        assert_eq!(ui.again, None);
    }

    /// The update message names the entries a merge added and the defaults put beside the user's files.
    #[test]
    fn an_update_message_lists_merges_and_new_defaults() {
        let i = Installed {
            mods: vec!["Turn Control".into()],
            exefs_only: false,
            patch_only: false,
            needs_build: false,
            parts: false,
            replaced: Some((PathBuf::from("bin/Turn Control (before update)"), 2)),
            merged: vec![(
                "exefs/settings.ini".into(),
                vec!["Controls/hold_key".into(), "Ui/scale".into()],
            )],
            new_beside: vec!["exefs/config.json".into()],
            dropped: Vec::new(),
            off_for: None,
            off_reason: None,
        };
        let (text, tone) = installed_message("Turn Control", Ok(i));
        assert!(matches!(tone, Tone::Ok));
        assert!(
            text.starts_with("Updated Turn Control. Your settings were kept (2 files)."),
            "{text}"
        );
        assert!(
            text.contains(
                " exefs/settings.ini: 2 new entries added (Controls/hold_key, Ui/scale)."
            ),
            "{text}"
        );
        assert!(
            text.contains(
                " exefs/config.json: the new version's default is beside it as config.json.new."
            ),
            "{text}"
        );
    }

    fn gfile(id: u64, name: &str, desc: &str, date: u64) -> GbFile {
        GbFile {
            id,
            name: name.into(),
            description: desc.into(),
            date,
            ..GbFile::default()
        }
    }

    fn gbmod(id: u64, name: &str) -> GbMod {
        GbMod {
            id,
            kind: "Mod".into(),
            name: name.into(),
            ..GbMod::default()
        }
    }

    fn with_file(id: u64, file: &str) -> Mod {
        let mut m = installed(id);
        m.info.file_name = file.into();
        m
    }

    /// The file picker ticks the recommended file; a file whose family is
    /// installed is marked and left unticked. Each ticked file is its own
    /// What the drop target accepts: an archive `tar.exe` can unpack, or a folder. The name alone never decides what
    /// the package is: `mods::prepare` reads the archive itself and `analyze` names the structure.
    #[test]
    fn the_drop_target_takes_archives_and_folders() {
        let dir = std::env::temp_dir().join(format!("ew-drop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in [
            "mod.zip",
            "Mod.ZIP",
            "mod.7z",
            "mod.rar",
            "mod.tar",
            "mod.tar.gz",
            "mod.tgz",
        ] {
            assert!(super::installable(&dir.join(name)), "{name} is an archive");
        }
        for name in ["mod.exe", "mod.txt", "mod", "mod.zip.txt", "mod.001"] {
            assert!(!super::installable(&dir.join(name)), "{name} is not");
        }
        assert!(
            super::installable(&dir),
            "a folder is a mod unzipped by hand"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// install, named by its file when there are several.
    #[test]
    fn the_file_picker_defaults_and_its_picks() {
        let m = gbmod(9, "Two Mods");
        let files = vec![
            gfile(1, "pleasenomoreclicking-v210-main-mod.zip", "MAIN MOD", 500),
            gfile(2, "manualstacking-v120-main-mod.zip", "MAIN MOD", 600),
            gfile(3, "manualstacking-v100.zip", "old", 100),
        ];
        let Ask::File {
            picked,
            installed: marks,
            ..
        } = file_ask(m.clone(), files.clone(), &[])
        else {
            panic!()
        };
        assert_eq!(
            picked,
            vec![false, true, false],
            "the recommended (newest) file is ticked"
        );
        assert_eq!(marks, vec![false, false, false]);
        // Its family is installed: marked, not ticked. Another page's copy changes nothing.
        let have = [
            with_file(9, "manualstacking-v110-main-mod.zip"),
            with_file(4, "pleasenomoreclicking-v200-main-mod.zip"),
        ];
        let Ask::File {
            picked,
            installed: marks,
            ..
        } = file_ask(m.clone(), files.clone(), &have)
        else {
            panic!()
        };
        assert_eq!(marks, vec![false, true, true]);
        assert_eq!(picked, vec![false, false, false]);
        // A copy whose file is not recorded marks nothing.
        let Ask::File {
            picked,
            installed: marks,
            ..
        } = file_ask(m.clone(), files.clone(), &[installed(9)])
        else {
            panic!()
        };
        assert_eq!((picked, marks), (vec![false, true, false], vec![false; 3]));
        let groups = picked_files(&m, &files, &[true, true, false], &[]);
        let names: Vec<(String, String, u64)> = groups
            .iter()
            .flatten()
            .map(|(n, mm, f)| (n.clone(), mm.name.clone(), f.id))
            .collect();
        assert_eq!(
            names,
            vec![
                (
                    "Two Mods (pleasenomoreclicking-v210-main-mod.zip)".to_string(),
                    "Two Mods - pleasenomoreclicking".to_string(),
                    1
                ),
                (
                    "Two Mods (manualstacking-v120-main-mod.zip)".to_string(),
                    "Two Mods - manualstacking".to_string(),
                    2
                )
            ],
            "two families: two jobs, each folder named by its family"
        );
        assert_eq!(groups.len(), 2);
        assert!(
            same_mod_warning(&files, &[true, true, false], &[false; 3]).is_empty(),
            "different mods: no warning"
        );
        let one = picked_files(&m, &files, &[false, true, false], &[]);
        assert_eq!(
            (one[0][0].0.as_str(), one[0][0].1.name.as_str()),
            ("Two Mods", "Two Mods"),
            "one family: the plain title"
        );
        // Another family of the page installed already: the folder names this one's.
        let one = picked_files(
            &m,
            &files,
            &[false, true, false],
            &["pleasenomoreclicking".to_string()],
        );
        assert_eq!(one[0][0].1.name, "Two Mods - manualstacking");
        assert_eq!(
            titled(&m, &files[1], &["manualstacking".to_string()]).name,
            "Two Mods",
            "its own family only"
        );
    }

    /// Two ticked files of one mod (one family): the one that fits this PC
    /// build starts, the other waits for it whatever their page order, so the
    /// recommended one comes in on and the other, a second copy, off; the
    /// picker says so.
    #[test]
    fn files_of_one_mod_wait_for_the_recommended_one() {
        let m = gbmod(742827, "Turn Control");
        // The emulator build first on the page: started side by side it could finish first.
        let files = vec![
            gfile(
                2,
                "turncontrol-030-emulator.zip",
                "atmosphere for emus",
                200,
            ),
            gfile(1, "turncontrol-030-emblemweave.zip", "for recomps", 200),
        ];
        let warn = same_mod_warning(&files, &[true, true], &[false, false]);
        assert_eq!(warn, vec!["turncontrol-030-emblemweave.zip and turncontrol-030-emulator.zip are the same mod: only one comes in switched on, turncontrol-030-emblemweave.zip; the other comes in as a second copy, switched off.".to_string()]);
        assert!(same_mod_warning(&files, &[true, false], &[false, false]).is_empty());
        // That mod installed already: both come in off.
        let warn = same_mod_warning(&files, &[true, true], &[true, true]);
        assert_eq!(warn, vec!["turncontrol-030-emblemweave.zip and turncontrol-030-emulator.zip are the same mod as one you have: each comes in as a second copy, switched off while that one is on.".to_string()]);
        let groups = picked_files(&m, &files, &[true, true], &[]);
        assert_eq!(
            groups.len(),
            1,
            "one family: one job, the other file waits for it"
        );
        assert_eq!(
            groups[0].iter().map(|(_, _, f)| f.id).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            groups[0][1].1.name, "Turn Control",
            "one family: the plain title"
        );
        // Started: one job, the other file waiting in it.
        let root = std::env::temp_dir().join(format!("ew-pages-wait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mods_dir = root.join("mods");
        let mut ui = Ui::default();
        start_next(&mut ui, groups[0].clone(), &mods_dir);
        assert_eq!(ui.jobs.len(), 1);
        assert_eq!(
            ui.jobs[0]
                .then
                .iter()
                .map(|(_, _, f)| f.id)
                .collect::<Vec<_>>(),
            vec![2]
        );
        // Installed in that order: the recommended one on, the other off.
        for (n, (_, mm, f)) in groups[0].iter().enumerate() {
            let d = root.join(format!("dl{n}"));
            let dll = d
                .join("TurnControl/exefs")
                .join(format!("turn_control_{n}.dll"));
            std::fs::create_dir_all(dll.parent().unwrap()).unwrap();
            std::fs::write(&dll, b"MZ\0\0nxp_get_plugin\0\0").unwrap();
            let info = mods::Info {
                title: mm.name.clone(),
                gamebanana_id: Some(m.id),
                file_name: f.name.clone(),
                ..mods::Info::default()
            };
            mods::finish(&mods::prepare(&d, info).unwrap(), &[0], &mods_dir).unwrap();
        }
        let mut l: Vec<(String, bool, String)> = mods::list(&mods_dir)
            .into_iter()
            .map(|x| (x.name, x.enabled, x.info.file_name))
            .collect();
        l.sort();
        assert_eq!(
            l,
            vec![
                (
                    "Turn Control".to_string(),
                    true,
                    "turncontrol-030-emblemweave.zip".to_string()
                ),
                (
                    "Turn Control (2)".to_string(),
                    false,
                    "turncontrol-030-emulator.zip".to_string()
                )
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The file picker of an update stays a single choice: an update
    /// replaces one copy, so nothing is ticked, nothing is marked installed,
    /// and each file has its own Update button.
    #[test]
    fn the_update_file_picker_stays_single() {
        let mut old = with_file(9, "mymod-v1-main-mod.zip");
        old.info.file_date = 100;
        let files = vec![
            gfile(1, "mymod-v2-main-mod.zip", "", 200),
            gfile(2, "mymod-v2-optional-addon.zip", "", 200),
        ];
        let gm = gbmod(9, "My Mod");
        let mut ui = Ui::default();
        ui.remote.insert(9, (gm.clone(), files.clone()));
        request_update(&mut ui, old, gm.clone(), files[0].clone());
        assert_eq!(
            ui.asks.len(),
            1,
            "the launcher can't tell main mod from add-on: it asks"
        );
        let Some(Ask::File {
            picked,
            installed: marks,
            update,
            ..
        }) = ui.asks.front()
        else {
            panic!()
        };
        assert!(update.is_some());
        assert!(!picked.contains(&true) && !marks.contains(&true));
        // The installed page's files are known from the check: the row offers Install another file.
        let mut ui = Ui::default();
        ui.pages.insert(9, (gm.clone(), vec![files[0].clone()]));
        ui.take_check(
            &[9],
            Remote::from([(9, (gm.clone(), files.clone()))]),
            Vec::new(),
        );
        assert_eq!(
            Row::of(ui.pages.get(&9).map(|(_, f)| f.as_slice())),
            Row::Another,
            "the check's newer list replaces the page read before"
        );
        assert_eq!(ui.remote.get(&9).map(|(_, f)| f.len()), Some(2));
    }

    /// Install another file only once the page is known to hold several
    /// current files; old versions and source code do not count.
    #[test]
    fn install_another_file_needs_several_current_files() {
        assert_eq!(
            Row::of(None),
            Row::Again,
            "the list carries no files: decided in the picker"
        );
        assert_eq!(
            (Row::Again.label(), Row::Another.label()),
            ("Install again", "Install another file")
        );
        let mut one = vec![
            gfile(1, "turncontrol-030.zip", "", 2),
            gfile(2, "turncontrol-010.zip", "", 1),
        ];
        one[1].archived = true;
        one.push(gfile(3, "turncontrol-030-source-only.zip", "", 3));
        assert_eq!(Row::of(Some(&one)), Row::Again);
        let two = vec![
            gfile(1, "turncontrol-030-emblemweave.zip", "", 2),
            gfile(2, "turncontrol-030-emulator.zip", "", 2),
        ];
        assert_eq!(Row::of(Some(&two)), Row::Another);
    }

    /// Keyboard focus on the title holds its card open, but only while it is
    /// there: once focus moves on, the card starts its grace period instead of
    /// staying open forever.
    #[test]
    fn the_card_lets_go_when_keyboard_focus_leaves_the_title() {
        let ctx = egui::Context::default();
        let mut ids = Vec::new();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                for text in ["Turn Control", "Another Mod"] {
                    ids.push(title_label(ui, RichText::new(text)).id);
                }
            });
        });
        // egui 0.36 panics on a dropped TexturesDelta that still holds deltas: a
        // real backend uploads them, a headless test has nothing to upload to.
        output.textures_delta.clear();
        let (first, second) = (ids[0], ids[1]);
        let now = std::time::Instant::now();
        let card = HoverCard {
            id: 7,
            anchor: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(10.0, 10.0)),
            since: now,
            seen: now,
            area: None,
            height: 0.0,
            title: first,
            beside: None,
        };
        // The pointer is nowhere near: only the title's focus can hold it.
        ctx.memory_mut(|m| m.request_focus(first));
        assert!(card.held(&ctx, None), "the focused title holds the card");
        ctx.memory_mut(|m| m.request_focus(second));
        assert!(
            !card.held(&ctx, None),
            "focus moved on: the card closes after the grace period"
        );
        // The pointer still holds it while it rests on the title.
        ctx.memory_mut(|m| m.surrender_focus(second));
        assert!(
            card.held(&ctx, Some(egui::pos2(5.0, 5.0))),
            "the pointer holds the card"
        );
        assert!(
            !card.held(&ctx, Some(egui::pos2(500.0, 500.0))),
            "away from the card: it closes"
        );
    }

    /// The card waits 320 ms on the title, then stays 220 ms after the pointer
    /// and focus leave, so the pointer can cross the gap into it.
    #[test]
    fn the_card_waits_before_showing_and_leaves_after_its_grace() {
        let base = std::time::Instant::now();
        let card = HoverCard {
            id: 7,
            anchor: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(10.0, 10.0)),
            since: base,
            seen: base,
            area: None,
            height: 0.0,
            title: egui::Id::new("title"),
            beside: None,
        };
        assert!(!card.ready(base + std::time::Duration::from_millis(319)));
        assert!(card.ready(base + std::time::Duration::from_millis(320)));
        assert!(!card.expired(base + std::time::Duration::from_millis(220)));
        assert!(card.expired(base + std::time::Duration::from_millis(221)));
    }

    /// A listing row has no summary or preview, and its feed entry can lack a
    /// profile URL: the panel still opens on the row and a link built from the id.
    #[test]
    fn a_listing_row_seeds_the_panel_before_its_page_is_read() {
        let row = GbMod {
            id: 738_457,
            kind: "Mod".into(),
            name: "Firebird's Weave".into(),
            author: "wicsm".into(),
            version: "1.00.05".into(),
            likes: 42,
            ..GbMod::default()
        };
        let seed = card_seed(&row);
        assert_eq!(seed.id, 738_457);
        assert_eq!(seed.name, "Firebird's Weave");
        assert_eq!(seed.author, "wicsm");
        assert_eq!(seed.version, "1.00.05");
        assert_eq!(seed.likes, 42);
        assert_eq!(seed.url, "https://gamebanana.com/mods/738457");
        assert!(
            seed.description.is_empty() && seed.thumbnail.is_empty(),
            "the page read fills these in"
        );
        // A URL the feed did give is kept as it is.
        let given = GbMod {
            url: "https://gamebanana.com/mods/42#downloads".into(),
            ..row
        };
        assert_eq!(
            card_seed(&given).url,
            "https://gamebanana.com/mods/42#downloads"
        );
    }

    /// An install records the page it came from, so its card opens without a
    /// page read and still links to GameBanana with no network.
    #[test]
    fn an_installed_mod_seeds_the_panel_from_its_install() {
        let m = row("Firebird's Weave", "wicsm", mods::Kind::RomFs, 1);
        let seed = installed_seed(&m, 738_457);
        assert_eq!(seed.id, 738_457);
        assert_eq!(seed.name, m.info.title);
        assert_eq!(seed.author, "wicsm");
        assert_eq!(seed.url, "https://gamebanana.com/mods/738457");
        assert!(
            seed.description.is_empty(),
            "only the page read adds a summary"
        );
    }

    /// A long description ends with an ellipsis instead of mid-word, and stays
    /// within the 420 characters the card documents.
    #[test]
    fn a_long_description_is_cut_with_an_ellipsis() {
        assert_eq!(summary("short"), "short");
        let exact = "a".repeat(420);
        assert_eq!(summary(&exact), exact, "420 characters fit as they are");
        let cut = summary(&"b".repeat(421));
        assert_eq!(cut.chars().count(), 420, "{cut}");
        assert!(cut.ends_with('…'), "{cut}");
        assert!(cut.starts_with('b'));
        // A cut inside a word backs up to the space before it.
        let mid_word = format!("{}{}", "a ".repeat(200), "b".repeat(50));
        let cut = summary(&mid_word);
        assert!(cut.ends_with("a…"), "{cut}");
        assert!(cut.chars().count() < 420, "{cut}");
    }

    /// A description whose only space is near the start and whose rest is one
    /// unbroken run (a bare URL) keeps the character cut: backing up to that
    /// space would collapse the summary to “…” or to a couple of words.
    #[test]
    fn a_bare_url_keeps_the_character_cut() {
        let url = format!("See https://gamebanana.com/mods/{}", "a".repeat(600));
        let cut = summary(&url);
        assert_eq!(cut.chars().count(), 420, "{cut}");
        assert!(
            cut.starts_with("See https://gamebanana.com/mods/aaa"),
            "{cut}"
        );
        assert!(cut.ends_with('…'), "{cut}");
        assert!(
            cut.chars().count() > 100,
            "the summary is not emptied: {cut}"
        );
    }

    /// A version that carries its own v is not prefixed again.
    #[test]
    fn a_version_with_its_own_v_is_not_prefixed() {
        assert_eq!(version_line("v1.3"), "v1.3");
        assert_eq!(version_line("V2"), "V2");
        assert_eq!(version_line("  v1.0.05 "), "v1.0.05");
        assert_eq!(version_line("1.1"), "Version 1.1");
        assert_eq!(version_line("2026-12-06"), "Version 2026-12-06");
        assert_eq!(version_line("verified"), "Version verified");
    }

    /// The two variants share every message table. The page names them once and
    /// offers the switch; it does not list hundreds of files that one sentence
    /// already answers. Other mods' shared files are still listed.
    #[test]
    fn a_variant_pair_is_not_listed_file_by_file() {
        let pairs = vec![("Honorifics".to_string(), "No Honorifics".to_string())];
        let variant_pair = mods::Conflict {
            file: "msg/usen/chapter.msbt.zst".into(),
            mods: vec!["Honorifics".into(), "No Honorifics".into()],
        };
        let other = mods::Conflict {
            file: "msg/usen/menu.msbt.zst".into(),
            mods: vec!["A".into(), "B".into()],
        };
        let shared = vec![variant_pair.clone(), other];
        let listed = listed_conflicts(&shared, &pairs);
        assert_eq!(listed.len(), 1, "only the other shared file is listed");
        assert_eq!(listed[0].file, "msg/usen/menu.msbt.zst");
        assert!(listed_conflicts(std::slice::from_ref(&variant_pair), &pairs).is_empty());
        // With no variant pair, every shared file is listed, as before.
        assert_eq!(listed_conflicts(&shared, &[]).len(), 2);
    }

    /// The picker offers every patch format the drop target accepts.
    #[test]
    fn the_picker_offers_the_patch_formats() {
        for ext in crate::modclass::PATCH_EXTENSIONS {
            assert!(MOD_FILES.contains(&ext), "{ext} is missing from the picker");
        }
        for ext in MOD_ARCHIVES {
            assert!(MOD_FILES.contains(&ext), "{ext} is missing from the picker");
        }
    }

    /// A real archive dropped on the window is what the page installs. The
    /// drop is read through the same helper the page draws with, then through
    /// `prepare`, which is where the dropped file has to arrive.
    #[test]
    fn a_dropped_archive_reaches_the_install_pipeline() {
        #[derive(Debug)]
        struct RealFile(std::path::PathBuf);
        impl egui::DroppedFile for RealFile {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                std::fs::read(&self.0).map_err(|e| e.to_string())
            }
        }

        // Its own folder: `the_drop_target_takes_archives_and_folders` owns `ew-drop-<pid>`.
        let root = std::env::temp_dir().join(format!("ew-dropped-mod-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/romfs")).unwrap();
        std::fs::write(root.join("src/romfs/trial.txt"), b"trial").unwrap();
        // A tar archive, not a zip: `prepare` unpacks with the system tar, and
        // GNU tar on Linux cannot read a zip. bsdtar on Windows reads both.
        let archive = root.join("Trial Mod.tar.gz");
        let made = std::process::Command::new(if cfg!(windows) { "tar.exe" } else { "tar" })
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(root.join("src"))
            .arg("romfs")
            // Not the test binary's own folder: another test may be in a
            // scratch folder that it has already removed.
            .current_dir(&root)
            .output()
            .expect("tar should be available");
        assert!(
            made.status.success(),
            "could not build the test archive: {}",
            String::from_utf8_lossy(&made.stderr).trim()
        );

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));
        let mut got = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(screen),
            dropped_files: vec![
                std::sync::Arc::new(RealFile(archive.clone())) as egui::DroppedFileHandle
            ],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| got = dropped_paths(ui.ctx()));
        // A headless test has no backend to upload the frame's textures to.
        output.textures_delta.clear();

        assert_eq!(got, vec![archive.clone()], "the page sees the dropped path");
        assert!(
            installable(&archive),
            "a .tar.gz is a drop the page accepts"
        );

        // `prepare` stages under the launcher's data folder, which is named here
        // instead of through `RECOMPLAUNCHER_DATA`. That variable and the cached
        // resolution behind it belong to the whole test binary: changing them made
        // another test stage into this folder, and this test removed it underneath.
        let prep =
            crate::mods::prepare_under(&root.join("data"), &archive, crate::mods::Info::default())
                .expect("the archive unpacks");
        let staged = prep
            .choices
            .iter()
            .filter_map(|c| c.romfs.as_ref())
            .any(|d| d.join("trial.txt").is_file());
        assert!(
            staged,
            "the dropped mod's file is staged under the launcher's data folder"
        );
        prep.discard();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn trinity_card_links_are_correct_and_deliver_clicks_in_the_foreground_layer() {
        let tr = trinity_info();
        assert_eq!(tr.author, "XiØN");
        assert_eq!(tr.author_url, "https://github.com/XiONDiGiTaL");
        assert_eq!(tr.url, "https://github.com/XiONDiGiTaL/Trinity");
        assert_eq!(info_card_order(), egui::Order::Foreground);

        fn frame(
            ctx: &egui::Context,
            screen: egui::Rect,
            events: Vec<egui::Event>,
            url: &str,
            link_rect: &mut Option<egui::Rect>,
        ) -> egui::FullOutput {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.label(crate::i18n::text("behind the card"));
                    });
                    egui::Area::new(egui::Id::new("click-test-card"))
                        .fixed_pos(egui::pos2(60.0, 60.0))
                        .order(info_card_order())
                        .show(ctx, |ui| {
                            let r = ui.hyperlink_to("Trinity on GitHub", url);
                            *link_rect = Some(r.rect);
                        });
                },
            );
            out.textures_delta.clear();
            out
        }

        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 400.0));
        let mut link_rect = None;
        // An Area settles at its fixed position after its first frame.
        frame(&ctx, screen, vec![], &tr.url, &mut link_rect);
        frame(&ctx, screen, vec![], &tr.url, &mut link_rect);
        let pos = link_rect.expect("the card link was drawn").center();
        frame(
            &ctx,
            screen,
            vec![egui::Event::PointerMoved(pos)],
            &tr.url,
            &mut link_rect,
        );
        frame(
            &ctx,
            screen,
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            &tr.url,
            &mut link_rect,
        );
        let release = frame(
            &ctx,
            screen,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &tr.url,
            &mut link_rect,
        );
        assert!(
            release.platform_output.commands.iter().any(|c| matches!(
                c,
                egui::OutputCommand::OpenUrl(o) if o.url == tr.url
            )),
            "commands: {:?}",
            release.platform_output.commands
        );
    }

    fn gb_test_meta() -> mods::GbMeta {
        let mut subcategories = std::collections::BTreeMap::new();
        subcategories.insert(
            1,
            mods::CachedSubcategories {
                fetched: 1,
                items: vec![
                    mods::GbSubcategory {
                        id: 10,
                        name: "Sub 10".into(),
                        item_count: 2,
                    },
                    mods::GbSubcategory {
                        id: 11,
                        name: "Sub 11".into(),
                        item_count: 1,
                    },
                ],
            },
        );
        mods::GbMeta {
            game: mods::GAMEBANANA_GAME,
            fetched: 1,
            categories: vec![
                mods::GbCategory {
                    id: 1,
                    name: "QoL".into(),
                    item_count: 5,
                    subcategory_count: 2,
                },
                mods::GbCategory {
                    id: 2,
                    name: "Classes".into(),
                    item_count: 3,
                    subcategory_count: 0,
                },
            ],
            types: vec![
                mods::GbTypeInfo {
                    kind: mods::GbType::Mod,
                    item_count: 8,
                },
                mods::GbTypeInfo {
                    kind: mods::GbType::Tool,
                    item_count: 2,
                },
            ],
            subcategories,
        }
    }

    #[test]
    fn gamebanana_filters_clear_summary_and_pagination_snapshot() {
        let mut ui = Ui::default();
        let meta = gb_test_meta();
        ui.gb_subcats = meta
            .subcategories
            .iter()
            .map(|(id, cache)| (*id, cache.items.clone()))
            .collect();
        ui.gb_meta = Some(meta);
        ui.gb_search = "weave".into();
        ui.gb_search_applied = "weave".into();
        ui.gb_category = Some(1);
        ui.gb_subcategory = Some(10);
        ui.gb_sort = mods::GbSort::MostLiked;
        ui.gb_updated = mods::GbUpdatedWithin::Week;
        ui.gb_featured = true;
        assert!(gb_filters_active(&ui));
        let summary = gb_active_summary(&ui).join(" · ");
        for part in [
            "search \"weave\"",
            "QoL",
            "Sub 10",
            "Updated in 7 days",
            "Featured only",
            "Sort: Most liked",
        ] {
            assert!(summary.contains(part), "{part} missing from {summary}");
        }
        let q = gb_query_from_ui(&ui);
        assert_eq!(q.search, "weave");
        assert_eq!(q.category, Some(1));
        assert_eq!(q.subcategory, Some(10));
        assert_eq!(q.sort, mods::GbSort::MostLiked);
        assert_eq!(q.updated, mods::GbUpdatedWithin::Week);
        assert!(q.featured);
        ui.page = 3;
        let q3 = gb_query_from_ui(&ui);
        assert_eq!(q3.page, 3);
        assert_eq!(q3.search, q.search);
        assert_eq!(q3.category, q.category);
        assert_eq!(q3.subcategory, q.subcategory);
        assert_eq!(q3.sort, q.sort);
        assert_eq!(q3.updated, q.updated);
        assert_eq!(q3.featured, q.featured);

        reset_gb_filters(&mut ui);
        assert!(!gb_filters_active(&ui));
        assert_eq!(gb_query_from_ui(&ui), mods::GbQuery::default());
        assert_eq!(ui.page, 1);
        assert!(ui.gb_subcategory.is_none());
        assert!(ui.gb_sub_error.is_none());
    }

    #[test]
    fn gamebanana_metadata_changes_update_and_validate_subcategory_selection() {
        let mut ui = Ui::default();
        let meta1 = gb_test_meta();
        adopt_gb_meta(&mut ui, meta1.clone());
        assert_eq!(ui.gb_subcats.get(&1).map(Vec::len), Some(2));
        assert_eq!(ui.gb_subcats.get(&2), None);
        ui.gb_category = Some(1);
        ui.gb_subcategory = Some(10);

        // Refresh changes subcategory ids: the stale selection is cleared and
        // the new list replaces the old one.
        let mut meta2 = meta1.clone();
        meta2.fetched = 2;
        meta2.subcategories.insert(
            1,
            mods::CachedSubcategories {
                fetched: 2,
                items: vec![mods::GbSubcategory {
                    id: 20,
                    name: "New sub".into(),
                    item_count: 4,
                }],
            },
        );
        adopt_gb_meta(&mut ui, meta2);
        assert_eq!(ui.gb_category, Some(1));
        assert_eq!(ui.gb_subcategory, None, "stale subcategory is dropped");
        assert_eq!(ui.gb_subcats[&1][0].id, 20);

        // Refresh without cached subcategories clears the old list; a removed
        // category also clears the category selection.
        let mut meta3 = meta1.clone();
        meta3.fetched = 3;
        meta3.subcategories.clear();
        meta3.categories.retain(|c| c.id == 2);
        adopt_gb_meta(&mut ui, meta3);
        assert_eq!(ui.gb_category, None);
        assert_eq!(ui.gb_subcategory, None);
        assert!(ui.gb_subcats.is_empty());

        // A type that disappeared from the game's profile falls back to the
        // first supported type instead of keeping an unreachable filter.
        ui.gb_kind = mods::GbType::Tool;
        let mut meta4 = meta1;
        meta4.fetched = 4;
        meta4.types.retain(|t| t.kind == mods::GbType::Mod);
        adopt_gb_meta(&mut ui, meta4);
        assert_eq!(ui.gb_kind, mods::GbType::Mod);
    }

    #[test]
    fn a_code_mod_that_needs_the_unshipped_runtime_is_not_told_to_build() {
        let none: Vec<String> = Vec::new();
        assert_eq!(runtime_block_note(&none), None);
        assert_eq!(hook_review_note(false, &none), None);
        let plain = hook_review_note(true, &none).expect("hooks keep the build note");
        assert!(plain.contains("needs building again"), "{plain}");
        let blocked_files = vec!["exefs/G0.dll".to_string()];
        let block = runtime_block_note(&blocked_files)
            .expect("the blocked DLL is named under the Trinity line");
        assert!(
            block.starts_with("cannot load: exefs/G0.dll imports weavecore.dll, "),
            "{block}"
        );
        assert!(block.contains("this build does not ship"), "{block}");
        assert!(
            block.contains("building the game will not make the mod work"),
            "{block}"
        );
        let blocked =
            hook_review_note(true, &blocked_files).expect("a blocked code mod gets a note");
        assert!(blocked.contains("its code cannot load"), "{blocked}");
        assert!(!blocked.contains("needs building again"), "{blocked}");
        let two = runtime_block_note(&["exefs/A.dll".into(), "exefs/B.dll".into()]).unwrap();
        assert!(
            two.contains("exefs/A.dll, exefs/B.dll import weavecore.dll"),
            "{two}"
        );
        assert_eq!(hook_review_note(false, &blocked_files), None);
    }
}
