//! Saves: save profiles as a carousel of independent playthroughs, the slots
//! inside a profile, the slot editor, and import/export.
//!
//! The profiles themselves are still the same folders under
//! `<save folder>/profiles/<name>` used by earlier versions. Nothing here
//! changes the game's save layout: selecting a card is only a view operation;
//! loading is a separate, backup-first copy into the account folder the game
//! reads.

use crate::savefile::{
    grade, support_level, support_next_level, Convoy, Flag, Ids, Player, Slot, Story, SupportTable,
    Unit, GRADES, MASTERY_NAMES, STAT_NAMES, SUPPORT_MAX_POINTS,
};
use crate::saves::{self, Profile, ProfileMeta};
use crate::theme;
use crate::widgets::{self, Tone};
use crate::App;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};
use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Default)]
pub struct Ui {
    pub editor: Option<Editor>,
    /// The profile the page last loaded, so the carousel can say which save is
    /// installed without making the selected card the loaded one.
    pub active_profile: Option<String>,
    /// The selected card. Selection is view-only; `active_profile` is the save
    /// the game actually reads.
    pub selected_profile: Option<String>,
    /// The Create Profile card is selected instead of a profile.
    pub create_selected: bool,
    /// Profile summaries and their parsed slot metadata, rebuilt only when a
    /// profile directory or its newest file changes.
    profile_cache: Option<ProfileCache>,
    pub dialog: Option<CreateDialog>,
    pub rename: Option<RenameDialog>,
    pub manage: Option<ManageDialog>,
    /// The profile whose portrait picker is open directly from its card.
    pub portrait: Option<String>,
    pub delete: Option<String>,
    /// Scroll the page to the editor on the next frame (the tour asks for it).
    pub scroll_to_editor: bool,
    /// Emulator saves found for the title, refreshed at most every few seconds
    /// from the Saves page. Scanning every frame watched every yuzu fork's
    /// NAND and made opening the page slower than it needed to be.
    pub sources: Vec<crate::saves::Found>,
    /// Emulator folders for the title that exist but hold no files. Kept apart
    /// from `sources` so nothing offers them for import; the page names them so
    /// an empty profile is not mistaken for "no emulator was found".
    pub empty_sources: Vec<PathBuf>,
    /// What the page last recovered from a backup-named slot. Kept on the page
    /// until dismissed, so the note is still readable after the notification
    /// has gone; Play only reports it in the launch message.
    pub recovered: Option<String>,
    pub sources_title: Option<u64>,
    pub sources_at: f64,
    ids: Option<Arc<Ids>>,
    /// The background read of the game data, and whether it is still running.
    ids_rx: Option<std::sync::mpsc::Receiver<Ids>>,
    ids_loading: bool,
    /// The game-language code the running read was started for.
    ids_loading_lang: Option<String>,
}

#[derive(Clone)]
struct CachedProfile {
    profile: Profile,
    meta: ProfileMeta,
}

struct ProfileCache {
    key: u64,
    items: Vec<CachedProfile>,
    active: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CreateMode {
    Empty,
    Duplicate,
    Import,
    Current,
}

pub struct CreateDialog {
    mode: CreateMode,
    name: String,
    source: Option<String>,
    import_dir: Option<PathBuf>,
    error: Option<String>,
}

impl CreateDialog {
    fn new(source: Option<String>) -> Self {
        Self {
            mode: CreateMode::Empty,
            name: String::new(),
            source,
            import_dir: None,
            error: None,
        }
    }
}

pub struct RenameDialog {
    target: String,
    name: String,
    error: Option<String>,
}

pub struct ManageDialog {
    profile: String,
    pending_delete: Option<PathBuf>,
    notice: Option<(String, Tone)>,
    /// Display-only slot labels. The game's file names and contents are not
    /// changed; see `Config::slot_names`.
    names: BTreeMap<String, String>,
    renaming: Option<String>,
    rename_text: String,
    slots: Option<Vec<crate::saves::SlotInfo>>,
}

/// Every editable value of one editor session, taken as a whole. Undo, redo and
/// the saved-value comparison all work on snapshots of this.
#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct Edits {
    player: Option<Player>,
    units: Vec<Unit>,
    name: Option<String>,
    story: Option<Story>,
    convoy: Option<Convoy>,
    convoy_qty: Vec<u16>,
    flags: Vec<Flag>,
    support: Option<SupportTable>,
}

/// One editable field, named well enough for its Revert control and for a test.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Field {
    Gold,
    Renown,
    Karma,
    Name,
    StoryChapter,
    StoryYear,
    StoryMonth,
    StoryDay,
    UnitLevel(usize),
    UnitExp(usize),
    UnitMaxHp(usize),
    UnitStat(usize, usize),
    ConvoyQty(usize),
    Flag(usize),
    Support(usize),
}

/// One undoable step: the state before it, and what the edit was.
#[derive(Clone)]
struct Step {
    label: String,
    before: Edits,
}

/// Two edits with the same label less than this apart count as one step, so
/// dragging a number is one undo, not one per frame.
const COALESCE: std::time::Duration = std::time::Duration::from_millis(700);

/// The undo/redo history of one editor session, plus the values of its last
/// save. Nothing here touches the slot file.
struct Session {
    saved: Edits,
    undo: Vec<Step>,
    redo: Vec<Step>,
    last: Option<(String, std::time::Instant)>,
}

impl Session {
    fn new(saved: Edits) -> Self {
        Self {
            saved,
            undo: Vec::new(),
            redo: Vec::new(),
            last: None,
        }
    }

    /// True when the editor holds a value that differs from the last save.
    fn dirty(&self, now: &Edits) -> bool {
        *now != self.saved
    }

    /// Record the step from `before` to `now`, when the two differ.
    fn note(&mut self, before: &Edits, now: &Edits) {
        if before == now {
            return;
        }
        let label = diff_label(before, now);
        let merge = self
            .last
            .as_ref()
            .is_some_and(|(l, t)| *l == label && t.elapsed() < COALESCE);
        self.redo.clear();
        if !merge {
            self.undo.push(Step {
                label: label.clone(),
                before: before.clone(),
            });
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.last = Some((label, std::time::Instant::now()));
    }

    /// The state to go back to, with the label of the step that is undone.
    fn undo(&mut self, now: &Edits) -> Option<(Edits, String)> {
        let step = self.undo.pop()?;
        self.redo.push(Step {
            label: step.label.clone(),
            before: now.clone(),
        });
        self.last = None;
        Some((step.before, step.label))
    }

    fn redo(&mut self, now: &Edits) -> Option<(Edits, String)> {
        let step = self.redo.pop()?;
        self.undo.push(Step {
            label: step.label.clone(),
            before: now.clone(),
        });
        self.last = None;
        Some((step.before, step.label))
    }

    /// Save wrote these values: they are the new baseline and the history starts over.
    fn mark_saved(&mut self, now: Edits) {
        self.saved = now;
        self.undo.clear();
        self.redo.clear();
        self.last = None;
    }

    fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }
}

/// What the first difference between two states is, for the undo list and the
/// message a press of Undo or Redo shows.
fn diff_label(before: &Edits, after: &Edits) -> String {
    if before.player != after.player {
        if let (Some(b), Some(a)) = (before.player, after.player) {
            if b.gold != a.gold {
                return crate::i18n::tr("Gold");
            }
            if b.renown != a.renown {
                return crate::i18n::tr("Renown");
            }
            if b.karma != a.karma {
                return crate::i18n::tr("Karma Shards");
            }
        }
        return crate::i18n::tr("Player");
    }
    if before.name != after.name {
        return crate::i18n::tr("Main character name");
    }
    if before.story != after.story {
        if let (Some(b), Some(a)) = (before.story, after.story) {
            if b.chapter != a.chapter {
                return crate::i18n::tr("Chapter");
            }
            if b.year != a.year || b.month != a.month || b.day != a.day {
                return crate::i18n::tr("In-game date");
            }
        }
        return crate::i18n::tr("Story");
    }
    if before.units != after.units {
        for (i, a) in after.units.iter().enumerate() {
            let Some(b) = before.units.get(i) else { break };
            if b == a {
                continue;
            }
            let what = if b.level != a.level {
                crate::i18n::tr("level")
            } else if b.exp != a.exp {
                crate::i18n::tr("experience")
            } else if b.max_hp != a.max_hp {
                crate::i18n::tr("max HP")
            } else if b.stats != a.stats {
                crate::i18n::tr("stats")
            } else if b.class != a.class {
                crate::i18n::tr("class")
            } else {
                crate::i18n::tr("record")
            };
            return format!("{}: {what}", a.name);
        }
        return crate::i18n::tr("Units");
    }
    if before.convoy_qty != after.convoy_qty {
        return crate::i18n::tr("Convoy quantity");
    }
    if before.convoy != after.convoy {
        return crate::i18n::tr("Convoy");
    }
    if before.flags != after.flags {
        return crate::i18n::tr("Named flag");
    }
    if before.support != after.support {
        return crate::i18n::tr("Support points");
    }
    crate::i18n::tr("Edit")
}

/// Put one field back to its last saved value. Returns whether it changed
/// anything, so a caller can say so.
fn revert_field(now: &mut Edits, saved: &Edits, f: Field) -> bool {
    let before = now.clone();
    match f {
        Field::Gold => {
            if let (Some(p), Some(s)) = (now.player.as_mut(), saved.player.as_ref()) {
                p.gold = s.gold;
            }
        }
        Field::Renown => {
            if let (Some(p), Some(s)) = (now.player.as_mut(), saved.player.as_ref()) {
                p.renown = s.renown;
            }
        }
        Field::Karma => {
            if let (Some(p), Some(s)) = (now.player.as_mut(), saved.player.as_ref()) {
                p.karma = s.karma;
            }
        }
        Field::Name => now.name = saved.name.clone(),
        Field::StoryChapter => {
            if let (Some(s), Some(o)) = (now.story.as_mut(), saved.story.as_ref()) {
                s.chapter = o.chapter;
            }
        }
        Field::StoryYear => {
            if let (Some(s), Some(o)) = (now.story.as_mut(), saved.story.as_ref()) {
                s.year = o.year;
            }
        }
        Field::StoryMonth => {
            if let (Some(s), Some(o)) = (now.story.as_mut(), saved.story.as_ref()) {
                s.month = o.month;
            }
        }
        Field::StoryDay => {
            if let (Some(s), Some(o)) = (now.story.as_mut(), saved.story.as_ref()) {
                s.day = o.day;
            }
        }
        Field::UnitLevel(i) => {
            if let (Some(u), Some(s)) = (now.units.get_mut(i), saved.units.get(i)) {
                u.level = s.level;
            }
        }
        Field::UnitExp(i) => {
            if let (Some(u), Some(s)) = (now.units.get_mut(i), saved.units.get(i)) {
                u.exp = s.exp;
            }
        }
        Field::UnitMaxHp(i) => {
            if let (Some(u), Some(s)) = (now.units.get_mut(i), saved.units.get(i)) {
                u.max_hp = s.max_hp;
            }
        }
        Field::UnitStat(i, k) => {
            if let (Some(u), Some(s)) = (now.units.get_mut(i), saved.units.get(i)) {
                if let Some(v) = u.stats.get_mut(k) {
                    *v = s.stats.get(k).copied().unwrap_or(*v);
                }
            }
        }
        Field::ConvoyQty(i) => {
            if let (Some(q), Some(s)) = (now.convoy_qty.get_mut(i), saved.convoy_qty.get(i)) {
                *q = *s;
            }
        }
        Field::Flag(i) => {
            if let (Some(f), Some(s)) = (now.flags.get_mut(i), saved.flags.get(i)) {
                f.value = s.value;
            }
        }
        Field::Support(i) => {
            let Some(s) = saved
                .support
                .as_ref()
                .and_then(|t| t.points.get(i))
                .map(|p| p.points)
            else {
                return false;
            };
            if let Some(p) = now.support.as_mut().and_then(|t| t.points.get_mut(i)) {
                p.points = s;
            }
        }
    }
    *now != before
}

/// The name a field has in its ↺ hover text and its context menu.
fn field_name(now: &Edits, f: Field) -> String {
    let unit = |i: usize| {
        now.units
            .get(i)
            .map(|u| u.name.clone())
            .unwrap_or_else(|| format!("#{}", i + 1))
    };
    match f {
        Field::Gold => crate::i18n::tr("Gold"),
        Field::Renown => crate::i18n::tr("Renown"),
        Field::Karma => crate::i18n::tr("Karma Shards"),
        Field::Name => crate::i18n::tr("Main character name"),
        Field::StoryChapter => crate::i18n::tr("Chapter"),
        Field::StoryYear => crate::i18n::tr("In-game year"),
        Field::StoryMonth => crate::i18n::tr("In-game month"),
        Field::StoryDay => crate::i18n::tr("In-game day"),
        Field::UnitLevel(i) => format!("{}: {}", unit(i), crate::i18n::tr("level")),
        Field::UnitExp(i) => format!("{}: {}", unit(i), crate::i18n::tr("experience")),
        Field::UnitMaxHp(i) => format!("{}: {}", unit(i), crate::i18n::tr("max HP")),
        Field::UnitStat(i, k) => format!(
            "{}: {}",
            unit(i),
            STAT_NAMES.get(k).copied().unwrap_or("stat")
        ),
        Field::ConvoyQty(i) => format!("{} {}", crate::i18n::tr("Convoy row"), i + 1),
        Field::Flag(i) => format!("{} {}", crate::i18n::tr("Flag"), i + 1),
        Field::Support(i) => format!("{} {}", crate::i18n::tr("Support pair"), i + 1),
    }
}

/// Rows of the unit roster that match `filter`: unit name, class name, class id in hex, or record offset.
fn unit_filter_indices(units: &[Unit], ids: &crate::savefile::Ids, filter: &str) -> Vec<usize> {
    let f = filter.trim().to_ascii_lowercase();
    if f.is_empty() {
        return (0..units.len()).collect();
    }
    units
        .iter()
        .enumerate()
        .filter(|(_, u)| {
            u.name.to_ascii_lowercase().contains(&f)
                || u.class_name.to_ascii_lowercase().contains(&f)
                || format!("{:08x}", u.class).contains(&f)
                || format!("{:#x}", u.at).contains(&f)
                || ids
                    .classes
                    .get(&u.class)
                    .is_some_and(|n| n.to_ascii_lowercase().contains(&f))
        })
        .map(|(i, _)| i)
        .collect()
}

/// Rows of the convoy that match `filter`: item name, item id in hex, or row number. Empty slots are shown only
/// when the filter is empty.
fn convoy_filter_indices(
    rows: &[Option<u32>],
    ids: &crate::savefile::Ids,
    filter: &str,
) -> Vec<usize> {
    let f = filter.trim().to_ascii_lowercase();
    if f.is_empty() {
        return (0..rows.len()).collect();
    }
    rows.iter()
        .enumerate()
        .filter(|(i, item)| {
            let Some(id) = item else { return false };
            let name = ids.items.get(id).cloned().unwrap_or_default();
            name.to_ascii_lowercase().contains(&f)
                || format!("{id:08x}").contains(&f)
                || (i + 1).to_string() == f
        })
        .map(|(i, _)| i)
        .collect()
}

/// A plain-language list of every pending difference between the saved state and the editor state, shown
/// before Save changes. Each line names the field and both values so the preview is a real review, not a count.
fn pending_changes(saved: &Edits, now: &Edits) -> Vec<String> {
    let mut out = Vec::new();
    let label = |key: &str| crate::i18n::tr(key);
    match (saved.player.as_ref(), now.player.as_ref()) {
        (Some(a), Some(b)) => {
            if a.gold != b.gold {
                out.push(format!("{}: {} -> {}", label("Gold"), a.gold, b.gold));
            }
            if a.renown != b.renown {
                out.push(format!("{}: {} -> {}", label("Renown"), a.renown, b.renown));
            }
            if a.karma != b.karma {
                out.push(format!(
                    "{}: {} -> {}",
                    label("Karma Shards"),
                    a.karma,
                    b.karma
                ));
            }
        }
        (None, Some(_)) | (Some(_), None) => out.push(label("Player record")),
        (None, None) => {}
    }
    if saved.name != now.name {
        out.push(format!(
            "{}: {:?} -> {:?}",
            label("Main character name"),
            saved.name.clone().unwrap_or_default(),
            now.name.clone().unwrap_or_default()
        ));
    }
    match (saved.story.as_ref(), now.story.as_ref()) {
        (Some(a), Some(b)) => {
            if a.chapter != b.chapter {
                out.push(format!(
                    "{}: {} -> {}",
                    label("Chapter"),
                    a.chapter,
                    b.chapter
                ));
            }
            if a.day != b.day {
                out.push(format!("{}: {} -> {}", label("In-game day"), a.day, b.day));
            }
            if a.month != b.month {
                out.push(format!(
                    "{}: {} -> {}",
                    label("In-game month"),
                    a.month,
                    b.month
                ));
            }
            if a.year != b.year {
                out.push(format!(
                    "{}: {} -> {}",
                    label("In-game year"),
                    a.year,
                    b.year
                ));
            }
        }
        (None, Some(_)) | (Some(_), None) => out.push(label("Story")),
        (None, None) => {}
    }
    let unit_count = saved.units.len().max(now.units.len());
    for i in 0..unit_count {
        match (saved.units.get(i), now.units.get(i)) {
            (Some(a), Some(b)) => {
                let n = &b.name;
                if a.class != b.class {
                    out.push(format!(
                        "{n}: {} {:#x} ({}) -> {:#x} ({})",
                        label("class"),
                        a.class,
                        a.class_name,
                        b.class,
                        b.class_name
                    ));
                }
                if a.level != b.level {
                    out.push(format!(
                        "{n}: {} {} -> {}",
                        label("level"),
                        a.level,
                        b.level
                    ));
                }
                if a.exp != b.exp {
                    out.push(format!(
                        "{n}: {} {} -> {}",
                        label("experience"),
                        a.exp,
                        b.exp
                    ));
                }
                if a.max_hp != b.max_hp {
                    out.push(format!(
                        "{n}: {} {} -> {}",
                        label("max HP"),
                        a.max_hp,
                        b.max_hp
                    ));
                }
                for k in 0..a.stats.len().min(b.stats.len()) {
                    if a.stats[k] != b.stats[k] {
                        out.push(format!(
                            "{n}: {} {} -> {}",
                            STAT_NAMES.get(k).copied().unwrap_or("stat"),
                            a.stats[k],
                            b.stats[k]
                        ));
                    }
                }
            }
            (Some(a), None) => out.push(format!("{}: {} removed", label("Unit"), a.name)),
            (None, Some(b)) => out.push(format!("{}: {} added", label("Unit"), b.name)),
            (None, None) => {}
        }
    }
    for i in 0..saved.convoy_qty.len().max(now.convoy_qty.len()) {
        let a = saved.convoy_qty.get(i).copied();
        let b = now.convoy_qty.get(i).copied();
        if a != b {
            out.push(format!(
                "{} {}: {:?} -> {:?}",
                label("Convoy row"),
                i + 1,
                a.unwrap_or(0),
                b.unwrap_or(0)
            ));
        }
    }
    if saved.convoy != now.convoy {
        out.push(label("Convoy layout"));
    }
    for i in 0..saved.flags.len().max(now.flags.len()) {
        match (saved.flags.get(i), now.flags.get(i)) {
            (Some(a), Some(b)) if a.value != b.value => out.push(format!(
                "{} #{:08x}: {} -> {}",
                label("Flag"),
                b.hash,
                a.value,
                b.value
            )),
            (Some(a), None) => out.push(format!("{} #{:08x} removed", label("Flag"), a.hash)),
            (None, Some(b)) => out.push(format!("{} #{:08x} added", label("Flag"), b.hash)),
            _ => {}
        }
    }
    match (saved.support.as_ref(), now.support.as_ref()) {
        (Some(a), Some(b)) => {
            for i in 0..a.points.len().min(b.points.len()) {
                if a.points[i].points != b.points[i].points {
                    let p = &b.points[i];
                    out.push(format!(
                        "{} {} / {}: {} -> {}",
                        label("Support pair"),
                        p.a,
                        p.b,
                        a.points[i].points,
                        p.points
                    ));
                }
            }
        }
        (None, Some(_)) | (Some(_), None) => out.push(label("Supports")),
        (None, None) => {}
    }
    out
}

/// A small Revert that puts the saved value of one field back. `changed` is
/// false when the field already holds that value, which disables the control.
fn revert_button(
    ui: &mut egui::Ui,
    changed: bool,
    f: Field,
    what: &str,
    requests: &mut Vec<Field>,
) {
    let hint = crate::i18n::tr("Revert {} to the saved value").replacen("{}", what, 1);
    let resp = ui
        .add_enabled(
            changed,
            egui::Button::new(crate::i18n::tr("Revert")).small(),
        )
        .on_hover_text(hint);
    if resp.clicked() {
        requests.push(f);
    }
}

/// The same control for a cell that has no room for a button: right-click the
/// value, then choose the revert.
fn cell_revert(
    resp: &egui::Response,
    changed: bool,
    f: Field,
    what: &str,
    requests: &mut Vec<Field>,
) {
    resp.context_menu(|ui| {
        let label = crate::i18n::tr("Revert {} to the saved value").replacen("{}", what, 1);
        if ui.add_enabled(changed, egui::Button::new(label)).clicked() {
            requests.push(f);
            ui.close();
        }
    });
}

pub struct Editor {
    slot: Slot,
    player: Option<Player>,
    units: Vec<Unit>,
    /// Search field for the roster table; matches unit name, class name or class id.
    unit_filter: String,
    /// Search field for the convoy table; matches item name, item id or row number.
    convoy_filter: String,
    name: Option<String>,
    /// The chapter and in-game date from the header, when this build can read them.
    story: Option<Story>,
    convoy: Option<Convoy>,
    convoy_qty: Vec<u16>,
    /// Existing named flags. Values are edited in place; the lists never gain
    /// or lose an entry, so no stored pointer moves.
    flags: Vec<Flag>,
    flag_filter: String,
    /// The dense support-point table, when `Reliance.bin` and the slot both
    /// provide one. Only these existing rows are edited.
    support: Option<SupportTable>,
    support_filter: String,
    support_all: bool,
    /// The values of the last save and this session's undo/redo history. It is
    /// the baseline that "unsaved changes" and each field's ↺ compare against.
    history: Session,
    /// The user pressed Restore original once; the second press is the
    /// confirmation that replaces the edited slot.
    restore_confirm: bool,
    /// Close was pressed while the session held unsaved edits: the body asks
    /// before it throws them away.
    confirm_discard: bool,
    /// Rows ticked for a bulk edit, as unit indices.
    bulk_selected: std::collections::BTreeSet<usize>,
    /// Which field a bulk edit writes (see `bulk_field_at`) and the value or
    /// class it would write.
    bulk_field: usize,
    bulk_value: u32,
    bulk_class: u32,
    /// The checked preview of the last Preview press. Apply is offered only
    /// while it is present and only writes the changes it lists.
    bulk_plan: Option<Vec<BulkChange>>,
    /// The readable result of the last comparison with another save.
    compare_result: Option<String>,
    /// Search fields of the Advanced Data and reference panels.
    adv_filter: String,
    ref_filter: String,
}

impl Editor {
    /// The whole editable state, cloned. The editor's fields stay the one copy
    /// the widgets write to; this is only a snapshot.
    fn edits(&self) -> Edits {
        Edits {
            player: self.player,
            units: self.units.clone(),
            name: self.name.clone(),
            story: self.story,
            convoy: self.convoy.clone(),
            convoy_qty: self.convoy_qty.clone(),
            flags: self.flags.clone(),
            support: self.support.clone(),
        }
    }

    fn apply_edits(&mut self, e: Edits) {
        self.player = e.player;
        self.units = e.units;
        self.name = e.name;
        self.story = e.story;
        self.convoy = e.convoy;
        self.convoy_qty = e.convoy_qty;
        self.flags = e.flags;
        self.support = e.support;
    }

    fn dirty(&self) -> bool {
        self.history.dirty(&self.edits())
    }

    /// Put one field back to its saved value. The change joins the undo history
    /// like any edit, so it can be undone.
    fn revert(&mut self, f: Field) -> bool {
        let mut now = self.edits();
        if revert_field(&mut now, &self.history.saved, f) {
            self.apply_edits(now);
            true
        } else {
            false
        }
    }
}

#[derive(Clone)]
enum Action {
    Select(String),
    Move(i32),
    Create,
    Load,
    Duplicate,
    Manage,
    Portrait(String),
    Export,
    OpenFolder,
    Rename,
    Delete,
    KeepCurrent,
}

fn stamp() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string()
}

/// Bytes as the page shows them: KB under a megabyte, then one decimal.
fn megabytes(bytes: u64) -> String {
    if bytes < 1 << 20 {
        format!("{} KB", bytes.div_ceil(1024).max(1))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// A slot file that still carries the launcher's backups stamp
/// (`1795325701-Auto`), with the slot the game would open, when that name is
/// still free. Play recovers these before launching (#79); the page offers the
/// same recovery where the file is listed.
fn stamped_slot_of(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let slot = crate::saves::stamped_slot_name(name)?;
    (!path.with_file_name(slot).exists()).then(|| slot.to_string())
}

/// Copy a stamped slot to the name the game opens and say what happened.
fn recover_stamped(app: &mut App, path: &Path, name: &str, slot_name: &str) -> (String, Tone) {
    match crate::saves::recover_stamped_slot(path) {
        Ok(Some(_)) => {
            app.saves_ui.editor = None;
            app.saves_ui.profile_cache = None;
            let note = format!(
                "{name} is now {slot_name}; the original is untouched and the game can open it now."
            );
            app.saves_ui.recovered = Some(note.clone());
            (note, Tone::Ok)
        }
        Ok(None) => (
            format!(
                "{name} was not recovered: {slot_name} already exists, or the file is not a save the game can open."
            ),
            Tone::Warn,
        ),
        Err(e) => (format!("Could not recover {name}: {e}"), Tone::Bad),
    }
}

/// A count and its noun, with the plural only when there is more than one.
fn plural(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

pub(crate) fn ago(t: Option<std::time::SystemTime>) -> String {
    let Some(secs) = t
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
        .map(|d| d.as_secs())
    else {
        return String::new();
    };
    match secs {
        0..=59 => crate::i18n::tr("just now"),
        60..=3599 => crate::i18n::tr("{} min ago").replacen("{}", &(secs / 60).to_string(), 1),
        3600..=86_399 => crate::i18n::tr("{} h ago").replacen("{}", &(secs / 3600).to_string(), 1),
        _ => crate::i18n::tr("{} days ago").replacen("{}", &(secs / 86_400).to_string(), 1),
    }
}

fn count(n: usize) -> String {
    let raw = n.to_string();
    let mut out = String::new();
    for (i, c) in raw.chars().enumerate() {
        if i > 0 && (raw.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn fit(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut s: String = text.chars().take(max.saturating_sub(1)).collect();
    if let Some(space) = s.rfind(' ') {
        if s.len() - space < 12 {
            s.truncate(space);
        }
    }
    s.push('…');
    s
}

/// A long path with its recognisable end kept, rather than a hard clip or the
/// repeated drive prefix. The full value stays in the hover text.
fn tail_path(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    let tail: String = chars[chars.len() - max.saturating_sub(1)..]
        .iter()
        .collect();
    format!("…{tail}")
}

/// The game's RomFS as a folder, where the game data (and so the names of
/// units) can be read: the one the engine was configured with, else the dump's
/// when it is a folder.
pub fn romfs_dir(app: &App) -> Option<PathBuf> {
    let ini = crate::engine::run_dir()
        .and_then(|d| std::fs::read_to_string(d.join("emblemweave.ini")).ok());
    let from_ini = ini.and_then(|t| {
        t.lines().find_map(|l| {
            l.trim()
                .strip_prefix("romfs")
                .map(|r| r.trim_start().trim_start_matches('=').trim().to_string())
        })
    });
    from_ini
        .map(PathBuf::from)
        .filter(|p| p.join("GameData").is_dir())
        .or_else(|| {
            app.game
                .romfs
                .clone()
                .filter(|p| p.join("GameData").is_dir())
        })
}

fn ids_for(app: &mut App) -> Arc<Ids> {
    start_ids_load(app);
    app.saves_ui.ids.clone().unwrap_or_default()
}

/// The game's message language for the current interface language: English
/// for languages the game has no message files for.
fn wanted_ids_lang(app: &App) -> &'static str {
    crate::savefile::gamedata::text_language_code(app.config.ui_language.code())
}

/// Read the game data on a worker thread. A `.nup` is the launcher's usual
/// game source and its message tables take seconds to read, so the page never
/// waits for them on the UI thread. Detection runs in a job too, so the
/// package the setup page recorded is used before that job has landed.
fn start_ids_load(app: &mut App) {
    let want = wanted_ids_lang(app);
    if app
        .saves_ui
        .ids
        .as_ref()
        .is_some_and(|ids| ids.lang == want)
    {
        return;
    }
    if app.saves_ui.ids_loading && app.saves_ui.ids_loading_lang.as_deref() == Some(want) {
        return;
    }
    let nup = app.game.nup.clone().or_else(|| {
        let root = PathBuf::from(&app.config.paths.game_root);
        root.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("nup"))
            .then_some(root)
    });
    let dir = romfs_dir(app);
    if dir.is_none() && nup.is_none() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    app.saves_ui.ids_loading = true;
    app.saves_ui.ids_loading_lang = Some(want.to_string());
    app.saves_ui.ids_rx = Some(rx);
    std::thread::spawn(move || {
        let ids = match dir {
            Some(dir) => Ids::from_romfs_in(&dir, want),
            None => nup.map(|p| Ids::from_nup_in(&p, want)).unwrap_or_default(),
        };
        let _ = tx.send(ids);
    });
}

/// Take a finished background read, if there is one, and show it: the profile
/// cards and the open editor are rebuilt with the game's names in the selected
/// language. A read for a language that is no longer selected is dropped.
fn poll_ids(app: &mut App) {
    let Some(mut rx) = app.saves_ui.ids_rx.take() else {
        return;
    };
    let want = wanted_ids_lang(app);
    match rx.try_recv() {
        Ok(ids) => {
            app.saves_ui.ids_loading = false;
            app.saves_ui.ids_loading_lang = None;
            if ids.lang != want {
                start_ids_load(app);
                return;
            }
            app.saves_ui.ids = Some(Arc::new(ids));
            app.saves_ui.profile_cache = None;
            relocalize_editor(app);
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            app.saves_ui.ids_loading = false;
            app.saves_ui.ids_loading_lang = None;
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            app.saves_ui.ids_rx = Some(rx);
        }
    }
}

/// Swap the display names in one editor state for fresh ones from the same
/// save, keeping every edited value. Units are paired by record offset and
/// support rows by pair hash, so an edit made before a language change
/// survives it.
fn relocalize_state(state: &mut Edits, fresh_units: &[Unit], fresh_support: Option<&SupportTable>) {
    // A save opened while the game data was still loading has no units yet.
    // Take the freshly read records so an early edit to gold cannot leave the
    // roster empty when the data lands.
    if state.units.is_empty() && !fresh_units.is_empty() {
        state.units = fresh_units.to_vec();
    }
    for u in state.units.iter_mut() {
        if let Some(f) = fresh_units.iter().find(|f| f.at == u.at) {
            u.name = f.name.clone();
            u.class_name = f.class_name.clone();
        }
    }
    if let (Some(table), Some(fresh)) = (state.support.as_mut(), fresh_support) {
        for row in table.points.iter_mut() {
            if let Some(f) = fresh.points.iter().find(|f| f.hash == row.hash) {
                row.a = f.a.clone();
                row.b = f.b.clone();
            }
        }
    }
}

/// Re-derive the open editor's names once a background read lands or the edge
/// language changes. Edited values are kept: only the display names change,
/// and the saved baseline and undo history move with them so no false
/// unsaved change appears.
fn relocalize_editor(app: &mut App) {
    let Some(ids) = app.saves_ui.ids.clone() else {
        return;
    };
    let Some(ed) = app.saves_ui.editor.as_mut() else {
        return;
    };
    let fresh_units = ed.slot.units(&ids);
    let fresh_support = ed.slot.support_points(&ids);
    if !ed.dirty() {
        ed.player = ed.slot.player();
        ed.units = fresh_units;
        ed.name = ed.slot.character_name();
        ed.support = fresh_support;
        let saved = ed.edits();
        ed.history = Session::new(saved);
        return;
    }
    // Dirty editor: rewrite names in the live state, the baseline and every
    // undo/redo snapshot, leaving all edited numbers, ids and flags alone.
    let mut now = ed.edits();
    relocalize_state(&mut now, &fresh_units, fresh_support.as_ref());
    ed.apply_edits(now);
    relocalize_state(&mut ed.history.saved, &fresh_units, fresh_support.as_ref());
    for step in ed.history.undo.iter_mut().chain(ed.history.redo.iter_mut()) {
        relocalize_state(&mut step.before, &fresh_units, fresh_support.as_ref());
    }
}

/// Open a slot in the editor. Profile slots work too: the editor writes the
/// slot it was opened on, without assuming it is the current account save.
pub fn open_slot(app: &mut App, path: &std::path::Path) -> Result<(), String> {
    let slot = Slot::open(path)?;
    let ids = ids_for(app);
    let (player, units) = (slot.player(), slot.units(&ids));
    let name = slot.character_name();
    let convoy = slot.convoy();
    let convoy_qty: Vec<u16> = convoy
        .as_ref()
        .map(|c| {
            c.slots
                .iter()
                .map(|s| {
                    if s.item_at == 0 {
                        0
                    } else {
                        u16::from_le_bytes([
                            slot.payload[c.at + s.qty_at],
                            slot.payload[c.at + s.qty_at + 1],
                        ])
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let flags: Vec<Flag> = slot.flag_maps().into_iter().flat_map(|m| m.flags).collect();
    let support = slot.support_points(&ids);
    let story = slot.story();
    let saved = Edits {
        player,
        units: units.clone(),
        name: name.clone(),
        story,
        convoy: convoy.clone(),
        convoy_qty: convoy_qty.clone(),
        flags: flags.clone(),
        support: support.clone(),
    };
    app.saves_ui.editor = Some(Editor {
        history: Session::new(saved),
        slot,
        player,
        units,
        unit_filter: String::new(),
        convoy_filter: String::new(),
        name,
        story,
        convoy,
        convoy_qty,
        flags,
        flag_filter: String::new(),
        support,
        support_filter: String::new(),
        support_all: false,
        restore_confirm: false,
        confirm_discard: false,
        bulk_selected: std::collections::BTreeSet::new(),
        bulk_field: 0,
        bulk_value: 0,
        bulk_class: 0,
        bulk_plan: None,
        compare_result: None,
        adv_filter: String::new(),
        ref_filter: String::new(),
    });
    Ok(())
}

/// The fields a bulk edit can write, in the order of the picker.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BulkField {
    Level,
    Exp,
    MaxHp,
    Stat(usize),
    Class,
}

/// Index of the class field in the bulk picker: level, experience, max HP,
/// the nine stat gains, then class.
const BULK_CLASS: usize = 12;

fn bulk_field_at(index: usize) -> BulkField {
    match index {
        0 => BulkField::Level,
        1 => BulkField::Exp,
        2 => BulkField::MaxHp,
        3..=11 => BulkField::Stat(index - 3),
        _ => BulkField::Class,
    }
}

/// What one unit in a plan will get. The plan carries the exact values the
/// preview showed, so pressing Apply cannot write anything else.
#[derive(Clone, PartialEq, Eq, Debug)]
enum BulkSet {
    Level(u8),
    Exp(u8),
    MaxHp(u16),
    Stat(usize, u16),
    Class(u32),
}

#[derive(Clone, Debug)]
struct BulkChange {
    index: usize,
    line: String,
    set: BulkSet,
}

/// Build the checked preview of a bulk edit. Every selected unit is validated
/// against the same limits as its own field; an invalid value or an unknown
/// class refuses the whole plan before anything is changed.
fn bulk_plan(
    units: &[Unit],
    selected: &std::collections::BTreeSet<usize>,
    field: BulkField,
    value: u32,
    class: u32,
    label: &str,
    ids: &Ids,
) -> Result<Vec<BulkChange>, String> {
    if selected.is_empty() {
        return Err(crate::i18n::tr("No unit selected."));
    }
    match field {
        BulkField::Level if !(1..=99).contains(&value) => {
            return Err(crate::i18n::tr("Level must be between 1 and 99."));
        }
        BulkField::Exp if !(0..=99).contains(&value) => {
            return Err(crate::i18n::tr("Experience must be between 0 and 99."));
        }
        BulkField::MaxHp if !(5..=999).contains(&value) => {
            return Err(crate::i18n::tr("Max HP must be between 5 and 999."));
        }
        BulkField::Stat(_) if !(0..=255).contains(&value) => {
            return Err(crate::i18n::tr("A stat gain must be between 0 and 255."));
        }
        BulkField::Class if !ids.classes.contains_key(&class) => {
            return Err(crate::i18n::tr(
                "Pick a class that the loaded game data knows.",
            ));
        }
        _ => {}
    }
    let mut plan = Vec::new();
    for &i in selected {
        let Some(u) = units.get(i) else {
            return Err(crate::i18n::tr(
                "The selected unit is no longer in this slot.",
            ));
        };
        if u.name == "" {
            continue;
        }
        let (set, shown) = match field {
            BulkField::Level => (BulkSet::Level(value as u8), value.to_string()),
            BulkField::Exp => (BulkSet::Exp(value as u8), value.to_string()),
            BulkField::MaxHp => {
                let max = if u.hp_width == 1 { 255 } else { 999 };
                if value > max {
                    return Err(format!(
                        "{}: {} {max}",
                        u.name,
                        crate::i18n::tr("Max HP for this one-byte record is at most")
                    ));
                }
                (BulkSet::MaxHp(value as u16), value.to_string())
            }
            BulkField::Stat(k) => (BulkSet::Stat(k, value as u16), value.to_string()),
            BulkField::Class => {
                let name = ids
                    .classes
                    .get(&class)
                    .cloned()
                    .unwrap_or_else(|| format!("class {class:08x}"));
                (BulkSet::Class(class), name)
            }
        };
        let old = match field {
            BulkField::Level => u.level.to_string(),
            BulkField::Exp => u.exp.to_string(),
            BulkField::MaxHp => u.max_hp.to_string(),
            BulkField::Stat(k) => u.stats.get(k).copied().unwrap_or(0).to_string(),
            BulkField::Class => u.class_name.clone(),
        };
        plan.push(BulkChange {
            index: i,
            line: format!("{} — {}: {} → {}", u.name, label, old, shown),
            set,
        });
    }
    if plan.is_empty() {
        return Err(crate::i18n::tr("No unit selected."));
    }
    Ok(plan)
}

/// Apply a previewed plan. The unit at each index must still be the unit the
/// plan was made for, and every value was validated by `bulk_plan`.
fn apply_bulk_plan(units: &mut [Unit], plan: &[BulkChange], ids: &Ids) -> usize {
    let mut n = 0;
    for c in plan {
        let Some(u) = units.get_mut(c.index) else {
            continue;
        };
        match c.set {
            BulkSet::Level(v) => u.level = v,
            BulkSet::Exp(v) => u.exp = v,
            BulkSet::MaxHp(v) => u.max_hp = v,
            BulkSet::Stat(k, v) => {
                if let Some(slot) = u.stats.get_mut(k) {
                    *slot = v;
                }
            }
            BulkSet::Class(id) => {
                u.class = id;
                u.class_name = ids
                    .classes
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| format!("class {id:08x}"));
            }
        }
        n += 1;
    }
    n
}

fn cache_key(profiles: &[Profile]) -> u64 {
    let mut h = DefaultHasher::new();
    for p in profiles {
        p.name.hash(&mut h);
        p.files.hash(&mut h);
        p.modified
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .hash(&mut h);
    }
    h.finish()
}

fn build_cache(save_dir: &Path, profiles: &[Profile], ids: &Ids) -> ProfileCache {
    let items = profiles
        .iter()
        .map(|profile| CachedProfile {
            profile: profile.clone(),
            meta: saves::profile_meta(profile, ids),
        })
        .collect();
    ProfileCache {
        key: cache_key(profiles),
        items,
        active: saves::installed_profile(save_dir, profiles),
    }
}

fn selected_index(items: &[CachedProfile], selected: Option<&str>, create: bool) -> usize {
    if create || items.is_empty() {
        items.len()
    } else {
        selected
            .and_then(|name| items.iter().position(|p| p.profile.name == name))
            .unwrap_or(0)
    }
}

fn slot_summary(meta: &ProfileMeta, empty: bool) -> (String, Tone) {
    if empty {
        return (crate::i18n::tr("No saves yet"), Tone::Accent);
    }
    if meta.slots.is_empty() {
        return (crate::i18n::tr("No save files"), Tone::Warn);
    }
    if meta.valid_slots == 0 {
        return (
            crate::i18n::tr("{} unreadable").replacen("{}", &meta.slots.len().to_string(), 1),
            Tone::Bad,
        );
    }
    if meta.valid_slots < meta.slots.len() {
        return (
            crate::i18n::tr("{} of {} readable")
                .replacen("{}", &meta.valid_slots.to_string(), 1)
                .replacen("{}", &meta.slots.len().to_string(), 1),
            Tone::Warn,
        );
    }
    (
        crate::i18n::tr("{} slot{}")
            .replacen("{}", &meta.slots.len().to_string(), 1)
            .replacen("{}", if meta.slots.len() == 1 { "" } else { "s" }, 1),
        Tone::Ok,
    )
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    poll_ids(app);
    if app.saves_ui.ids_loading {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }
    let p = app.config.theme.palette();
    widgets::page_header(ui, &p, "Saves", "Browse playthroughs as profiles, inspect their saves, and load one only when you choose to.");
    // Offline access to the existing Save states view: the same tab the in-game F10 window shows, without a running game.
    ui.horizontal_wrapped(|ui| {
        if widgets::button(ui, &p, &crate::i18n::tr("Save states..."), true)
            .on_hover_text(crate::i18n::tr("Inspect, rename, delete or open the storage folder for the five save-state slots. Loading needs a compatible running game session."))
            .clicked()
        {
            crate::ingame::open_offline_states(app);
        }
    });
    ui.add_space(6.0);
    let Some(save_dir) = crate::config::Config::save_dir() else {
        return;
    };
    let title = app
        .game
        .title_id
        .or_else(|| {
            app.game
                .nacp
                .as_deref()
                .and_then(crate::saves::nacp_save_owner)
        })
        .unwrap_or(crate::saves::FALLBACK_TITLE_ID);
    let running = crate::platform::game_running();
    let mut message: Option<(String, Tone)> = None;

    if running {
        widgets::status_line(
            ui,
            &p,
            Tone::Warn,
            "The game is running",
            "Close it before loading or editing saves: it writes its save when it closes.",
        );
        ui.add_space(theme::SPACE_S);
    }

    let profiles = crate::saves::profiles(&save_dir);
    let ids = ids_for(app);
    let key = cache_key(&profiles);
    if app
        .saves_ui
        .profile_cache
        .as_ref()
        .is_none_or(|c| c.key != key)
    {
        app.saves_ui.profile_cache = Some(build_cache(&save_dir, &profiles, &ids));
    }
    let mut inferred_active = app
        .saves_ui
        .profile_cache
        .as_ref()
        .and_then(|c| c.active.clone());
    if inferred_active
        .as_deref()
        .is_some_and(|name| !profiles.iter().any(|p| p.name == name))
    {
        inferred_active = None;
    }
    let mut active = app.saves_ui.active_profile.clone().or(inferred_active);
    if active
        .as_deref()
        .is_some_and(|name| !profiles.iter().any(|p| p.name == name))
    {
        active = None;
    }
    app.saves_ui.active_profile = active.clone();

    if profiles.is_empty() {
        app.saves_ui.create_selected = true;
        app.saves_ui.selected_profile = None;
    } else if !app.saves_ui.create_selected {
        let selected_exists = app
            .saves_ui
            .selected_profile
            .as_deref()
            .is_some_and(|name| profiles.iter().any(|p| p.name == name));
        if !selected_exists {
            app.saves_ui.selected_profile =
                active.clone().or_else(|| Some(profiles[0].name.clone()));
        }
    }
    let items = app
        .saves_ui
        .profile_cache
        .as_ref()
        .map(|c| c.items.clone())
        .unwrap_or_default();

    widgets::eyebrow(ui, &p, "Save profiles");
    ui.add_space(2.0);
    // Show effective save_dir from emblemweave.ini (what the game actually uses).
    if let Some(effective) = crate::engine::effective_save_dir() {
        if effective != save_dir {
            ui.label(
                crate::i18n::text(format!(
                    "Effective save folder (emblemweave.ini): {} (differs from configured)",
                    effective.display()
                ))
                .size(11.0)
                .color(p.warn),
            )
            .on_hover_text(crate::i18n::tr(
                "The game reads saves from this folder. If it differs from the configured folder, saves may appear missing.",
            ));
            ui.add_space(4.0);
        }
    }
    // A missing current save beside recoverable profiles/backups is the shape
    // that made issue #79 look like data loss. Say it before Play is pressed,
    // and name the folders that can be loaded or restored.
    let current_account = crate::saves::account_dir(&save_dir);
    let recoverable = crate::saves::recoverable_saves(&save_dir);
    if !crate::saves::has_save(&current_account) && !recoverable.is_empty() {
        let names = recoverable
            .iter()
            .take(3)
            .map(|r| format!("{} \"{}\"", r.kind.label(), r.name))
            .collect::<Vec<_>>()
            .join(", ");
        widgets::status_line(
            ui,
            &p,
            Tone::Warn,
            "No current save",
            &format!(
                "Found {}: {}. Load or restore one below; Play asks before starting a new empty save.",
                plural(recoverable.len(), "recoverable save"),
                names
            ),
        );
        ui.add_space(theme::SPACE_S);
    } else if let Some(note) = crate::saves::backup_named_blocker_preview(&save_dir, &recoverable) {
        // The account has a current save, but only under a backup name the
        // game cannot open. Warn beside the Backups list before Play is used.
        widgets::status_line(ui, &p, Tone::Warn, "Older save only", &note);
        ui.add_space(theme::SPACE_S);
    }
    ui.label(
        crate::i18n::text("Independent playthroughs")
            .font(theme::display(20.0))
            .color(p.ink),
    );
    ui.label(
        crate::i18n::text(if items.is_empty() {
            "Create your first profile below. It keeps its own slots, backups and edits apart from every other playthrough."
        } else {
            "The center card is selected for viewing. Nothing is loaded until you press Load Profile."
        })
        .size(12.5)
        .color(p.body),
    );
    ui.add_space(theme::SPACE_S);

    let action = if items.is_empty() {
        empty_profiles(ui, &p, &save_dir, running)
    } else {
        carousel(app, ui, &p, &items, active.as_deref(), running)
    };
    if let Some(action) = action {
        match action {
            Action::Select(name) => {
                app.saves_ui.selected_profile = Some(name);
                app.saves_ui.create_selected = false;
            }
            Action::Move(delta) => {
                let n = items.len() + 1;
                let idx = selected_index(
                    &items,
                    app.saves_ui.selected_profile.as_deref(),
                    app.saves_ui.create_selected,
                );
                let next = (idx as i32 + delta).rem_euclid(n as i32) as usize;
                if next == items.len() {
                    app.saves_ui.create_selected = true;
                    app.saves_ui.selected_profile = None;
                } else {
                    app.saves_ui.create_selected = false;
                    app.saves_ui.selected_profile = items.get(next).map(|i| i.profile.name.clone());
                }
            }
            Action::Create => {
                app.saves_ui.dialog =
                    Some(CreateDialog::new(app.saves_ui.selected_profile.clone()));
                app.saves_ui.create_selected = true;
            }
            Action::KeepCurrent => {
                let current = crate::saves::has_save(&crate::saves::account_dir(&save_dir));
                if current {
                    app.saves_ui.dialog = Some(CreateDialog {
                        mode: CreateMode::Current,
                        ..CreateDialog::new(None)
                    });
                } else {
                    message = Some((
                        "There is no current save to keep yet. Play once, or import a save first."
                            .into(),
                        Tone::Warn,
                    ));
                }
            }
            Action::Load => {
                if let Some(item) = selected_item(&items, app.saves_ui.selected_profile.as_deref())
                {
                    let before = app.saves_ui.active_profile.clone();
                    message = Some(load_profile(
                        app,
                        &save_dir,
                        &item.profile,
                        title,
                        active.as_deref(),
                        running,
                    ));
                    // The carousel above was drawn with the old active profile.
                    // Use the one the load actually installed for the rest of
                    // this frame, and draw the next frame with the new badge
                    // instead of waiting for the mouse to move.
                    if app.saves_ui.active_profile != before {
                        active = app.saves_ui.active_profile.clone();
                        ui.ctx().request_repaint();
                    }
                }
            }
            Action::Duplicate => {
                if let Some(item) = selected_item(&items, app.saves_ui.selected_profile.as_deref())
                {
                    app.saves_ui.dialog = Some(CreateDialog {
                        mode: CreateMode::Duplicate,
                        source: Some(item.profile.name.clone()),
                        ..CreateDialog::new(None)
                    });
                }
            }
            Action::Manage => {
                if let Some(item) = selected_item(&items, app.saves_ui.selected_profile.as_deref())
                {
                    app.saves_ui.manage = Some(ManageDialog {
                        names: app
                            .config
                            .slot_names
                            .get(&item.profile.name)
                            .cloned()
                            .unwrap_or_default(),
                        profile: item.profile.name.clone(),
                        pending_delete: None,
                        notice: None,
                        renaming: None,
                        rename_text: String::new(),
                        slots: None,
                    });
                }
            }
            Action::Portrait(profile) => {
                app.saves_ui.portrait = Some(profile);
            }
            Action::Export => {
                if let Some(item) = selected_item(&items, app.saves_ui.selected_profile.as_deref())
                {
                    if let Some(dest) = crate::pickers::FileDialog::new()
                        .set_title("Choose a folder for the profile backup")
                        .pick_folder()
                    {
                        message = Some(
                            match crate::saves::export_profile(&item.profile, &dest, title) {
                                Ok((to, n)) => (
                                    format!(
                                        "Exported {} to {} ({n} files)",
                                        item.profile.name,
                                        to.display()
                                    ),
                                    Tone::Ok,
                                ),
                                Err(e) => (format!("Could not export the profile: {e}"), Tone::Bad),
                            },
                        );
                    }
                }
            }
            Action::OpenFolder => {
                if let Some(item) = selected_item(&items, app.saves_ui.selected_profile.as_deref())
                {
                    let _ = std::fs::create_dir_all(&item.profile.path);
                    let _ = crate::platform::open_folder(&item.profile.path);
                }
            }
            Action::Rename => {
                if let Some(item) = selected_item(&items, app.saves_ui.selected_profile.as_deref())
                {
                    app.saves_ui.rename = Some(RenameDialog {
                        target: item.profile.name.clone(),
                        name: item.profile.name.clone(),
                        error: None,
                    });
                }
            }
            Action::Delete => {
                if let Some(item) = selected_item(&items, app.saves_ui.selected_profile.as_deref())
                {
                    app.saves_ui.delete = Some(item.profile.name.clone());
                }
            }
        }
    }

    if let Some(m) = current_save(ui, &p, &save_dir, active.as_deref(), title, running) {
        message = Some(m);
    }

    current_slots(app, ui, &p, &save_dir, &mut message, running);

    if let Some(m) = editor(app, ui, &p, running) {
        message = Some(m);
    }

    // Whole saves kept by an import or a removed profile. A player who loaded
    // the wrong branch wants the old one back without hunting through Explorer.
    let backups = crate::saves::backups(&save_dir);
    widgets::section(ui, &p, "Backups", |ui| {
        if widgets::button(ui, &p, "Copy save health check", true)
            .on_hover_text(crate::i18n::tr(
                "Copies a read-only report of every recognized slot, its checksum and structure verdict, existing backups, recoverable saves and save-location mismatches. It does not change any save.",
            ))
            .clicked()
        {
            let text = crate::saves::save_health_text(&save_dir, title);
            ui.ctx().copy_text(text);
            message = Some(("Save health check copied to the clipboard".into(), Tone::Ok));
        }
        ui.add_space(4.0);
        if backups.is_empty() {
            ui.label(crate::i18n::text("No backups yet. Importing a save, loading a profile, or deleting a profile keeps the replaced data here.").size(12.5).color(p.muted));
        }
        for b in &backups {
            let is_profile_backup = b.name.contains("-profile-");
            ui.horizontal(|ui| {
                ui.label(crate::i18n::text(&b.name).font(theme::mono(12.5)).color(p.ink));
                ui.label(crate::i18n::text(format!("{}, {}", plural(b.files, "file"), ago(b.modified))).size(12.0).color(p.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if is_profile_backup {
                        // Profile backup: restore as a profile (not the current save)
                        if widgets::button(ui, &p, "Restore Profile", !running)
                            .on_hover_text(crate::i18n::tr("Restores this profile to the profiles list; it does not replace the current save"))
                            .clicked()
                        {
                            message = Some(match crate::saves::restore_profile(&save_dir, &b.name) {
                                Ok(profile) => {
                                    app.saves_ui.profile_cache = None;
                                    (format!("Restored profile {}", profile.name), Tone::Ok)
                                }
                                Err(e) => (format!("Could not restore profile {}: {e}", b.name), Tone::Bad),
                            });
                        }
                    } else {
                        // Whole-save backup: restore as current save
                        if widgets::button(ui, &p, "Restore", !running)
                            .on_hover_text(crate::i18n::tr("Makes this backup the current save; the save it replaces is kept in the backups folder"))
                            .clicked()
                        {
                            message = Some(match crate::saves::restore_backup_verified(&save_dir, b, title, &stamp()) {
                                Ok(i) => {
                                    app.saves_ui.editor = None;
                                    app.saves_ui.active_profile = None;
                                    app.saves_ui.profile_cache = None;
                                    (format!("Restored {} ({} files){}", b.name, i.files, i.backup.map(|p| format!("; the save it replaced is in {}", p.display())).unwrap_or_default()), Tone::Ok)
                                }
                                Err(e) => (format!("Could not restore {}: {e}", b.name), Tone::Bad),
                            });
                        }
                    }
                });
            });
        }
        ui.add_space(4.0);
        if widgets::button(ui, &p, "Open backups folder", true).clicked() {
            let _ = std::fs::create_dir_all(save_dir.join("backups"));
            let _ = crate::platform::open_folder(&save_dir.join("backups"));
        }
    });

    crate::pages::setup::saves_section(app, ui, &p);

    // The floating panels are drawn after the page so their backgrounds cover
    // the cards and the action row cleanly.
    create_dialog(app, ui.ctx(), &save_dir, &profiles, &p);
    rename_dialog(app, ui.ctx(), &save_dir, &profiles, &p);
    delete_dialog(app, ui.ctx(), &save_dir, &p);
    manage_dialog(app, ui.ctx(), &save_dir, &ids, &p, running, &mut message);
    portrait_dialog(app, ui.ctx(), &save_dir, &p);

    if let Some((text, tone)) = message {
        app.notify(text, tone);
    }
}

fn selected_item<'a>(
    items: &'a [CachedProfile],
    selected: Option<&str>,
) -> Option<&'a CachedProfile> {
    selected.and_then(|name| items.iter().find(|i| i.profile.name == name))
}

/// The empty state replaces the profile carousel rather than showing one
/// oversized creation card in the middle of it. It stays compact and points at
/// the two ways a first profile is made.
fn empty_profiles(
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    save_dir: &Path,
    running: bool,
) -> Option<Action> {
    let current_files = crate::saves::has_save(&crate::saves::account_dir(save_dir));
    let mut action = None;
    widgets::section(ui, p, "Start here", |ui| {
        ui.horizontal_top(|ui| {
            let (icon, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
            ui.painter().rect_filled(icon, CornerRadius::same(10), theme::alpha(p.accent, 20));
            crate::pages::Page::Saves.paint_icon(ui.painter(), icon.shrink(11.0), p.accent_hi);
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.label(crate::i18n::text("No save profiles yet").font(theme::display(18.0)).color(p.ink));
                ui.label(
                    crate::i18n::text(
                        "A profile keeps a whole playthrough separate: its slots, backups and edits. Make one from a fresh save, or keep the save that is already loaded.",
                    )
                    .size(12.0)
                    .color(p.body),
                );
            });
        });
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if widgets::primary_button(ui, p, "Create a profile", !running).clicked() {
                action = Some(Action::Create);
            }
            if widgets::button(ui, p, "Keep current save", !running && current_files)
                .on_hover_text(if current_files {
                    "Copies the save the game currently reads into a new, independent profile"
                } else {
                    "There is no current save to keep yet. Play once, or import a save below."
                })
                .clicked()
            {
                action = Some(Action::KeepCurrent);
            }
            if widgets::button(ui, p, "Saves folder", true).clicked() {
                let dir = crate::saves::account_dir(save_dir);
                let _ = std::fs::create_dir_all(&dir);
                let _ = crate::platform::open_folder(&dir);
            }
        });
        if running {
            ui.add_space(4.0);
            ui.label(crate::i18n::text("Close the game before creating or loading a profile; it writes its save when it closes.").size(11.0).color(p.warn));
        }
        ui.add_space(5.0);
        ui.label(crate::i18n::text("Importing from an emulator or a folder is available in the Save data section below.").size(10.5).color(p.muted));
    });
    action
}

fn load_profile(
    app: &mut App,
    save_dir: &Path,
    profile: &Profile,
    title: u64,
    active: Option<&str>,
    running: bool,
) -> (String, Tone) {
    if running {
        return (
            "Close the game before loading a profile: it writes its save when it closes.".into(),
            Tone::Warn,
        );
    }
    if active == Some(profile.name.as_str()) {
        return (
            format!("{} is already the loaded profile", profile.name),
            Tone::Neutral,
        );
    }
    match crate::saves::load_profile_verified(save_dir, profile, title, &stamp()) {
        Ok(imported) => {
            app.saves_ui.editor = None;
            app.saves_ui.active_profile = Some(profile.name.clone());
            app.saves_ui.profile_cache = None;
            let backup = imported
                .backup
                .map(|b| format!("; the previous save is in {}", b.display()))
                .unwrap_or_default();
            (
                format!(
                    "Loaded {} ({} files{})",
                    profile.name, imported.files, backup
                ),
                Tone::Ok,
            )
        }
        Err(e) => (format!("Could not load the profile: {e}"), Tone::Bad),
    }
}

fn current_save(
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    save_dir: &Path,
    active: Option<&str>,
    title: u64,
    running: bool,
) -> Option<(String, Tone)> {
    let account = crate::saves::account_dir(save_dir);
    let current = crate::saves::slots_with_sizes(save_dir);
    let mut message = None;
    widgets::section(ui, p, "Current save", |ui| {
        ui.label(
            crate::i18n::text("The game reads this folder")
                .size(12.0)
                .color(p.muted),
        );
        let path_text = account.display().to_string();
        ui.add(
            egui::Label::new(
                crate::i18n::text(tail_path(&path_text, 96))
                    .font(theme::mono(11.5))
                    .color(p.ink),
            )
            .truncate(),
        )
        .on_hover_text(format!(
            "{}\naccount/<the title's fixed user id>",
            account.display()
        ));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let newest = current.iter().filter_map(|s| s.1).max();
            widgets::pill(
                ui,
                p,
                &plural(current.len(), "slot"),
                if current.is_empty() {
                    Tone::Neutral
                } else {
                    Tone::Ok
                },
            );
            if !current.is_empty() {
                widgets::pill(
                    ui,
                    p,
                    &megabytes(current.iter().map(|s| s.2).sum()),
                    Tone::Neutral,
                );
            }
            if let Some(t) = newest {
                widgets::pill(ui, p, &ago(Some(t)), Tone::Neutral);
            }
            if let Some(name) = active {
                widgets::pill(ui, p, &format!("loaded: {name}"), Tone::Accent);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button(ui, p, "Open folder", true).clicked() {
                    let _ = std::fs::create_dir_all(&account);
                    let _ = crate::platform::open_folder(&account);
                }
            });
        });
        if current.is_empty() {
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text("No save here yet. Play once, or import one below.")
                    .size(12.5)
                    .color(p.warn),
            );
        }
        // A save can sit in this folder in a shape the game does not open: an import from an older build left it
        // one level too deep, or an account folder the game never reads holds it. Name it and make it usable here,
        // instead of showing "no save" while the files are a folder away (issue #79).
        // Profiles are left out: the carousel already lists them, and loading one is its own action.
        let profile_root = save_dir.join("profiles");
        let orphans: Vec<_> = crate::saves::find_orphan_saves(save_dir)
            .into_iter()
            .filter(|o| !o.path.starts_with(&profile_root))
            .collect();
        if !orphans.is_empty() {
            ui.add_space(6.0);
            ui.label(
                crate::i18n::text("Saves in this folder that the game does not read")
                    .font(theme::semibold(12.5))
                    .color(p.warn),
            );
            for orphan in orphans.iter().take(4) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        crate::i18n::text(format!(
                            "{}: {} files",
                            orphan.description, orphan.files
                        ))
                        .size(11.5)
                        .color(p.body),
                    );
                    if widgets::button(ui, p, "Use this save", !running)
                        .on_hover_text(crate::i18n::tr(
                            "Copies this save into the folder the game reads. The save there now is moved to Backups first.",
                        ))
                        .clicked()
                    {
                        message = Some(
                            match crate::saves::adopt_orphan_save(orphan, save_dir, title, &stamp()) {
                                Ok(imported) => (
                                    format!(
                                        "Using the save in {}: {} files copied",
                                        orphan.path.display(),
                                        imported.files
                                    ),
                                    Tone::Ok,
                                ),
                                Err(e) => (format!("Could not use that save: {e}"), Tone::Bad),
                            },
                        );
                    }
                });
            }
        }
        ui.add_space(5.0);
        if active.is_none() {
            ui.label(
                crate::i18n::text("The current save is not one of the profiles. Keep it as a profile to make it part of the carousel.")
                    .size(12.0)
                    .color(p.muted),
            );
        }
    });
    message
}

#[derive(Debug, Clone, Copy)]
struct CarouselLayout {
    compact: bool,
    center_w: f32,
    center_h: f32,
    side_w: f32,
    side_h: f32,
    create_w: f32,
    gap: f32,
}

impl CarouselLayout {
    fn row_width(&self, with_create: bool) -> f32 {
        if self.compact {
            return self.center_w;
        }
        if with_create {
            self.center_w + 2.0 * self.side_w + 2.0 * self.create_w + 4.0 * self.gap
        } else {
            self.center_w + 2.0 * self.side_w + 2.0 * self.gap
        }
    }
}

/// The carousel keeps a large center card for reading the save and two smaller
/// side cards for moving around it. Below 780 px there is no honest room for
/// five columns, so the side cards leave and the center card takes the width.
/// The navigation row and a Create button remain, so no destination is lost.
fn carousel_layout(available: f32, gap: f32) -> CarouselLayout {
    let available = available.max(320.0);
    let gap = gap.max(10.0);
    if available < 780.0 {
        return CarouselLayout {
            compact: true,
            center_w: (available - 8.0).clamp(280.0, 380.0),
            center_h: 352.0,
            side_w: 0.0,
            side_h: 0.0,
            create_w: 0.0,
            gap,
        };
    }
    let center_w = (available * 0.38).clamp(300.0, 340.0);
    let mut side_w = ((available - center_w - 2.0 * gap) / 2.0).clamp(120.0, 180.0);
    let create_w = (side_w * 0.62).clamp(96.0, 116.0);
    let fixed = center_w + 2.0 * create_w + 4.0 * gap;
    if fixed + 2.0 * side_w > available {
        side_w = ((available - fixed) * 0.5).max(84.0);
    }
    CarouselLayout {
        compact: false,
        center_w,
        center_h: 352.0,
        side_w,
        side_h: 258.0,
        create_w,
        gap,
    }
}

fn carousel(
    app: &mut App,
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    items: &[CachedProfile],
    active: Option<&str>,
    running: bool,
) -> Option<Action> {
    let selected = app.saves_ui.selected_profile.as_deref();
    let idx = selected_index(items, selected, app.saves_ui.create_selected);
    let n = items.len() + 1;
    let available = ui.available_width().max(320.0);
    let layout = carousel_layout(available, ui.spacing().item_spacing.x);
    let CarouselLayout {
        compact,
        center_w,
        center_h,
        side_w,
        side_h,
        create_w,
        gap,
    } = layout;
    let total = layout.row_width(idx != items.len());
    let pad = ((available - total) / 2.0).max(0.0);
    let mut action = None;
    let mut carousel_hovered = false;

    if compact {
        ui.vertical_centered(|ui| {
            if idx == items.len() {
                if draw_create_card(ui, p, true, center_w, center_h).clicked() {
                    action = Some(Action::Create);
                }
            } else if let Some(item) = items.get(idx) {
                let (card, portrait) = draw_profile_card(
                    ui,
                    p,
                    item,
                    portrait_key(app, item),
                    true,
                    active == Some(item.profile.name.as_str()),
                    center_w,
                    center_h,
                );
                carousel_hovered = card.hovered();
                if portrait.is_some_and(|r| r.clicked()) {
                    action = Some(Action::Portrait(item.profile.name.clone()));
                } else if card.clicked() {
                    action = Some(Action::Select(item.profile.name.clone()));
                }
            }
        });
    } else {
        let row = ui.horizontal(|ui| {
            // The spacer after the previous card mirrors the creation card: it
            // keeps the selected profile on the center line even though the
            // creation card sits at the far right.
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(pad);
            let left = idx.checked_sub(1).and_then(|i| items.get(i));
            match left {
                Some(item) => {
                    let (card, portrait) = draw_profile_card(
                        ui,
                        p,
                        item,
                        portrait_key(app, item),
                        false,
                        active == Some(item.profile.name.as_str()),
                        side_w,
                        side_h,
                    );
                    if portrait.is_some_and(|r| r.clicked()) {
                        action = Some(Action::Portrait(item.profile.name.clone()));
                    } else if card.clicked() {
                        action = Some(Action::Select(item.profile.name.clone()));
                    }
                }
                None => {
                    ui.allocate_exact_size(Vec2::new(side_w, side_h), Sense::hover());
                }
            }
            ui.add_space(gap);
            if idx == items.len() {
                if draw_create_card(ui, p, true, center_w, center_h).clicked() {
                    action = Some(Action::Create);
                }
            } else if let Some(item) = items.get(idx) {
                ui.add_space(create_w);
                ui.add_space(gap);
                let active_here = active == Some(item.profile.name.as_str());
                let (card, portrait) = draw_profile_card(
                    ui,
                    p,
                    item,
                    portrait_key(app, item),
                    true,
                    active_here,
                    center_w,
                    center_h,
                );
                if portrait.is_some_and(|r| r.clicked()) {
                    action = Some(Action::Portrait(item.profile.name.clone()));
                } else if card.clicked() {
                    action = Some(Action::Select(item.profile.name.clone()));
                }
            }
            ui.add_space(gap);
            let right = if idx < items.len() {
                items.get(idx + 1)
            } else {
                None
            };
            match right {
                Some(item) => {
                    let (card, portrait) = draw_profile_card(
                        ui,
                        p,
                        item,
                        portrait_key(app, item),
                        false,
                        active == Some(item.profile.name.as_str()),
                        side_w,
                        side_h,
                    );
                    if portrait.is_some_and(|r| r.clicked()) {
                        action = Some(Action::Portrait(item.profile.name.clone()));
                    } else if card.clicked() {
                        action = Some(Action::Select(item.profile.name.clone()));
                    }
                }
                None => {
                    ui.allocate_exact_size(Vec2::new(side_w, side_h), Sense::hover());
                }
            }
            if idx != items.len() {
                ui.add_space(gap);
                if draw_create_card(ui, p, false, create_w, side_h).clicked() {
                    action = Some(Action::Create);
                }
            }
        });
        carousel_hovered = row.response.hovered();
    }
    // 0.34 delivers one mouse-wheel notch as a smoothed delta spread over
    // several frames, each still over the threshold, so stepping on every
    // frame moved four cards per notch. One gesture moves one card: re-arm
    // only once the smoothed delta has settled back to zero.
    let wheel = ui.input(|i| i.smooth_scroll_delta.y);
    let wheel_id = egui::Id::new("saves-carousel-wheel");
    if wheel.abs() < 1.0 {
        ui.ctx().data_mut(|d| d.insert_temp(wheel_id, true));
    } else if action.is_none()
        && carousel_hovered
        && n > 1
        && wheel.abs() > 4.0
        && ui
            .ctx()
            .data(|d| d.get_temp::<bool>(wheel_id).unwrap_or(true))
    {
        action = Some(Action::Move(if wheel > 0.0 { -1 } else { 1 }));
        ui.ctx().data_mut(|d| d.insert_temp(wheel_id, false));
    }

    ui.add_space(4.0);
    ui.vertical_centered(|ui| {
        let nav_w = available.min(360.0);
        ui.allocate_ui_with_layout(Vec2::new(nav_w, 24.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.add_space(((nav_w - 286.0) * 0.5).max(0.0));
            if widgets::button(ui, p, "‹ Previous", n > 1).clicked() {
                action = Some(Action::Move(-1));
            }
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(Vec2::new(86.0, 24.0), egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                let label = if items.is_empty() {
                    "No profiles yet".to_string()
                } else {
                    crate::i18n::tr("{} of {}")
                        .replacen("{}", &(idx + 1).to_string(), 1)
                        .replacen("{}", &n.to_string(), 1)
                };
                ui.label(crate::i18n::text(label).font(theme::mono(11.5)).color(p.muted));
            });
            ui.add_space(4.0);
            if widgets::button(ui, p, "Next ›", n > 1).clicked() {
                action = Some(Action::Move(1));
            }
        });
        ui.add_space(2.0);
        ui.label(
            crate::i18n::text(if compact {
                "Use the arrows or left/right keys. Selecting a card never loads it."
            } else {
                "Click a side card, scroll over the carousel, or use the arrows and left/right keys. Selecting a card never loads it."
            })
            .size(12.0)
            .color(p.muted),
        );
        if compact {
            ui.add_space(4.0);
            if widgets::button(ui, p, "Create New Profile", true).clicked() {
                action = Some(Action::Create);
            }
        }
    });

    if app.saves_ui.create_selected || items.is_empty() {
        ui.add_space(theme::SPACE_S);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                crate::i18n::text("Create a separate playthrough")
                    .font(theme::semibold(14.0))
                    .color(p.ink),
            );
            if widgets::primary_button(ui, p, "Create New Profile", true).clicked() {
                action = Some(Action::Create);
            }
            if widgets::button(ui, p, "Keep current save as profile", true).clicked() {
                action = Some(Action::KeepCurrent);
            }
        });
        return action;
    }

    let Some(item) = selected_item(items, app.saves_ui.selected_profile.as_deref()) else {
        return action;
    };
    let active_here = active == Some(item.profile.name.as_str());
    let (slot_text, slot_tone) =
        slot_summary(&item.meta, crate::saves::is_empty_profile(&item.profile));
    ui.add_space(theme::SPACE_S);
    ui.horizontal_wrapped(|ui| {
        widgets::status_dot(ui, p, if active_here { Tone::Ok } else { Tone::Accent });
        ui.label(
            crate::i18n::text(&item.profile.name)
                .font(theme::display(19.0))
                .color(p.ink),
        );
        if active_here {
            widgets::pill(ui, p, "Currently loaded", Tone::Ok);
        } else {
            widgets::pill(ui, p, "Selected, not loaded", Tone::Neutral);
        }
        widgets::pill(ui, p, &slot_text, slot_tone);
        let _ = (running, active_here);
    });
    ui.add_space(8.0);
    let can_load = !running
        && !active_here
        && (item.meta.valid_slots > 0 || crate::saves::is_empty_profile(&item.profile));
    ui.horizontal_wrapped(|ui| {
        let load = widgets::primary_button(
            ui,
            p,
            if active_here {
                "Loaded"
            } else {
                "Load Profile"
            },
            can_load,
        );
        let load = if running {
            load.on_hover_text(crate::i18n::tr("Close the game first"))
        } else if active_here {
            load.on_hover_text(crate::i18n::tr("This is already the save the game reads"))
        } else if !can_load {
            load.on_hover_text(crate::i18n::tr(
                "This profile has no readable save. Use Manage Saves to inspect it.",
            ))
        } else {
            load
        };
        if load.clicked() {
            action = Some(Action::Load);
        }
        if widgets::button(ui, p, "Manage Saves", true).clicked() {
            action = Some(Action::Manage);
        }
        if widgets::button(ui, p, "Duplicate", true).clicked() {
            action = Some(Action::Duplicate);
        }
        if widgets::button(ui, p, "Rename", true).clicked() {
            action = Some(Action::Rename);
        }
        if widgets::button(ui, p, "Export Backup", item.meta.valid_slots > 0).clicked() {
            action = Some(Action::Export);
        }
        if widgets::button(ui, p, "Open Folder", true).clicked() {
            action = Some(Action::OpenFolder);
        }
        if widgets::button(ui, p, "Delete…", true)
            .on_hover_text(crate::i18n::tr(
                "Moves the profile folder to Backups; the current save is not changed",
            ))
            .clicked()
        {
            action = Some(Action::Delete);
        }
    });
    if crate::platform::game_running() {
        ui.label(
            crate::i18n::text("Loading and deleting are disabled while the game is running.")
                .size(11.5)
                .color(p.warn),
        );
    }

    if ui.ctx().memory(|m| m.focused().is_none()) {
        if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
            action = Some(Action::Move(-1));
        } else if ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
            action = Some(Action::Move(1));
        } else if ui.input(|i| i.key_pressed(egui::Key::Enter)) && app.saves_ui.create_selected {
            action = Some(Action::Create);
        }
    }
    action
}

fn portrait_key(app: &App, item: &CachedProfile) -> Option<&'static str> {
    crate::portraits::for_profile(
        app.config
            .profile_portraits
            .get(&item.profile.name)
            .map(String::as_str),
        item.meta.leader.as_deref(),
        &item.profile.name,
    )
}

fn draw_profile_card(
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    item: &CachedProfile,
    portrait: Option<&'static str>,
    selected: bool,
    active: bool,
    width: f32,
    height: f32,
) -> (egui::Response, Option<egui::Response>) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if !ui.is_rect_visible(rect) {
        return (response, None);
    }
    let painter = ui.painter().clone();
    let hover = ui.ctx().animate_bool(
        response.id.with("card-hover"),
        response.hovered() && !selected,
    );
    let focus_ring = response.has_focus();
    painter.rect_filled(rect, theme::CARD, p.surface);
    if hover > 0.0 {
        painter.rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(theme::RADIUS_M - 1),
            Color32::from_white_alpha((5.0 * hover) as u8),
        );
    }
    painter.rect_stroke(
        rect,
        theme::CARD,
        Stroke::new(
            if selected {
                1.6_f32
            } else {
                1.0_f32 + hover * 0.4
            },
            if selected {
                p.accent
            } else if hover > 0.0 {
                p.accent_hi.gamma_multiply(0.55 + 0.45 * hover)
            } else {
                p.line
            },
        ),
        StrokeKind::Inside,
    );
    if selected {
        painter.rect_stroke(
            rect.shrink(3.0),
            CornerRadius::same(theme::RADIUS_M - 3),
            Stroke::new(1.0_f32, theme::alpha(p.accent_hi, 55)),
            StrokeKind::Inside,
        );
    }

    let art = Rect::from_min_max(
        rect.min + Vec2::splat(1.0),
        Pos2::new(
            rect.max.x - 1.0,
            rect.top() + height * if selected { 0.43 } else { 0.47 },
        ),
    );
    draw_art(ui, &painter, art, p, item, portrait, selected);

    let active_badge = active;
    if active_badge {
        draw_tag(
            &painter,
            Pos2::new(art.left() + 12.0, art.bottom() - 31.0),
            p,
            "Active",
            Tone::Ok,
        );
    } else if crate::saves::is_empty_profile(&item.profile) {
        draw_tag(
            &painter,
            Pos2::new(art.left() + 12.0, art.bottom() - 31.0),
            p,
            "Empty",
            Tone::Accent,
        );
    } else if item.meta.valid_slots == 0 {
        draw_tag(
            &painter,
            Pos2::new(art.left() + 12.0, art.bottom() - 31.0),
            p,
            "Check save",
            Tone::Warn,
        );
    }

    let x = rect.left() + if selected { 18.0 } else { 12.0 };
    let text_w = (rect.width() - 2.0 * (x - rect.left())).max(40.0);
    let name_y = art.bottom() + if selected { 17.0 } else { 12.0 };
    let name = painter.layout(
        fit(&item.profile.name, if selected { 34 } else { 18 }),
        theme::display(if selected { 21.0 } else { 14.0 }),
        p.ink,
        text_w,
    );
    painter.galley(Pos2::new(x, name_y), name.clone(), p.ink);
    if selected {
        let stats = [
            (
                crate::i18n::tr("Gold"),
                item.meta
                    .gold
                    .map(|v| count(v as usize))
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                crate::i18n::tr("Renown"),
                item.meta
                    .renown
                    .map(|v| count(v as usize))
                    .unwrap_or_else(|| "—".into()),
            ),
            (
                crate::i18n::tr("Save slots"),
                if item.meta.valid_slots == item.meta.slots.len() {
                    item.meta.slots.len().to_string()
                } else {
                    format!("{} / {}", item.meta.valid_slots, item.meta.slots.len())
                },
            ),
            (
                crate::i18n::tr("Units"),
                if item.meta.units == 0 {
                    "—".into()
                } else {
                    item.meta.units.to_string()
                },
            ),
            (
                crate::i18n::tr("Modified"),
                if item.profile.modified.is_some() {
                    ago(item.profile.modified)
                } else {
                    "—".into()
                },
            ),
        ];
        let start = name_y + name.size().y + 7.0;
        for (i, (label, value)) in stats.iter().enumerate() {
            let y = start + i as f32 * 20.0;
            painter.text(
                Pos2::new(x, y),
                Align2::LEFT_TOP,
                label.as_str(),
                FontId::proportional(11.5),
                p.muted,
            );
            let g = painter.layout_no_wrap(value.clone(), theme::semibold(12.0), p.body);
            painter.galley(
                Pos2::new(rect.right() - 18.0 - g.size().x, y - 1.0),
                g,
                p.body,
            );
        }
        painter.text(
            Pos2::new(x, rect.bottom() - 18.0),
            Align2::LEFT_CENTER,
            crate::i18n::tr("VIEW ONLY · LOAD FROM ACTIONS").as_str(),
            theme::semibold(8.5),
            theme::alpha(p.muted, 190),
        );
    } else {
        let (slot_text, tone) =
            slot_summary(&item.meta, crate::saves::is_empty_profile(&item.profile));
        painter.text(
            Pos2::new(x, rect.bottom() - 16.0),
            Align2::LEFT_CENTER,
            slot_text,
            theme::semibold(9.5),
            tone.color(p),
        );
        painter.text(
            Pos2::new(rect.right() - 12.0, rect.bottom() - 16.0),
            Align2::RIGHT_CENTER,
            crate::i18n::tr("VIEW").as_str(),
            theme::semibold(9.0),
            p.muted,
        );
    }
    // A direct way into the portrait picker: the Manage Saves dialog has one,
    // but the card should not require finding that dialog first. It is painted
    // over the portrait with its own interaction, and checked before the card's
    // click so pressing it does not merely select the profile.
    let button = Rect::from_center_size(
        Pos2::new(art.right() - 16.0, art.top() + 16.0),
        Vec2::splat(28.0),
    );
    let mut portrait_hit = ui.interact(
        button,
        ui.id()
            .with(("portrait-button", item.profile.name.as_str())),
        Sense::click(),
    );
    let button_hover = ui.ctx().animate_bool(
        portrait_hit.id.with("hover"),
        portrait_hit.hovered() || portrait_hit.has_focus(),
    );
    painter.circle_filled(
        button.center() + Vec2::new(0.0, 1.0),
        14.0,
        Color32::from_black_alpha(70),
    );
    painter.circle_filled(
        button.center(),
        14.0,
        Color32::from_black_alpha(78 + (58.0 * button_hover) as u8),
    );
    painter.circle_stroke(
        button.center(),
        14.0,
        Stroke::new(
            1.0_f32,
            Color32::from_white_alpha(110 + (65.0 * button_hover) as u8),
        ),
    );
    draw_pencil(&painter, button.center(), theme::alpha(Color32::WHITE, 235));
    if portrait_hit.has_focus() {
        painter.circle_stroke(button.center(), 15.5, Stroke::new(1.5_f32, p.electric));
    }
    portrait_hit.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Change Portrait")
    });
    portrait_hit = portrait_hit
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(crate::i18n::tr("Change Portrait"));
    if focus_ring {
        painter.rect_stroke(
            rect.shrink(1.5),
            CornerRadius::same(theme::RADIUS_M - 2),
            Stroke::new(1.5_f32, p.electric),
            StrokeKind::Inside,
        );
    }
    (
        response.on_hover_cursor(egui::CursorIcon::PointingHand),
        Some(portrait_hit),
    )
}

/// A pencil drawn from two quads and a nib triangle. The project has no icon
/// font, and the old text glyph varied with whichever fallback font the player
/// had installed; this stays crisp at the 14 px the overlay uses.
fn draw_pencil(painter: &egui::Painter, center: Pos2, color: Color32) {
    let dir = Vec2::new(0.72, -0.69);
    let perp = Vec2::new(-dir.y, dir.x);
    let half = 1.9;
    let body_start = center - dir * 2.0;
    let body_end = center + dir * 5.0;
    painter.add(egui::Shape::convex_polygon(
        vec![
            body_start + perp * half,
            body_end + perp * half,
            body_end - perp * half,
            body_start - perp * half,
        ],
        color,
        Stroke::NONE,
    ));
    let tip = body_start - dir * 3.0;
    painter.add(egui::Shape::convex_polygon(
        vec![body_start + perp * half, body_start - perp * half, tip],
        color,
        Stroke::NONE,
    ));
    // The eraser band: a dark hairline so the silhouette reads as a pencil and
    // not as a diagonal dash on a busy portrait.
    let band = body_end - dir * 1.25;
    painter.line_segment(
        [band + perp * half, band - perp * half],
        Stroke::new(1.0_f32, Color32::from_black_alpha(90)),
    );
}

fn draw_create_card(
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    selected: bool,
    width: f32,
    height: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let hover = ui.ctx().animate_bool(
        response.id.with("create-hover"),
        response.hovered() && !selected,
    );
    painter.rect_filled(rect, theme::CARD, p.panel_hi);
    if hover > 0.0 {
        painter.rect_filled(
            rect.shrink(1.0),
            CornerRadius::same(theme::RADIUS_M - 1),
            Color32::from_white_alpha((6.0 * hover) as u8),
        );
    }
    painter.rect_stroke(
        rect,
        theme::CARD,
        Stroke::new(
            if selected { 1.6_f32 } else { 1.0_f32 },
            if selected {
                p.accent
            } else if hover > 0.0 {
                p.accent_hi.gamma_multiply(0.5 + 0.5 * hover)
            } else {
                p.line_strong
            },
        ),
        StrokeKind::Inside,
    );
    widgets::gradient_fill(
        painter,
        rect.shrink(1.0),
        theme::RADIUS_M as f32 - 1.0,
        theme::alpha(p.accent, if selected { 42 } else { 16 }),
        Color32::TRANSPARENT,
    );
    let c = Pos2::new(rect.center().x, rect.top() + height * 0.32);
    painter.circle_filled(
        c,
        if selected { 31.0 } else { 24.0 },
        theme::alpha(p.accent, 35),
    );
    painter.circle_stroke(
        c,
        if selected { 31.0 } else { 24.0 },
        Stroke::new(1.2_f32, theme::alpha(p.accent_hi, 120)),
    );
    let arm = if selected { 11.0 } else { 9.0 };
    painter.line_segment(
        [c - Vec2::new(arm, 0.0), c + Vec2::new(arm, 0.0)],
        Stroke::new(2.0_f32, p.accent_hi),
    );
    painter.line_segment(
        [c - Vec2::new(0.0, arm), c + Vec2::new(0.0, arm)],
        Stroke::new(2.0_f32, p.accent_hi),
    );
    let title = painter.layout(
        crate::i18n::tr("Create New Profile"),
        theme::semibold(if selected { 17.0 } else { 12.5 }),
        p.ink,
        (width - 24.0).max(40.0),
    );
    painter.galley(
        Pos2::new(rect.center().x - title.size().x / 2.0, c.y + 46.0),
        title,
        p.ink,
    );
    if selected {
        let body = painter.layout(
            crate::i18n::tr("Start a separate playthrough with its own save slots."),
            FontId::proportional(12.0),
            p.body,
            (width - 48.0).max(40.0),
        );
        painter.galley(
            Pos2::new(rect.center().x - body.size().x / 2.0, c.y + 75.0),
            body,
            p.body,
        );
        painter.text(
            Pos2::new(rect.center().x, rect.bottom() - 24.0),
            Align2::CENTER_CENTER,
            "OPEN CREATION OPTIONS",
            theme::semibold(9.0),
            p.accent_hi,
        );
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect.shrink(1.5),
            CornerRadius::same(theme::RADIUS_M - 2),
            Stroke::new(1.5_f32, p.electric),
            StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn draw_art(
    ui: &egui::Ui,
    painter: &egui::Painter,
    art: Rect,
    p: &crate::theme::Palette,
    item: &CachedProfile,
    portrait: Option<&str>,
    selected: bool,
) {
    let clipped = painter.with_clip_rect(art);
    widgets::gradient_fill(
        &clipped,
        art,
        theme::RADIUS_M as f32 - 1.0,
        theme::alpha(p.accent, if selected { 58 } else { 30 }),
        theme::alpha(p.bg_deep, 20),
    );
    if let Some(key) = portrait {
        if crate::portraits::paint(&clipped, art, p, key) {
            clipped.line_segment(
                [
                    Pos2::new(art.left() + 18.0, art.bottom() - 1.0),
                    Pos2::new(art.right() - 18.0, art.bottom() - 1.0),
                ],
                Stroke::new(1.0_f32, theme::alpha(p.accent_hi, 40)),
            );
            return;
        }
    }
    let c = Pos2::new(art.center().x, art.top() + art.height() * 0.56);
    let scale = if selected { 1.0 } else { 0.82 };
    // A deliberately generic portrait silhouette. It is used when a character
    // asset has not been matched, and never pretends to be a specific unit.
    clipped.circle_filled(
        Pos2::new(c.x, c.y - 24.0 * scale),
        20.0 * scale,
        theme::alpha(p.ink, 26),
    );
    let shoulders = vec![
        Pos2::new(c.x - 46.0 * scale, art.bottom() - 9.0),
        Pos2::new(c.x - 31.0 * scale, c.y + 7.0 * scale),
        Pos2::new(c.x + 31.0 * scale, c.y + 7.0 * scale),
        Pos2::new(c.x + 46.0 * scale, art.bottom() - 9.0),
    ];
    clipped.add(egui::Shape::convex_polygon(
        shoulders,
        theme::alpha(p.ink, 22),
        Stroke::NONE,
    ));
    let initial = item
        .profile
        .name
        .chars()
        .next()
        .unwrap_or('+')
        .to_uppercase()
        .to_string();
    clipped.text(
        Pos2::new(art.right() - 16.0, art.top() + 20.0),
        Align2::RIGHT_TOP,
        initial,
        theme::display(if selected { 44.0 } else { 30.0 }),
        theme::alpha(p.accent_hi, if selected { 60 } else { 36 }),
    );
    clipped.line_segment(
        [
            Pos2::new(art.left() + 18.0, art.bottom() - 1.0),
            Pos2::new(art.right() - 18.0, art.bottom() - 1.0),
        ],
        Stroke::new(1.0_f32, theme::alpha(p.accent_hi, 36)),
    );
    let _ = ui;
}

fn draw_tag(painter: &egui::Painter, at: Pos2, p: &crate::theme::Palette, text: &str, tone: Tone) {
    let font = theme::semibold(9.5);
    let g = painter.layout_no_wrap(text.into(), font, tone.color(p));
    let rect = Rect::from_min_size(at, Vec2::new(g.size().x + 14.0, 21.0));
    painter.rect_filled(
        rect,
        CornerRadius::same(255),
        theme::alpha(tone.color(p), 34),
    );
    painter.galley(
        Pos2::new(rect.left() + 7.0, rect.center().y - g.size().y / 2.0),
        g,
        tone.color(p),
    );
}

fn current_slots(
    app: &mut App,
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    save_dir: &Path,
    message: &mut Option<(String, Tone)>,
    running: bool,
) {
    let account = crate::saves::account_dir(save_dir);
    let slots = crate::saves::slots_with_sizes(save_dir);
    // A per-visit id resets the drawer each time navigation lands on Saves,
    // without storing anything in the config: the default stays collapsed.
    let drawer_id = format!("current-slots-{}", app.page_epoch);
    let summary = if slots.is_empty() {
        "No save yet".to_string()
    } else {
        format!(
            "{} slot{} · {}",
            slots.len(),
            if slots.len() == 1 { "" } else { "s" },
            megabytes(slots.iter().map(|s| s.2).sum())
        )
    };
    widgets::section_drawer(
        ui,
        p,
        &drawer_id,
        "Slots in the current save",
        &summary,
        false,
        |ui| {
            // What the last recovery did, still on the page after the notification
            // has gone: a stamped file fixed here must leave a trace beside the
            // slots it was fixed for.
            if let Some(note) = app.saves_ui.recovered.clone() {
                widgets::status_line(ui, p, Tone::Ok, "Recovered a backup-named save", &note);
                if widgets::button(ui, p, "Dismiss", true).clicked() {
                    app.saves_ui.recovered = None;
                }
                ui.add_space(6.0);
            }
            let account_text = format!("The save the game reads is {}:", account.display());
            ui.add(
                egui::Label::new(
                    crate::i18n::text(account_text.clone())
                        .size(12.5)
                        .color(p.muted),
                )
                .truncate(),
            )
            .on_hover_text(account_text);
            ui.label(
                crate::i18n::text(format!(
                    "{} slot{}, {} in total.",
                    slots.len(),
                    if slots.len() == 1 { "" } else { "s" },
                    megabytes(slots.iter().map(|s| s.2).sum())
                ))
                .size(12.5)
                .color(p.muted),
            );
            if slots.is_empty() {
                ui.label(
                    crate::i18n::text("No save yet. Play the game or import a save below.")
                        .color(p.muted),
                );
            }
            egui::Grid::new("slots").num_columns(4).spacing([18.0, 6.0]).striped(true).show(ui, |ui| {
                for (path, when, size) in &slots {
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    ui.label(crate::i18n::text(&name).font(theme::mono(13.0)).color(p.ink));
                    ui.label(crate::i18n::text(format!("{}, {}", megabytes(*size), ago(*when))).color(p.muted));
                    ui.horizontal(|ui| {
                        let open = app.saves_ui.editor.as_ref().is_some_and(|e| &e.slot.path == path);
                        if widgets::button(ui, p, if open { "Editing" } else { "Edit" }, !open).clicked() {
                            if let Err(e) = open_slot(app, path) {
                                *message = Some((format!("{name}: {e}"), Tone::Bad));
                            }
                        }
                        // A slot copied back out of Backups keeps the stamp, and
                        // the game never opens it: offer the recovery Play does,
                        // here, next to the file that needs it.
                        if let Some(slot_name) = stamped_slot_of(path) {
                            if widgets::button(ui, p, "Recover", !running)
                                .on_hover_text(format!(
                                    "Copies this file to {slot_name}, the name the game opens; the original is left in place"
                                ))
                                .clicked()
                            {
                                *message = Some(recover_stamped(app, path, &name, &slot_name));
                            }
                        }
                    });
                    if widgets::button(ui, p, "Move to backups", !running)
                        .on_hover_text(crate::i18n::tr("The game offers a new game in this slot again; the file is kept in the backups folder"))
                        .clicked()
                    {
                        *message = Some(match crate::saves::archive_slot(save_dir, path, &stamp()) {
                            Ok(to) => {
                                app.saves_ui.editor = None;
                                (format!("Moved {name} to {}", to.display()), Tone::Ok)
                            }
                            Err(e) => (format!("Could not move {name}: {e}"), Tone::Bad),
                        });
                    }
                    ui.end_row();
                }
            });
        },
    );
}

fn create_dialog(
    app: &mut App,
    ctx: &egui::Context,
    save_dir: &Path,
    profiles: &[Profile],
    p: &crate::theme::Palette,
) {
    let Some(mut d) = app.saves_ui.dialog.take() else {
        return;
    };
    let title = app
        .game
        .title_id
        .or_else(|| {
            app.game
                .nacp
                .as_deref()
                .and_then(crate::saves::nacp_save_owner)
        })
        .unwrap_or(crate::saves::FALLBACK_TITLE_ID);
    let mut close = false;
    let submitted = std::cell::Cell::new(None);
    let ready = std::cell::Cell::new(false);
    let submit_mode = std::cell::Cell::new(CreateMode::Empty);
    let mut choose_import = false;
    let shown = widgets::modal(
        ctx,
        p,
        "create-profile",
        "Create profile",
        "An independent copy of the whole save folder.",
        540.0,
        |ui| {
            ui.radio_value(
                &mut d.mode,
                CreateMode::Empty,
                crate::i18n::text("Empty profile"),
            );
            ui.label(crate::i18n::text("Starts with no save. Loading it gives the game a fresh save slot to create on its next play.").size(11.5).color(p.muted));
            ui.add_space(4.0);
            ui.radio_value(
                &mut d.mode,
                CreateMode::Duplicate,
                "Duplicate an existing profile",
            );
            ui.add_space(4.0);
            ui.radio_value(
                &mut d.mode,
                CreateMode::Import,
                "Import a profile backup or a save folder",
            );
            ui.add_space(4.0);
            ui.radio_value(
                &mut d.mode,
                CreateMode::Current,
                "Save the current save as a profile",
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(
                    crate::i18n::text("Profile name")
                        .font(theme::semibold(13.0))
                        .color(p.ink),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut d.name)
                        .hint_text(crate::i18n::tr("Run A, before the choice"))
                        .desired_width(260.0),
                );
            });
            if !d.name.trim().is_empty() {
                if let Err(e) = crate::saves::checked_profile_name(&d.name) {
                    ui.label(crate::i18n::text(e).size(11.5).color(p.bad));
                } else if profiles.iter().any(|profile| profile.name == d.name.trim()) {
                    ui.label(
                        crate::i18n::text("That profile name is already in the carousel.")
                            .size(11.5)
                            .color(p.warn),
                    );
                }
            }
            if d.mode == CreateMode::Duplicate {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::text("Source").color(p.muted));
                    egui::ComboBox::from_id_salt("duplicate-source")
                        .selected_text(
                            d.source
                                .clone()
                                .unwrap_or_else(|| "choose a profile".into()),
                        )
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for profile in profiles {
                                ui.selectable_value(
                                    &mut d.source,
                                    Some(profile.name.clone()),
                                    &profile.name,
                                );
                            }
                        });
                });
            }
            if d.mode == CreateMode::Import {
                ui.horizontal(|ui| {
                    if widgets::button(ui, p, "Choose folder", true).clicked() {
                        choose_import = true;
                    }
                    ui.add(
                        egui::Label::new(
                            crate::i18n::text(
                                d.import_dir
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| "No folder chosen".into()),
                            )
                            .size(12.0)
                            .color(p.muted),
                        )
                        .truncate(),
                    );
                });
                ui.label(
                    crate::i18n::text(
                        "The folder is validated before it is added. Its source is never changed.",
                    )
                    .size(11.0)
                    .color(p.muted),
                );
            }
            if let Some(error) = &d.error {
                ui.add_space(6.0);
                widgets::error_note(ui, p, error);
            }
            let name = crate::saves::checked_profile_name(&d.name);
            let duplicate = name
                .as_ref()
                .ok()
                .is_some_and(|n| profiles.iter().any(|x| x.name == *n));
            let can_create = match d.mode {
                CreateMode::Empty => name.is_ok() && !duplicate,
                CreateMode::Duplicate => {
                    name.is_ok()
                        && !duplicate
                        && d.source
                            .as_ref()
                            .is_some_and(|s| profiles.iter().any(|x| x.name == *s))
                }
                CreateMode::Import => name.is_ok() && !duplicate && d.import_dir.is_some(),
                CreateMode::Current => {
                    name.is_ok()
                        && !duplicate
                        && crate::saves::has_save(&crate::saves::account_dir(save_dir))
                }
            };
            ready.set(can_create);
            submit_mode.set(d.mode);
        },
        |ui| {
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, p, "Create", ready.get()).clicked() {
                    submitted.set(Some(submit_mode.get()));
                }
                if widgets::button(ui, p, "Cancel", true).clicked() {
                    close = true;
                }
            });
        },
    );
    if shown.close {
        close = true;
    }
    if choose_import {
        if let Some(dir) = crate::pickers::FileDialog::new().set_title("Choose a profile backup, an old save folder, or a folder holding the contents of 000").pick_folder() {
            d.import_dir = Some(dir);
            d.error = None;
        }
    }
    if let Some(mode) = submitted.get() {
        let name = match crate::saves::checked_profile_name(&d.name) {
            Ok(n) => n,
            Err(e) => {
                d.error = Some(e);
                app.saves_ui.dialog = Some(d);
                return;
            }
        };
        if profiles.iter().any(|p| p.name == name) {
            d.error = Some(format!("there is already a profile called {name}"));
            app.saves_ui.dialog = Some(d);
            return;
        }
        let result: Result<Profile, String> = match mode {
            CreateMode::Empty => crate::saves::create_empty_profile(save_dir, &name),
            CreateMode::Duplicate => match d
                .source
                .as_ref()
                .and_then(|s| profiles.iter().find(|p| p.name == *s))
            {
                Some(source) => crate::saves::duplicate_profile(save_dir, source, &name),
                None => Err("choose a profile to duplicate".into()),
            },
            CreateMode::Import => match d.import_dir.as_ref() {
                Some(source) => crate::saves::import_profile(save_dir, &name, source, title),
                None => Err("choose a backup folder to import".into()),
            },
            CreateMode::Current => {
                if !crate::saves::has_save(&crate::saves::account_dir(save_dir)) {
                    Err("there is no current save to keep yet".into())
                } else {
                    match crate::saves::store_profile(save_dir, &name, &stamp()) {
                        Ok(_) => crate::saves::profiles(save_dir)
                            .into_iter()
                            .find(|p| p.name == name)
                            .ok_or_else(|| {
                                "the profile was written but could not be listed".into()
                            }),
                        Err(e) => Err(e),
                    }
                }
            }
        };
        match result {
            Ok(profile) => {
                if d.mode == CreateMode::Duplicate {
                    if let Some(names) = d
                        .source
                        .as_ref()
                        .and_then(|source| app.config.slot_names.get(source))
                        .cloned()
                    {
                        app.config.slot_names.insert(profile.name.clone(), names);
                    }
                    if let Some(portrait) = d
                        .source
                        .as_ref()
                        .and_then(|source| app.config.profile_portraits.get(source))
                        .cloned()
                    {
                        app.config
                            .profile_portraits
                            .insert(profile.name.clone(), portrait);
                    }
                }
                app.saves_ui.selected_profile = Some(profile.name.clone());
                app.saves_ui.create_selected = false;
                app.saves_ui.profile_cache = None;
                app.saves_ui.dialog = None;
                app.notify(format!("Created profile {}", profile.name), Tone::Ok);
            }
            Err(e) => {
                d.error = Some(e);
                app.saves_ui.dialog = Some(d);
            }
        }
    } else if close {
        app.saves_ui.dialog = None;
    } else {
        app.saves_ui.dialog = Some(d);
    }
}

fn rename_dialog(
    app: &mut App,
    ctx: &egui::Context,
    save_dir: &Path,
    profiles: &[Profile],
    p: &crate::theme::Palette,
) {
    let Some(mut d) = app.saves_ui.rename.take() else {
        return;
    };
    let mut close = false;
    let mut submit = false;
    let valid = std::cell::Cell::new(false);
    let subtitle = format!("Rename {} without touching its save files.", d.target);
    let shown = widgets::modal(
        ctx,
        p,
        "rename-profile",
        "Rename profile",
        &subtitle,
        460.0,
        |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut d.name)
                    .hint_text(crate::i18n::tr("New name"))
                    .desired_width(360.0),
            );
            if let Some(e) = &d.error {
                ui.add_space(6.0);
                widgets::error_note(ui, p, e);
            }
            valid.set(!d.name.trim().is_empty() && d.name.trim() != d.target);
        },
        |ui| {
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, p, "Rename", valid.get()).clicked() {
                    submit = true;
                }
                if widgets::button(ui, p, "Cancel", true).clicked() {
                    close = true;
                }
            });
        },
    );
    if shown.close {
        close = true;
    }
    if submit {
        let name = match crate::saves::checked_profile_name(&d.name) {
            Ok(n) => n,
            Err(e) => {
                d.error = Some(e);
                app.saves_ui.rename = Some(d);
                return;
            }
        };
        if profiles
            .iter()
            .any(|p| p.name != d.target && p.name == name)
        {
            d.error = Some(format!("there is already a profile called {name}"));
            app.saves_ui.rename = Some(d);
            return;
        }
        let Some(old) = profiles.iter().find(|p| p.name == d.target) else {
            app.saves_ui.rename = None;
            return;
        };
        match crate::saves::rename_profile(save_dir, old, &name) {
            Ok(new) => {
                if let Some(names) = app.config.slot_names.remove(old.name.as_str()) {
                    app.config.slot_names.insert(new.name.clone(), names);
                }
                if let Some(portrait) = app.config.profile_portraits.remove(old.name.as_str()) {
                    app.config
                        .profile_portraits
                        .insert(new.name.clone(), portrait);
                }
                if app.saves_ui.active_profile.as_deref() == Some(old.name.as_str()) {
                    app.saves_ui.active_profile = Some(new.name.clone());
                }
                if app.saves_ui.selected_profile.as_deref() == Some(old.name.as_str()) {
                    app.saves_ui.selected_profile = Some(new.name.clone());
                }
                app.saves_ui.profile_cache = None;
                app.saves_ui.rename = None;
                app.notify(format!("Renamed {} to {}", old.name, new.name), Tone::Ok);
            }
            Err(e) => {
                d.error = Some(e);
                app.saves_ui.rename = Some(d);
            }
        }
    } else if close {
        app.saves_ui.rename = None;
    } else {
        app.saves_ui.rename = Some(d);
    }
}

fn delete_dialog(app: &mut App, ctx: &egui::Context, save_dir: &Path, p: &crate::theme::Palette) {
    let Some(target) = app.saves_ui.delete.clone() else {
        return;
    };
    let mut close = false;
    let mut submit = false;
    let shown = widgets::modal(
        ctx,
        p,
        "delete-profile",
        "Move profile to Backups?",
        &format!("Remove {target} from the carousel."),
        480.0,
        |ui| {
            ui.label(crate::i18n::text("The profile folder is moved to Backups, not deleted. The current save is not changed, so this cannot remove the save the game is reading.").size(12.0).color(p.body));
        },
        |ui| {
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, p, "Move to Backups", true).clicked() {
                    submit = true;
                }
                if widgets::button(ui, p, "Cancel", true).clicked() {
                    close = true;
                }
            });
        },
    );
    if shown.close {
        close = true;
    }
    if submit {
        let Some(profile) = crate::saves::profiles(save_dir)
            .into_iter()
            .find(|p| p.name == target)
        else {
            app.saves_ui.delete = None;
            return;
        };
        match crate::saves::remove_profile(save_dir, &profile, &stamp()) {
            Ok(to) => {
                app.config.slot_names.remove(target.as_str());
                app.config.profile_portraits.remove(target.as_str());
                if app.saves_ui.active_profile.as_deref() == Some(target.as_str()) {
                    app.saves_ui.active_profile = None;
                }
                app.saves_ui.selected_profile = None;
                app.saves_ui.profile_cache = None;
                app.saves_ui.delete = None;
                app.notify(
                    format!("Moved profile {target} to {}", to.display()),
                    Tone::Ok,
                );
            }
            Err(e) => {
                app.saves_ui.delete = None;
                app.notify(format!("Could not remove the profile: {e}"), Tone::Bad);
            }
        }
    } else if close {
        app.saves_ui.delete = None;
    }
}

/// The small picker opened by the pencil on a profile card. It edits the same
/// `profile_portraits` entry the Manage Saves dialog does, so the two controls
/// stay in step.
fn portrait_dialog(app: &mut App, ctx: &egui::Context, save_dir: &Path, p: &crate::theme::Palette) {
    let Some(name) = app.saves_ui.portrait.clone() else {
        return;
    };
    if !crate::saves::profiles(save_dir)
        .iter()
        .any(|profile| profile.name == name)
    {
        app.saves_ui.portrait = None;
        return;
    }
    let explicit = app.config.profile_portraits.get(&name).cloned();
    let mut choice: Option<Option<String>> = None;
    let shown = widgets::modal(
        ctx,
        p,
        "profile-portrait",
        "Profile portrait",
        &name,
        520.0,
        |ui| {
            ui.label(
                crate::i18n::text(
                    "Automatic uses the route lord stored in the newest readable save, so a Theodora run shows Theodora even when another protagonist appears first in the roster.",
                )
                .size(12.0)
                .color(p.body),
            );
            ui.add_space(8.0);
            choice = crate::portraits::picker(ui, p, explicit.as_deref());
        },
        |_| {},
    );
    if shown.close {
        app.saves_ui.portrait = None;
        return;
    }
    if let Some(choice) = choice {
        match choice {
            Some(key) => {
                app.config.profile_portraits.insert(name.clone(), key);
                app.notify(format!("Portrait for {name} set"), Tone::Ok);
            }
            None => {
                app.config.profile_portraits.remove(&name);
                app.notify(
                    format!("Portrait for {name} follows the save again"),
                    Tone::Ok,
                );
            }
        }
        app.saves_ui.portrait = None;
    }
}

fn manage_dialog(
    app: &mut App,
    ctx: &egui::Context,
    save_dir: &Path,
    ids: &Ids,
    p: &crate::theme::Palette,
    running: bool,
    message: &mut Option<(String, Tone)>,
) {
    let Some(mut m) = app.saves_ui.manage.take() else {
        return;
    };
    let Some(profile) = crate::saves::profiles(save_dir)
        .into_iter()
        .find(|p| p.name == m.profile)
    else {
        app.notify("That profile is no longer there", Tone::Warn);
        return;
    };
    let title_now = app
        .game
        .title_id
        .or_else(|| {
            app.game
                .nacp
                .as_deref()
                .and_then(crate::saves::nacp_save_owner)
        })
        .unwrap_or(crate::saves::FALLBACK_TITLE_ID);
    let active_now = app.saves_ui.active_profile.clone();
    if m.slots.is_none() {
        m.slots = Some(crate::saves::profile_slots(&profile, ids));
    }
    let slots = m.slots.clone().unwrap_or_default();
    let newest = slots
        .iter()
        .find(|slot| slot.valid)
        .or_else(|| slots.first());
    let meta = saves::ProfileMeta {
        gold: newest.and_then(|slot| slot.gold),
        renown: newest.and_then(|slot| slot.renown),
        units: newest.map_or(0, |slot| slot.units),
        leader: newest.and_then(|slot| slot.leader.clone()),
        valid_slots: slots.iter().filter(|slot| slot.valid).count(),
        slots: slots.clone(),
    };
    let mut close = false;
    let mut open_editor: Option<PathBuf> = None;
    let mut backup_slot: Option<PathBuf> = None;
    let mut restore_slot: Option<PathBuf> = None;
    let mut export_slot: Option<PathBuf> = None;
    let mut archive_slot: Option<PathBuf> = None;
    let mut recover_slot: Option<PathBuf> = None;
    let mut dismissed = false;
    let explicit_portrait = app.config.profile_portraits.get(&profile.name).cloned();
    let mut portrait_choice: Option<Option<String>> = None;
    let subtitle = format!(
        "{} · {} files · portrait follows the newest save unless you choose one.",
        profile.path.display(),
        profile.files
    );
    let shown = widgets::modal(
        ctx,
        p,
        "manage-saves",
        &profile.name,
        &subtitle,
        780.0,
        |ui| {
            ui.horizontal(|ui| {
                if app.saves_ui.active_profile.as_deref() == Some(profile.name.as_str()) {
                    widgets::pill(ui, p, "Currently loaded", Tone::Ok);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(ui, p, "Open folder", true).clicked() {
                        let _ = std::fs::create_dir_all(&profile.path);
                        let _ = crate::platform::open_folder(&profile.path);
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(
                crate::i18n::text("Carousel portrait")
                    .font(theme::semibold(11.0))
                    .color(p.muted),
            );
            portrait_choice = crate::portraits::picker(ui, p, explicit_portrait.as_deref());
            ui.add_space(4.0);
            let (summary, tone) = slot_summary(&meta, saves::is_empty_profile(&profile));
            widgets::status_line(
                ui,
                p,
                tone,
                &summary,
                "Actual files in this profile. Unknown files are kept, never tidied away.",
            );
            if let Some((text, tone)) = &m.notice {
                ui.add_space(4.0);
                ui.label(crate::i18n::text(text).size(12.0).color(tone.color(p)));
            }
            ui.separator();
            if slots.is_empty() {
                ui.add_space(12.0);
                widgets::empty_note(
                    ui,
                    p,
                    "This profile has no save files yet",
                    "Load it as a fresh playthrough, then create a save in the game.",
                );
                ui.add_space(6.0);
                if widgets::primary_button(
                    ui,
                    p,
                    "Load as a fresh playthrough",
                    !running && saves::is_empty_profile(&profile),
                )
                .clicked()
                {
                    *message = Some(load_profile(
                        app,
                        save_dir,
                        &profile,
                        title_now,
                        active_now.as_deref(),
                        running,
                    ));
                    close = true;
                }
            } else {
                for slot in &slots {
                    let display = m
                        .names
                        .get(&slot.relative)
                        .cloned()
                        .unwrap_or_else(|| slot.relative.clone());
                    // The read-only summary: what the slot itself says, with a gap wherever a field could not be read.
                    let s = &slot.summary;
                    let mut parts: Vec<String> = Vec::new();
                    if let Some(g) = slot.gold {
                        parts.push(format!("Gold {}", count(g as usize)))
                    }
                    if let Some(r) = slot.renown {
                        parts.push(format!("Renown {}", count(r as usize)))
                    }
                    if slot.units > 0 {
                        parts.push(format!("{} units", slot.units))
                    }
                    if let Some(st) = s.story {
                        parts.push(st.file_name().unwrap_or_else(|| {
                            format!("route {} part {} chapter {}", st.route, st.part, st.chapter)
                        }));
                        parts.push(st.date());
                    }
                    if let Some(n) = s.flags {
                        parts.push(format!("{} flags", count(n)))
                    }
                    let meta = parts.join("  ");
                    ui.horizontal_wrapped(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    crate::i18n::text(fit(&display, 48))
                                        .font(theme::semibold(13.0))
                                        .color(p.ink),
                                )
                                .on_hover_text(
                                    if display == slot.relative {
                                        slot.relative.clone()
                                    } else {
                                        format!("File: {}", slot.relative)
                                    },
                                );
                                widgets::pill(ui, p, slot.kind.label(), Tone::Neutral);
                                if slot.valid {
                                    widgets::pill(ui, p, "Readable", Tone::Ok);
                                } else {
                                    widgets::pill(ui, p, "Unreadable", Tone::Bad);
                                }
                            });
                            ui.label(
                                crate::i18n::text(format!(
                                    "{} · {} · {}",
                                    megabytes(slot.size),
                                    ago(slot.modified),
                                    meta.trim_end()
                                ))
                                .size(11.5)
                                .color(p.muted),
                            );
                            if !slot.problems.is_empty() {
                                ui.label(
                                    crate::i18n::text(slot.problems.join("; "))
                                        .size(11.0)
                                        .color(p.warn),
                                );
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(slot_name) = stamped_slot_of(&slot.path) {
                                if widgets::button(ui, p, "Recover", !running)
                                    .on_hover_text(format!(
                                        "Copies this file to {slot_name}, the name the game opens; the original is left in place"
                                    ))
                                    .clicked()
                                {
                                    recover_slot = Some(slot.path.clone());
                                }
                            }
                            if widgets::button(ui, p, "Remove", true).clicked() {
                                m.pending_delete = Some(slot.path.clone());
                            }
                            if widgets::button(ui, p, "Rename", true).clicked() {
                                m.renaming = Some(slot.relative.clone());
                                m.rename_text = m
                                    .names
                                    .get(&slot.relative)
                                    .cloned()
                                    .unwrap_or_else(|| slot.relative.clone());
                            }
                            if widgets::button(ui, p, "Export", true).clicked() {
                                export_slot = Some(slot.path.clone());
                            }
                            if !saves::slot_backups(&slot.path).is_empty()
                                && widgets::button(ui, p, "Restore", true).clicked()
                            {
                                restore_slot = Some(slot.path.clone());
                            }
                            if widgets::button(ui, p, "Backup", true).clicked() {
                                backup_slot = Some(slot.path.clone());
                            }
                            if widgets::button(ui, p, "Inspect", slot.valid).clicked() {
                                open_editor = Some(slot.path.clone());
                            }
                        });
                    });
                    if m.renaming.as_deref() == Some(slot.relative.as_str()) {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(crate::i18n::text("Display name").size(12.0).color(p.muted));
                            ui.add(
                                egui::TextEdit::singleline(&mut m.rename_text).desired_width(260.0),
                            );
                            if widgets::primary_button(ui, p, "Save name", true).clicked() {
                                let label =
                                    m.rename_text.trim().chars().take(48).collect::<String>();
                                if label.is_empty() {
                                    m.names.remove(&slot.relative);
                                } else {
                                    m.names.insert(slot.relative.clone(), label);
                                }
                                app.config
                                    .slot_names
                                    .insert(profile.name.clone(), m.names.clone());
                                m.renaming = None;
                            }
                            if widgets::button(ui, p, "Cancel", true).clicked() {
                                m.renaming = None;
                            }
                        });
                        ui.label(crate::i18n::text("This label is not written into the game save; the file keeps its name.").size(11.0).color(p.muted));
                    }
                    if m.pending_delete.as_ref() == Some(&slot.path) {
                        ui.horizontal_wrapped(|ui| {
                                ui.label(crate::i18n::text("Move this slot to Backups? The game will offer a new save there.").size(12.0).color(p.warn));
                                if widgets::primary_button(ui, p, "Confirm remove", true).clicked() {
                                    archive_slot = Some(slot.path.clone());
                                }
                                if widgets::button(ui, p, "Cancel", true).clicked() {
                                    m.pending_delete = None;
                                }
                            });
                    }
                    ui.separator();
                }
            }
        },
        |_| {},
    );
    if shown.close {
        close = true;
    }
    if let Some(choice) = portrait_choice {
        match choice {
            Some(key) => {
                app.config
                    .profile_portraits
                    .insert(profile.name.clone(), key);
            }
            None => {
                app.config.profile_portraits.remove(&profile.name);
            }
        }
    }
    if let Some(path) = open_editor {
        match open_slot(app, &path) {
            Ok(()) => {
                app.saves_ui.scroll_to_editor = true;
                app.saves_ui.manage = None;
                dismissed = true;
                app.notify("Opened the slot in the editor", Tone::Accent);
            }
            Err(e) => m.notice = Some((e, Tone::Bad)),
        }
    }
    if let Some(path) = backup_slot {
        match saves::backup_slot(save_dir, &profile, &path, &stamp()) {
            Ok(to) => m.notice = Some((format!("Backed up to {}", to.display()), Tone::Ok)),
            Err(e) => m.notice = Some((e, Tone::Bad)),
        }
    }
    if let Some(path) = restore_slot {
        match saves::restore_slot_backup(&path) {
            Ok((from, kept)) => {
                m.slots = None;
                let name = |p: &Path| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.display().to_string())
                };
                m.notice = Some((
                    format!(
                        "Restored {}; the copy it replaced is {}",
                        name(&from),
                        name(&kept)
                    ),
                    Tone::Ok,
                ));
            }
            Err(e) => m.notice = Some((e, Tone::Bad)),
        }
    }
    if let Some(path) = export_slot {
        if let Some(dest) = crate::pickers::FileDialog::new()
            .set_title("Export save slot")
            .set_file_name(path.file_name().unwrap_or_default().to_string_lossy())
            .save_file()
        {
            match std::fs::copy(&path, &dest) {
                Ok(_) => m.notice = Some((format!("Exported to {}", dest.display()), Tone::Ok)),
                Err(e) => m.notice = Some((format!("Could not export the slot: {e}"), Tone::Bad)),
            }
        }
    }
    if let Some(path) = archive_slot {
        match saves::archive_slot(save_dir, &path, &stamp()) {
            Ok(to) => {
                m.pending_delete = None;
                m.slots = None;
                app.saves_ui.profile_cache = None;
                m.notice = Some((format!("Moved slot to {}", to.display()), Tone::Ok));
            }
            Err(e) => m.notice = Some((e, Tone::Bad)),
        }
    }
    if let Some(path) = recover_slot {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let slot_name = stamped_slot_of(&path).unwrap_or_default();
        let (text, tone) = recover_stamped(app, &path, &name, &slot_name);
        m.slots = None;
        m.notice = Some((text, tone));
    }
    let dismissed = close || dismissed;
    app.config
        .slot_names
        .insert(profile.name.clone(), m.names.clone());
    if !dismissed {
        app.saves_ui.manage = Some(m);
    }
}

fn editor(
    app: &mut App,
    ui: &mut egui::Ui,
    p: &crate::theme::Palette,
    running: bool,
) -> Option<(String, Tone)> {
    let ids = app.saves_ui.ids.clone().unwrap_or_default();
    // `--open-unit N`: a screenshot run shows unit N's panel open. Read before
    // the editor is borrowed mutably below.
    let open_unit = app.open_unit();
    if app.saves_ui.editor.is_some() && app.saves_ui.scroll_to_editor {
        app.saves_ui.scroll_to_editor = false;
        ui.scroll_to_cursor(Some(egui::Align::TOP));
    }
    let ed = app.saves_ui.editor.as_mut()?;
    let mut message = None;
    let mut close = false;
    let mut saved = false;
    let mut reopen = None;
    let mut restore_now = false;
    let mut requests: Vec<Field> = Vec::new();
    let mut want_undo = false;
    let mut want_redo = false;
    let mut clear_history = false;
    // Save tools: language switch, JSON report and comparison are handled after
    // the body so they do not hold a second borrow of the app.
    let mut chosen_language: Option<crate::i18n::Language> = None;
    let mut export_report = false;
    let mut compare_pick = false;
    // Set inside the panel when Apply wrote the previewed plan; the plan is
    // already consumed then, so the stale-plan check below must not count it.
    let mut applied_bulk = false;
    // The state this frame started with: the widgets edit `ed` in place, and the
    // difference to this snapshot becomes one undo step.
    let mut before = ed.edits();
    let named = !ids.people.is_empty();
    let ids_loading = app.saves_ui.ids_loading;
    let app_lang = app.config.ui_language;
    let name_limit = ed.slot.character_name_limit();
    let path = ed.slot.path.clone();
    let convoy_rows: Vec<Option<u32>> = ed
        .convoy
        .as_ref()
        .map(|c| {
            (0..c.slots.len())
                .map(|i| c.item_id(&ed.slot.payload, i))
                .collect()
        })
        .unwrap_or_default();
    let dirty_at_start = ed.dirty();
    let title = format!(
        "Editing {}{}",
        ed.slot
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy(),
        if dirty_at_start {
            crate::i18n::tr(" — unsaved changes")
        } else {
            String::new()
        }
    );
    widgets::section(ui, p, &title, |ui| {
        let problems = ed.slot.verify();
        if !problems.is_empty() {
            widgets::status_line(ui, p, Tone::Warn, "Checksums", &problems.join(", "));
        }
        // Save tools: the language of the game's names, a JSON report of the
        // saved slot, and a comparison with another save. None of them writes
        // the slot on disk.
        ui.horizontal_wrapped(|ui| {
            ui.label(crate::i18n::text("Game names language").color(p.muted));
            let current = app_lang;
            egui::ComboBox::from_id_salt("editor-game-language")
                .selected_text(current.native_label())
                .width(150.0)
                .show_ui(ui, |ui| {
                    for language in crate::i18n::Language::ALL {
                        if ui
                            .selectable_label(current == language, language.native_label())
                            .clicked()
                        {
                            chosen_language = Some(language);
                        }
                    }
                });
            if current != crate::i18n::Language::English
                && crate::savefile::gamedata::text_language_code(current.code()) == "en"
            {
                ui.label(
                    crate::i18n::text("The game has no message files for this language; game names stay in English.")
                        .size(12.0)
                        .color(p.muted),
                );
            }
            if widgets::button(ui, p, "Export JSON report", !running).clicked() {
                export_report = true;
            }
            if widgets::button(ui, p, "Compare with another save…", !running).clicked() {
                compare_pick = true;
            }
        });
        ui.label(
            crate::i18n::text("A JSON report is not a game save; exporting it changes nothing. A comparison only lists differences in recognized fields.")
                .size(12.0)
                .color(p.muted),
        );
        if let Some(result) = ed.compare_result.as_ref() {
            egui::CollapsingHeader::new(crate::i18n::text("Comparison result"))
                .id_salt("compare-result")
                .default_open(true)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .id_salt("compare-scroll")
                        .show(ui, |ui| {
                            ui.label(crate::i18n::text(result).size(12.5).color(p.ink));
                        });
                });
        }
        ui.add_space(6.0);
        if dirty_at_start {
            widgets::status_line(
                ui,
                p,
                Tone::Warn,
                "Unsaved changes",
                "The slot file is not touched until you press Save changes. Undo, redo and each field's Revert work on this session only.",
            );
            let pending = pending_changes(&ed.history.saved, &ed.edits());
            if !pending.is_empty() {
                let heading = crate::i18n::tr("Pending changes ({})").replacen(
                    "{}",
                    &pending.len().to_string(),
                    1,
                );
                egui::CollapsingHeader::new(crate::i18n::text(heading))
                    .id_salt("pending-changes")
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.label(
                            crate::i18n::text("Review before saving. Nothing on disk changes until Save changes runs the full validation.")
                                .size(12.0)
                                .color(p.muted),
                        );
                        for line in pending.iter().take(200) {
                            ui.label(crate::i18n::text(format!("• {line}")).size(12.5).color(p.ink));
                        }
                        if pending.len() > 200 {
                            let more = crate::i18n::tr("... and {} more changes")
                                .replacen("{}", &(pending.len() - 200).to_string(), 1);
                            ui.label(crate::i18n::text(more).size(12.0).color(p.muted));
                        }
                    });
            }
        }
        if let Some(pl) = ed.player.as_mut() {
            ui.horizontal(|ui| {
                ui.label(
                    crate::i18n::text("Gold")
                        .font(theme::semibold(14.0))
                        .color(p.ink),
                );
                ui.add(egui::DragValue::new(&mut pl.gold).range(0..=9_999_999));
                let gold_changed = ed.history.saved.player.map(|s| s.gold) != Some(pl.gold);
                revert_button(
                    ui,
                    gold_changed,
                    Field::Gold,
                    &crate::i18n::tr("Gold"),
                    &mut requests,
                );
                ui.add_space(18.0);
                ui.label(
                    crate::i18n::text("Renown")
                        .font(theme::semibold(14.0))
                        .color(p.ink),
                );
                ui.add(egui::DragValue::new(&mut pl.renown).range(0..=999_999));
                let renown_changed = ed.history.saved.player.map(|s| s.renown) != Some(pl.renown);
                revert_button(
                    ui,
                    renown_changed,
                    Field::Renown,
                    &crate::i18n::tr("Renown"),
                    &mut requests,
                );
                ui.add_space(18.0);
                ui.label(
                    crate::i18n::text("Karma Shards")
                        .font(theme::semibold(14.0))
                        .color(p.ink),
                );
                ui.add(egui::DragValue::new(&mut pl.karma).range(0..=9_999_999));
                let karma_changed = ed.history.saved.player.map(|s| s.karma) != Some(pl.karma);
                revert_button(
                    ui,
                    karma_changed,
                    Field::Karma,
                    &crate::i18n::tr("Karma Shards"),
                    &mut requests,
                );
            });
            ui.add_space(6.0);
        } else {
            ui.label(
                crate::i18n::text("This slot has no player data (gold, renown).").color(p.muted),
            );
        }
        if let Some(name) = ed.name.as_mut() {
            ui.horizontal(|ui| {
                ui.label(
                    crate::i18n::text("Main character name")
                        .font(theme::semibold(14.0))
                        .color(p.ink),
                );
                ui.add(
                    egui::TextEdit::singleline(name)
                        .char_limit(name_limit.unwrap_or(0))
                        .desired_width(220.0),
                );
                let saved_name = ed.history.saved.name.clone().unwrap_or_default();
                revert_button(
                    ui,
                    *name != saved_name,
                    Field::Name,
                    &crate::i18n::tr("Main character name"),
                    &mut requests,
                );
            });
            ui.label(
                crate::i18n::text(format!(
                    "The game stores this name in the save. It is limited to {} bytes; the original value is kept until Save changes.",
                    name_limit.unwrap_or(0)
                ))
                .size(12.0)
                .color(p.muted),
            );
            ui.add_space(6.0);
        } else {
            ui.label(crate::i18n::text("This slot has no editable character name.").color(p.muted));
        }
        if let Some(st) = ed.story.as_mut() {
            ui.add_space(8.0);
            let saved_story = ed.history.saved.story;
            let route = match crate::savefile::story_route_name(st.route) {
                Some(name) => format!("route {name} (id {}), part {}", st.route, st.part),
                None => format!("route {} part {}", st.route, st.part),
            };
            let title = match st.file_name() {
                Some(name) => format!("Story: {name}"),
                None => format!("Story: {route}"),
            };
            ui.label(
                crate::i18n::text(title)
                    .font(theme::semibold(14.0))
                    .color(p.ink),
            );
            ui.label(
                crate::i18n::text(format!(
                    "The game names its chapter saves after these numbers ({route}), and its own slot card showed the same chapter. The route and the part are shown, not written."
                ))
                .size(12.0)
                .color(p.muted),
            );
            ui.horizontal(|ui| {
                ui.label(
                    crate::i18n::text("Chapter")
                        .font(theme::semibold(14.0))
                        .color(p.ink),
                );
                ui.add(egui::DragValue::new(&mut st.chapter).range(1..=99));
                revert_button(
                    ui,
                    saved_story.map(|s| s.chapter) != Some(st.chapter),
                    Field::StoryChapter,
                    &crate::i18n::tr("Chapter"),
                    &mut requests,
                );
                ui.add_space(18.0);
                ui.label(
                    crate::i18n::text("In-game date")
                        .font(theme::semibold(14.0))
                        .color(p.ink),
                );
                ui.add(egui::DragValue::new(&mut st.day).range(1..=31).speed(0.2));
                revert_button(
                    ui,
                    saved_story.map(|s| s.day) != Some(st.day),
                    Field::StoryDay,
                    &crate::i18n::tr("In-game day"),
                    &mut requests,
                );
                ui.add(egui::DragValue::new(&mut st.month).range(1..=12).speed(0.2));
                revert_button(
                    ui,
                    saved_story.map(|s| s.month) != Some(st.month),
                    Field::StoryMonth,
                    &crate::i18n::tr("In-game month"),
                    &mut requests,
                );
                ui.add(
                    egui::DragValue::new(&mut st.year)
                        .range(1000..=3000)
                        .speed(1.0),
                );
                revert_button(
                    ui,
                    saved_story.map(|s| s.year) != Some(st.year),
                    Field::StoryYear,
                    &crate::i18n::tr("In-game year"),
                    &mut requests,
                );
                ui.label(crate::i18n::text(format!("= {}", st.date())).color(p.muted));
            });
            ui.label(
                crate::i18n::text(
                    "Day, month and year. The date is stored twice, in the header and in the day schedule; both copies are written or neither is. Changing the chapter or the date moves neither the party, the convoy nor the flags, so the game may refuse a chapter that its own state does not match.",
                )
                .size(12.0)
                .color(p.muted),
            );
        }
        if ids_loading {
            ui.label(crate::i18n::text("Reading the game's message files; the English unit, class and item names appear as soon as that finishes.").color(p.muted));
        } else if !named {
            ui.label(crate::i18n::text("Units are found by the ids in your game data; choose your game on Game Setup to list them.").color(p.muted));
        } else if !ids.texts_loaded {
            ui.label(crate::i18n::text("The game's message files were not found, so names are the raw ids. Point Game Setup at the RomFS folder to read the translated names.").color(p.warn));
        } else if ed.units.is_empty() {
            ui.label(crate::i18n::text("No units were found in this slot.").color(p.muted));
        } else {
            ui.label(
                crate::i18n::text("Stats are what each unit has gained from level-ups; the game adds class and personal bases on top. HP is current HP.")
                    .size(12.5)
                    .color(p.muted),
            );
            ui.label(
                crate::i18n::text("Changes here modify the saved file, not a running battle: max HP is the save's maximum HP, not current HP. Load the save again for them to take effect.")
                    .size(12.0)
                    .color(p.muted),
            );
            ui.horizontal(|ui| {
                ui.label(crate::i18n::text("Filter").color(p.muted));
                ui.add(
                    egui::TextEdit::singleline(&mut ed.unit_filter)
                        .desired_width(220.0)
                        .hint_text(crate::i18n::text("unit name, class or class id")),
                );
            });
            let shown_units = unit_filter_indices(&ed.units, &ids, &ed.unit_filter);
            let count_text = crate::i18n::tr("{} of {} units shown")
                .replacen("{}", &shown_units.len().to_string(), 1)
                .replacen("{}", &ed.units.len().to_string(), 1);
            ui.label(crate::i18n::text(count_text).size(12.0).color(p.muted));
            if shown_units.is_empty() {
                ui.label(crate::i18n::text("No units match this filter.").color(p.muted));
            } else {
                egui::ScrollArea::horizontal()
                    .id_salt("units")
                    .show(ui, |ui| {
                        egui::Grid::new("units")
                            .num_columns(14)
                            .spacing([10.0, 6.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for h in ["Unit", "Class", "Lv", "Exp", "Max HP"]
                                    .iter()
                                    .chain(STAT_NAMES.iter())
                                {
                                    ui.label(
                                        crate::i18n::text(*h)
                                            .font(theme::semibold(12.0))
                                            .color(p.muted),
                                    );
                                }
                                ui.end_row();
                                for n in shown_units.iter().copied() {
                                    let u = &mut ed.units[n];
                                    ui.label(crate::i18n::text(&u.name).color(p.ink))
                                        .on_hover_text(format!("record at {:#x}", u.at));
                                    let before = u.class;
                                    class_picker(ui, ("class", n), &mut u.class, &ids.classes);
                                    if u.class != before {
                                        u.class_name =
                                            ids.classes.get(&u.class).cloned().unwrap_or_else(
                                                || format!("class {:08x}", u.class),
                                            );
                                    }
                                    let orig = ed.history.saved.units.get(n);
                                    let lv =
                                        ui.add(egui::DragValue::new(&mut u.level).range(1..=99));
                                    cell_revert(
                                        &lv,
                                        orig.is_some_and(|s| s.level != u.level),
                                        Field::UnitLevel(n),
                                        &format!("{}: {}", u.name, crate::i18n::tr("level")),
                                        &mut requests,
                                    );
                                    let xp = ui.add(egui::DragValue::new(&mut u.exp).range(0..=99));
                                    cell_revert(
                                        &xp,
                                        orig.is_some_and(|s| s.exp != u.exp),
                                        Field::UnitExp(n),
                                        &format!("{}: {}", u.name, crate::i18n::tr("experience")),
                                        &mut requests,
                                    );
                                    let hp = ui.add(
                                        egui::DragValue::new(&mut u.max_hp)
                                            .range(5..=if u.hp_width == 1 { 255 } else { 999 }),
                                    );
                                    cell_revert(
                                        &hp,
                                        orig.is_some_and(|s| s.max_hp != u.max_hp),
                                        Field::UnitMaxHp(n),
                                        &format!("{}: {}", u.name, crate::i18n::tr("max HP")),
                                        &mut requests,
                                    );
                                    for (k, v) in u.stats.iter_mut().enumerate() {
                                        let cell = ui.add(egui::DragValue::new(v).range(0..=255));
                                        cell_revert(
                                            &cell,
                                            orig.is_some_and(|s| {
                                                s.stats.get(k).copied() != Some(*v)
                                            }),
                                            Field::UnitStat(n, k),
                                            &format!(
                                                "{}: {}",
                                                u.name,
                                                STAT_NAMES.get(k).copied().unwrap_or("stat")
                                            ),
                                            &mut requests,
                                        );
                                    }
                                    ui.end_row();
                                }
                            });
                    });
            }
            ui.add_space(8.0);
            egui::CollapsingHeader::new(crate::i18n::text("Bulk edit selected units"))
                .id_salt("bulk-edit")
                .show(ui, |ui| {
                    ui.label(
                        crate::i18n::text("Tick the units to change, pick one field and one value, then press Preview changes. Nothing changes until you press Apply to selected units; the preview lists every change first and every applied change joins the undo history.")
                            .size(12.0)
                            .color(p.muted),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if widgets::button(ui, p, "Select all shown", true).clicked() {
                            for n in &shown_units {
                                ed.bulk_selected.insert(*n);
                            }
                            ed.bulk_plan = None;
                        }
                        if widgets::button(ui, p, "Clear selection", true).clicked() {
                            ed.bulk_selected.clear();
                            ed.bulk_plan = None;
                        }
                        let count = crate::i18n::tr("{} selected")
                            .replacen("{}", &ed.bulk_selected.len().to_string(), 1);
                        ui.label(crate::i18n::text(count).size(12.0).color(p.muted));
                    });
                    egui::ScrollArea::vertical()
                        .max_height(150.0)
                        .id_salt("bulk-list")
                        .show(ui, |ui| {
                            egui::Grid::new("bulk-units").num_columns(3).spacing([10.0, 3.0]).show(ui, |ui| {
                                for n in 0..ed.units.len() {
                                    let mut ticked = ed.bulk_selected.contains(&n);
                                    if ui.checkbox(&mut ticked, "").changed() {
                                        if ticked {
                                            ed.bulk_selected.insert(n);
                                        } else {
                                            ed.bulk_selected.remove(&n);
                                        }
                                        ed.bulk_plan = None;
                                    }
                                    let u = &ed.units[n];
                                    ui.label(crate::i18n::text(&u.name).color(p.ink));
                                    let lv = crate::i18n::tr("Lv {} · {}")
                                        .replacen("{}", &u.level.to_string(), 1)
                                        .replacen("{}", &u.class_name, 1);
                                    ui.label(crate::i18n::text(lv).size(12.0).color(p.muted));
                                    ui.end_row();
                                }
                            });
                        });
                    let labels = ["Level", "Experience", "Max HP", "HP", "Str", "Mag", "Dex", "Spd", "Lck", "Def", "Res", "Cha", "Class"];
                    ui.horizontal_wrapped(|ui| {
                        ui.label(crate::i18n::text("Bulk field").color(p.muted));
                        let current = labels.get(ed.bulk_field).copied().unwrap_or("Level");
                        egui::ComboBox::from_id_salt("bulk-field")
                            .selected_text(crate::i18n::tr(current))
                            .width(130.0)
                            .show_ui(ui, |ui| {
                                for (i, label) in labels.iter().enumerate() {
                                    if ui.selectable_label(ed.bulk_field == i, crate::i18n::tr(label)).clicked() && ed.bulk_field != i {
                                        ed.bulk_field = i;
                                        ed.bulk_plan = None;
                                    }
                                }
                            });
                        if ed.bulk_field == BULK_CLASS {
                            if !ids.classes.is_empty() && !ids.classes.contains_key(&ed.bulk_class) {
                                ed.bulk_class = ids.classes.keys().copied().min().unwrap_or(0);
                            }
                            if class_picker(ui, "bulk-class", &mut ed.bulk_class, &ids.classes) {
                                ed.bulk_plan = None;
                            }
                        } else {
                            ui.label(crate::i18n::text("Value").color(p.muted));
                            if ui
                                .add(egui::DragValue::new(&mut ed.bulk_value).range(0..=9999))
                                .changed()
                            {
                                ed.bulk_plan = None;
                            }
                        }
                    });
                    let mut preview_now = false;
                    let mut apply_now = false;
                    ui.horizontal_wrapped(|ui| {
                        if widgets::button(ui, p, "Preview changes", true).clicked() {
                            preview_now = true;
                        }
                        if widgets::button(ui, p, "Apply to selected units", ed.bulk_plan.is_some()).clicked() {
                            apply_now = true;
                        }
                    });
                    if preview_now {
                        let field = bulk_field_at(ed.bulk_field);
                        let label = crate::i18n::tr(labels.get(ed.bulk_field).copied().unwrap_or("Level"));
                        match bulk_plan(&ed.units, &ed.bulk_selected, field, ed.bulk_value, ed.bulk_class, &label, &ids) {
                            Ok(plan) => ed.bulk_plan = Some(plan),
                            Err(e) => {
                                ed.bulk_plan = None;
                                message = Some((e, Tone::Bad));
                            }
                        }
                    }
                    if apply_now {
                        if let Some(plan) = ed.bulk_plan.take() {
                            let n = apply_bulk_plan(&mut ed.units, &plan, &ids);
                            let text = crate::i18n::tr("Applied the preview to {} units. Nothing is written until you press Save changes.")
                                .replacen("{}", &n.to_string(), 1);
                            message = Some((text, Tone::Ok));
                            applied_bulk = true;
                        }
                    }
                    if let Some(plan) = ed.bulk_plan.as_ref() {
                        let preview = crate::i18n::tr("Preview: {} units will change. Press Apply to selected units to write these values into the editor session.")
                            .replacen("{}", &plan.len().to_string(), 1);
                        ui.label(crate::i18n::text(preview).size(12.5).color(p.accent_hi));
                        egui::ScrollArea::vertical().max_height(160.0).id_salt("bulk-preview").show(ui, |ui| {
                            for c in plan {
                                ui.label(crate::i18n::text(format!("• {}", c.line)).size(12.0).color(p.ink));
                            }
                        });
                    }
                });
            ui.add_space(6.0);
            for (n, u) in ed.units.iter_mut().enumerate() {
                if u.classes.is_empty()
                    && u.masteries.is_empty()
                    && u.items.is_empty()
                    && u.spells.is_empty()
                {
                    continue;
                }
                let mut more = egui::CollapsingHeader::new(
                    crate::i18n::text(format!("{}: class history, masteries and items", u.name))
                        .color(p.ink),
                )
                .id_salt(("unit-more", n));
                if open_unit == Some(n) {
                    more = more.open(Some(true));
                }
                more.show(ui, |ui| {
                    if !u.classes.is_empty() {
                        ui.label(crate::i18n::text("Registered classes (existing entries; the list is not resized)").font(theme::semibold(12.5)).color(p.muted));
                        for (i, (_, id)) in u.classes.iter_mut().enumerate() {
                            class_picker(ui, ("known-class", n, i), id, &ids.classes);
                        }
                        ui.add_space(4.0);
                    }
                    if !u.masteries.is_empty() {
                        ui.label(crate::i18n::text("Masteries (experience, grade)").font(theme::semibold(12.5)).color(p.muted));
                        egui::Grid::new(("mastery", n)).num_columns(4).spacing([10.0, 4.0]).show(ui, |ui| {
                            for (_, k, v) in u.masteries.iter_mut() {
                                ui.label(MASTERY_NAMES.get(*k as usize).copied().unwrap_or("?"));
                                ui.add(egui::DragValue::new(v).range(0..=2560));
                                ui.label(crate::i18n::text(grade(*v)).font(theme::semibold(13.0)).color(p.accent_hi));
                                egui::ComboBox::from_id_salt(("grade", n, *k)).selected_text(crate::i18n::tr("set grade")).width(90.0).show_ui(ui, |ui| {
                                    for (g, t) in GRADES {
                                        if ui.selectable_label(false, g).clicked() {
                                            *v = t;
                                        }
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    }
                    for (label, list) in [("Items", &mut u.items), ("Spells", &mut u.spells)] {
                        if list.is_empty() {
                            continue;
                        }
                        ui.label(crate::i18n::text(label).font(theme::semibold(12.5)).color(p.muted));
                        for (i, (_, id)) in list.iter_mut().enumerate() {
                            item_picker(ui, (label, n, i), id, &ids.items);
                        }
                    }
                    ui.label(crate::i18n::text("Items are swapped in place: the slot keeps its kind (a forged item stays forged). Adding or removing slots is not supported yet.").size(12.0).color(p.muted));
                });
            }
        }
        if let Some(c) = ed.convoy.as_ref() {
            ui.add_space(8.0);
            let heading =
                crate::i18n::tr("Convoy ({} slots)").replacen("{}", &c.slots.len().to_string(), 1);
            egui::CollapsingHeader::new(crate::i18n::text(heading))
                .id_salt("convoy")
                .show(ui, |ui| {
                    ui.label(
                        crate::i18n::text("Quantities are edited in place. The row layout is kept exactly as the game wrote it; adding or removing a row is not supported because it would move every row after it.")
                            .size(12.0)
                            .color(p.muted),
                    );
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::text("Filter").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut ed.convoy_filter)
                                .desired_width(220.0)
                                .hint_text(crate::i18n::text("item name, item id or row number")),
                        );
                    });
                    let shown_convoy = convoy_filter_indices(&convoy_rows, &ids, &ed.convoy_filter);
                    let count_text = crate::i18n::tr("{} of {} convoy rows shown")
                        .replacen("{}", &shown_convoy.len().to_string(), 1)
                        .replacen("{}", &convoy_rows.len().to_string(), 1);
                    ui.label(crate::i18n::text(count_text).size(12.0).color(p.muted));
                    if shown_convoy.is_empty() {
                        ui.label(crate::i18n::text("No convoy items match this filter.").color(p.muted));
                    } else {
                    egui::ScrollArea::vertical().max_height(260.0).id_salt("convoy-scroll").show(ui, |ui| {
                        egui::Grid::new("convoy-grid").num_columns(4).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
                            for i in shown_convoy.iter().copied() {
                                let item = convoy_rows.get(i).copied().flatten();
                                let name = item
                                    .and_then(|id| ids.items.get(&id))
                                    .cloned()
                                    .or_else(|| item.map(|id| format!("item {id:08x}")))
                                    .unwrap_or_else(|| crate::i18n::tr("empty"));
                                ui.label(crate::i18n::text(format!("{:>4}", i + 1)).color(p.muted));
                                ui.label(crate::i18n::text(name).color(p.ink));
                                if item.is_some() {
                                    ui.add(egui::DragValue::new(&mut ed.convoy_qty[i]).range(1..=9999));
                                    let saved_qty = ed.history.saved.convoy_qty.get(i).copied();
                                    let what = format!("{} {}", crate::i18n::tr("Convoy row"), i + 1);
                                    revert_button(
                                        ui,
                                        saved_qty != Some(ed.convoy_qty[i]),
                                        Field::ConvoyQty(i),
                                        &what,
                                        &mut requests,
                                    );
                                } else {
                                    ui.label(crate::i18n::text("empty").color(p.muted));
                                    ui.label("");
                                }
                                ui.end_row();
                            }
                        });
                    });
                    }
                });
        }
        if let Some(table) = ed.support.as_mut() {
            ui.add_space(8.0);
            let mut filter_text = std::mem::take(&mut ed.support_filter);
            let mut show_all = ed.support_all;
            egui::CollapsingHeader::new(crate::i18n::text(format!("Supports ({} pairs)", table.points.len())))
                .id_salt("supports")
                .show(ui, |ui| {
                    ui.label(
                        crate::i18n::text("The save stores one 12-byte row per support pair: pair key, points and an extra word. Only the points are written here; the pair key and extra word stay untouched, and no row is added or removed. The game derives the support level from the points; 3200 is level 5.")
                            .size(12.0)
                            .color(p.muted),
                    );
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::text("Filter").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut filter_text)
                                .desired_width(220.0)
                                .hint_text(crate::i18n::text("character name")),
                        );
                        ui.checkbox(&mut show_all, crate::i18n::text("Show every pair"));
                    });
                    let filter = filter_text.trim().to_lowercase();
                    let rows: Vec<usize> = table
                        .points
                        .iter()
                        .enumerate()
                        .filter(|(_, row)| {
                            let pair = format!("{} {}", row.a, row.b).to_lowercase();
                            (show_all || row.points > 0 || !filter.is_empty())
                                && (filter.is_empty() || pair.contains(&filter))
                        })
                        .map(|(i, _)| i)
                        .collect();
                    ui.label(crate::i18n::text(format!(
                        "{} of {} pairs shown{}",
                        rows.len(),
                        table.points.len(),
                        if rows.len() > 400 { "; refine the filter to see the rest" } else { "" }
                    ))
                    .size(12.0)
                    .color(p.muted));
                    egui::ScrollArea::vertical().max_height(300.0).id_salt("supports-scroll").show(ui, |ui| {
                        egui::Grid::new("supports-grid").num_columns(5).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
                            for idx in rows.iter().take(400) {
                                let saved_points = ed
                                    .history
                                    .saved
                                    .support
                                    .as_ref()
                                    .and_then(|t| t.points.get(*idx))
                                    .map(|p| p.points);
                                let row = &mut table.points[*idx];
                                ui.label(crate::i18n::text(format!("{} ↔ {}", row.a, row.b)).color(p.ink));
                                ui.add(
                                    egui::DragValue::new(&mut row.points)
                                        .range(0..=SUPPORT_MAX_POINTS)
                                        .speed(1.0),
                                );
                                let what = format!("{}: {} ↔ {}", crate::i18n::tr("Support pair"), row.a, row.b);
                                revert_button(
                                    ui,
                                    saved_points != Some(row.points),
                                    Field::Support(*idx),
                                    &what,
                                    &mut requests,
                                );
                                ui.label(crate::i18n::text(format!("Lv {}", support_level(row.points))).color(p.accent_hi));
                                let next = support_next_level(row.points)
                                    .map(|n| format!("next at {n}"))
                                    .unwrap_or_else(|| "max".to_string());
                                ui.label(crate::i18n::text(next).size(12.0).color(p.muted));
                                ui.end_row();
                            }
                        });
                    });
                });
            ed.support_filter = filter_text;
            ed.support_all = show_all;
        } else if !ids.support_people.is_empty() {
            ui.add_space(8.0);
            ui.label(
                crate::i18n::text(
                    "This slot has no complete support-point table for the loaded game data.",
                )
                .size(12.0)
                .color(p.muted),
            );
        }
        if !ed.flags.is_empty() {
            ui.add_space(8.0);
            egui::CollapsingHeader::new(crate::i18n::text(format!("Named flags ({})", ed.flags.len())))
                .id_salt("flags")
                .show(ui, |ui| {
                    ui.label(
                        crate::i18n::text("Only values already stored in the save are editable here. Adding or removing a flag would resize its list and move every pointer after it, so the editor leaves that to the game. A byte flag accepts 0-254; a wide flag accepts the full i32 range.")
                            .size(12.0)
                            .color(p.muted),
                    );
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::text("Filter").color(p.muted));
                        ui.add(
                            egui::TextEdit::singleline(&mut ed.flag_filter)
                                .desired_width(220.0)
                                .hint_text(crate::i18n::text("hash, list or byte/i32")),
                        );
                    });
                    let filter = ed.flag_filter.trim().to_ascii_lowercase();
                    let matches: Vec<usize> = ed
                        .flags
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| {
                            filter.is_empty()
                                || format!("#{} {:08x} {}", f.map + 1, f.hash, if f.wide { "i32 wide" } else { "byte" })
                                    .contains(&filter)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    ui.label(crate::i18n::text(format!(
                        "{} of {} flags shown{}",
                        matches.len(),
                        ed.flags.len(),
                        if matches.len() > 400 { "; refine the filter to see the rest" } else { "" }
                    ))
                    .size(12.0)
                    .color(p.muted));
                    egui::ScrollArea::vertical().max_height(280.0).id_salt("flags-scroll").show(ui, |ui| {
                        egui::Grid::new("flags-grid").num_columns(5).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
                            for idx in matches.iter().take(400) {
                                let saved_value = ed.history.saved.flags.get(*idx).map(|f| f.value);
                                let flag = &mut ed.flags[*idx];
                                ui.label(crate::i18n::text(format!("#{}", flag.map + 1)).color(p.muted));
                                ui.label(crate::i18n::text(format!("{:08x}", flag.hash)).color(p.ink))
                                    .on_hover_text(crate::i18n::text("FNV-1 32 of the game's flag name"));
                                ui.label(crate::i18n::text(if flag.wide { "i32" } else { "byte" }).color(p.muted));
                                ui.add(
                                    egui::DragValue::new(&mut flag.value)
                                        .range(0..=if flag.wide { i32::MAX } else { 254 }),
                                );
                                let what = format!(
                                    "{} {} (#{})",
                                    crate::i18n::tr("Flag"),
                                    flag.hash,
                                    flag.map + 1
                                );
                                revert_button(
                                    ui,
                                    saved_value != Some(flag.value),
                                    Field::Flag(*idx),
                                    &what,
                                    &mut requests,
                                );
                                ui.end_row();
                            }
                        });
                    });
                });
        }
        ui.add_space(8.0);
        egui::CollapsingHeader::new(crate::i18n::text("Advanced Data"))
            .id_salt("advanced-data")
            .show(ui, |ui| {
                ui.label(
                    crate::i18n::text("Read-only: the editor does not write these bytes. Unknown blocks and unmapped fields are preserved exactly as the game wrote them.")
                        .size(12.0)
                        .color(p.muted),
                );
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::text("Filter").color(p.muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut ed.adv_filter)
                            .desired_width(240.0)
                            .hint_text(crate::i18n::text("block, field, location or confidence")),
                    );
                });
                let filter = ed.adv_filter.trim().to_ascii_lowercase();
                let blocks = crate::savefile::report::block_reports(&ed.slot);
                let shown_blocks: Vec<_> = blocks
                    .iter()
                    .filter(|b| {
                        filter.is_empty()
                            || format!("{} {} {} {}", b.name, b.hash, b.known, b.editable)
                                .to_ascii_lowercase()
                                .contains(&filter)
                    })
                    .collect();
                let blocks_title = crate::i18n::tr("Blocks ({} known, {} unnamed; {} shown)")
                    .replacen("{}", &blocks.iter().filter(|b| b.known).count().to_string(), 1)
                    .replacen("{}", &blocks.iter().filter(|b| !b.known).count().to_string(), 1)
                    .replacen("{}", &shown_blocks.len().to_string(), 1);
                ui.label(
                    crate::i18n::text(blocks_title)
                        .font(theme::semibold(12.5))
                        .color(p.muted),
                );
                egui::ScrollArea::vertical().max_height(170.0).id_salt("blocks-scroll").show(ui, |ui| {
                    egui::Grid::new("blocks-grid").num_columns(5).spacing([10.0, 3.0]).striped(true).show(ui, |ui| {
                        for h in ["Block", "Hash", "Offset", "Size", "Kind"] {
                            ui.label(crate::i18n::text(h).font(theme::semibold(12.0)).color(p.muted));
                        }
                        ui.end_row();
                        for b in shown_blocks {
                            ui.label(crate::i18n::text(&b.name).color(p.ink));
                            ui.label(crate::i18n::text(&b.hash).size(12.0).color(p.muted));
                            ui.label(crate::i18n::text(format!("{:#x}", b.start)).size(12.0).color(p.muted));
                            ui.label(crate::i18n::text(b.size.to_string()).size(12.0).color(p.muted));
                            let kind = if b.known {
                                crate::i18n::tr("known, preserved")
                            } else {
                                crate::i18n::tr("unnamed, preserved")
                            };
                            ui.label(crate::i18n::text(kind).size(12.0).color(p.muted));
                            ui.end_row();
                        }
                    });
                });
                let confidence_label = |c: crate::savefile::report::Confidence| -> String {
                    match c {
                        crate::savefile::report::Confidence::Verified => crate::i18n::tr("Verified"),
                        crate::savefile::report::Confidence::StronglySupported => crate::i18n::tr("Strongly supported"),
                        crate::savefile::report::Confidence::PartiallyUnderstood => crate::i18n::tr("Partially understood"),
                        crate::savefile::report::Confidence::Unknown => crate::i18n::tr("Unknown"),
                    }
                };
                let fields: Vec<_> = crate::savefile::report::SAVE_SCHEMA
                    .iter()
                    .filter(|f| {
                        filter.is_empty()
                            || format!("{} {} {} {} {} {}", f.area, f.field, f.location, f.kind, f.range, f.basis)
                                .to_ascii_lowercase()
                                .contains(&filter)
                            || confidence_label(f.confidence).to_ascii_lowercase().contains(&filter)
                    })
                    .collect();
                ui.add_space(4.0);
                let schema_title = crate::i18n::tr("Field schema ({} of {} fields shown)")
                    .replacen("{}", &fields.len().to_string(), 1)
                    .replacen("{}", &crate::savefile::report::SAVE_SCHEMA.len().to_string(), 1);
                ui.label(
                    crate::i18n::text(schema_title)
                        .font(theme::semibold(12.5))
                        .color(p.muted),
                );
                egui::ScrollArea::vertical().max_height(220.0).id_salt("schema-scroll").show(ui, |ui| {
                    for f in fields {
                        let state = if f.editable {
                            crate::i18n::tr("Editable")
                        } else {
                            crate::i18n::tr("Read-only")
                        };
                        ui.label(
                            crate::i18n::text(format!("{} — {} [{}] {}", f.area, f.field, confidence_label(f.confidence), state))
                                .font(theme::semibold(12.0))
                                .color(p.ink),
                        );
                        ui.label(crate::i18n::text(format!("{} · {} · {}", f.location, f.kind, f.range)).size(11.5).color(p.muted));
                        ui.label(crate::i18n::text(f.basis).size(11.5).color(p.body));
                        ui.add_space(3.0);
                    }
                });
            });
        ui.add_space(8.0);
        egui::CollapsingHeader::new(crate::i18n::text("Game reference (offline)"))
            .id_salt("game-reference")
            .show(ui, |ui| {
                ui.label(
                    crate::i18n::text("Offline facts from Game8 and the fefw decompilation. Guide prose and images are not included. See docs/SAVE_FORMAT.md for the source list.")
                        .size(12.0)
                        .color(p.muted),
                );
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::text("Search").color(p.muted));
                    ui.add(
                        egui::TextEdit::singleline(&mut ed.ref_filter)
                            .desired_width(240.0)
                            .hint_text(crate::i18n::text("class, character, route, likes or availability")),
                    );
                });
                let hits = crate::savefile::reference::search(&ed.ref_filter);
                let shown = hits.len().min(120);
                let mut shown_text = crate::i18n::tr("{} reference entries shown")
                    .replacen("{}", &shown.to_string(), 1);
                if hits.len() > shown {
                    shown_text.push_str("; ");
                    shown_text.push_str(&crate::i18n::tr("refine the search"));
                }
                ui.label(crate::i18n::text(shown_text).size(12.0).color(p.muted));
                egui::ScrollArea::vertical().max_height(300.0).id_salt("reference-scroll").show(ui, |ui| {
                    for hit in hits.iter().take(shown) {
                        match hit {
                            crate::savefile::reference::SearchHit::Class(c) => {
                                ui.label(crate::i18n::text(format!("{}: {} — {}", crate::i18n::tr("Class"), c.name, crate::i18n::tr(c.tier))).font(theme::semibold(12.5)).color(p.ink));
                                ui.label(crate::i18n::text(format!("{}: {} · {}: {} · {}: {}", crate::i18n::tr("License"), c.license, crate::i18n::tr("Ideal level"), c.ideal_level, crate::i18n::tr("Renown level"), c.renown_level)).size(11.5).color(p.muted));
                                if !c.unlock.is_empty() {
                                    ui.label(crate::i18n::text(format!("{}: {}", crate::i18n::tr("Unlock"), c.unlock)).size(11.5).color(p.body));
                                }
                            }
                            crate::savefile::reference::SearchHit::Character(c) => {
                                ui.label(crate::i18n::text(format!("{}: {}", crate::i18n::tr("Character"), c.name)).font(theme::semibold(12.5)).color(p.ink));
                                ui.label(crate::i18n::text(format!("{}: {}", crate::i18n::tr("Availability"), c.availability)).size(11.5).color(p.muted));
                                if !c.likes.is_empty() {
                                    ui.label(crate::i18n::text(format!("{}: {}", crate::i18n::tr("Likes"), c.likes.join(", "))).size(11.5).color(p.body));
                                }
                                if !c.interests.is_empty() {
                                    ui.label(crate::i18n::text(format!("{}: {}", crate::i18n::tr("Interests"), c.interests.join(", "))).size(11.5).color(p.body));
                                }
                            }
                            crate::savefile::reference::SearchHit::Route(r) => {
                                ui.label(crate::i18n::text(format!("{}: {}", crate::i18n::tr("Route"), r.name)).font(theme::semibold(12.5)).color(p.ink));
                                let mut parts = Vec::new();
                                if let Some(code) = r.code {
                                    parts.push(format!("{}: {code}", crate::i18n::tr("Route code")));
                                }
                                if let Some(lord) = r.lord {
                                    parts.push(format!("{}: {lord}", crate::i18n::tr("Lord")));
                                }
                                if let Some(chapters) = r.chapters {
                                    parts.push(format!("{}: {chapters}", crate::i18n::tr("Chapters")));
                                }
                                if !parts.is_empty() {
                                    ui.label(crate::i18n::text(parts.join(" · ")).size(11.5).color(p.muted));
                                }
                                ui.label(crate::i18n::text(format!("{}: {}", crate::i18n::tr("Note"), r.note)).size(11.5).color(p.body));
                            }
                        }
                        ui.add_space(4.0);
                    }
                });
            });
        ui.add_space(8.0);
        let dirty = ed.dirty();
        // Ctrl+Z undoes, Ctrl+Shift+Z or Ctrl+Y redoes. A focused text field keeps
        // its own undo, so typing is not mixed into the session history.
        if ui.ctx().memory(|m| m.focused().is_none()) {
            ui.input(|i| {
                if !i.modifiers.command {
                    return;
                }
                if i.key_pressed(egui::Key::Z) {
                    if i.modifiers.shift {
                        want_redo = true;
                    } else {
                        want_undo = true;
                    }
                }
                if i.key_pressed(egui::Key::Y) {
                    want_redo = true;
                }
            });
        }
        ui.horizontal(|ui| {
            if widgets::primary_button(ui, p, "Save changes", dirty && !running).clicked() {
                // Stage every edit on a copy: a rejected name, convoy value or
                // serialization leaves the open slot and the file untouched.
                let mut staged = ed.slot.clone();
                let name_result = match ed.name.clone() {
                    Some(name) => staged.set_character_name(&name),
                    None => Ok(0),
                };
                let convoy_result = match (ed.convoy.as_ref(), ed.convoy_qty.as_slice()) {
                    (Some(c), q) => staged.set_convoy_quantities(c, q),
                    (None, _) => Ok(0),
                };
                let flag_result = staged.set_flag_values(&ed.flags);
                let support_result = match ed.support.as_ref() {
                    Some(table) => staged.set_support_points(table),
                    None => Ok(0),
                };
                // An untouched story is not written at all, so a slot whose two
                // date copies disagree can still take every other edit.
                let story_result = match (ed.story.as_ref(), ed.history.saved.story) {
                    (Some(story), Some(saved)) if *story == saved => Ok(()),
                    (Some(story), _) => staged.set_story(story),
                    (None, _) => Ok(()),
                };
                let ids_result = if ed.units.is_empty() {
                    Ok(())
                } else {
                    staged.validate_unit_ids(&ed.units, &ids)
                };
                message = Some(match name_result
                    .and(convoy_result)
                    .and(flag_result)
                    .and(support_result)
                    .and(story_result)
                    .and(ids_result)
                {
                    Err(e) => (format!("Could not save the edit: {e}"), Tone::Bad),
                    Ok(_) => {
                        if let Some(pl) = ed.player {
                            staged.set_player(&pl);
                        }
                        let written = ed.units.iter().try_for_each(|u| staged.write_unit(u).map(|_| ()));
                        match written {
                            Err(e) => (format!("Could not write a unit: {e}"), Tone::Bad),
                            Ok(()) => match staged.save() {
                                Ok(()) => {
                                    ed.slot = staged;
                                    // The written values are the new baseline; the
                                    // session history starts over from them.
                                    clear_history = true;
                                    ed.restore_confirm = false;
                                    saved = true;
                                    (
                                        format!(
                                            "Saved {}. The file it replaced is kept beside it: {} on the first edit of a slot, then a numbered .bak copy on every later one.",
                                            ed.slot.path.display(),
                                            ".orig"
                                        ),
                                        Tone::Ok,
                                    )
                                }
                                Err(e) => (format!("Could not save: {e}"), Tone::Bad),
                            },
                        }
                    }
                });
            }
            let undo_hint = match ed.history.undo_label() {
                Some(l) => crate::i18n::tr("Undo {}").replacen("{}", l, 1),
                None => crate::i18n::tr("Nothing to undo"),
            };
            if widgets::button(ui, p, "Undo", ed.history.can_undo())
                .on_hover_text(undo_hint)
                .clicked()
            {
                want_undo = true;
            }
            let redo_hint = match ed.history.redo_label() {
                Some(l) => crate::i18n::tr("Redo {}").replacen("{}", l, 1),
                None => crate::i18n::tr("Nothing to redo"),
            };
            if widgets::button(ui, p, "Redo", ed.history.can_redo())
                .on_hover_text(redo_hint)
                .clicked()
            {
                want_redo = true;
            }
            if widgets::button(ui, p, "Revert", dirty)
                .on_hover_text(crate::i18n::tr("Put every field back to its saved value"))
                .clicked()
            {
                let baseline = ed.history.saved.clone();
                ed.apply_edits(baseline);
                ed.restore_confirm = false;
            }
            if widgets::button(ui, p, "Restore original", ed.slot.has_original() && !running).clicked() {
                ed.restore_confirm = true;
            }
            if widgets::button(ui, p, "Close", true).clicked() {
                if dirty {
                    ed.confirm_discard = true;
                } else {
                    close = true;
                }
            }
        });
        if ed.confirm_discard {
            ui.add_space(4.0);
            let note = crate::i18n::tr(
                "This session has edits that are not saved. Closing throws them away. The slot file is not touched, and Save changes is the only way to keep them.",
            );
            widgets::error_note(ui, p, &note);
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, p, "Throw the edits away and close", !running)
                    .clicked()
                {
                    ed.confirm_discard = false;
                    close = true;
                }
                if widgets::button(ui, p, "Keep editing", true).clicked() {
                    ed.confirm_discard = false;
                }
            });
        }
        if ed.restore_confirm {
            ui.add_space(4.0);
            widgets::error_note(
                ui,
                p,
                "Restoring replaces this slot with the untouched .orig copy. The edited file is kept as .pre-restore. This cannot be undone in the editor.",
            );
            ui.horizontal(|ui| {
                if widgets::primary_button(ui, p, "Restore and reopen", !running).clicked() {
                    restore_now = true;
                }
                if widgets::button(ui, p, "Cancel", true).clicked() {
                    ed.restore_confirm = false;
                }
            });
        }
    });
    if clear_history {
        ed.history.mark_saved(ed.edits());
        before = ed.edits();
    }
    for f in std::mem::take(&mut requests) {
        ed.revert(f);
    }
    if want_undo {
        let now = ed.edits();
        if let Some((state, label)) = ed.history.undo(&now) {
            ed.apply_edits(state);
            before = ed.edits();
            message = Some((
                format!("Undid {label}. Nothing is written until you press Save changes."),
                Tone::Ok,
            ));
        }
    }
    if want_redo {
        let now = ed.edits();
        if let Some((state, label)) = ed.history.redo(&now) {
            ed.apply_edits(state);
            before = ed.edits();
            message = Some((
                format!("Redid {label}. Nothing is written until you press Save changes."),
                Tone::Ok,
            ));
        }
    }
    // A revert from this frame is one undo step, like any other edit.
    let after = ed.edits();
    ed.history.note(&before, &after);
    // A manual roster edit after a Preview makes the old plan stale; drop it
    // so Apply can never overwrite the newer value with the previewed one.
    if before.units != after.units && !applied_bulk {
        ed.bulk_plan = None;
    }
    // Save tools that need the whole app: language switch, report export and
    // comparison. None of them writes the open slot.
    if let Some(language) = chosen_language {
        app.config.ui_language = language;
        crate::i18n::set_language(language);
        crate::theme::install_font_provider(ui.ctx(), language);
        crate::theme::configure_fonts(ui.ctx(), &app.config.fonts, language);
        app.saves_ui.ids_loading = false;
        app.saves_ui.ids_rx = None;
        app.saves_ui.ids_loading_lang = None;
        start_ids_load(app);
        ui.ctx().request_repaint();
        message = Some((
            format!(
                "{} {}. {}",
                crate::i18n::tr("Language set to"),
                language.native_label(),
                crate::i18n::tr("Game names reload for the new language; your edits are kept.")
            ),
            Tone::Neutral,
        ));
    }
    if export_report {
        let slot = app.saves_ui.editor.as_ref().map(|e| e.slot.clone());
        if let Some(slot) = slot {
            let base = slot
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "save".into());
            if let Some(dest) = crate::pickers::FileDialog::new()
                .set_title(crate::i18n::tr("Export JSON report"))
                .add_filter("JSON", &["json"])
                .set_file_name(format!("{base}.report.json"))
                .save_file()
            {
                let result = crate::savefile::report::report_json(&slot, &ids)
                    .and_then(|text| std::fs::write(&dest, text).map_err(|e| e.to_string()));
                message = Some(match result {
                    Ok(()) => (
                        crate::i18n::tr("Report written to {}").replacen(
                            "{}",
                            &dest.display().to_string(),
                            1,
                        ),
                        Tone::Ok,
                    ),
                    Err(e) => (
                        crate::i18n::tr("Could not write the report: {}").replacen("{}", &e, 1),
                        Tone::Bad,
                    ),
                });
            }
        }
    }
    if compare_pick {
        if let Some(second) = crate::pickers::FileDialog::new()
            .set_title(crate::i18n::tr("Choose a second save to compare"))
            .add_filter(crate::i18n::tr("Fortune's Weave save"), &["*"])
            .pick_file()
        {
            let first = app.saves_ui.editor.as_ref().map(|e| e.slot.clone());
            let result = match (first, Slot::open(&second)) {
                (Some(a), Ok(b)) => {
                    let an = a
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let bn = second
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let diffs = crate::savefile::report::compare(&a, &b, &ids);
                    let text = crate::savefile::report::compare_text(&an, &bn, &diffs);
                    Ok((bn, diffs.len(), text))
                }
                (None, _) => Err(crate::i18n::tr("The editor is not open.")),
                (_, Err(e)) => Err(e),
            };
            match result {
                Ok((bn, n, text)) => {
                    if let Some(ed) = app.saves_ui.editor.as_mut() {
                        ed.compare_result = Some(text);
                    }
                    message = Some((
                        crate::i18n::tr("Compared with {}: {} differences in recognized fields.")
                            .replacen("{}", &bn, 1)
                            .replacen("{}", &n.to_string(), 1),
                        Tone::Ok,
                    ));
                }
                Err(e) => {
                    message = Some((
                        crate::i18n::tr("The second save could not be opened: {}")
                            .replacen("{}", &e, 1),
                        Tone::Bad,
                    ));
                }
            }
        }
    }
    if restore_now {
        let result = app
            .saves_ui
            .editor
            .as_mut()
            .map(|ed| ed.slot.restore_original());
        message = Some(match result {
            Some(Ok(n)) => {
                reopen = Some(path);
                (
                    format!("Restored {} bytes from the original copy", n),
                    Tone::Ok,
                )
            }
            Some(Err(e)) => (format!("Could not restore the original: {e}"), Tone::Bad),
            None => ("The editor closed before the restore ran".into(), Tone::Bad),
        });
    }
    if let Some(path) = reopen {
        app.saves_ui.editor = None;
        if let Err(e) = open_slot(app, &path) {
            message = Some((
                format!("The original was restored, but reopening it failed: {e}"),
                Tone::Warn,
            ));
        }
    }
    if close {
        app.saves_ui.editor = None;
    }
    if saved {
        app.saves_ui.profile_cache = None;
    }
    message
}

/// A searchable class choice. The class id is written in place; learned
/// classes, usable weapons and class skills are not recalculated.
fn class_picker(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + Copy + std::fmt::Debug,
    id: &mut u32,
    names: &std::collections::HashMap<u32, String>,
) -> bool {
    let before = *id;
    let before = *id;
    let current = names
        .get(id)
        .cloned()
        .unwrap_or_else(|| format!("class {id:08x}"));
    let filter_id = ui.make_persistent_id(("class-filter", salt));
    egui::ComboBox::from_id_salt(salt)
        .selected_text(current)
        .width(190.0)
        .height(300.0)
        .show_ui(ui, |ui| {
            let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id).unwrap_or_default());
            ui.add(
                egui::TextEdit::singleline(&mut filter)
                    .hint_text(crate::i18n::tr("search"))
                    .desired_width(170.0),
            );
            ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
            let f = filter.to_lowercase();
            let mut shown: Vec<(&u32, &String)> = names
                .iter()
                .filter(|(_, n)| f.is_empty() || n.to_lowercase().contains(&f))
                .collect();
            shown.sort_by(|a, b| a.1.cmp(b.1));
            for (k, n) in shown.into_iter().take(300) {
                if ui.selectable_label(k == id, n).clicked() {
                    *id = *k;
                }
            }
        });
    *id != before
}

#[cfg(test)]
mod editor_tests {
    use super::*;

    fn player(gold: u32, renown: u32, karma: u32) -> Player {
        Player {
            gold,
            renown,
            karma,
        }
    }

    fn unit(level: u8, exp: u8, max_hp: u16) -> Unit {
        Unit {
            at: 0,
            name: "Theodora".to_string(),
            class: 0,
            class_name: String::new(),
            stats_at: 0,
            stats: [1, 2, 3, 4, 5, 6, 7, 8, 9],
            level_at: 0,
            level,
            exp,
            max_hp,
            hp_width: 2,
            masteries: Vec::new(),
            classes: Vec::new(),
            items: Vec::new(),
            spells: Vec::new(),
        }
    }

    /// Two units, a player record, two convoy rows and one flag: enough to tell
    /// one field from another.
    fn edits() -> Edits {
        Edits {
            player: Some(player(100, 20, 5)),
            units: vec![unit(6, 27, 34), unit(5, 10, 30)],
            name: Some("Theodora".into()),
            story: Some(Story {
                route: 3,
                part: 1,
                chapter: 4,
                year: 1449,
                month: 3,
                day: 1,
            }),
            convoy: None,
            convoy_qty: vec![3, 7],
            flags: vec![Flag {
                map: 0,
                hash: 7,
                value_at: 0,
                wide: false,
                value: 1,
            }],
            support: None,
        }
    }

    #[test]
    fn a_session_is_dirty_only_while_it_differs_from_its_saved_values() {
        let saved = edits();
        let mut session = Session::new(saved.clone());
        assert!(!session.dirty(&saved));
        let mut now = saved.clone();
        now.player.as_mut().unwrap().gold = 200;
        assert!(session.dirty(&now));
        session.mark_saved(now.clone());
        assert!(!session.dirty(&now));
        assert!(!session.can_undo());
        assert!(!session.can_redo());
    }

    #[test]
    fn undo_steps_back_through_the_edits_and_redo_returns_them() {
        let saved = edits();
        let mut session = Session::new(saved.clone());

        let mut one = saved.clone();
        one.player.as_mut().unwrap().gold = 200;
        session.note(&saved, &one);

        // A different field is its own step, even in the same second.
        let mut two = one.clone();
        two.units[0].level = 9;
        session.note(&one, &two);
        assert_eq!(session.undo.len(), 2);

        let (state, label) = session.undo(&two).expect("a step to undo");
        assert_eq!(state, one);
        assert!(label.contains("level"), "label {label:?}");

        let (state, _) = session.undo(&state).expect("a step to undo");
        assert_eq!(state, saved);
        assert!(!session.can_undo());

        let (state, _) = session.redo(&state).expect("a step to redo");
        assert_eq!(state, one);
    }

    #[test]
    fn a_held_edit_is_one_undo_step() {
        let saved = edits();
        let mut session = Session::new(saved.clone());
        // A drag arrives as a run of values, one frame apart.
        let mut previous = saved.clone();
        for gold in 101..=140u32 {
            let mut now = saved.clone();
            now.player.as_mut().unwrap().gold = gold;
            session.note(&previous, &now);
            previous = now;
        }
        assert_eq!(session.undo.len(), 1, "one drag is one step");
        let (state, _) = session.undo(&previous).expect("the drag to undo");
        assert_eq!(state.player.unwrap().gold, 100);
    }

    #[test]
    fn a_new_edit_clears_the_redo_steps() {
        let saved = edits();
        let mut session = Session::new(saved.clone());
        let mut now = saved.clone();
        now.player.as_mut().unwrap().gold = 300;
        session.note(&saved, &now);
        let (back, _) = session.undo(&now).unwrap();
        assert!(session.can_redo());

        let mut other = back.clone();
        other.name = Some("Someone else".into());
        session.note(&back, &other);
        assert!(
            !session.can_redo(),
            "a new edit drops the steps that were undone"
        );
    }

    #[test]
    fn reverting_one_field_leaves_every_other_field_alone() {
        let saved = edits();
        let mut now = saved.clone();
        now.player.as_mut().unwrap().gold = 999;
        now.player.as_mut().unwrap().renown = 77;
        now.units[0].level = 40;
        now.units[0].exp = 50;
        now.units[1].max_hp = 80;
        now.convoy_qty[1] = 1;
        now.flags[0].value = 9;
        now.name = Some("Edited".into());

        let mut only = now.clone();
        assert!(revert_field(&mut only, &saved, Field::Gold));
        assert_eq!(only.player.unwrap().gold, 100);
        assert_eq!(
            only.player.unwrap().renown,
            77,
            "the other player field keeps its value"
        );
        assert_eq!(only.units[0].level, 40);
        assert_eq!(only.flags[0].value, 9);

        assert!(revert_field(&mut only, &saved, Field::UnitLevel(0)));
        assert_eq!(only.units[0].level, 6);
        assert_eq!(
            only.units[0].exp, 50,
            "the other field of that unit keeps its value"
        );

        assert!(revert_field(&mut only, &saved, Field::ConvoyQty(1)));
        assert_eq!(only.convoy_qty, vec![3, 7]);
        assert!(revert_field(&mut only, &saved, Field::Flag(0)));
        assert_eq!(only.flags[0].value, 1);
        assert!(revert_field(&mut only, &saved, Field::Name));
        assert_eq!(only.name.as_deref(), Some("Theodora"));

        // A field that already holds its saved value is not a change.
        assert!(!revert_field(&mut only, &saved, Field::Gold));

        // The rest, one press each, brings the whole state back.
        assert!(revert_field(&mut only, &saved, Field::Renown));
        assert!(revert_field(&mut only, &saved, Field::UnitExp(0)));
        assert!(revert_field(&mut only, &saved, Field::UnitMaxHp(1)));
        assert_eq!(only, saved);
    }

    #[test]
    fn the_story_fields_revert_one_at_a_time_and_count_as_an_edit() {
        let saved = edits();
        let mut now = saved.clone();
        let story = now.story.as_mut().unwrap();
        story.chapter = 6;
        story.day = 9;
        assert!(Session::new(saved.clone()).dirty(&now));

        assert!(revert_field(&mut now, &saved, Field::StoryChapter));
        assert_eq!(now.story.unwrap().chapter, 4);
        assert_eq!(now.story.unwrap().day, 9, "the date keeps its own edit");
        assert!(revert_field(&mut now, &saved, Field::StoryDay));
        assert_eq!(now.story, saved.story);
        assert!(!revert_field(&mut now, &saved, Field::StoryDay));

        let mut moved = saved.clone();
        moved.story.as_mut().unwrap().year = 1451;
        assert_eq!(diff_label(&saved, &moved), crate::i18n::tr("In-game date"));
        let mut next = saved.clone();
        next.story.as_mut().unwrap().chapter = 7;
        assert_eq!(diff_label(&saved, &next), crate::i18n::tr("Chapter"));
    }

    #[test]
    fn an_undo_label_names_the_field_that_changed() {
        let saved = edits();
        let mut now = saved.clone();
        now.player.as_mut().unwrap().renown = 500;
        assert_eq!(diff_label(&saved, &now), crate::i18n::tr("Renown"));

        let mut now = saved.clone();
        now.units[0].exp = 40;
        let label = diff_label(&saved, &now);
        assert!(label.contains("experience"), "label {label:?}");
        assert!(label.contains("Theodora"), "label {label:?}");

        let mut now = saved.clone();
        now.convoy_qty[0] = 1;
        assert_eq!(diff_label(&saved, &now), crate::i18n::tr("Convoy quantity"));
    }

    #[test]
    fn a_field_name_names_its_unit() {
        let now = edits();
        assert_eq!(field_name(&now, Field::UnitStat(1, 3)), "Theodora: Dex");
        assert!(field_name(&now, Field::Gold).contains("Gold"));
    }

    #[test]
    fn pending_changes_lists_every_edit_with_both_values() {
        let saved = edits();
        let now = saved.clone();
        assert!(
            pending_changes(&saved, &now).is_empty(),
            "no edit means no preview"
        );

        let mut changed = saved.clone();
        changed.player.as_mut().unwrap().gold = 250;
        let lines = pending_changes(&saved, &changed);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("100 -> 250"), "{}", lines[0]);

        let mut changed = saved.clone();
        changed.player.as_mut().unwrap().gold = 250;
        changed.name = Some("Leda".into());
        changed.story.as_mut().unwrap().chapter = 6;
        changed.story.as_mut().unwrap().day = 30;
        changed.units[0].class = 0x1234;
        changed.units[0].class_name = "Lord".into();
        changed.units[0].level = 8;
        changed.units[0].exp = 40;
        changed.units[0].max_hp = 40;
        changed.units[0].stats[3] = 12;
        changed.convoy_qty[1] = 2;
        changed.flags[0].value = 0;
        let lines = pending_changes(&saved, &changed);
        for needle in [
            "100 -> 250",
            "Leda",
            "Chapter",
            "30",
            "class",
            "Lord",
            "level",
            "40",
            "experience",
            "max HP",
            "Dex",
            "Convoy row 2",
            "7 -> 2",
            "Flag",
            "1 -> 0",
        ] {
            assert!(
                lines.iter().any(|l| l.contains(needle)),
                "missing {needle:?} in {lines:?}"
            );
        }
        // Reverting every field clears the preview again.
        assert!(pending_changes(&saved, &saved).is_empty());
    }

    #[test]
    fn unit_and_convoy_filters_search_names_and_ids_but_keep_original_indices() {
        let mut ids = crate::savefile::Ids::default();
        ids.classes.insert(0x1111_0001, "Cavalier".into());
        ids.items.insert(0x2222_0001, "Iron Sword".into());
        ids.items.insert(0x2222_0002, "Fire Tome".into());
        let mut a = unit(6, 27, 34);
        a.name = "Theodora".into();
        a.class = 0x1111_0001;
        a.class_name = "Cavalier".into();
        let mut b = unit(5, 10, 30);
        b.name = "Lilian".into();
        b.class = 0x3333_0002;
        b.class_name = "Mage".into();
        let units = vec![a, b];
        assert_eq!(unit_filter_indices(&units, &ids, ""), vec![0, 1]);
        assert_eq!(unit_filter_indices(&units, &ids, "theo"), vec![0]);
        assert_eq!(unit_filter_indices(&units, &ids, "MAGE"), vec![1]);
        assert_eq!(unit_filter_indices(&units, &ids, "11110001"), vec![0]);
        assert_eq!(unit_filter_indices(&units, &ids, "3333"), vec![1]);
        assert!(unit_filter_indices(&units, &ids, "nobody").is_empty());

        let rows = vec![Some(0x2222_0001), None, Some(0x2222_0002)];
        assert_eq!(convoy_filter_indices(&rows, &ids, ""), vec![0, 1, 2]);
        assert_eq!(convoy_filter_indices(&rows, &ids, "sword"), vec![0]);
        assert_eq!(convoy_filter_indices(&rows, &ids, "22220002"), vec![2]);
        assert_eq!(convoy_filter_indices(&rows, &ids, "3"), vec![2]);
        assert!(convoy_filter_indices(&rows, &ids, "missing").is_empty());
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn carousel_rows_fit_the_width_they_were_given() {
        for width in [320.0, 480.0, 779.0, 780.0, 800.0, 900.0, 1000.0, 1320.0] {
            let layout = carousel_layout(width, 12.0);
            assert!(
                layout.row_width(true) <= width + 0.01,
                "{width}px row is {}px",
                layout.row_width(true)
            );
            assert!(layout.center_w <= width);
            if !layout.compact {
                assert!(
                    layout.side_w >= 84.0,
                    "{width}px side card is {}",
                    layout.side_w
                );
            }
        }
    }

    #[test]
    fn narrow_layouts_keep_one_readable_card() {
        let narrow = carousel_layout(420.0, 12.0);
        assert!(narrow.compact);
        assert_eq!(narrow.center_w, 380.0);
        assert_eq!(narrow.side_w, 0.0);
        let normal = carousel_layout(900.0, 12.0);
        assert!(!normal.compact);
        assert_eq!(normal.center_h, 352.0);
        assert_eq!(normal.side_h, 258.0);
    }

    /// Everything the accessibility tree says about a frame, for a test that has
    /// to put the pointer on a widget: egui is the only source of widget rects.
    fn tree(out: &egui::FullOutput) -> Vec<(String, String, egui::Rect)> {
        let mut nodes = Vec::new();
        if let Some(update) = &out.platform_output.accesskit_update {
            for (_, node) in &update.nodes {
                if let Some(b) = node.bounds() {
                    nodes.push((
                        format!("{:?}", node.role()),
                        node.label().unwrap_or_default().to_string(),
                        egui::Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        ),
                    ));
                }
            }
        }
        nodes
    }

    fn class_frame(
        ctx: &egui::Context,
        screen: egui::Rect,
        events: Vec<egui::Event>,
        class: &mut u32,
        ids: &crate::savefile::Ids,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                class_picker(ui, ("class", 0usize), class, &ids.classes);
            });
        });
        out.textures_delta.clear();
        out
    }

    fn item_frame(
        ctx: &egui::Context,
        screen: egui::Rect,
        events: Vec<egui::Event>,
        item: &mut u32,
        ids: &crate::savefile::Ids,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                item_picker(ui, ("item", 0usize, 0usize), item, &ids.items);
            });
        });
        out.textures_delta.clear();
        out
    }

    /// The real game data and save the picker tests drive.
    ///
    /// `None` means this machine has no game data or no save, so the test stops
    /// before it can drive anything; the printed line names every path it looked
    /// at. CI runners have neither, so they skip; a green run with the variables
    /// set means both pickers were really opened and clicked.
    fn real_data() -> Option<(crate::savefile::Ids, crate::savefile::Slot)> {
        let romfs = std::env::var_os("EMBLEMWEAVE_ROMFS").map(std::path::PathBuf::from);
        let save = std::env::var_os("EMBLEMWEAVE_SAVE").map(std::path::PathBuf::from);
        let mut missing = Vec::new();
        match &romfs {
            Some(path) if path.join("GameData").is_dir() => {}
            Some(path) => missing.push(format!(
                "the game data at {} (EMBLEMWEAVE_ROMFS must contain GameData/)",
                path.display()
            )),
            None => missing.push(
                "the game data (set EMBLEMWEAVE_ROMFS to a romfs folder containing GameData/)"
                    .to_string(),
            ),
        }
        match &save {
            Some(path) if path.is_file() => {}
            Some(path) => missing.push(format!(
                "the Auto save at {} (EMBLEMWEAVE_SAVE)",
                path.display()
            )),
            None => missing.push("an Auto save (set EMBLEMWEAVE_SAVE)".to_string()),
        }
        if !missing.is_empty() {
            // Straight to stderr, not `eprintln!`: the test harness captures the
            // print macros and shows them only for a failed test, so a CI job would
            // log this test as "ok" with no sign that it never drove a picker.
            let line = format!(
                "SKIP: the picker tests need {}. Point EMBLEMWEAVE_ROMFS at the romfs folder (which must \
                 contain GameData/) and EMBLEMWEAVE_SAVE at an Auto save, then rerun \
                 `EMBLEMWEAVE_ROMFS=<romfs> EMBLEMWEAVE_SAVE=<save> cargo test -p emblemweave picker`.",
                missing.join(" and ")
            );
            use std::io::Write as _;
            let _ = writeln!(std::io::stderr(), "{line}");
            return None;
        }
        let romfs = romfs.unwrap();
        let save = save.unwrap();
        let ids = crate::savefile::Ids::from_romfs(&romfs);
        let slot = crate::savefile::Slot::open(&save).expect("the test save opens");
        Some((ids, slot))
    }

    fn press(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        }
    }

    fn release(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    #[test]
    fn the_class_picker_lists_the_save_s_class_and_takes_a_choice() {
        let Some((ids, slot)) = real_data() else {
            return;
        };
        assert!(ids.texts_loaded, "the game's English names load");
        let mut units = slot.units(&ids);
        let Some(unit) = units
            .iter_mut()
            .find(|u| ids.classes.contains_key(&u.class) && !u.items.is_empty())
        else {
            panic!("the save has no unit with a named class and an item");
        };
        let original = unit.class;
        let mut class = original;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));

        let out = class_frame(&ctx, screen, Vec::new(), &mut class, &ids);
        let combo = tree(&out)
            .into_iter()
            .find(|(r, _, _)| r == "ComboBox")
            .expect("the picker is drawn")
            .2;
        let at = combo.center();
        class_frame(
            &ctx,
            screen,
            vec![egui::Event::PointerMoved(at), press(at)],
            &mut class,
            &ids,
        );
        class_frame(&ctx, screen, vec![release(at)], &mut class, &ids);
        // egui draws the ComboBox popup one frame after the click, so read the frame that holds it.
        let open = class_frame(&ctx, screen, Vec::new(), &mut class, &ids);

        let shown = tree(&open);
        let current = ids
            .classes
            .get(&original)
            .cloned()
            .expect("the save's class has a name");
        let listed = shown
            .iter()
            .filter(|(r, l, _)| r == "Button" && ids.classes.values().any(|n| n == l))
            .count();
        assert!(
            listed > 100,
            "the popup lists the save's classes, not a stub: {listed}"
        );
        assert!(
            shown.iter().any(|(r, l, _)| r == "Button" && *l == current),
            "the class the save stores is in the list: {current}"
        );

        let (label, rect) = shown
            .iter()
            .find(|(r, l, rect)| {
                r == "Button"
                    && !l.is_empty()
                    && *l != current
                    && rect.center().y > 30.0
                    && rect.center().y < 300.0
            })
            .map(|(_, l, r)| (l.clone(), *r))
            .expect("a visible class below the search field");
        class_frame(
            &ctx,
            screen,
            vec![egui::Event::PointerMoved(rect.center())],
            &mut class,
            &ids,
        );
        class_frame(&ctx, screen, vec![press(rect.center())], &mut class, &ids);
        class_frame(&ctx, screen, vec![release(rect.center())], &mut class, &ids);
        assert_eq!(
            ids.classes.get(&class).map(String::as_str),
            Some(label.as_str()),
            "clicking {label} writes a class with that name into the save record"
        );
        assert_ne!(class, original);
    }

    #[test]
    fn the_item_picker_lists_the_save_s_items_and_takes_a_choice() {
        let Some((ids, slot)) = real_data() else {
            return;
        };
        let mut units = slot.units(&ids);
        let Some(unit) = units.iter_mut().find(|u| !u.items.is_empty()) else {
            panic!("the save has no unit carrying an item");
        };
        let original = unit.items[0].1;
        let mut item = original;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 700.0));

        let out = item_frame(&ctx, screen, Vec::new(), &mut item, &ids);
        let combo = tree(&out)
            .into_iter()
            .find(|(r, _, _)| r == "ComboBox")
            .expect("the picker is drawn")
            .2;
        let at = combo.center();
        item_frame(
            &ctx,
            screen,
            vec![egui::Event::PointerMoved(at), press(at)],
            &mut item,
            &ids,
        );
        item_frame(&ctx, screen, vec![release(at)], &mut item, &ids);
        // Same frame offset as the class picker above.
        let open = item_frame(&ctx, screen, Vec::new(), &mut item, &ids);

        let shown = tree(&open);
        let listed = shown
            .iter()
            .filter(|(r, l, _)| r == "Button" && ids.items.values().any(|n| n == l))
            .count();
        assert!(listed > 50, "the popup lists the game's items: {listed}");

        let (label, rect) = shown
            .iter()
            .find(|(r, l, rect)| {
                r == "Button" && !l.is_empty() && rect.center().y > 30.0 && rect.center().y < 320.0
            })
            .map(|(_, l, r)| (l.clone(), *r))
            .expect("a visible item below the search field");
        item_frame(
            &ctx,
            screen,
            vec![egui::Event::PointerMoved(rect.center())],
            &mut item,
            &ids,
        );
        item_frame(&ctx, screen, vec![press(rect.center())], &mut item, &ids);
        item_frame(&ctx, screen, vec![release(rect.center())], &mut item, &ids);
        assert_eq!(
            ids.items.get(&item).map(String::as_str),
            Some(label.as_str()),
            "clicking {label} writes an item with that name into the save record"
        );
        assert_ne!(item, original, "the picker changed the item");
    }
}

#[cfg(test)]
mod bulk_tests {
    use super::*;

    fn unit(level: u8, exp: u8, max_hp: u16) -> Unit {
        Unit {
            at: 0,
            name: "Theodora".to_string(),
            class: 0,
            class_name: String::new(),
            stats_at: 0,
            stats: [1, 2, 3, 4, 5, 6, 7, 8, 9],
            level_at: 0,
            level,
            exp,
            max_hp,
            hp_width: 2,
            masteries: Vec::new(),
            classes: Vec::new(),
            items: Vec::new(),
            spells: Vec::new(),
        }
    }

    #[test]
    fn bulk_plan_validates_the_value_and_apply_writes_only_the_planned_units() {
        use std::collections::BTreeSet;
        let mut ids = crate::savefile::Ids::default();
        ids.classes.insert(0x100, "Myrmidon".into());
        ids.classes.insert(0x200, "Archer".into());
        let mut units = vec![unit(5, 10, 20), unit(7, 20, 30), unit(9, 30, 40)];
        units[0].name = "Theodora".into();
        units[1].name = "Cai".into();
        units[2].name = "Leda".into();
        units[0].class = 0x100;
        units[0].class_name = "Myrmidon".into();
        let mut selected = BTreeSet::new();
        selected.insert(0);
        selected.insert(2);
        let plan = bulk_plan(&units, &selected, BulkField::Level, 21, 0, "Level", &ids).unwrap();
        assert_eq!(plan.len(), 2);
        assert!(plan[0].line.contains("Theodora — Level: 5 → 21"));
        assert_eq!(apply_bulk_plan(&mut units, &plan, &ids), 2);
        assert_eq!(
            (units[0].level, units[1].level, units[2].level),
            (21, 7, 21)
        );
        let plan = bulk_plan(&units, &selected, BulkField::Class, 0, 0x200, "Class", &ids).unwrap();
        apply_bulk_plan(&mut units, &plan, &ids);
        assert_eq!(units[2].class, 0x200);
        assert_eq!(units[2].class_name, "Archer");
        assert_eq!(units[1].class_name, "");
        assert_eq!(
            apply_bulk_plan(&mut units, &[], &ids),
            0,
            "an empty plan writes nothing"
        );
        // Range and class checks refuse the whole plan before any write.
        assert!(bulk_plan(&units, &selected, BulkField::Level, 0, 0, "Level", &ids).is_err());
        assert!(bulk_plan(
            &units,
            &selected,
            BulkField::Exp,
            100,
            0,
            "Experience",
            &ids
        )
        .is_err());
        assert!(bulk_plan(&units, &selected, BulkField::Class, 0, 0x999, "Class", &ids).is_err());
        assert!(bulk_plan(
            &units,
            &BTreeSet::new(),
            BulkField::Level,
            5,
            0,
            "Level",
            &ids
        )
        .is_err());
        units[2].hp_width = 1;
        assert!(bulk_plan(&units, &selected, BulkField::MaxHp, 300, 0, "Max HP", &ids).is_err());
        assert!(bulk_plan(&units, &selected, BulkField::MaxHp, 255, 0, "Max HP", &ids).is_ok());
        let plan = bulk_plan(&units, &selected, BulkField::Stat(1), 99, 0, "Str", &ids).unwrap();
        apply_bulk_plan(&mut units, &plan, &ids);
        assert_eq!(units[0].stats[1], 99);
        assert_eq!(units[2].stats[1], 99);
        assert_eq!(units[1].stats[1], 2);
    }

    #[test]
    fn relocalizing_keeps_edited_values_and_swaps_only_names() {
        let mut state = Edits {
            units: vec![unit(9, 1, 20)],
            ..Edits::default()
        };
        state.units[0].at = 0x500;
        state.units[0].name = "Theodora (EN)".into();
        state.units[0].class_name = "Fighter".into();
        state.units[0].stats[0] = 42;
        let mut fresh = state.units.clone();
        fresh[0].name = "テオドラ".into();
        fresh[0].class_name = "戦士".into();
        fresh[0].stats[0] = 1;
        relocalize_state(&mut state, &fresh, None);
        assert_eq!(state.units[0].name, "テオドラ");
        assert_eq!(state.units[0].class_name, "戦士");
        assert_eq!(state.units[0].stats[0], 42, "an edited stat is kept");
        assert_eq!(state.units[0].level, 9);
        let before = state.clone();
        relocalize_state(&mut state, &fresh, None);
        assert_eq!(state, before, "relocalizing twice changes nothing more");
    }
}

/// A searchable choice of item, by the id names in the player's game data.
fn item_picker(
    ui: &mut egui::Ui,
    salt: impl std::hash::Hash + Copy + std::fmt::Debug,
    id: &mut u32,
    names: &std::collections::HashMap<u32, String>,
) {
    let current = names
        .get(id)
        .cloned()
        .unwrap_or_else(|| format!("item {id:08x}"));
    let filter_id = ui.make_persistent_id(("item-filter", salt));
    egui::ComboBox::from_id_salt(salt)
        .selected_text(current)
        .width(260.0)
        .height(320.0)
        .show_ui(ui, |ui| {
            let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id).unwrap_or_default());
            ui.add(
                egui::TextEdit::singleline(&mut filter)
                    .hint_text(crate::i18n::tr("search"))
                    .desired_width(240.0),
            );
            ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
            let f = filter.to_lowercase();
            let mut shown: Vec<(&u32, &String)> = names
                .iter()
                .filter(|(_, n)| f.is_empty() || n.to_lowercase().contains(&f))
                .collect();
            shown.sort_by(|a, b| a.1.cmp(b.1));
            for (k, n) in shown.into_iter().take(300) {
                if ui.selectable_label(k == id, n).clicked() {
                    *id = *k;
                }
            }
        });
}
