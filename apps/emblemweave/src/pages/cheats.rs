//! Cheats: Atmosphere cheat codes to switch on and off, and Cheat Engine
//! tables with live, editable and freezable values.

use crate::cheats::{
    self, Code, Entry, Memory, ScanCancelToken, ScanProgress, ScanUnitsConfig, Table,
};
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui::{self};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

struct CodeFile {
    name: String,
    path: PathBuf,
    codes: Vec<Code>,
    error: Option<String>,
}

struct TableState {
    table: Table,
    path: PathBuf,
    /// The game process the symbols, switched-on scripts and frozen values belong to.
    pid: Option<u32>,
    symbols: HashMap<String, u64>,
    /// Script entries switched on, by id.
    active: HashSet<String>,
    edits: HashMap<String, String>,
    frozen: HashMap<String, (u64, Vec<u8>)>,
    notes: HashMap<String, String>,
    /// Pattern searches still running, by entry id.
    pending: HashMap<String, Arc<Mutex<Option<Vec<(String, Option<u64>)>>>>>,
}

#[derive(Default)]
pub struct Ui {
    loaded: bool,
    files: Vec<CodeFile>,
    enabled: HashMap<String, Vec<String>>,
    new_name: String,
    new_codes: String,
    tables: Vec<TableState>,
    runner: Option<cheats::Handle>,
    /// Unit records found in the game's memory, and the search under way. `found_total` is everything the last scan
    /// found: `units` holds only the first [`UNIT_ROWS`] of them, so the page can say the rest are not listed.
    units: Vec<u64>,
    found_total: usize,
    searching: Option<Arc<Mutex<Option<Result<Vec<u64>, String>>>>>,
    /// Cancellation token for the unit scan.
    scan_cancel: Option<Arc<ScanCancelToken>>,
    /// Progress of the current unit scan.
    scan_progress: Option<Arc<Mutex<ScanProgress>>>,
    /// When the scan started.
    scan_start: Option<Instant>,
    /// Per unit: the switches in `QUICK` order (infinite HP, quick level-up).
    unit_cheats: HashMap<u64, [bool; cheats::QUICK_COUNT]>,
    /// Per unit: the highest HP seen for its record in this session. The block has no max HP field, so this is the value a
    /// restore writes, and the value the page shows after the slash. It is kept across scans and shared with the engine.
    unit_max: HashMap<u64, u32>,
    /// The unit one-shot actions (Restore HP, Set Level 10, Reset) apply to.
    selected_unit: Option<u64>,
    /// The person id last read at each record address. A record's address can be reused by another character (the class intro's
    /// level-43 objects became the battle's party), and the old maximum or switches must not follow the address to the new unit.
    unit_pids: HashMap<u64, u32>,
    /// Direct-walk discovery information per record: side, group index and the game's base-plus-gained maximum HP.
    unit_info: HashMap<u64, cheats::DiscoveryUnit>,
    /// Person id to display name and the save's maximum HP, read from `cheats\units-meta.txt` (written from the save).
    meta: Option<HashMap<u32, cheats::meta::Entry>>,
    meta_rx: Option<std::sync::mpsc::Receiver<HashMap<u32, cheats::meta::Entry>>>,
    meta_loading: bool,
    meta_tried: bool,
    /// The shared unit state file's text as this page last read or wrote it. A different text came from the engine's F1 tab, so
    /// its switches are taken; equal text needs no read and no write.
    shared_text: String,
    /// Every unit the shared file held at the last read: entries for units this page does not list belong to the engine and are
    /// written back unchanged, so neither side drops the other's rows.
    shared_units: Vec<cheats::shared::Unit>,
    /// A switch was clicked on this page, so the shared file needs writing. A pull never sets this: only a person's change does.
    shared_dirty: bool,
    /// When the shared file was last read.
    shared_at: Option<Instant>,
    /// A failure to write the shared file, shown on the page instead of being lost.
    shared_error: Option<String>,
    /// A Reset was requested once; the second request is the confirmation.
    pending_reset: Option<u64>,
    /// Search over the unit list, by name or person id.
    unit_filter: String,
    /// Values for the verified custom one-shot actions: current HP, level, EXP into the level.
    custom_hp: u32,
    custom_level: u8,
    custom_exp: u8,
    /// A preset was chosen once; the second press confirms that it may change existing switches.
    pending_preset: Option<u8>,
    /// Persisted switches by person id, read from `unit-config.txt`. Reloaded once a second so a switch set in the
    /// engine's F1 tab shows here, and a switch set here survives a later game launch.
    unit_config: std::collections::BTreeMap<u32, [bool; 2]>,
    config_at: Option<Instant>,
    /// Item pickup multiplier and its live convoy search.
    item_factor: u32,
    item_on: bool,
    item_status: String,
    item_search: Option<Arc<Mutex<Option<Result<cheats::ItemMultiplier, String>>>>>,
    /// Free-time clock hold (the game's turn currency) and its search.
    clock_on: bool,
    clock_status: String,
    clock_search: Option<Arc<Mutex<Option<Result<cheats::ClockFreeze, String>>>>>,
}

impl Ui {
    /// Drop live state when the game is not running: a switch must not stay on for a process that is gone. Returns
    /// whether anything was cleared.
    pub fn forget_stopped_game(&mut self) -> bool {
        let live = self.item_on
            || self.clock_on
            || !self.units.is_empty()
            || !self.unit_info.is_empty()
            || !self.unit_cheats.is_empty()
            || self.selected_unit.is_some();
        if live {
            self.reset_units();
        }
        live
    }

    pub fn reset_units(&mut self) {
        self.units.clear();
        self.found_total = 0;
        self.unit_cheats.clear();
        self.unit_max.clear();
        self.unit_pids.clear();
        self.unit_info.clear();
        self.selected_unit = None;
        self.meta = None;
        self.meta_rx = None;
        self.meta_loading = false;
        self.meta_tried = false;
        self.pending_reset = None;
        self.pending_preset = None;
        self.unit_filter.clear();
        self.searching = None;
        self.scan_cancel = None;
        self.scan_progress = None;
        self.scan_start = None;
        self.shared_text.clear();
        self.shared_units.clear();
        self.shared_dirty = false;
        self.shared_at = None;
        self.shared_error = None;
        self.item_on = false;
        self.item_search = None;
        self.item_status =
            crate::i18n::tr("Start the game and load a save, then switch the multiplier on again.");
        self.clock_on = false;
        self.clock_search = None;
        self.clock_status =
            crate::i18n::tr("Start the game and load a save, then switch the clock hold on again.");
    }
}

/// The shared unit state files live in the cheats folder beside the Atmosphere codes. They are not code lists, so the
/// page must not list them as files that failed to parse.
fn is_unit_state_file(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "units.txt" | "units-meta.txt" | "units-scan.txt" | "unit-config.txt" | "suspend.txt"
    )
}

fn load(ui_state: &mut Ui, dir: &std::path::Path) {
    ui_state.files.clear();
    ui_state.tables.clear();
    ui_state.enabled = cheats::load_enabled(dir);
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    entries.sort();
    for path in entries {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if ext == "txt" && is_unit_state_file(&name) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        match ext.as_str() {
            "txt" => {
                let (codes, error) = match cheats::parse_codes(&text) {
                    Ok(c) => (c, None),
                    Err(e) => (Vec::new(), Some(e)),
                };
                ui_state.files.push(CodeFile {
                    name,
                    path,
                    codes,
                    error,
                });
            }
            "ct" => {
                if let Ok(table) = cheats::parse_table(&name, &text) {
                    ui_state.tables.push(TableState {
                        table,
                        path,
                        pid: None,
                        symbols: HashMap::new(),
                        active: HashSet::new(),
                        edits: HashMap::new(),
                        frozen: HashMap::new(),
                        notes: HashMap::new(),
                        pending: HashMap::new(),
                    });
                }
            }
            _ => {}
        }
    }
    if ui_state.item_factor < 2 {
        ui_state.item_factor = 3;
    }
    ui_state.loaded = true;
}

fn copy_in(dir: &std::path::Path, from: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = dir.join(from.file_name().ok_or("no file name")?);
    std::fs::copy(from, &to).map_err(|e| format!("copying {}: {e}", from.display()))?;
    Ok(())
}

/// Drop what a previous run of the game found. Addresses scanned in one process mean nothing in the next, and
/// re-applying its frozen bytes would write them into whatever now sits there. Text typed into an edit box is not game
/// state, so it is kept.
fn forget_old_process(t: &mut TableState, pid: Option<u32>) {
    if t.pid == pid {
        return;
    }
    t.pid = pid;
    t.symbols.clear();
    t.active.clear();
    t.frozen.clear();
    t.notes.clear();
    t.pending.clear();
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    widgets::page_header(ui, &p, "Cheats", "Quick per-unit cheats, Atmosphere cheat codes and Cheat Engine tables, applied to the game while it runs.");
    let Some(dir) = cheats::dir() else { return };
    let mut message: Option<(String, Tone)> = None;
    if !app.cheats_ui.loaded {
        load(&mut app.cheats_ui, &dir);
    }
    // The runner reads and writes the game's memory: a process handle on Windows, /proc on
    // Linux. Both are wired, so the thread starts on either platform.
    if app.cheats_ui.runner.is_none() {
        app.cheats_ui.runner = Some(cheats::start());
    }
    let game = cheats::game();
    // Live values only exist while the game runs; with no game attached the
    // page is a still list and needs no frames of its own.
    if game.is_some() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(300));
    }

    match &game {
        // Found but not readable: say why. A silent "attached" line would leave a user
        // wondering why nothing happens.
        Some(g) if g.attach_error().is_some() => widgets::status_line(
            ui,
            &p,
            Tone::Warn,
            "Game found, memory not readable",
            &format!("{}. Cheats cannot apply until this is fixed.", g.attach_error().unwrap_or_default()),
        ),
        Some(g) => widgets::status_line(ui, &p, Tone::Ok, "Game running", &format!("Attached to {} (process {}). Switched-on codes are applied continuously while the game runs.", cheats::GAME_EXE, g.pid)),
        None => widgets::status_line(ui, &p, Tone::Neutral, "Game not running", "Switch codes on here; they apply as soon as the game starts. Table values show while it runs."),
    }
    ui.add_space(theme::SPACE_S);

    // ------------------------------------------------------- quick cheats
    // The same switches the in-game menu's Quick tab has (F10); they need the
    // game running to find its units, so they are also offered here rather
    // than only behind the in-game menu.
    quick(app, ui);

    // ------------------------------------------------------------ codes
    let mut enabled_changed = false;
    widgets::section(ui, &p, "Cheat codes (Atmosphere format)", |ui| {
        if app.cheats_ui.files.is_empty() {
            ui.label(
                crate::i18n::text(
                    "No cheat files yet. Add codes below or import a .txt from a cheats folder.",
                )
                .color(p.muted),
            );
        }
        for f in &app.cheats_ui.files {
            ui.label(
                crate::i18n::text(&f.name)
                    .font(theme::semibold(14.0))
                    .color(p.ink),
            );
            if let Some(e) = &f.error {
                widgets::status_line(ui, &p, Tone::Bad, "Could not read it", e);
            }
            let on = app.cheats_ui.enabled.entry(f.name.clone()).or_default();
            for c in &f.codes {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    if c.master {
                        widgets::pill(ui, &p, "master", Tone::Accent);
                        ui.label(crate::i18n::text(&c.name).color(p.body))
                            .on_hover_text(crate::i18n::tr(
                                "Runs whenever any code of this file is on",
                            ));
                        return;
                    }
                    if let Some(t) = c.unsupported {
                        // A switch here would only look switched on: the runner has no case for this code type, so the
                        // code would change nothing however often it was ticked.
                        ui.label(crate::i18n::text(&c.name).color(p.muted));
                        ui.label(
                            crate::i18n::text(format!(
                                "uses code type {t:X}, which EmblemWeave cannot run (no switch)"
                            ))
                            .size(12.0)
                            .color(p.warn),
                        );
                        return;
                    }
                    let mut is_on = on.contains(&c.name);
                    if widgets::toggle(ui, &p, &mut is_on).changed() {
                        if is_on {
                            on.push(c.name.clone());
                        } else {
                            on.retain(|n| n != &c.name);
                        }
                        enabled_changed = true;
                    }
                    ui.label(crate::i18n::text(&c.name).color(p.ink));
                    ui.label(
                        crate::i18n::text(format!("{} words", c.words.len()))
                            .size(12.0)
                            .color(p.muted),
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                if widgets::button(ui, &p, "Edit file", true).clicked() {
                    let _ = std::process::Command::new("notepad").arg(&f.path).spawn();
                }
            });
            ui.add_space(6.0);
        }
        ui.separator();
        ui.label(
            crate::i18n::text("Add codes")
                .font(theme::semibold(14.0))
                .color(p.ink),
        );
        ui.label(
            crate::i18n::text("Paste codes as they are shared for Atmosphere: a [Name] line, then the code's hex words. Several codes can go in one paste.")
                .size(12.5)
                .color(p.muted),
        );
        ui.horizontal(|ui| {
            ui.label(crate::i18n::text("File name"));
            ui.add(
                egui::TextEdit::singleline(&mut app.cheats_ui.new_name)
                    .hint_text(crate::i18n::tr("my-codes"))
                    .desired_width(200.0),
            );
        });
        ui.add(
            egui::TextEdit::multiline(&mut app.cheats_ui.new_codes)
                .font(egui::TextStyle::Monospace)
                .desired_rows(6)
                .desired_width(f32::INFINITY)
                .hint_text(crate::i18n::tr("[Max gold]\n04100000 01234567 0098967F")),
        );
        ui.horizontal(|ui| {
            let parsed = cheats::parse_codes(&app.cheats_ui.new_codes);
            let ok = matches!(&parsed, Ok(c) if !c.is_empty());
            if widgets::button(ui, &p, "Add", ok).clicked() {
                let name = crate::mods::clean_name(if app.cheats_ui.new_name.trim().is_empty() {
                    "codes"
                } else {
                    app.cheats_ui.new_name.trim()
                });
                let path = dir.join(format!("{name}.txt"));
                let mut text = std::fs::read_to_string(&path).unwrap_or_default();
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(app.cheats_ui.new_codes.trim());
                text.push('\n');
                let _ = std::fs::create_dir_all(&dir);
                message = Some(match std::fs::write(&path, text) {
                    Ok(()) => (format!("Added to {}", path.display()), Tone::Ok),
                    Err(e) => (
                        format!("Could not write {}: {e}", path.display()),
                        Tone::Bad,
                    ),
                });
                app.cheats_ui.new_codes.clear();
                app.cheats_ui.loaded = false;
            }
            if let Err(e) = &parsed {
                if !app.cheats_ui.new_codes.trim().is_empty() {
                    ui.label(crate::i18n::text(e).color(p.bad));
                }
            }
            if widgets::button(ui, &p, "Import .txt…", true).clicked() {
                if let Some(f) = crate::pickers::FileDialog::new()
                    .add_filter("Atmosphere cheats", &["txt"])
                    .pick_file()
                {
                    message = Some(match copy_in(&dir, &f) {
                        Ok(()) => ("Imported the cheat file".into(), Tone::Ok),
                        Err(e) => (e, Tone::Bad),
                    });
                    app.cheats_ui.loaded = false;
                }
            }
            if widgets::button(ui, &p, "Open cheats folder", true).clicked() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = crate::platform::open_folder(&dir);
            }
            if widgets::button(ui, &p, "Reload", true).clicked() {
                app.cheats_ui.loaded = false;
            }
        });
        ui.label(
            crate::i18n::text("Codes that patch the game's instructions do nothing here (the code is compiled ahead of time); codes that change data, follow pointers or test buttons work. Button tests read the first controller.")
                .size(12.5)
                .color(p.muted),
        );
    });
    if enabled_changed {
        cheats::save_enabled(&dir, &app.cheats_ui.enabled);
    }

    // ------------------------------------------------------------ tables
    widgets::section(ui, &p, "Cheat Engine tables", |ui| {
        ui.horizontal(|ui| {
            if widgets::button(ui, &p, "Load table…", true).clicked() {
                if let Some(f) = crate::pickers::FileDialog::new()
                    .add_filter("Cheat Engine table", &["CT", "ct"])
                    .pick_file()
                {
                    message = Some(
                        match std::fs::read_to_string(&f)
                            .map_err(|e| e.to_string())
                            .and_then(|t| cheats::parse_table("", &t))
                            .and_then(|_| copy_in(&dir, &f))
                        {
                            Ok(()) => ("Loaded the table".into(), Tone::Ok),
                            Err(e) => (e, Tone::Bad),
                        },
                    );
                    app.cheats_ui.loaded = false;
                }
            }
        });
        ui.label(
            crate::i18n::text("Switch on a script entry to find its pattern in the game's memory; the values below it then show live. The script switch only finds addresses; it does not apply a cheat by itself. Type a value and press Enter to write it, or tick Freeze to hold it.")
                .size(12.5)
                .color(p.muted),
        );
        let pid = game.as_ref().map(|g| g.pid);
        for t in app.cheats_ui.tables.iter_mut() {
            forget_old_process(t, pid);
        }
        for (ti, t) in app.cheats_ui.tables.iter_mut().enumerate() {
            egui::CollapsingHeader::new(
                crate::i18n::text(&t.table.name)
                    .font(theme::semibold(14.0))
                    .color(p.ink),
            )
            .id_salt(("table", ti))
            .default_open(true)
            .show(ui, |ui| {
                let entries = t.table.entries.clone();
                for e in &entries {
                    entry(ui, &p, t, e, None, game.as_ref(), &mut message);
                }
                if widgets::button(ui, &p, "Remove table", true).clicked() {
                    let _ = std::fs::rename(&t.path, t.path.with_extension("CT.removed"));
                    app.cheats_ui.loaded = false;
                }
            });
        }
    });

    // Hand the switched-on codes and frozen values to the cheat thread.
    if let Some(r) = &app.cheats_ui.runner {
        let mut codes = Vec::new();
        for f in &app.cheats_ui.files {
            let on = app
                .cheats_ui
                .enabled
                .get(&f.name)
                .cloned()
                .unwrap_or_default();
            codes.extend(cheats::codes_to_run(&f.codes, &on));
        }
        let freezes: Vec<(u64, Vec<u8>)> = app
            .cheats_ui
            .tables
            .iter()
            .flat_map(|t| t.frozen.values().cloned())
            .collect();
        let mut s = r.lock().unwrap();
        s.codes = codes;
        s.freezes = freezes;
    }
    if let Some((text, tone)) = message {
        app.notify(text, tone);
    }
}

type Game = crate::cheats::process::Process;

fn entry(
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    t: &mut TableState,
    e: &Entry,
    parent: Option<u64>,
    game: Option<&Arc<Game>>,
    message: &mut Option<(String, Tone)>,
) {
    let mut addr = None;
    let script = !e.scans.is_empty() || e.unsupported_script;
    let done = t.pending.get(&e.id).and_then(|s| s.lock().unwrap().take());
    if let Some(found) = done {
        t.pending.remove(&e.id);
        if !found.is_empty() && found.iter().all(|(_, a)| a.is_some()) {
            for (sym, a) in found {
                t.symbols.insert(sym, a.unwrap());
            }
            t.active.insert(e.id.clone());
            t.notes.insert(
                e.id.clone(),
                "found; edit or freeze the values below".into(),
            );
        } else {
            t.notes.insert(
                e.id.clone(),
                "pattern not found (the data may not be loaded yet: try again in game)".into(),
            );
        }
    }
    if script {
        ui.horizontal(|ui| {
            if e.unsupported_script {
                // No switch: this entry's script patches the game's code, which EmblemWeave cannot do, and the scan
                // path below would only ever end in "pattern not found".
                ui.label(
                    crate::i18n::text(&e.description)
                        .font(theme::semibold(13.5))
                        .color(p.ink),
                );
                ui.label(
                    crate::i18n::text("uses script commands EmblemWeave cannot run (no switch)")
                        .size(12.0)
                        .color(p.warn),
                );
                return;
            }
            let mut on = t.active.contains(&e.id) || t.pending.contains_key(&e.id);
            let r = widgets::toggle(ui, p, &mut on);
            ui.label(
                crate::i18n::text(&e.description)
                    .font(theme::semibold(13.5))
                    .color(p.ink),
            );
            if let Some(n) = t.notes.get(&e.id) {
                ui.label(crate::i18n::text(n).size(12.0).color(p.muted));
            }
            if r.changed() {
                if on {
                    match game {
                        None => {
                            *message = Some((
                                "Start the game first: the pattern is searched in its memory"
                                    .into(),
                                Tone::Warn,
                            ))
                        }
                        Some(g) => {
                            let (g, scans) = (g.clone(), e.scans.clone());
                            let slot: Arc<Mutex<Option<Vec<(String, Option<u64>)>>>> =
                                Default::default();
                            let out = slot.clone();
                            std::thread::spawn(move || {
                                let r = scans
                                    .iter()
                                    .map(|s| {
                                        (
                                            s.symbol.to_ascii_lowercase(),
                                            cheats::aob_scan_parallel(
                                                g.as_ref(),
                                                cheats::GUEST_RANGE.0,
                                                cheats::GUEST_RANGE.1,
                                                &s.pattern,
                                            ),
                                        )
                                    })
                                    .collect();
                                *out.lock().unwrap() = Some(r);
                            });
                            t.pending.insert(e.id.clone(), slot);
                            t.notes
                                .insert(e.id.clone(), "searching the game's memory…".into());
                        }
                    }
                } else {
                    t.active.remove(&e.id);
                    t.pending.remove(&e.id);
                    for s in &e.scans {
                        t.symbols.remove(&s.symbol.to_ascii_lowercase());
                    }
                    t.notes.remove(&e.id);
                    let ids: Vec<String> = all_ids(e);
                    t.frozen.retain(|k, _| !ids.contains(k));
                }
            }
        });
    }
    if let Some(var) = e.var {
        addr = cheats::resolve(&e.address, parent, &t.symbols);
        ui.horizontal(|ui| {
            ui.add_space(if parent.is_some() { 24.0 } else { 0.0 });
            ui.label(crate::i18n::text(&e.description).color(p.body));
            match (addr, game) {
                (Some(a), Some(g)) => {
                    let mut buf = vec![0u8; var.size()];
                    let read_ok = g.read(a, &mut buf);
                    let value = if read_ok {
                        var.format(&buf, e.signed)
                    } else {
                        "??".into()
                    };
                    ui.label(
                        crate::i18n::text(&value)
                            .font(theme::mono(13.0))
                            .color(p.ink),
                    )
                    .on_hover_text(format!("{a:#x}"));
                    let text = t.edits.entry(e.id.clone()).or_default();
                    let r = ui.add(
                        egui::TextEdit::singleline(text)
                            .desired_width(90.0)
                            .hint_text(crate::i18n::tr("new value")),
                    );
                    if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        match var.encode(text) {
                            Some(b) => {
                                if !g.write(a, &b) {
                                    *message = Some((
                                        "Could not write to the game's memory".into(),
                                        Tone::Bad,
                                    ));
                                }
                                if let Some(f) = t.frozen.get_mut(&e.id) {
                                    f.1 = b;
                                }
                            }
                            None => {
                                *message =
                                    Some((format!("{text:?} is not a valid value"), Tone::Bad))
                            }
                        }
                        text.clear();
                    }
                    let mut frozen = t.frozen.contains_key(&e.id);
                    // An unreadable value is zeros in `buf`: freezing it would write those zeros into the game. The
                    // switch stays usable to release an existing freeze.
                    let freeze = ui.add_enabled_ui(frozen || read_ok, |ui| {
                        ui.checkbox(&mut frozen, crate::i18n::text("Freeze"))
                    });
                    if freeze.inner.changed() {
                        if frozen {
                            t.frozen.insert(e.id.clone(), (a, buf));
                        } else {
                            t.frozen.remove(&e.id);
                        }
                    }
                }
                (None, _) => {
                    ui.label(
                        crate::i18n::text("switch on the entry above")
                            .size(12.0)
                            .color(p.muted),
                    );
                }
                (Some(_), None) => {
                    ui.label(
                        crate::i18n::text("game not running")
                            .size(12.0)
                            .color(p.muted),
                    );
                }
            }
        });
    } else if !script && !e.group && !e.address.is_empty() {
        addr = cheats::resolve(&e.address, parent, &t.symbols);
    }
    if e.children.is_empty() {
        return;
    }
    let child_parent = addr.or(parent);
    if script || e.group {
        egui::CollapsingHeader::new(if script {
            "Values".to_string()
        } else {
            e.description.clone()
        })
        .id_salt(("ce", &t.table.name, &e.id))
        .default_open(script && t.active.contains(&e.id))
        .show(ui, |ui| {
            for c in &e.children {
                entry(ui, p, t, c, child_parent, game, message);
            }
        });
    } else {
        ui.indent(("ce", &e.id), |ui| {
            for c in &e.children {
                entry(ui, p, t, c, child_parent, game, message);
            }
        });
    }
}

fn all_ids(e: &Entry) -> Vec<String> {
    let mut v = vec![e.id.clone()];
    for c in &e.children {
        v.extend(all_ids(c));
    }
    v
}

/// How many found records the page lists and gives switches. A scan can find more: `found_total` keeps that number so
/// the page can say the rest are not listed.
const UNIT_ROWS: usize = 40;

/// The per-unit switches, in the order `cheats::UnitCheats` holds them. The record has current HP, level and EXP; it has no
/// stat or max HP field, so a switch for those would write nothing the game reads.
const QUICK: [(&str, &str); cheats::QUICK_COUNT] = [
    (
        "Infinite HP",
        "current HP is held at 999 every tick, including from 0 HP; the record has no max HP field, the game computes it",
    ),
    (
        "EXP +99",
        "adds 99 EXP every quarter second, up to the end of the current level; it never writes the level",
    ),
];

fn clock_text(value: &[u8]) -> String {
    if value.len() < 6 {
        return "the save's clock".into();
    }
    let year = u16::from_le_bytes([value[0], value[1]]);
    format!(
        "{year:04}-{:02}-{:02} {:02}:{:02}",
        value[2], value[3], value[4], value[5]
    )
}

/// Party-wide modifications derived from ReWeaver's save layout: convoy row
/// quantities and the free-time clock that gives each chapter its turns.
fn toolbox(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    if app.cheats_ui.runner.is_none() {
        app.cheats_ui.runner = Some(cheats::start());
    }
    if app.cheats_ui.item_factor < 2 {
        app.cheats_ui.item_factor = 3;
    }
    let game = cheats::game();
    if let Some(done) = app
        .cheats_ui
        .item_search
        .as_ref()
        .and_then(|s| s.lock().unwrap().take())
    {
        app.cheats_ui.item_search = None;
        match done {
            Ok(mut m) => {
                // The search was started with the factor the UI showed then; the reader may have moved the value while
                // it ran, and the number on screen is what the multiplier must apply.
                m.factor = app.cheats_ui.item_factor.max(2);
                let (base, rows) = (m.base, m.slots.len());
                if let Some(r) = &app.cheats_ui.runner {
                    r.lock().unwrap().item_multiplier = Some(m);
                }
                app.cheats_ui.item_on = true;
                app.cheats_ui.item_status = crate::i18n::tr_args(
                    "Watching {rows} convoy rows at {base}.",
                    &[("rows", rows.to_string()), ("base", format!("{base:#x}"))],
                );
            }
            Err(e) => {
                app.cheats_ui.item_on = false;
                app.cheats_ui.item_status = e.clone();
                app.notify(e, Tone::Bad);
            }
        }
    }
    if let Some(done) = app
        .cheats_ui
        .clock_search
        .as_ref()
        .and_then(|s| s.lock().unwrap().take())
    {
        app.cheats_ui.clock_search = None;
        match done {
            Ok(c) => {
                let (n, text) = (c.addresses.len(), clock_text(&c.value));
                if let Some(r) = &app.cheats_ui.runner {
                    r.lock().unwrap().clock_freeze = Some(c);
                }
                app.cheats_ui.clock_on = true;
                app.cheats_ui.clock_status = crate::i18n::tr_args(
                    "Holding {text} in {n} memory location(s).",
                    &[("text", text), ("n", n.to_string())],
                );
            }
            Err(e) => {
                app.cheats_ui.clock_on = false;
                app.cheats_ui.clock_status = e.clone();
                app.notify(e, Tone::Bad);
            }
        }
    }

    widgets::section(ui, &p, "Party & free time", |ui| {
        ui.label(
            crate::i18n::text(
                "These use the save layout ReWeaver and the community save editor document: convoy rows hold a quantity, and free time spends one turn each time the clock crosses a six-hour boundary.",
            )
            .size(12.0)
            .color(p.muted),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let mut on = app.cheats_ui.item_on;
            if widgets::toggle(ui, &p, &mut on).changed() {
                if on {
                    match (game.clone(), crate::config::Config::save_dir()) {
                        (Some(g), Some(dir)) => {
                            let factor = app.cheats_ui.item_factor.max(2);
                            let slot: Arc<Mutex<Option<Result<cheats::ItemMultiplier, String>>>> = Default::default();
                            let out = slot.clone();
                            std::thread::spawn(move || {
                                let r = cheats::find_item_multiplier(g.as_ref(), &dir, factor);
                                *out.lock().unwrap() = Some(r);
                            });
                            app.cheats_ui.item_search = Some(slot);
                            app.cheats_ui.item_on = true;
                            app.cheats_ui.item_status = crate::i18n::tr("Searching the game's memory for the current convoy…");
                        }
                        (None, _) => {
                            app.cheats_ui.item_on = false;
                            app.notify("Start the game and load a save first", Tone::Warn);
                        }
                        (_, None) => {
                            app.cheats_ui.item_on = false;
                            app.notify("The launcher's save folder is not set up yet", Tone::Warn);
                        }
                    }
                } else {
                    app.cheats_ui.item_on = false;
                    app.cheats_ui.item_search = None;
                    app.cheats_ui.item_status = crate::i18n::tr("Off.");
                    if let Some(r) = &app.cheats_ui.runner {
                        r.lock().unwrap().item_multiplier = None;
                    }
                }
            }
            ui.label(crate::i18n::text("Item pickup multiplier").font(theme::semibold(13.0)).color(p.ink))
                .on_hover_text(crate::i18n::tr("Multiplies the quantity the game adds to an existing stack of 2 or more. New rows and one-slot gear are left alone"));
            let mut factor = app.cheats_ui.item_factor.max(2);
            if ui
                .add(egui::DragValue::new(&mut factor).range(2..=9).speed(0.2))
                .on_hover_text(crate::i18n::tr("How many times each pickup is multiplied (2-9)"))
                .changed()
            {
                app.cheats_ui.item_factor = factor;
                if let Some(r) = &app.cheats_ui.runner {
                    if let Some(m) = r.lock().unwrap().item_multiplier.as_mut() {
                        m.factor = factor;
                    }
                }
            }
            ui.label(crate::i18n::text("×").color(p.muted));
        });
        if !app.cheats_ui.item_status.is_empty() {
            // Stored already translated when it is set, so the render only draws it.
            ui.label(
                egui::RichText::new(&app.cheats_ui.item_status)
                    .size(11.5)
                    .color(p.muted),
            );
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let mut on = app.cheats_ui.clock_on;
            if widgets::toggle(ui, &p, &mut on).changed() {
                if on {
                    match (game.clone(), crate::config::Config::save_dir()) {
                        (Some(g), Some(dir)) => {
                            let slot: Arc<Mutex<Option<Result<cheats::ClockFreeze, String>>>> = Default::default();
                            let out = slot.clone();
                            std::thread::spawn(move || {
                                let r = cheats::find_clock_freeze(g.as_ref(), &dir);
                                *out.lock().unwrap() = Some(r);
                            });
                            app.cheats_ui.clock_search = Some(slot);
                            app.cheats_ui.clock_on = true;
                            app.cheats_ui.clock_status = crate::i18n::tr("Looking for the free-time clock in the game's memory…");
                        }
                        (None, _) => {
                            app.cheats_ui.clock_on = false;
                            app.notify("Start the game and load a save first", Tone::Warn);
                        }
                        (_, None) => {
                            app.cheats_ui.clock_on = false;
                            app.notify("The launcher's save folder is not set up yet", Tone::Warn);
                        }
                    }
                } else {
                    app.cheats_ui.clock_on = false;
                    app.cheats_ui.clock_search = None;
                    app.cheats_ui.clock_status = crate::i18n::tr("Off.");
                    if let Some(r) = &app.cheats_ui.runner {
                        r.lock().unwrap().clock_freeze = None;
                    }
                }
            }
            ui.label(crate::i18n::text("Hold the free-time clock")
                .font(theme::semibold(13.0))
                .color(p.ink))
                .on_hover_text(crate::i18n::tr("Holds the in-game date and time at the save's current value, so the clock does not cross the six-hour boundaries that spend free-time turns. When the seconds byte is stored elsewhere, the hold is to the minute"));
        });
        if !app.cheats_ui.clock_status.is_empty() {
            ui.label(
                egui::RichText::new(&app.cheats_ui.clock_status)
                    .size(11.5)
                    .color(p.muted),
            );
        }
        ui.label(
            crate::i18n::text(
                "Switch the clock hold on while free time is visible. It holds the current date and time (to the minute when the seconds field is stored elsewhere), so exploration and activities do not cross a turn boundary. Switching it off lets the clock run again from the held time; it does not spend or refund turns.",
            )
            .size(11.0)
            .color(p.muted),
        );
    });
}

/// What the unit list shows for one record: the game's own person id, the display name the launcher resolved from the save and game
/// data, and this record's place among copies of that character. A record whose identity does not check is `Unknown Unit`: no name is
/// taken from HP, level, an address or scan order.
#[derive(Clone, Debug, PartialEq, Eq)]
struct UnitLabel {
    pid: u32,
    name: String,
    copies: u16,
    copy_no: u16,
    max_hp: u32,
    side: u8,
}

fn unit_labels(
    ids: &[(u64, u32)],
    meta: &HashMap<u32, cheats::meta::Entry>,
    seen: &HashMap<u64, u32>,
) -> Vec<UnitLabel> {
    unit_labels_with_sides(ids, meta, seen, &HashMap::new())
}

fn unit_labels_with_sides(
    ids: &[(u64, u32)],
    meta: &HashMap<u32, cheats::meta::Entry>,
    seen: &HashMap<u64, u32>,
    info: &HashMap<u64, cheats::DiscoveryUnit>,
) -> Vec<UnitLabel> {
    let mut out: Vec<UnitLabel> = ids
        .iter()
        .map(|&(addr, pid)| {
            let entry = if pid != 0 { meta.get(&pid) } else { None };
            let name = entry
                .map(|e| e.name.clone())
                .unwrap_or_else(|| format!("Unidentified unit (pid {pid:#010x})"));
            let max_hp = entry
                .map(|e| u32::from(e.max_hp))
                .unwrap_or(0)
                .max(seen.get(&addr).copied().unwrap_or(0))
                .max(info.get(&addr).map(|d| d.max_hp).unwrap_or(0));
            UnitLabel {
                pid,
                name,
                copies: 0,
                copy_no: 0,
                max_hp,
                side: info
                    .get(&addr)
                    .map(|d| d.side)
                    .unwrap_or(cheats::SIDE_UNKNOWN),
            }
        })
        .collect();
    // Three enemies can share one localized name (Striped Wolf). Give distinct people a stable ordinal so a player can
    // tell the rows apart without reading memory addresses.
    let mut by_name: HashMap<String, Vec<u32>> = HashMap::new();
    for l in &out {
        if l.pid == 0 {
            continue;
        }
        let list = by_name.entry(l.name.clone()).or_default();
        if !list.contains(&l.pid) {
            list.push(l.pid);
        }
    }
    for l in &mut out {
        if l.pid == 0 {
            continue;
        }
        if let Some(list) = by_name.get(&l.name) {
            if list.len() > 1 {
                if let Some(pos) = list.iter().position(|&p| p == l.pid) {
                    l.name = format!("{} {}", l.name, pos + 1);
                }
            }
        }
    }
    for i in 0..out.len() {
        if out[i].pid == 0 {
            continue;
        }
        let mut count = 0u16;
        let mut index = 0u16;
        for j in 0..out.len() {
            if out[j].pid != out[i].pid {
                continue;
            }
            if j <= i {
                index += 1;
            }
            count += 1;
        }
        out[i].copies = count;
        out[i].copy_no = index;
    }
    out
}

/// Unit rows that match the filter, by display name, person id or "copy". An empty filter keeps every row.
fn visible_units(labels: &[UnitLabel], filter: &str) -> Vec<usize> {
    let f = filter.trim().to_ascii_lowercase();
    labels
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            f.is_empty()
                || l.name.to_ascii_lowercase().contains(&f)
                || format!("{:#x}", l.pid).contains(&f)
                || l.pid.to_string().contains(&f)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Applies a one-shot action to every listed copy of the selected character. Each copy is re-checked against the same
/// person id first, so a copied or relocated record cannot receive the action under another character's identity.
fn apply_action_to_copies(
    g: &dyn cheats::Memory,
    pairs: &[(u64, u32)],
    pid: u32,
    action: cheats::UnitAction,
) -> Result<(usize, String), String> {
    if pid == 0 {
        return Err("the selected record has no checked identity; it cannot be edited".into());
    }
    let (mut done, mut last_ok, mut last_err) = (0usize, String::new(), None);
    for &(addr, other) in pairs {
        if other != pid {
            continue;
        }
        match cheats::apply_unit_action_checked(g, addr, pid, action) {
            Ok(text) => {
                done += 1;
                last_ok = text;
            }
            Err(e) => last_err = Some(e),
        }
    }
    if done > 0 {
        Ok((done, last_ok))
    } else {
        Err(last_err.unwrap_or_else(|| "the unit record is no longer available".into()))
    }
}

/// Reads the save once (on a worker thread) and writes `units-meta.txt` for the F1 tab: the English name of every person the save
/// holds, with the maximum HP the game wrote. No game data or save means no table, and the engine then says `Unknown Unit`.
fn start_meta_load(app: &mut App) {
    if app.cheats_ui.meta.is_some() || app.cheats_ui.meta_loading || app.cheats_ui.meta_tried {
        return;
    }
    app.cheats_ui.meta_tried = true;
    let Some(romfs) = crate::pages::saves::romfs_dir(app) else {
        return;
    };
    let Some(save_dir) = crate::config::Config::save_dir() else {
        return;
    };
    app.cheats_ui.meta_loading = true;
    let (tx, rx) = std::sync::mpsc::channel();
    app.cheats_ui.meta_rx = Some(rx);
    std::thread::spawn(move || {
        let ids = crate::savefile::Ids::from_romfs(&romfs);
        // Every `PID_` in the game data gets a name, so units that are not in any save (enemies, generic NPCs, green
        // allies, reinforcements) resolve to their real names too. A save later adds a trustworthy maximum HP.
        let mut table: HashMap<u32, cheats::meta::Entry> = HashMap::new();
        for (&pid, name) in &ids.people {
            if pid != 0 && !name.trim().is_empty() {
                table.insert(
                    pid,
                    cheats::meta::Entry {
                        name: name.clone(),
                        max_hp: 0,
                    },
                );
            }
        }
        // The game resumes whichever slot the player last used, and a person id is the same in every slot: read them all, so the
        // list is named the same whichever one is loaded. Reading only `Auto` left the party of a chapter slot unnamed.
        let dir = crate::saves::account_dir(&save_dir).join("000");
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .map(|it| {
                it.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.is_file())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        for path in files {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.ends_with(".bak") || name.ends_with(".orig") || name == "Global" {
                continue;
            }
            let Ok(slot) = crate::savefile::Slot::open(&path) else {
                continue;
            };
            for u in slot.units(&ids) {
                let Some(bytes) = slot.payload.get(u.at..u.at + 4) else {
                    continue;
                };
                let pid = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                if pid == 0 {
                    continue;
                }
                let name = if u.name.trim().is_empty() {
                    format!("Unidentified unit (pid {pid:#010x})")
                } else {
                    u.name.clone()
                };
                let e = table.entry(pid).or_insert(cheats::meta::Entry {
                    name: name.clone(),
                    max_hp: 0,
                });
                if e.name.trim().is_empty() {
                    e.name = name;
                }
                // A one-byte low HP in a save is a current value (the rescue Citizen is stored at 1 HP with a computed
                // maximum of 4), so it must never be written as a maximum. Wider fields and normal values are maximums.
                let trusted = u.hp_width >= 2 || u.max_hp >= 5;
                if trusted && u.max_hp > e.max_hp {
                    e.max_hp = u.max_hp;
                }
            }
        }
        let rows: Vec<(u32, u16, String)> = table
            .iter()
            .map(|(&pid, e)| (pid, e.max_hp, e.name.clone()))
            .collect();
        if !rows.is_empty() {
            let _ = cheats::meta::write(&rows);
        }
        let _ = tx.send(table);
    });
}

fn poll_meta_load(app: &mut App) {
    let Some(rx) = app.cheats_ui.meta_rx.take() else {
        return;
    };
    match rx.try_recv() {
        Ok(table) => {
            app.cheats_ui.meta = Some(table);
            app.cheats_ui.meta_loading = false;
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => app.cheats_ui.meta_rx = Some(rx),
        Err(std::sync::mpsc::TryRecvError::Disconnected) => app.cheats_ui.meta_loading = false,
    }
}

/// Quick cheats: per-unit switches for the units found in the game's memory.
pub fn quick(app: &mut App, ui: &mut egui::Ui) {
    let p = app.config.theme.palette();
    if app.cheats_ui.runner.is_none() {
        app.cheats_ui.runner = Some(cheats::start());
    }
    if cheats::game().is_some() {
        start_meta_load(app);
        poll_meta_load(app);
    }
    toolbox(app, ui);
    let game = cheats::game();
    if game.is_none() {
        app.cheats_ui.forget_stopped_game(); // the switches and records belong to the process that is gone
    }
    widgets::section(ui, &p, "Units on the map", |ui| {
        ui.label(
            crate::i18n::text("Finds the units in the game's memory by the layout their records share (experimental: results may include units not on the map). Search once a map is loaded, and again on the next map.")
                .size(12.5)
                .color(p.muted),
        );
        ui.label(
                            crate::i18n::text("Each unit has two switches: Infinite HP (every record of that character is written back to its maximum HP after the game applies damage; it is damage correction, not damage prevention) and EXP +99 (99 EXP every quarter second, up to the end of the current level; the level is never written). The record holds current HP, level and EXP, and nothing else. Select a unit for the one-shot Restore HP, Level +1, Set Level 10 and Reset buttons. The in-game menu's Quick tab (F10) uses this same state.")
                .size(12.5)
                .color(p.body),
        );
        ui.label(
            crate::i18n::text("Switching a cheat off stops holding it; values it already wrote stay. These switches are one state shared with the engine's F1 Cheats tab: a switch set there shows here, and the units it found are listed here too.")
                .size(11.5)
                .color(p.muted),
        );
        let suspended_now = app
            .cheats_ui
            .runner
            .as_ref()
            .is_some_and(|r| r.lock().unwrap().suspended);
        ui.horizontal(|ui| {
            let label = if suspended_now {
                "Resume cheats"
            } else {
                "Suspend cheats"
            };
            if widgets::button(ui, &p, label, game.is_some()).clicked() {
                let new = !suspended_now;
                let mut error = None;
                if let (Some(pid), Some(path)) = (game.as_ref().map(|g| g.pid), cheats::suspend::path()) {
                    if let Err(e) = cheats::suspend::save(&path, pid, new) {
                        error = Some(e);
                    }
                }
                if let Some(r) = &app.cheats_ui.runner {
                    r.lock().unwrap().suspended = new;
                }
                if let Some(e) = error {
                    app.notify(
                        format!("The suspension could not be shared with the engine: {e}"),
                        Tone::Warn,
                    );
                } else {
                    app.notify(
                        if new {
                            "Cheats suspended: settings and targets are kept; no writes are made until resumed"
                        } else {
                            "Cheats resumed"
                        },
                        Tone::Ok,
                    );
                }
            }
            if suspended_now {
                ui.label(
                    crate::i18n::text("Suspended: settings are kept, and no cheat writes until you resume.")
                        .color(p.warn),
                );
            }
        });

        let busy = app.cheats_ui.searching.is_some();
        ui.horizontal(|ui| {
            if busy {
                // Show progress and cancel button while scanning.
                let cancel = app.cheats_ui.scan_cancel.clone();
                let progress = app.cheats_ui.scan_progress.clone();
                let start = app.cheats_ui.scan_start;

                let (completed, total, found, elapsed, canceled, timed_out, device_lost, regions, bytes, rejected) = if let Some(ref p) = progress {
                    let pg = p.lock().unwrap_or_else(|e| e.into_inner());
                    (
                        pg.completed_pieces,
                        pg.total_pieces,
                        pg.units_found,
                        pg.elapsed_secs,
                        pg.canceled,
                        pg.timed_out,
                        pg.device_lost,
                        pg.regions_examined,
                        pg.bytes_examined,
                        pg.candidates_rejected,
                    )
                } else {
                    (0, 0, 0, 0.0, false, false, false, 0, 0, 0)
                };
                // Which pass is reading, so "0 units" says where the scan has looked.
                let pass = progress
                    .as_ref()
                    .map(|p| p.lock().unwrap_or_else(|e| e.into_inner()).pass_name())
                    .unwrap_or("not started");

                // Cancel and the deadline are observed when a read returns. The status says so rather than implying a
                // ReadProcessMemory call in flight can be interrupted.
                let status = if device_lost {
                    "The game closed; finishing the scan…".to_string()
                } else if timed_out {
                    "Timed out; waiting for the current memory read to return".to_string()
                } else if canceled {
                    "Cancelling; waiting for the current memory read to return".to_string()
                } else if total > 0 {
                    format!(
                        "Scanning {pass}: {}/{} pieces, {} unit(s), {} rejected, {} regions, {:.0} MB ({:.1}s)",
                        completed,
                        total,
                        found,
                        rejected,
                        regions,
                        bytes as f64 / (1024.0 * 1024.0),
                        elapsed
                    )
                } else {
                    "Searching…".to_string()
                };

                if widgets::button(ui, &p, "Cancel", !canceled && !device_lost).clicked() {
                    if let Some(c) = cancel {
                        c.cancel();
                    }
                    // Show the request immediately even while a read is blocked. The worker keeps running until that
                    // read returns, so this is deliberately "Cancelling", not "Cancelled".
                    if let Some(pg) = &progress {
                        let mut pg = pg.lock().unwrap_or_else(|e| e.into_inner());
                        pg.canceled = true;
                        pg.elapsed_secs = start.map_or(pg.elapsed_secs, |s| s.elapsed().as_secs_f64());
                    }
                }
                ui.label(crate::i18n::text(&status).color(p.muted));
            } else {
                if widgets::button(ui, &p, "Find units", game.is_some()).clicked() {
                    if let Some(g) = game.as_ref() {
                        let started = Instant::now();
                        match cheats::discover_units(g.as_ref()) {
                            Ok(found) => {
                                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                                crate::jobs::launcher_log(
                                    cheats::find_units_walk_log_line(found.len(), elapsed_ms),
                                );
                                let mut addrs: Vec<u64> = found.iter().map(|u| u.record).collect();
                                addrs.sort_unstable();
                                addrs.dedup();
                                app.cheats_ui.found_total = found.len();
                                app.cheats_ui.units = addrs.into_iter().take(UNIT_ROWS).collect();
                                app.cheats_ui.searching = None;
                                app.cheats_ui.scan_cancel = None;
                                app.cheats_ui.scan_progress = None;
                                app.cheats_ui.scan_start = None;
                                if let Some(r) = &app.cheats_ui.runner {
                                    r.lock().unwrap().rejected = 0;
                                }
                                let keep: HashSet<u64> = app.cheats_ui.units.iter().copied().collect();
                                app.cheats_ui.unit_max.retain(|k, _| keep.contains(k));
                                app.cheats_ui.unit_pids.retain(|k, _| keep.contains(k));
                                app.cheats_ui.unit_cheats.retain(|k, _| keep.contains(k));
                                app.cheats_ui.unit_info.clear();
                                for u in &found {
                                    if !keep.contains(&u.record) {
                                        continue;
                                    }
                                    app.cheats_ui.unit_info.insert(u.record, u.clone());
                                    app.cheats_ui.unit_pids.insert(u.record, u.pid);
                                    let meta_max = app
                                        .cheats_ui
                                        .meta
                                        .as_ref()
                                        .and_then(|m| m.get(&u.pid))
                                        .map(|e| u32::from(e.max_hp))
                                        .unwrap_or(0);
                                    let mut best = app
                                        .cheats_ui
                                        .unit_max
                                        .get(&u.record)
                                        .copied()
                                        .unwrap_or(0)
                                        .max(u.max_hp)
                                        .max(meta_max);
                                    if u.hp < cheats::unit::MAX_HP {
                                        best = best.max(u.hp);
                                    }
                                    app.cheats_ui.unit_max.insert(u.record, best);
                                    if !app.cheats_ui.unit_cheats.contains_key(&u.record) {
                                        let on = app
                                            .cheats_ui
                                            .unit_config
                                            .get(&u.pid)
                                            .copied()
                                            .unwrap_or([false, false]);
                                        app.cheats_ui.unit_cheats.insert(u.record, on);
                                    }
                                }
                                if !keep.contains(&app.cheats_ui.selected_unit.unwrap_or(0)) {
                                    app.cheats_ui.selected_unit = None;
                                }
                                let count = |side: u8| found.iter().filter(|u| u.side == side).count();
                                app.notify(
                                    format!(
                                        "Found {} unit(s): {} player, {} enemy, {} ally, {} neutral/other · walked the game's unit lists in {:.2} ms, no heap scan",
                                        found.len(),
                                        count(cheats::SIDE_PLAYER),
                                        count(cheats::SIDE_ENEMY),
                                        count(cheats::SIDE_ALLY),
                                        count(cheats::SIDE_NEUTRAL),
                                        elapsed_ms
                                    ),
                                    Tone::Ok,
                                );
                            }
                            Err(e) => {
                                // Keep any earlier valid list: a temporary title screen or loading state must not erase it.
                                app.cheats_ui.searching = None;
                                app.notify(format!("Find units: {e}"), Tone::Warn);
                            }
                        }
                    }
                } else if false {
                    // The engine keeps the party on screen in `cheats/units.txt`, written for this run of the game. Reading that
                    // list is a few dozen bytes; the heap walk is about 11 GB, and that walk is what stalled the game's audio
                    // during a scan (issue #76). A row that no longer checks is dropped, and an empty or foreign file falls
                    // through to the scan, so this is a fast path, not the only path.
                    let from_engine: Vec<u64> = game
                        .as_ref()
                        .and_then(|g| {
                            cheats::shared::path().map(|path| {
                                let mut rows: Vec<u64> =                                     cheats::shared::load(&path, g.pid)
                                    .into_iter()
                                    .filter(|u| {
                                        cheats::check_live_unit(g.as_ref(), u.addr)
                                            .is_ok_and(|live| u.pid == 0 || live.pid == u.pid)
                                    })
                                    .map(|u| u.addr)
                                    .collect();
                                rows.sort_unstable();
                                rows.dedup();
                                rows
                            })
                        })
                        .unwrap_or_default();
                    // A row the save cannot name is not a party member: the file can hold a list the game built for a scene (an
                    // intro roster), and the people in it have no save maximum. When none of the rows is named, the engine is
                    // asked to walk the heap again: its scan keeps the list with the most save-known people, which is the
                    // party the player has on this map.
                    let named = game.as_ref().is_some_and(|g| {
                        let Some(meta) = app.cheats_ui.meta.as_ref() else { return false };
                        from_engine.iter().any(|&a| cheats::unit_pid(g.as_ref(), a).is_some_and(|pid| pid != 0 && meta.contains_key(&pid)))
                    });
                    if !from_engine.is_empty() && named {
                        app.cheats_ui.found_total = from_engine.len();
                        app.cheats_ui.units = from_engine.into_iter().take(UNIT_ROWS).collect();
                        // The refused-write count belongs to the records that were on screen; a new set starts it again.
                        if let Some(r) = &app.cheats_ui.runner {
                            r.lock().unwrap().rejected = 0;
                        }
                        app.cheats_ui.unit_cheats.retain(|k, _| app.cheats_ui.units.contains(k));
                        app.cheats_ui.unit_max.retain(|k, _| app.cheats_ui.units.contains(k));
                        if !app.cheats_ui.units.contains(&app.cheats_ui.selected_unit.unwrap_or(0)) {
                            app.cheats_ui.selected_unit = None;
                        }
                        let n = app.cheats_ui.units.len();
                        app.notify(format!("Found {n} unit(s) from the game's own unit list; no memory scan was needed"), Tone::Ok);
                    } else if let Some(path) = cheats::scan_request::path() {
                        // No party in the file: the game's own scanner is cheaper than this process reading 11 GB, and it runs
                        // inside the game, where the pages are already mapped. Its result lands in the same file.
                        let _ = cheats::scan_request::request(&path);
                        app.notify(
                            "Asked the game's own scanner for the units on this map; the list fills in about ten seconds",
                            Tone::Ok,
                        );
                    } else if let Some(g) = game.clone() {
                        let cancel = Arc::new(ScanCancelToken::new());
                        let progress = Arc::new(Mutex::new(ScanProgress {
                            total_pieces: 0,
                            completed_pieces: 0,
                            units_found: 0,
                            elapsed_secs: 0.0,
                            remaining_secs: 0.0,
                            canceled: false,
                            timed_out: false,
                            device_lost: false,
                            regions_examined: 0,
                            bytes_examined: 0,
                            candidates_rejected: 0,
                            workers: 0,
                            pass: 0,
                            rejects: [0; cheats::UnitReject::COUNT],
                        }));
                        let start = Instant::now();
                        let out_cancel = cancel.clone();
                        let out_progress = progress.clone();
                        let slot: Arc<Mutex<Option<Result<Vec<u64>, String>>>> = Default::default();
                        let out_slot = slot.clone();

                        std::thread::spawn(move || {
                            let config = ScanUnitsConfig::default();
                            let (units, prog) = crate::scan_helper::scan_units_supervised(
                                g.pid,
                                config,
                                Some(&out_cancel),
                                Some(&out_progress),
                            );
                            let found = units.len();
                            // The raw scan matches the stat block shape. Before any address reaches the page, require
                            // the surrounding object header and the game's identity record too, so lookalike blocks and
                            // stale copies are dropped instead of being offered as writable units.
                            let result = cheats::scan_outcome(units, &prog).map(|units| {
                                units
                                    .into_iter()
                                    .filter(|&a| cheats::check_live_unit(g.as_ref(), a).is_ok())
                                    .collect::<Vec<_>>()
                            });
                            let (kept, error) = match &result {
                                Ok(units) => (units.len(), None),
                                Err(e) => (0, Some(e.as_str())),
                            };
                            // The notification is gone after a few seconds; the launcher log keeps the pass and reject
                            // summary for a report.
                            crate::jobs::launcher_log(cheats::find_units_log_line(found, kept, &prog, error));
                            *out_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                        });

                        app.cheats_ui.searching = Some(slot);
                        app.cheats_ui.scan_cancel = Some(cancel);
                        app.cheats_ui.scan_progress = Some(progress);
                        app.cheats_ui.scan_start = Some(start);
                    }
                }
            }
            if game.is_none() {
                ui.label(crate::i18n::text("Start the game first.").color(p.muted));
            }
        });

        // Check for completed scan.
        if let Some(done) = app
            .cheats_ui
            .searching
            .as_ref()
            .and_then(|s| s.lock().unwrap().take())
        {
            let diagnostics = app.cheats_ui.scan_progress.as_ref().map(|p| {
                let pg = p.lock().unwrap_or_else(|e| e.into_inner());
                // The pass and the reject breakdown are what say why a scan found nothing: a scan that matched no field
                // of the layout reads very differently from one that never reached the game's memory.
                let rejects = pg.reject_summary();
                format!(
                    "{} region(s), {:.1} MB, {} rejected ({}), {} worker(s), {:.1}s, last pass: {}",
                    pg.regions_examined,
                    pg.bytes_examined as f64 / (1024.0 * 1024.0),
                    pg.candidates_rejected,
                    if rejects.is_empty() {
                        "no candidate passed the first gate"
                    } else {
                        rejects.as_str()
                    },
                    pg.workers,
                    pg.elapsed_secs,
                    pg.pass_name()
                )
            });
            app.cheats_ui.searching = None;
            app.cheats_ui.scan_cancel = None;
            app.cheats_ui.scan_progress = None;
            app.cheats_ui.scan_start = None;
            match done {
                Ok(units) => {
                    app.cheats_ui.found_total = units.len();
                    app.cheats_ui.units = units.into_iter().take(UNIT_ROWS).collect();
                    // The refused-write count belongs to the records that were on screen; a new set starts it again.
                    if let Some(r) = &app.cheats_ui.runner {
                        r.lock().unwrap().rejected = 0;
                    }
                    app.cheats_ui
                        .unit_cheats
                        .retain(|k, _| app.cheats_ui.units.contains(k));
                    app.cheats_ui
                        .unit_max
                        .retain(|k, _| app.cheats_ui.units.contains(k));
                    if !app
                        .cheats_ui
                        .units
                        .contains(&app.cheats_ui.selected_unit.unwrap_or(0))
                    {
                        app.cheats_ui.selected_unit = None;
                    }
                    app.notify(
                        format!(
                            "Unit scan complete: {} record(s) found{}",
                            app.cheats_ui.units.len(),
                            diagnostics.map(|d| format!(" · {d}")).unwrap_or_default()
                        ),
                        Tone::Ok,
                    );
                }
                Err(e) => {
                    app.notify(format!("Unit scan failed: {e}"), Tone::Bad);
                }
            }
        }

        let Some(g) = game.as_deref() else { return };
        // The engine's F1 tab writes the same file. Take its switches four times a second; text this page wrote is skipped, so a
        // switch just clicked here is not undone before it is saved at the end of the frame.
        let shared_path = cheats::shared::path();
        if let Some(path) = &shared_path {
            if app
                .cheats_ui
                .shared_at
                .is_none_or(|t: Instant| t.elapsed().as_millis() >= 250)
            {
                app.cheats_ui.shared_at = Some(Instant::now());
                let text = cheats::shared::read_text(path).unwrap_or_default();
                if !text.is_empty() && text != app.cheats_ui.shared_text {
                    let pid = g.pid;
                    let units = cheats::shared::parse(&text, pid);
                    // The engine's rows are merged into the list instead of replacing it: a direct discovery that found
                    // all four sides must not be cut down to whatever the engine last wrote. A row that validates is
                    // added only when it is not listed yet; existing rows keep their order and selection.
                    for u in &units {
                        // A temporary copy of a character already listed (the game's record-copy hook can keep one at an
                        // older address) must not add a second row for the same person.
                        let already_listed = u.pid != 0
                            && app.cheats_ui.units.iter().any(|a| {
                                app.cheats_ui.unit_pids.get(a).copied() == Some(u.pid)
                                    || app
                                        .cheats_ui
                                        .unit_info
                                        .get(a)
                                        .is_some_and(|d| d.pid == u.pid)
                            });
                        if !already_listed
                            && !app.cheats_ui.units.contains(&u.addr)
                            && app.cheats_ui.units.len() < UNIT_ROWS
                            && cheats::check_live_unit(g, u.addr)
                                .is_ok_and(|live| u.pid == 0 || live.pid == u.pid)
                        {
                            app.cheats_ui.units.push(u.addr);
                            if u.pid != 0 {
                                app.cheats_ui.unit_pids.insert(u.addr, u.pid);
                            }
                        }
                        app.cheats_ui
                            .unit_cheats
                            .insert(u.addr, [u.infinite_hp, u.quick_level]);
                        // 999 is the held value of the Infinite HP switch, never a maximum; an older shared file could carry it.
                        if u.max_hp > 0 && u.max_hp < cheats::unit::MAX_HP {
                            let max = app.cheats_ui.unit_max.entry(u.addr).or_insert(u.max_hp);
                            *max = (*max).max(u.max_hp);
                        }
                    }
                    app.cheats_ui.shared_units = units;
                    app.cheats_ui.shared_text = text;
                }
            }
        }
        // The name comes from the person id inside each record, read live. Copies of one character share the name and are numbered;
        // a record whose identity does not check is `Unknown Unit`, never a guess.
        let pairs: Vec<(u64, u32)> = app
            .cheats_ui
            .units
            .iter()
            .map(|&a| (a, cheats::check_live_unit(g, a).map(|u| u.pid).unwrap_or(0)))
            .collect();
        // Persisted switches, keyed by the game's person id. Loading this every second means a switch set in the engine's
        // F1 tab shows here, and a switch set here is already in the file when the next session finds the same person.
        if app
            .cheats_ui
            .config_at
            .is_none_or(|t| t.elapsed().as_millis() >= 1000)
        {
            app.cheats_ui.config_at = Some(Instant::now());
            if let Some(path) = cheats::unit_config::path() {
                let map = cheats::unit_config::load(&path);
                if map != app.cheats_ui.unit_config {
                    app.cheats_ui.unit_config = map;
                    if !app.cheats_ui.shared_dirty {
                        for &(addr, pid) in &pairs {
                            if pid != 0 {
                                let on = app
                                    .cheats_ui
                                    .unit_config
                                    .get(&pid)
                                    .copied()
                                    .unwrap_or([false, false]);
                                app.cheats_ui.unit_cheats.insert(addr, on);
                            }
                        }
                    }
                }
            }
        }
        for &(addr, pid) in &pairs {
            if let Some(old) = app.cheats_ui.unit_pids.insert(addr, pid) {
                if old != pid && pid != 0 {
                    // Another character at the same address: its maximum and switches belong to the old one.
                    app.cheats_ui.unit_max.remove(&addr);
                    app.cheats_ui.unit_cheats.remove(&addr);
                }
            }
            if !app.cheats_ui.unit_cheats.contains_key(&addr) {
                let on = if pid != 0 {
                    app.cheats_ui
                        .unit_config
                        .get(&pid)
                        .copied()
                        .unwrap_or([false, false])
                } else {
                    [false, false]
                };
                app.cheats_ui.unit_cheats.insert(addr, on);
            }
        }
        let empty = HashMap::new();
        let labels = unit_labels_with_sides(
            &pairs,
            app.cheats_ui.meta.as_ref().unwrap_or(&empty),
            &app.cheats_ui.unit_max,
            &app.cheats_ui.unit_info,
        );
        ui.horizontal(|ui| {
            ui.label(crate::i18n::text("Filter").color(p.muted));
            ui.add(
                egui::TextEdit::singleline(&mut app.cheats_ui.unit_filter)
                    .hint_text(crate::i18n::tr("Unit name or person id")),
            );
        });
        let visible = visible_units(&labels, &app.cheats_ui.unit_filter);
        let suspended = app
            .cheats_ui
            .runner
            .as_ref()
            .is_some_and(|r| r.lock().unwrap().suspended);
        let mut release: Option<(u64, u32, u32)> = None;
        let mut config_error: Option<String> = None;
        egui::Grid::new("quick-units").num_columns(7).spacing([12.0, 6.0]).striped(true).show(ui, |ui| {
            if !visible.is_empty() {
                for h in ["Unit", "Lv", "HP", "EXP", "State", QUICK[0].0, QUICK[1].0] {
                    ui.label(crate::i18n::text(h).font(theme::semibold(12.0)).color(p.muted));
                }
                ui.end_row();
            }
            for n in visible {
                let a = pairs[n].0;
                let label = &labels[n];
                let mut b = [0u8; cheats::unit::LEN];
                let readable = g.read(a, &mut b) && cheats::looks_like_unit(&b);
                let live = if readable { cheats::check_live_unit(g, a).ok() } else { None };
                let identity_ok = live.is_some_and(|l| label.pid != 0 && l.pid == label.pid);
                let hp = if readable { u32::from_le_bytes([b[0x00], b[0x01], b[0x02], b[0x03]]) } else { 0 };
                // One byte: the byte at +7 belongs to the game, and a two-byte read turned a level 6 unit into level 518.
                let level = if readable { u16::from(b[0x06]) } else { 0 };
                let exp = if readable { u32::from_le_bytes([b[0x0C], b[0x0D], b[0x0E], b[0x0F]]) } else { 0 };
                let selected = app.cheats_ui.selected_unit == Some(a);
                let side_text = cheats::side_label(label.side);
                let text = if label.copies > 1 {
                    format!("[{side_text}] {} ({}/{})", label.name, label.copy_no, label.copies)
                } else {
                    format!("[{side_text}] {}", label.name)
                };
                if ui
                    .selectable_label(selected, text)
                    .on_hover_text(format!(
                        "person id {:#010x}{}\nrecord at {a:#x}",
                        label.pid,
                        if label.pid == 0 { " (identity did not check)" } else { "" }
                    ))
                    .clicked()
                {
                    app.cheats_ui.selected_unit = Some(a);
                    app.cheats_ui.pending_reset = None;
                }
                if !readable {
                    // Keep the row on screen and name it as unavailable instead of silently dropping it.
                    ui.label("—");
                    ui.label("—");
                    ui.label("—");
                    ui.label(crate::i18n::text("Unavailable").color(p.warn));
                    ui.label("");
                    ui.label("");
                    ui.end_row();
                    continue;
                }
                // The record's HP is the game's current HP, read again every frame. The maximum is the save's max HP (written by the
                // game), raised to the highest HP seen; a record with neither has no maximum and Restore HP is refused. A held 999 is
                // not a maximum: letting it into this value would make turning the hold off write 999 straight back.
                let max = app.cheats_ui.unit_max.entry(a).or_insert(0);
                if hp < cheats::unit::MAX_HP {
                    *max = (*max).max(hp);
                }
                *max = (*max).max(label.max_hp);
                let max = *max;
                ui.label(format!("{level}"));
                ui.label(format!("{hp} / {max}")).on_hover_text(match app.cheats_ui.meta.as_ref().and_then(|m| m.get(&label.pid)) {
                    Some(e) => format!("current HP, then the save's maximum HP ({})", e.max_hp),
                    None => format!("current HP, then the highest HP seen ({}); the save has no maximum for this person", max),
                });
                ui.label(format!("{exp}")).on_hover_text(format!(
                    "running EXP total; {} into this level",
                    exp.saturating_sub(u32::from(level.saturating_sub(1)) * 100)
                ));
                let mut flags = app.cheats_ui.unit_cheats.get(&a).copied().unwrap_or_default();
                let state = cheats::unit_cheat_state(
                    if identity_ok { live.as_ref() } else { None },
                    cheats::UnitCheats {
                        infinite_hp: flags[0],
                        quick_level: flags[1],
                    },
                    suspended,
                    false,
                );
                ui.label(crate::i18n::text(state.label()))
                    .on_hover_text(crate::i18n::tr(
                        "Disabled or Enforcing means the switch is off or the target value is held; Applying means the next write will set it; Suspended keeps the setting but writes nothing; Target unavailable means the record or its identity changed and must be found again; Failed means a write was refused.",
                    ));
                if identity_ok {
                    for (i, (_, help)) in QUICK.iter().enumerate() {
                        if i == 1 && !matches!(label.side, cheats::SIDE_PLAYER | cheats::SIDE_UNKNOWN) {
                            // Experience belongs to the player's units; allied green units get health restoration only.
                            flags[1] = false;
                            ui.label("—").on_hover_text(crate::i18n::tr(
                                "EXP +99 applies only to player-controlled units. Restore HP works for allied units.",
                            ));
                            continue;
                        }
                        if widgets::toggle(ui, &p, &mut flags[i])
                            .on_hover_text(*help)
                            .changed()
                        {
                            app.cheats_ui.shared_dirty = true;
                            let pid = label.pid;
                            if let Some(path) = cheats::unit_config::path() {
                                match cheats::unit_config::set_switch(&path, pid, i, flags[i]) {
                                    Ok(map) => {
                                        app.cheats_ui.unit_config = map;
                                    }
                                    Err(e) => config_error = Some(format!(
                                        "The saved unit switch could not be written: {e}"
                                    )),
                                }
                            }
                            // The hold left this record at 999; switching it off gives the character its real HP back now, not at
                            // the next Restore HP click. The maximum is the save's, or the highest HP seen before the hold.
                            if i == 0 && !flags[0] {
                                release = Some((a, pid, max));
                            }
                        }
                    }
                    app.cheats_ui.unit_cheats.insert(a, flags);
                } else {
                    ui.label(crate::i18n::text("Unavailable").color(p.warn));
                    ui.label("");
                    // An enabled switch whose target is gone is not left silently looking active.
                    app.cheats_ui.unit_cheats.insert(a, flags);
                }
                ui.end_row();
            }
        });
        if let Some(e) = config_error {
            app.cheats_ui.shared_error = Some(e);
        }
        if let Some((a, pid, max)) = release {
            let targets: Vec<u64> = app
                .cheats_ui
                .units
                .iter()
                .copied()
                .filter(|&t| {
                    (t == a || (pid != 0 && app.cheats_ui.unit_pids.get(&t) == Some(&pid)))
                        && cheats::check_live_unit(g, t).is_ok_and(|l| l.pid == pid)
                })
                .collect();
            let (mut done, mut last) = (0usize, None);
            for t in targets {
                match cheats::release_hp(g, t, max) {
                    Ok(()) => done += 1,
                    Err(e) => last = Some(e),
                }
            }
            if done > 0 {
                app.notify(
                    format!("Infinite HP off: HP set back to {max} on {done} record(s)"),
                    Tone::Ok,
                );
            } else if let Some(e) = last {
                app.notify(e, Tone::Warn);
            }
        }
        if app.cheats_ui.found_total > app.cheats_ui.units.len() {
            ui.label(
                crate::i18n::text(format!(
                    "Showing the first {} of the {} records the scan found; the rest are not listed and have no switches.",
                    app.cheats_ui.units.len(),
                    app.cheats_ui.found_total
                ))
                .size(11.5)
                .color(p.muted),
            );
        }
        if let Some(a) = app.cheats_ui.selected_unit {
            let selected_index = app.cheats_ui.units.iter().position(|&x| x == a);
            let selected_pid = selected_index.map(|i| labels[i].pid).unwrap_or(0);
            let selected_max = selected_index.map(|i| labels[i].max_hp).unwrap_or(0);
            let selected_side = selected_index
                .map(|i| labels[i].side)
                .unwrap_or(cheats::SIDE_UNKNOWN);
            let player_only = matches!(selected_side, cheats::SIDE_PLAYER | cheats::SIDE_UNKNOWN);
            let active = app
                .cheats_ui
                .unit_cheats
                .get(&a)
                .copied()
                .unwrap_or_default();
            let active_cheats = cheats::UnitCheats {
                infinite_hp: active[0],
                quick_level: active[1],
            };
            ui.horizontal(|ui| {
                if widgets::button(ui, &p, "Restore HP", true).clicked() {
                    if let Some(why) = cheats::action_conflict(active_cheats, cheats::UnitAction::RestoreHp) {
                        app.notify(why.to_string(), Tone::Warn);
                    } else if selected_max == 0 {
                        app.notify("The maximum HP of this unit is not known: it is not in the save and has not been seen at full HP.", Tone::Bad);
                    } else if selected_pid == 0 {
                        app.notify("The selected record has no checked identity; it cannot be edited.", Tone::Bad);
                    } else {
                        let targets: Vec<u64> = pairs
                            .iter()
                            .filter(|(_, pid)| *pid == selected_pid)
                            .map(|(addr, _)| *addr)
                            .collect();
                        let (mut done, mut last) = (0usize, None);
                        for t in targets {
                            if !cheats::check_live_unit(g, t).is_ok_and(|l| l.pid == selected_pid) {
                                last = Some("a record no longer matches this character".to_string());
                                continue;
                            }
                            match cheats::restore_hp(g, t, selected_max) {
                                Ok(_) => done += 1,
                                Err(e) => last = Some(e),
                            }
                        }
                        if done > 0 {
                            app.notify(format!("Restored HP to {selected_max} on {done} record(s) of this unit"), Tone::Ok);
                        } else {
                            app.notify(last.unwrap_or_else(|| "the restore wrote nothing".into()), Tone::Bad);
                        }
                    }
                }
                if !player_only {
                    ui.label(crate::i18n::text("Level and EXP actions apply to player-controlled units only; Restore HP is available for allied units.").color(p.muted));
                }
                if widgets::button(ui, &p, "Level +1", player_only).clicked() {
                    match apply_action_to_copies(g, &pairs, selected_pid, cheats::UnitAction::LevelUp) {
                        Ok((n, text)) => app.notify(format!("{text} ({n} record(s))"), Tone::Ok),
                        Err(text) => app.notify(text, Tone::Bad),
                    }
                }
                if widgets::button(ui, &p, "Set Level 10", player_only).clicked() {
                    match apply_action_to_copies(g, &pairs, selected_pid, cheats::UnitAction::SetLevel(10)) {
                        Ok((n, text)) => app.notify(format!("{text} ({n} record(s))"), Tone::Ok),
                        Err(text) => app.notify(text, Tone::Bad),
                    }
                }
                let reset_label = if app.cheats_ui.pending_reset == Some(a) {
                    "Confirm reset"
                } else {
                    "Reset level & EXP"
                };
                if widgets::button(ui, &p, reset_label, player_only).clicked() {
                    if app.cheats_ui.pending_reset == Some(a) {
                        match apply_action_to_copies(g, &pairs, selected_pid, cheats::UnitAction::ResetLevelAndExp) {
                            Ok((n, text)) => app.notify(format!("{text} ({n} record(s))"), Tone::Ok),
                            Err(text) => app.notify(text, Tone::Bad),
                        }
                        app.cheats_ui.pending_reset = None;
                    } else {
                        app.cheats_ui.pending_reset = Some(a);
                        app.notify(
                            "Reset sets this unit to level 1 and 0 EXP. It does not undo stat gains; press Confirm reset.",
                            Tone::Warn,
                        );
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(crate::i18n::text("Current HP").color(p.body));
                ui.add(
                    egui::DragValue::new(&mut app.cheats_ui.custom_hp)
                        .range(0..=cheats::unit::MAX_HP),
                );
                if widgets::button(ui, &p, "Set HP", true).clicked() {
                    let action = cheats::UnitAction::SetHp(app.cheats_ui.custom_hp);
                    if let Some(why) = cheats::action_conflict(active_cheats, action) {
                        app.notify(why.to_string(), Tone::Warn);
                    } else {
                        match apply_action_to_copies(g, &pairs, selected_pid, action) {
                            Ok((n, text)) => {
                                app.notify(format!("{text} ({n} record(s))"), Tone::Ok)
                            }
                            Err(text) => app.notify(text, Tone::Bad),
                        }
                    }
                }
                ui.add_space(12.0);
                ui.label(crate::i18n::text("Level").color(p.body));
                ui.add(egui::DragValue::new(&mut app.cheats_ui.custom_level).range(1..=99));
                if widgets::button(ui, &p, "Set level", player_only).clicked() {
                    let action = cheats::UnitAction::SetLevel(app.cheats_ui.custom_level);
                    match apply_action_to_copies(g, &pairs, selected_pid, action) {
                        Ok((n, text)) => app.notify(format!("{text} ({n} record(s))"), Tone::Ok),
                        Err(text) => app.notify(text, Tone::Bad),
                    }
                }
                ui.add_space(12.0);
                ui.label(crate::i18n::text("EXP into level").color(p.body));
                ui.add(egui::DragValue::new(&mut app.cheats_ui.custom_exp).range(0..=99));
                if widgets::button(ui, &p, "Set EXP", player_only).clicked() {
                    let action = cheats::UnitAction::SetExp(app.cheats_ui.custom_exp);
                    if let Some(why) = cheats::action_conflict(active_cheats, action) {
                        app.notify(why.to_string(), Tone::Warn);
                    } else {
                        match apply_action_to_copies(g, &pairs, selected_pid, action) {
                            Ok((n, text)) => {
                                app.notify(format!("{text} ({n} record(s))"), Tone::Ok)
                            }
                            Err(text) => app.notify(text, Tone::Bad),
                        }
                    }
                }
            });
            ui.label(
                crate::i18n::text("Every action re-reads the record, its object header and its identity first, and writes every listed copy of the same character. A one-shot action that conflicts with an active persistent switch is refused with the reason instead of being overwritten on the next tick. They change current HP, level and EXP only: the record has no stat field, so the launcher does not invent a stat rebuild.")
                    .size(11.5)
                    .color(p.muted),
            );
            ui.label(
                crate::i18n::text("Custom HP, level and EXP act on every listed copy of the selected character. Actions refused by a conflict with an active switch show the reason.")
                    .size(11.5)
                    .color(p.muted),
            );
        }
        // Presets touch one switch at a time on named units only, and ask for a second press first, so a preset cannot
        // silently replace a custom configuration.
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (i, label) in [
                "Faster progression",
                "Player advantage",
                "Turn off listed unit cheats",
            ]
            .iter()
            .enumerate()
            {
                if widgets::button(ui, &p, label, true).clicked() {
                    app.cheats_ui.pending_preset = if app.cheats_ui.pending_preset == Some(i as u8)
                    {
                        None
                    } else {
                        Some(i as u8)
                    };
                }
            }
        });
        if let Some(choice) = app.cheats_ui.pending_preset {
            let what = match choice {
                0 => "Turn on EXP +99 for every named listed unit, keeping other switches as they are?",
                1 => "Turn on Infinite HP for every named listed unit, keeping other switches as they are?",
                _ => "Turn off every switch for the listed units?",
            };
            ui.label(crate::i18n::text(what).color(p.warn));
            ui.horizontal(|ui| {
                if widgets::button(ui, &p, "Confirm preset", true).clicked() {
                    let mut error = None;
                    for &(addr, pid) in &pairs {
                        if pid == 0 || !cheats::check_live_unit(g, addr).is_ok_and(|l| l.pid == pid)
                        {
                            continue;
                        }
                        let side = app
                            .cheats_ui
                            .unit_info
                            .get(&addr)
                            .map(|d| d.side)
                            .unwrap_or(cheats::SIDE_UNKNOWN);
                        if (choice == 0 || choice == 1)
                            && !matches!(side, cheats::SIDE_PLAYER | cheats::SIDE_UNKNOWN)
                        {
                            continue; // experience and player advantage belong to player-controlled units only
                        }
                        let mut flags = app
                            .cheats_ui
                            .unit_cheats
                            .get(&addr)
                            .copied()
                            .unwrap_or_default();
                        match choice {
                            0 => flags[1] = true,
                            1 => flags[0] = true,
                            _ => flags = [false, false],
                        }
                        app.cheats_ui.unit_cheats.insert(addr, flags);
                        if let Some(path) = cheats::unit_config::path() {
                            for i in 0..2 {
                                let wanted = if choice == 2 { false } else { flags[i] };
                                match cheats::unit_config::set_switch(&path, pid, i, wanted) {
                                    Ok(map) => app.cheats_ui.unit_config = map,
                                    Err(e) => {
                                        error = Some(format!(
                                            "The saved unit switch could not be written: {e}"
                                        ))
                                    }
                                }
                            }
                        }
                    }
                    app.cheats_ui.shared_dirty = true;
                    app.cheats_ui.pending_preset = None;
                    if let Some(e) = error {
                        app.cheats_ui.shared_error = Some(e);
                    } else {
                        app.notify("Preset applied to the listed named units", Tone::Ok);
                    }
                }
                if widgets::button(ui, &p, "Cancel", true).clicked() {
                    app.cheats_ui.pending_preset = None;
                }
            });
        }
        // Write the switches out for the engine's F1 tab when a person changed one here. Only units with a switch on are listed: that
        // is the state the tab has to show, and writing every scanned address would fill the file with records neither side acts on.
        // Entries for units this page does not list are the engine's own and go back unchanged.
        if let Some(path) = &shared_path {
            if app.cheats_ui.shared_dirty {
                let pid = g.pid;
                let ours: std::collections::HashSet<u64> =
                    app.cheats_ui.units.iter().copied().collect();
                let mut list: Vec<cheats::shared::Unit> = app
                    .cheats_ui
                    .shared_units
                    .iter()
                    .filter(|u| !ours.contains(&u.addr))
                    .copied()
                    .collect();
                for &a in &app.cheats_ui.units {
                    let on = app
                        .cheats_ui
                        .unit_cheats
                        .get(&a)
                        .copied()
                        .unwrap_or_default();
                    if !on.iter().any(|x| *x) {
                        continue;
                    }
                    let Some(live) = cheats::check_live_unit(g, a).ok().filter(|l| {
                        app.cheats_ui
                            .unit_pids
                            .get(&a)
                            .is_none_or(|p| *p == 0 || *p == l.pid)
                    }) else {
                        continue;
                    };
                    let max_hp = app
                        .cheats_ui
                        .unit_max
                        .get(&a)
                        .copied()
                        .unwrap_or(live.hp)
                        .max(live.hp);
                    list.push(cheats::shared::Unit {
                        addr: a,
                        hp: live.hp,
                        max_hp,
                        level: live.level,
                        exp: live.exp,
                        infinite_hp: on[0],
                        quick_level: on[1],
                        pid: live.pid,
                    });
                }
                match cheats::shared::save_merged(path, pid, &app.cheats_ui.shared_units, &list) {
                    Ok(saved) => {
                        app.cheats_ui.shared_text = cheats::shared::encode(pid, &saved);
                        for u in &saved {
                            if app.cheats_ui.units.contains(&u.addr) {
                                app.cheats_ui
                                    .unit_cheats
                                    .insert(u.addr, [u.infinite_hp, u.quick_level]);
                            }
                        }
                        app.cheats_ui.shared_units = saved;
                        app.cheats_ui.shared_dirty = false;
                        app.cheats_ui.shared_error = None;
                    }
                    Err(e) => {
                        app.cheats_ui.shared_error =
                            Some(format!("The shared unit state could not be saved: {e}"))
                    }
                }
            }
        }
        if let Some(e) = &app.cheats_ui.shared_error {
            ui.label(crate::i18n::text(e).size(11.5).color(p.warn));
        }
        ui.label(crate::i18n::text("\"Unit can move again\" is not available yet: where the game keeps a unit's moved flag has not been found.").size(12.0).color(p.muted));
    });
    // The cheat thread holds each switched-on cheat every tick, so they keep
    // applying while the menu is closed and to a unit that has just died.
    if let Some(r) = &app.cheats_ui.runner {
        let live_game = cheats::game();
        let mut s = r.lock().unwrap();
        s.units = app
            .cheats_ui
            .unit_cheats
            .iter()
            .filter(|(a, on)| app.cheats_ui.units.contains(a) && on.iter().any(|x| *x))
            .filter_map(|(a, on)| {
                let g = live_game.as_deref()?;
                let pid = cheats::check_live_unit(g, *a).ok()?.pid;
                Some(cheats::UnitTarget {
                    addr: *a,
                    pid,
                    cheats: cheats::UnitCheats {
                        infinite_hp: on[0],
                        quick_level: on[1],
                    },
                })
            })
            .collect();
        if s.rejected > 0 {
            let n = s.rejected;
            ui.label(crate::i18n::text(format!("{n} live cheat writes were refused: a unit, convoy or clock address may have moved. Find units again, or switch the party cheat off and on.")).size(12.0).color(p.warn));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_state() -> TableState {
        TableState {
            table: Table {
                name: "test".into(),
                entries: Vec::new(),
            },
            path: PathBuf::from("test.CT"),
            pid: None,
            symbols: HashMap::new(),
            active: HashSet::new(),
            edits: HashMap::new(),
            frozen: HashMap::new(),
            notes: HashMap::new(),
            pending: HashMap::new(),
        }
    }

    /// A new run of the game must not inherit the old run's scan results: its addresses are meaningless, and frozen
    /// bytes pushed at them would be written into whatever now lives there.
    #[test]
    fn a_new_game_process_forgets_what_the_old_one_found() {
        let mut t = table_state();
        forget_old_process(&mut t, Some(1));
        t.symbols.insert("gold".into(), 0x1000);
        t.active.insert("7".into());
        t.frozen.insert("7".into(), (0x1000, vec![1, 2]));
        t.notes.insert("7".into(), "found".into());
        t.pending.insert("8".into(), Arc::default());
        t.edits.insert("7".into(), "42".into());

        forget_old_process(&mut t, Some(1));
        assert!(t.active.contains("7"), "the same process keeps its scan");

        forget_old_process(&mut t, Some(2));
        assert!(t.symbols.is_empty(), "symbols belong to the old process");
        assert!(
            t.active.is_empty(),
            "no script stays switched on across a restart"
        );
        assert!(
            t.frozen.is_empty(),
            "frozen addresses are not written into the new process"
        );
        assert!(t.notes.is_empty());
        assert!(t.pending.is_empty());
        assert_eq!(
            t.edits.get("7").map(String::as_str),
            Some("42"),
            "typed text is not game state"
        );
        assert_eq!(t.pid, Some(2));
    }

    #[test]
    fn the_game_stopping_drops_the_scan_state() {
        let mut t = table_state();
        forget_old_process(&mut t, Some(3));
        t.frozen.insert("1".into(), (0x2000, vec![9]));
        forget_old_process(&mut t, None);
        assert!(t.frozen.is_empty());
        assert_eq!(t.pid, None);
    }

    /// The page's switches and found records belong to a running game. Once it is gone they must not stay on, with no
    /// thread left to apply them and no row to switch them off from.
    #[test]
    fn switches_do_not_stay_on_for_a_game_that_is_gone() {
        let mut ui = Ui::default();
        ui.item_on = true;
        ui.item_status = "Watching 3 convoy rows at 0x1234.".into();
        ui.clock_on = true;
        ui.units = vec![0x1000];
        ui.unit_cheats.insert(0x1000, [true, false]);
        ui.selected_unit = Some(0x1000);

        assert!(ui.forget_stopped_game(), "there was live state to clear");
        assert!(!ui.item_on && !ui.clock_on);
        assert!(
            ui.units.is_empty(),
            "the old process's records are not kept"
        );
        assert!(ui.unit_cheats.is_empty(), "no unit switch stays on");
        assert!(ui.selected_unit.is_none());
        assert!(
            !ui.item_status.is_empty(),
            "the status says what to do next instead of looking switched on"
        );
        assert!(!ui.forget_stopped_game(), "nothing live is left to clear");
    }

    /// Two records of one person share a name and are numbered; a record with no identity checks is `Unknown Unit`, never a guess.
    #[test]
    fn unit_names_come_from_the_person_id_and_copies_are_numbered() {
        let mut meta = HashMap::new();
        meta.insert(
            0xF1CD_D1A8,
            cheats::meta::Entry {
                name: "Theodora".into(),
                max_hp: 34,
            },
        );
        let ids = [(0x1000, 0xF1CD_D1A8), (0x2000, 0xF1CD_D1A8), (0x3000, 0)];
        let labels = unit_labels(&ids, &meta, &HashMap::new());
        assert_eq!(labels[0].name, "Theodora");
        assert_eq!((labels[0].copies, labels[0].copy_no), (2, 1));
        assert_eq!((labels[1].copies, labels[1].copy_no), (2, 2));
        assert_eq!(labels[0].max_hp, 34, "the save's maximum is used");
        assert_eq!(labels[2].name, "Unidentified unit (pid 0x00000000)");
        assert_eq!(labels[2].side, cheats::SIDE_UNKNOWN);
        assert_eq!(
            labels[2].max_hp, 0,
            "no identity and no HP seen: no guessed maximum"
        );
    }

    /// A person absent from the save keeps the highest HP actually seen; the two are never mixed up between people.
    #[test]
    fn a_person_outside_the_save_uses_only_a_seen_hp() {
        let seen = HashMap::from([(0x4000u64, 12u32)]);
        let labels = unit_labels(&[(0x4000, 0x1234_5678)], &HashMap::new(), &seen);
        assert_eq!(labels[0].max_hp, 12);
        assert_eq!(labels[0].name, "Unidentified unit (pid 0x12345678)");
    }

    /// The shared unit state files sit in the same folder as the Atmosphere codes. They must not be listed as cheat files
    /// with a parse error; ordinary .txt code files beside them still load.
    #[test]
    fn load_skips_the_shared_unit_state_files() {
        let dir = std::env::temp_dir().join(format!(
            "ew-cheats-load-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("units.txt"),
            "# EmblemWeave unit cheats.\npid 1234\n0x7800000000 10 10 5 400 0 0\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("units-meta.txt"),
            "# person-id max-hp name\n0x29c382bc 48 Hong Hua\n",
        )
        .unwrap();
        std::fs::write(dir.join("UNITS-SCAN.TXT"), "scan\n").unwrap();
        std::fs::write(
            dir.join("unit-config.txt"),
            "# person-id infinite-hp quick-exp\n0x4a4e5dcb 0 1\n",
        )
        .unwrap();
        std::fs::write(dir.join("suspend.txt"), "pid 1234\nsuspended 0\n").unwrap();
        std::fs::write(
            dir.join("player.txt"),
            "[Keep Unit Alive]\n04000000 00000000 00000001\n",
        )
        .unwrap();

        let mut ui = Ui::default();
        load(&mut ui, &dir);
        assert_eq!(ui.files.len(), 1);
        assert_eq!(ui.files[0].name, "player.txt");
        assert!(ui.files[0].error.is_none());
        assert_eq!(ui.files[0].codes.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unit_filter_matches_name_and_hex_or_decimal_person_id() {
        let labels = vec![
            UnitLabel {
                pid: 42,
                name: "Theodora".into(),
                copies: 1,
                copy_no: 1,
                max_hp: 34,
                side: 0,
            },
            UnitLabel {
                pid: 0xF1CD_D1A8,
                name: "Lilian".into(),
                copies: 2,
                copy_no: 1,
                max_hp: 20,
                side: 0,
            },
            UnitLabel {
                pid: 0,
                name: "Unknown Unit".into(),
                copies: 0,
                copy_no: 0,
                max_hp: 0,
                side: 0,
            },
        ];
        assert_eq!(visible_units(&labels, ""), vec![0, 1, 2]);
        assert_eq!(visible_units(&labels, "theo"), vec![0]);
        assert_eq!(visible_units(&labels, "42"), vec![0]);
        assert_eq!(visible_units(&labels, "f1cdd1a8"), vec![1]);
        assert_eq!(visible_units(&labels, "unknown"), vec![2]);
        assert!(visible_units(&labels, "nobody").is_empty());
    }
}
