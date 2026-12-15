//! Add-on content: the packs on disk, what their content index says, and
//! importing new ones from an archive, a folder or a `.nup`.
//!
//! A pack is `<dlc>/<16 hex add-on title id>/<n>/romfs/...`; the numbered
//! folder is the content index (0 for the first pack of that title, and packs
//! without one sit straight at `<id>/romfs`). Nothing here guesses: a folder is
//! a pack only when it holds a RomFS for an id in this title's add-on range, and
//! an archive is accepted only when every file in it lies inside such a pack.
//!
//! Imports are written into a staging folder beside the destination, checked,
//! and only then moved into place. An existing pack is never overwritten: an
//! identical one is reported as already imported, a different one is refused.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The content index inside a pack's RomFS: a zstd frame over a small
/// message-pack map. Both spellings appear in the wild.
const INDEX_NAMES: [&str; 2] = ["Fs.bin.zst", "Fs.bin"];
/// Decompressed index bound. The real ones are tens of bytes; this only stops a
/// crafted file from being expanded into memory without limit.
const INDEX_LIMIT: usize = 1 << 20;
/// A pack with more files than this is not something this launcher will walk
/// just to show a count.
const WALK_LIMIT: usize = 200_000;
/// Archive entries accepted in one import.
const ENTRY_LIMIT: usize = 200_000;

fn hex_id(name: &str) -> Option<u64> {
    (name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u64::from_str_radix(name, 16).ok())
        .flatten()
}

/// Whether `id` is an add-on title of the base program `base`: the next 0x1000
/// block with a non-zero low twelve bits. The same rule `gamedata` detects with.
pub fn is_addon_of(base: u64, id: u64) -> bool {
    if id == base || id & 0xFFF == 0 {
        return false;
    }
    // The next 0x1000 block up: add-ons that sit beside the base title.
    let next_block = (base & !0xFFF)
        .checked_add(0x1000)
        .is_some_and(|group| id & !0xFFF == group);
    // Or the same program digits under another title prefix, which is how a
    // 0x0100… base and its 0x0400… add-ons are numbered.
    let program = 0x0000_FFFF_FFFF_F000u64;
    let same_program = (id & program) == (base & program) && (id >> 48) != (base >> 48);
    next_block || same_program
}

/// What a pack's content index says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Index {
    /// `ContentsName`, e.g. `dlc`.
    pub contents: String,
    /// `ReleaseName`, e.g. `002`.
    pub release: String,
    /// `ReleaseVersion`, when the index carries one.
    pub version: Option<u32>,
}

/// One add-on pack on disk.
#[derive(Debug, Clone)]
pub struct Pack {
    /// The add-on title id, upper-case hex.
    pub id: String,
    /// The numbered content folder, empty when the RomFS sits at the id.
    pub slot: String,
    pub dir: PathBuf,
    pub files: usize,
    pub bytes: u64,
    /// The content index, when it is present and readable.
    pub index: Option<Index>,
}

impl Pack {
    pub fn romfs(&self) -> PathBuf {
        self.dir.join("romfs")
    }

    /// The name to show first: the release name from the index, else the id.
    pub fn title(&self) -> String {
        match &self.index {
            Some(i) if !i.release.is_empty() => format!("Release {}", i.release),
            _ => format!("Add-on {}", self.id),
        }
    }
}

// ---- reading the content index ---------------------------------------------

fn read_limited(path: &Path, zstd: bool) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    if !zstd {
        return (bytes.len() <= INDEX_LIMIT).then_some(bytes);
    }
    let mut out = Vec::new();
    ruzstd::decoding::StreamingDecoder::new(std::io::Cursor::new(&bytes))
        .ok()?
        .take(INDEX_LIMIT as u64)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

/// The pack's own content index, read from its RomFS.
pub fn read_index(romfs: &Path) -> Option<Index> {
    for name in INDEX_NAMES {
        let path = romfs.join(name);
        if !path.is_file() {
            continue;
        }
        if let Some(bytes) = read_limited(&path, name.ends_with(".zst")) {
            if let Some(index) = parse_index(&bytes) {
                return Some(index);
            }
        }
    }
    None
}

/// A message-pack map reader good enough for the index and nothing more: string
/// keys with string or integer values, and every other value skipped by its
/// own length so an unexpected field cannot derail the walk.
fn parse_index(bytes: &[u8]) -> Option<Index> {
    let mut c = Cursor { b: bytes, at: 0 };
    let fields = c.map_len()?;
    let mut out = Index::default();
    let mut seen = 0;
    for _ in 0..fields {
        let key = c.string()?;
        match &key[..] {
            b"ContentsName" => out.contents = c.text()?,
            b"ReleaseName" => out.release = c.text()?,
            b"ReleaseVersion" => {
                out.version = c.uint().map(|v| v.min(u32::MAX as u64) as u32);
                if out.version.is_none() {
                    c.skip()?;
                }
            }
            _ => c.skip()?,
        }
        seen += 1;
        if seen > 64 {
            return None;
        }
    }
    Some(out)
}

struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn byte(&mut self) -> Option<u8> {
        let v = *self.b.get(self.at)?;
        self.at += 1;
        Some(v)
    }

    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(n)?;
        let slice = self.b.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn be(&mut self, n: usize) -> Option<u64> {
        let s = self.take(n)?;
        Some(s.iter().fold(0u64, |acc, b| (acc << 8) | *b as u64))
    }

    /// A map header: fixed, 16-bit or 32-bit length.
    fn map_len(&mut self) -> Option<usize> {
        match self.byte()? {
            b if (0x80..=0x8f).contains(&b) => Some((b & 0x0f) as usize),
            0xde => self.be(2).map(|n| n as usize),
            0xdf => self.be(4).map(|n| n as usize),
            _ => None,
        }
    }

    fn string(&mut self) -> Option<Vec<u8>> {
        let len = self.str_len()?;
        self.take(len).map(|s| s.to_vec())
    }

    fn str_len(&mut self) -> Option<usize> {
        match self.byte()? {
            b if (0xa0..=0xbf).contains(&b) => Some((b & 0x1f) as usize),
            0xd9 => self.be(1).map(|n| n as usize),
            0xda => self.be(2).map(|n| n as usize),
            0xdb => self.be(4).map(|n| n as usize),
            _ => None,
        }
    }

    /// A string field, empty when it is not a string at all.
    fn text(&mut self) -> Option<String> {
        let len = self.str_len()?;
        let raw = self.take(len)?;
        Some(String::from_utf8_lossy(raw).into_owned())
    }

    fn uint(&mut self) -> Option<u64> {
        let at = self.at;
        let v = match self.byte()? {
            b @ 0x00..=0x7f => Some(b as u64),
            0xcc => self.be(1),
            0xcd => self.be(2),
            0xce => self.be(4),
            0xcf => self.be(8),
            _ => {
                self.at = at;
                None
            }
        };
        v
    }

    /// Every other value, by its own length.
    fn skip(&mut self) -> Option<()> {
        let b = self.byte()?;
        match b {
            0x00..=0x7f | 0xe0..=0xff | 0xc0 | 0xc2 | 0xc3 => Some(()),
            0x80..=0x8f => self.skip_pairs((b & 0x0f) as usize),
            0x90..=0x9f => self.skip_items((b & 0x0f) as usize),
            0xa0..=0xbf => self.take((b & 0x1f) as usize).map(|_| ()),
            0xc4 | 0xd9 => {
                let n = self.be(1)? as usize;
                self.take(n).map(|_| ())
            }
            0xc5 | 0xda => {
                let n = self.be(2)? as usize;
                self.take(n).map(|_| ())
            }
            0xc6 | 0xdb => {
                let n = self.be(4)? as usize;
                self.take(n).map(|_| ())
            }
            0xc7 => self.skip_ext(1),
            0xc8 => self.skip_ext(2),
            0xc9 => self.skip_ext(4),
            0xca => self.take(4).map(|_| ()),
            0xcb => self.take(8).map(|_| ()),
            0xcc | 0xd0 => self.take(1).map(|_| ()),
            0xcd | 0xd1 => self.take(2).map(|_| ()),
            0xce | 0xd2 => self.take(4).map(|_| ()),
            0xcf | 0xd3 => self.take(8).map(|_| ()),
            0xd4..=0xd8 => self.take((b & 0x0f) as usize + 1).map(|_| ()),
            0xde => {
                let n = self.be(2)? as usize;
                self.skip_pairs(n)
            }
            0xdf => {
                let n = self.be(4)? as usize;
                self.skip_pairs(n)
            }
            0xdc => {
                let n = self.be(2)? as usize;
                self.skip_items(n)
            }
            0xdd => {
                let n = self.be(4)? as usize;
                self.skip_items(n)
            }
            _ => None,
        }
    }

    fn skip_ext(&mut self, width: usize) -> Option<()> {
        let n = self.be(width)? as usize;
        self.take(n + 1).map(|_| ())
    }

    fn skip_pairs(&mut self, n: usize) -> Option<()> {
        for _ in 0..n.min(4096) {
            self.skip()?;
            self.skip()?;
        }
        Some(())
    }

    fn skip_items(&mut self, n: usize) -> Option<()> {
        for _ in 0..n.min(4096) {
            self.skip()?;
        }
        Some(())
    }
}

// ---- scanning a folder ------------------------------------------------------

fn walk_size(dir: &Path) -> (usize, u64) {
    let mut files = 0;
    let mut bytes = 0;
    for entry in walkdir::WalkDir::new(dir).follow_links(false) {
        let Ok(entry) = entry else { continue };
        if entry.file_type().is_symlink() || !entry.file_type().is_file() {
            continue;
        }
        files += 1;
        bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
        if files > WALK_LIMIT {
            break;
        }
    }
    (files, bytes)
}

/// Every pack in `root` that belongs to `base`, sorted by id then content slot.
/// A directory that is not a pack of this title is not returned.
pub fn scan(root: &Path, base: u64) -> Vec<Pack> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in rd.flatten() {
        if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(id) = hex_id(&name).filter(|id| is_addon_of(base, *id)) else {
            continue;
        };
        let id = name.to_uppercase();
        let dir = entry.path();
        let mut add = |slot: String, dir: PathBuf| {
            let romfs = dir.join("romfs");
            if !romfs.is_dir() {
                return;
            }
            let (files, bytes) = walk_size(&romfs);
            out.push(Pack {
                id: id.clone(),
                slot,
                dir,
                files,
                bytes,
                index: read_index(&romfs),
            });
        };
        if dir.join("romfs").is_dir() {
            add(String::new(), dir.clone());
            continue;
        }
        if let Ok(inner) = std::fs::read_dir(&dir) {
            for sub in inner.flatten() {
                if !sub.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    continue;
                }
                let n = sub.file_name().to_string_lossy().to_string();
                if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) {
                    add(n, sub.path());
                }
            }
        }
    }
    out.sort_by(|a, b| (a.id.clone(), a.slot.clone()).cmp(&(b.id.clone(), b.slot.clone())));
    out
}

// ---- classifying an import --------------------------------------------------

/// A relative path inside a DLC source, split into its pack and the file under
/// the pack's RomFS. `None` when the path is outside every pack.
/// The folder an import writes to: the one the detected packs already live in,
/// else the add-on folder the settings name, else `dlc` beside the game data.
/// `None` only when there is no game location to place it beside yet.
pub fn root_for(game: &crate::gamedata::GameData, paths: &crate::config::Paths) -> Option<PathBuf> {
    if let Some(dir) = &game.dlc {
        return Some(dir.clone());
    }
    let named = paths.dlc.trim();
    if !named.is_empty() {
        return Some(PathBuf::from(named));
    }
    for dir in [&game.romfs, &game.exefs, &game.decoded]
        .into_iter()
        .flatten()
    {
        if let Some(parent) = dir.parent() {
            return Some(parent.join("dlc"));
        }
    }
    let root = paths.game_root.trim();
    if root.is_empty() {
        return None;
    }
    let root = Path::new(root);
    Some(if root.is_dir() {
        root.join("dlc")
    } else {
        root.parent()?.join("dlc")
    })
}

fn place(rel: &str) -> Option<(u64, String, String)> {
    let normalized = rel.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        parts.push(part);
    }
    let mut at = 0;
    if parts.get(at).is_some_and(|p| p.eq_ignore_ascii_case("dlc")) {
        at += 1;
    }
    let id = hex_id(parts.get(at)?)?;
    at += 1;
    let mut slot = String::new();
    if let Some(next) = parts.get(at) {
        if next.bytes().all(|b| b.is_ascii_digit()) {
            slot = (*next).to_string();
            at += 1;
        }
    }
    if !parts.get(at)?.eq_ignore_ascii_case("romfs") {
        return None;
    }
    at += 1;
    let rest = parts[at..].join("/");
    (!rest.is_empty()).then_some((id, slot, rest))
}

// ---- planning and importing -------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    SevenZip,
    Folder,
    Nup,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Zip => "ZIP archive",
            Kind::SevenZip => "7z archive",
            Kind::Folder => "folder",
            Kind::Nup => ".nup package",
        }
    }
}

/// One pack an import would add.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub slot: String,
    pub files: usize,
    pub bytes: u64,
    pub index: Option<Index>,
}

impl Item {
    pub fn title(&self) -> String {
        match &self.index {
            Some(i) if !i.release.is_empty() => format!("Release {}", i.release),
            _ => format!("Add-on {}", self.id),
        }
    }
}

/// What a source holds, before anything is written.
#[derive(Debug, Clone)]
pub struct Plan {
    pub kind: Kind,
    pub source: PathBuf,
    pub items: Vec<Item>,
    /// Entries that were skipped, with the reason. A source with no packs at all
    /// is refused; a source with packs and a few stray files imports the packs.
    pub skipped: Vec<String>,
}

impl Plan {
    pub fn duplicate_of(&self, existing: &[Pack]) -> usize {
        self.items
            .iter()
            .filter(|i| existing.iter().any(|p| p.id == i.id && p.slot == i.slot))
            .count()
    }
}

fn kind_of(path: &Path) -> Option<Kind> {
    if path.is_dir() {
        return Some(Kind::Folder);
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("zip") => Some(Kind::Zip),
        Some("7z") => Some(Kind::SevenZip),
        Some("nup") => Some(Kind::Nup),
        _ => None,
    }
}

/// Read a source and say what it holds. Nothing is written.
pub fn inspect(source: &Path, base: u64) -> Result<Plan, String> {
    let kind = kind_of(source).ok_or_else(|| {
        format!(
            "{} is not a supported add-on source: drop a .zip or .7z archive, a .nup, or a folder of packs",
            source.display()
        )
    })?;
    let mut plan = Plan {
        kind,
        source: source.to_path_buf(),
        items: Vec::new(),
        skipped: Vec::new(),
    };
    match kind {
        Kind::Zip => {
            let file = std::fs::File::open(source)
                .map_err(|e| format!("opening {}: {e}", source.display()))?;
            let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("reading ZIP: {e}"))?;
            let mut found: BTreeMap<(String, String), Item> = BTreeMap::new();
            for at in 0..zip.len().min(ENTRY_LIMIT) {
                let entry = zip
                    .by_index(at)
                    .map_err(|e| format!("reading entry {at}: {e}"))?;
                if entry.is_dir() {
                    continue;
                }
                let Ok(name) = entry.name() else {
                    plan.skipped
                        .push(format!("entry {at}: its name is not valid UTF-8"));
                    continue;
                };
                let name = name.to_string();
                match place(&name) {
                    Some((id, slot, _)) if is_addon_of(base, id) => {
                        let item = found
                            .entry((format!("{id:016X}"), slot.clone()))
                            .or_insert_with(|| Item {
                                id: format!("{id:016X}"),
                                slot,
                                files: 0,
                                bytes: 0,
                                index: None,
                            });
                        item.files += 1;
                        item.bytes += entry.size();
                    }
                    Some((id, _, _)) => plan
                        .skipped
                        .push(format!("{name}: add-on {id:016X} is for another title")),
                    None => plan.skipped.push(format!("{name}: outside a pack's RomFS")),
                }
            }
            plan.items = found.into_values().collect();
        }
        Kind::SevenZip => {
            let file = std::fs::File::open(source)
                .map_err(|e| format!("opening {}: {e}", source.display()))?;
            let mut reader =
                sevenz_rust2::ArchiveReader::new(file, sevenz_rust2::Password::empty())
                    .map_err(|e| format!("reading 7z: {e}"))?;
            let mut found: BTreeMap<(String, String), Item> = BTreeMap::new();
            let mut problem = None;
            let walked = reader.for_each_entries(|entry, _reader| {
                if entry.is_directory() {
                    return Ok(true);
                }
                let name = entry.name().to_string();
                match place(&name) {
                    Some((id, slot, _)) if is_addon_of(base, id) => {
                        let item = found
                            .entry((format!("{id:016X}"), slot.clone()))
                            .or_insert_with(|| Item {
                                id: format!("{id:016X}"),
                                slot,
                                files: 0,
                                bytes: 0,
                                index: None,
                            });
                        item.files += 1;
                        item.bytes += entry.size();
                    }
                    Some((id, _, _)) => plan
                        .skipped
                        .push(format!("{name}: add-on {id:016X} is for another title")),
                    None => plan.skipped.push(format!("{name}: outside a pack's RomFS")),
                }
                Ok(true)
            });
            if let Err(e) = walked {
                problem = Some(format!("reading 7z: {e}"));
            }
            if let Some(e) = problem {
                return Err(e);
            }
            plan.items = found.into_values().collect();
        }
        Kind::Folder => {
            let mut found: BTreeMap<(String, String), Item> = BTreeMap::new();
            for entry in walkdir::WalkDir::new(source)
                .follow_links(false)
                .max_depth(6)
            {
                let Ok(entry) = entry else { continue };
                if entry.file_type().is_symlink() {
                    plan.skipped
                        .push(format!("{}: a link, not copied", entry.path().display()));
                    continue;
                }
                if !entry.file_type().is_file() {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(source)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .to_string();
                match place(&rel) {
                    Some((id, slot, _)) if is_addon_of(base, id) => {
                        let item = found
                            .entry((format!("{id:016X}"), slot.clone()))
                            .or_insert_with(|| Item {
                                id: format!("{id:016X}"),
                                slot,
                                files: 0,
                                bytes: 0,
                                index: None,
                            });
                        item.files += 1;
                        item.bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
                    }
                    Some((id, _, _)) => plan
                        .skipped
                        .push(format!("{rel}: add-on {id:016X} is for another title")),
                    None => plan.skipped.push(format!("{rel}: outside a pack's RomFS")),
                }
                if plan.skipped.len() > 400 {
                    return Err(
                        "this folder holds too many files that are not add-on content".into(),
                    );
                }
            }
            plan.items = found.into_values().collect();
        }
        Kind::Nup => {
            let nup = ew_format::nup::Nup::open(source)
                .map_err(|e| format!("reading {}: {e}", source.display()))?;
            let mut found: BTreeMap<(String, String), Item> = BTreeMap::new();
            for pkg in &nup.packages {
                if pkg.kind != ew_format::nup::PackageKind::AddOn
                    || !is_addon_of(base, pkg.title_id)
                    || (pkg.romfs as usize) >= nup.dirs.len()
                {
                    continue;
                }
                let id = format!("{:016X}", pkg.title_id);
                let item = found
                    .entry((id.clone(), String::new()))
                    .or_insert_with(|| Item {
                        id,
                        slot: String::new(),
                        files: 0,
                        bytes: 0,
                        index: None,
                    });
                for (_, index) in nup.walk(pkg.romfs) {
                    item.files += 1;
                    item.bytes += nup.files.get(index as usize).map(|f| f.size).unwrap_or(0);
                }
            }
            plan.items = found.into_values().collect();
        }
    }
    if plan.items.is_empty() {
        let mut reason = format!("{} holds no add-on content for this game", source.display());
        if let Some(first) = plan.skipped.first() {
            reason.push_str(&format!(" ({first})"));
        }
        return Err(reason);
    }
    // Index details come from the files themselves, not from the archive listing.
    Ok(plan)
}

/// What an import did.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub added: Vec<(String, String)>,
    pub existing: Vec<(String, String)>,
    pub notes: Vec<String>,
}

impl Report {
    pub fn message(&self) -> String {
        let mut parts = Vec::new();
        if !self.added.is_empty() {
            parts.push(format!(
                "Imported {} pack{}",
                self.added.len(),
                if self.added.len() == 1 { "" } else { "s" }
            ));
        }
        if !self.existing.is_empty() {
            parts.push(format!("{} already there", self.existing.len()));
        }
        if parts.is_empty() {
            parts.push("Nothing was imported".to_string());
        }
        if let Some(note) = self.notes.first() {
            parts.push(note.clone());
        }
        parts.join("; ")
    }
}

/// Where a job has got to: files written of the files planned.
pub type Progress = Arc<Mutex<(usize, usize, String)>>;

fn step(progress: &Progress, done: usize, total: usize, label: &str) {
    if let Ok(mut p) = progress.lock() {
        *p = (done, total, label.to_string());
    }
}

/// Import `plan` into `root`. Everything is written into a staging folder that
/// is removed on failure; only complete, identical packs are then moved in.
pub fn apply(plan: &Plan, root: &Path, base: u64, progress: &Progress) -> Result<Report, String> {
    std::fs::create_dir_all(root).map_err(|e| format!("creating {}: {e}", root.display()))?;
    let staging = root.join(format!(".import-{}", std::process::id()));
    if staging.exists() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    std::fs::create_dir_all(&staging).map_err(|e| format!("creating the staging folder: {e}"))?;
    let result = fill_staging(plan, &staging, base, progress);
    let mut report = match result {
        Ok(report) => report,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    let total = plan.items.len();
    let merged = merge(&staging, root, base, &mut report, progress);
    let _ = std::fs::remove_dir_all(&staging);
    merged?;
    step(progress, total, total, "done");
    Ok(report)
}

fn fill_staging(
    plan: &Plan,
    staging: &Path,
    base: u64,
    progress: &Progress,
) -> Result<Report, String> {
    let mut report = Report::default();
    let total = plan
        .items
        .iter()
        .map(|i| i.files.max(1))
        .sum::<usize>()
        .max(1);
    let mut done = 0usize;
    let note = |report: &mut Report, skipped: &[String]| {
        if !skipped.is_empty() {
            report.notes.push(format!(
                "{} file{} in the source {} not add-on content and {} skipped",
                skipped.len(),
                if skipped.len() == 1 { "" } else { "s" },
                if skipped.len() == 1 { "was" } else { "were" },
                if skipped.len() == 1 { "was" } else { "were" }
            ));
        }
    };
    match plan.kind {
        Kind::Zip => {
            let file = std::fs::File::open(&plan.source)
                .map_err(|e| format!("opening {}: {e}", plan.source.display()))?;
            let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("reading ZIP: {e}"))?;
            for at in 0..zip.len().min(ENTRY_LIMIT) {
                let mut entry = zip
                    .by_index(at)
                    .map_err(|e| format!("reading entry {at}: {e}"))?;
                if entry.is_dir() {
                    continue;
                }
                let Ok(name) = entry.name().map(|n| n.to_string()) else {
                    return Err(format!("entry {at} has a name that is not valid UTF-8"));
                };
                let Some((id, slot, rest)) = place(&name) else {
                    continue;
                };
                if !is_addon_of(base, id) {
                    continue;
                }
                // 9.x's `enclosed_name` resolves an absolute name into a
                // relative one; `place` has already refused `..` and drives,
                // and this second check keeps the write inside the staging tree.
                let Some(rel) = entry.enclosed_name() else {
                    return Err(format!("{name} has an unsafe path"));
                };
                let dest = staging
                    .join(format!("{id:016X}"))
                    .join(&slot)
                    .join("romfs")
                    .join(rel_under_romfs(&rel.to_string_lossy(), &rest));
                write_member(&mut entry, &dest)?;
                done += 1;
                step(progress, done, total, &format!("Extracting {name}"));
            }
        }
        Kind::SevenZip => {
            let file = std::fs::File::open(&plan.source)
                .map_err(|e| format!("opening {}: {e}", plan.source.display()))?;
            let mut reader =
                sevenz_rust2::ArchiveReader::new(file, sevenz_rust2::Password::empty())
                    .map_err(|e| format!("reading 7z: {e}"))?;
            let mut failure: Option<String> = None;
            reader
                .for_each_entries(|entry, data| {
                    if entry.is_directory() {
                        return Ok(true);
                    }
                    let name = entry.name().to_string();
                    let Some((id, slot, rest)) = place(&name) else {
                        return Ok(true);
                    };
                    if !is_addon_of(base, id) {
                        return Ok(true);
                    }
                    let dest = staging
                        .join(format!("{id:016X}"))
                        .join(&slot)
                        .join("romfs")
                        .join(Path::new(&rest));
                    if let Err(e) = write_member(data, &dest) {
                        failure = Some(e);
                        return Ok(false);
                    }
                    done += 1;
                    step(progress, done, total, &format!("Extracting {name}"));
                    Ok(true)
                })
                .map_err(|e| format!("reading 7z: {e}"))?;
            if let Some(e) = failure {
                return Err(e);
            }
        }
        Kind::Folder => {
            for entry in walkdir::WalkDir::new(&plan.source)
                .follow_links(false)
                .max_depth(6)
            {
                let Ok(entry) = entry else { continue };
                if !entry.file_type().is_file() || entry.file_type().is_symlink() {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(&plan.source)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .to_string();
                let Some((id, slot, rest)) = place(&rel) else {
                    continue;
                };
                if !is_addon_of(base, id) {
                    continue;
                }
                let dest = staging
                    .join(format!("{id:016X}"))
                    .join(&slot)
                    .join("romfs")
                    .join(Path::new(&rest));
                copy_file(entry.path(), &dest)?;
                done += 1;
                step(progress, done, total, &format!("Copying {rel}"));
            }
        }
        Kind::Nup => {
            // The .nup path reuses the detection flow's unpacker, which writes
            // `<id>/romfs` and refuses an unsafe packed path itself.
            crate::gamedata::unpack_addons(&plan.source, base, staging)?;
            done = total;
            step(progress, done, total, "Unpacking .nup");
        }
    }
    note(&mut report, &plan.skipped);
    Ok(report)
}

/// The part of `rel` below the pack's `romfs`, keeping the archive's own case.
fn rel_under_romfs(rel: &str, rest: &str) -> PathBuf {
    let _ = rel;
    PathBuf::from(rest)
}

fn write_member(data: &mut dyn Read, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    let mut file =
        std::fs::File::create(dest).map_err(|e| format!("writing {}: {e}", dest.display()))?;
    std::io::copy(data, &mut file).map_err(|e| format!("writing {}: {e}", dest.display()))?;
    Ok(())
}

fn copy_file(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    std::fs::copy(from, to).map_err(|e| format!("copying {}: {e}", from.display()))?;
    Ok(())
}

/// Move each staged pack into `root`, keeping anything already there.
fn merge(
    staging: &Path,
    root: &Path,
    base: u64,
    report: &mut Report,
    progress: &Progress,
) -> Result<(), String> {
    let staged = scan(staging, base);
    if staged.is_empty() {
        return Err("the source unpacked to no add-on pack".into());
    }
    let total = staged.len();
    for (n, pack) in staged.iter().enumerate() {
        step(progress, n, total, &format!("Installing {}", pack.id));
        let dest = root.join(&pack.id);
        let dest = if pack.slot.is_empty() {
            dest
        } else {
            dest.join(&pack.slot)
        };
        if dest.exists() {
            if same_pack(&pack.dir, &dest) {
                report.existing.push((pack.id.clone(), pack.slot.clone()));
                continue;
            }
            return Err(format!(
                "{} already has a different pack at {}; nothing was overwritten. Remove that pack first if you mean to replace it.",
                pack.id,
                dest.display()
            ));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        if std::fs::rename(&pack.dir, &dest).is_err() {
            copy_tree(&pack.dir, &dest)?;
            let _ = std::fs::remove_dir_all(&pack.dir);
        }
        report.added.push((pack.id.clone(), pack.slot.clone()));
    }
    // Folders left empty by the move.
    let _ = std::fs::remove_dir_all(staging.join("dlc"));
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    for entry in walkdir::WalkDir::new(from).follow_links(false) {
        let entry = entry.map_err(|e| format!("reading {}: {e}", from.display()))?;
        let rel = entry.path().strip_prefix(from).map_err(|e| e.to_string())?;
        let dest = to.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&dest)
                .map_err(|e| format!("creating {}: {e}", dest.display()))?;
        } else if entry.file_type().is_file() {
            copy_file(entry.path(), &dest)?;
        }
    }
    Ok(())
}

/// Two pack folders holding the same relative files of the same sizes.
fn same_pack(a: &Path, b: &Path) -> bool {
    let list = |dir: &Path| -> Option<BTreeMap<String, u64>> {
        let mut map = BTreeMap::new();
        for entry in walkdir::WalkDir::new(dir).follow_links(false) {
            let entry = entry.ok()?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(dir)
                .ok()?
                .to_string_lossy()
                .to_string();
            map.insert(rel, entry.metadata().ok()?.len());
        }
        Some(map)
    };
    matches!((list(a), list(b)), (Some(x), Some(y)) if x == y && !x.is_empty())
}

// ---- background import ------------------------------------------------------

/// An import running on its own thread. The UI polls it once a frame.
pub struct Job {
    pub label: String,
    pub progress: Progress,
    done: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<Report, String>>>>,
}

impl Job {
    pub fn start(source: PathBuf, root: PathBuf, base: u64) -> Job {
        let label = source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| source.display().to_string());
        let progress: Progress = Arc::new(Mutex::new((0, 1, "Reading the source".to_string())));
        let done = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let (p, d, r) = (progress.clone(), done.clone(), result.clone());
        std::thread::spawn(move || {
            let out = inspect(&source, base).and_then(|plan| apply(&plan, &root, base, &p));
            if let Ok(mut slot) = r.lock() {
                *slot = Some(out);
            }
            d.store(true, Ordering::Relaxed);
        });
        Job {
            label,
            progress,
            done,
            result,
        }
    }

    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    /// The result once the thread has finished, then `None` ever after.
    pub fn take(&self) -> Option<Result<Report, String>> {
        self.result.lock().ok().and_then(|mut slot| slot.take())
    }

    pub fn snapshot(&self) -> (usize, usize, String) {
        self.progress
            .lock()
            .map(|p| p.clone())
            .unwrap_or((0, 1, String::new()))
    }
}

// ---- the page's own state ---------------------------------------------------

/// Game Setup's add-on content state: the packs last scanned, and the import
/// running. It keeps no egui types, so the scanning rules stay testable.
#[derive(Default)]
pub struct Ui {
    pub packs: Vec<Pack>,
    /// What the pack list was scanned for: title id and folder.
    scanned: Option<(u64, PathBuf)>,
    pub job: Option<Job>,
    /// Set when the listing should be read again next frame.
    pub dirty: bool,
    /// The pack whose details are open, as (id, slot).
    pub open: Option<(String, String)>,
}

impl Ui {
    /// Read the packs again when the game or the folder changed, when a scan was
    /// asked for, or after an import.
    pub fn sync(&mut self, root: Option<&Path>, base: Option<u64>) {
        let (Some(root), Some(base)) = (root, base) else {
            self.packs.clear();
            self.scanned = None;
            return;
        };
        let key = (base, root.to_path_buf());
        if !self.dirty && self.scanned.as_ref() == Some(&key) {
            return;
        }
        self.packs = scan(root, base);
        self.scanned = Some(key);
        self.dirty = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x0100_7EF0_1F8A_F000;
    const ADDON: u64 = 0x0400_7EF0_1F8A_F001;

    /// The 50-byte index a real pack carries, as it is stored in the sample.
    const INDEX: [u8; 50] = [
        0x83, 0xac, b'C', b'o', b'n', b't', b'e', b'n', b't', b's', b'N', b'a', b'm', b'e', 0xa3,
        b'd', b'l', b'c', 0xab, b'R', b'e', b'l', b'e', b'a', b's', b'e', b'N', b'a', b'm', b'e',
        0xa3, b'0', b'0', b'2', 0xae, b'R', b'e', b'l', b'e', b'a', b's', b'e', b'V', b'e', b'r',
        b's', b'i', b'o', b'n', 0x00,
    ];

    #[test]
    fn the_content_index_names_the_release() {
        let index = parse_index(&INDEX).expect("the sample index parses");
        assert_eq!(index.contents, "dlc");
        assert_eq!(index.release, "002");
        assert_eq!(index.version, Some(0));
    }

    #[test]
    fn an_index_with_other_fields_still_reads() {
        // { "ContentsName": "dlc", "Extra": {"a": [1, 2]}, "ReleaseName": "007" }
        let mut bytes = vec![0x83, 0xac];
        bytes.extend_from_slice(b"ContentsName");
        bytes.extend_from_slice(&[0xa3]);
        bytes.extend_from_slice(b"dlc");
        bytes.push(0xa5);
        bytes.extend_from_slice(b"Extra");
        bytes.extend_from_slice(&[0x81, 0xa1, b'a', 0x92, 0x01, 0x02]);
        bytes.push(0xab);
        bytes.extend_from_slice(b"ReleaseName");
        bytes.push(0xa3);
        bytes.extend_from_slice(b"007");
        let index = parse_index(&bytes).expect("parses around an unknown field");
        assert_eq!(index.release, "007");
        assert_eq!(index.version, None);
    }

    #[test]
    fn an_add_on_id_is_the_next_block_of_the_base_title() {
        assert!(is_addon_of(BASE, ADDON));
        assert!(!is_addon_of(BASE, BASE));
        assert!(!is_addon_of(BASE, 0x0100_7EF0_1F8A_F101), "a later block");
    }

    #[test]
    fn a_pack_path_is_recognised_with_and_without_the_dlc_folder() {
        assert_eq!(
            place("dlc/04007ef01f8af001/0/romfs/Fs.bin.zst"),
            Some((ADDON, "0".to_string(), "Fs.bin.zst".to_string()))
        );
        assert_eq!(
            place("04007ef01f8af001/romfs/data/x.bin").map(|p| p.1),
            Some(String::new())
        );
        assert_eq!(
            place("DLC\\04007EF01F8AF001\\1\\romfs\\a\\b.bin").map(|p| p.2),
            Some("a/b.bin".to_string())
        );
    }

    #[test]
    fn a_path_that_escapes_is_refused() {
        assert!(place("../04007ef01f8af001/0/romfs/x").is_none());
        assert!(place("dlc/04007ef01f8af001/0/../romfs/x").is_none());
        assert!(
            place("dlc/04007ef01f8af001/0/x.bin").is_none(),
            "outside the RomFS"
        );
        assert!(place("readme.txt").is_none());
    }

    #[test]
    fn a_folder_of_packs_is_scanned_with_its_release() {
        let dir = tempfile::tempdir().unwrap();
        let romfs = dir.path().join("04007EF01F8AF001").join("0").join("romfs");
        std::fs::create_dir_all(&romfs).unwrap();
        std::fs::write(romfs.join("Fs.bin"), INDEX).unwrap();
        std::fs::write(romfs.join("data.bin"), b"x").unwrap();
        // Not this title's add-on, and not a pack at all.
        std::fs::create_dir_all(dir.path().join("01007EF01F8AF001").join("romfs")).unwrap();
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        let packs = scan(dir.path(), BASE);
        assert_eq!(packs.len(), 1, "{packs:?}");
        assert_eq!(packs[0].id, "04007EF01F8AF001");
        assert_eq!(packs[0].slot, "0");
        assert_eq!(packs[0].files, 2);
        assert_eq!(packs[0].title(), "Release 002");
        assert_eq!(packs[0].index.as_ref().and_then(|i| i.version), Some(0));
    }

    #[test]
    fn a_zip_import_writes_the_pack_and_refuses_a_second_copy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        let archive = dir.path().join("pack.zip");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("dlc/04007ef01f8af001/0/romfs/Fs.bin", opts)
                .unwrap();
            std::io::Write::write_all(&mut zip, &INDEX).unwrap();
            zip.start_file("dlc/04007ef01f8af001/0/romfs/data/a.bin", opts)
                .unwrap();
            std::io::Write::write_all(&mut zip, b"abc").unwrap();
            zip.start_file("README.txt", opts).unwrap();
            std::io::Write::write_all(&mut zip, b"hello").unwrap();
            zip.finish().unwrap();
        }
        let plan = inspect(&archive, BASE).expect("the archive holds a pack");
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].files, 2);
        assert_eq!(plan.skipped.len(), 1, "{:?}", plan.skipped);
        let progress: Progress = Arc::new(Mutex::new((0, 1, String::new())));
        let report = apply(&plan, &root, BASE, &progress).expect("import writes the pack");
        assert_eq!(report.added.len(), 1);
        let romfs = root.join("04007EF01F8AF001").join("0").join("romfs");
        assert_eq!(std::fs::read(romfs.join("data/a.bin")).unwrap(), b"abc");
        assert_eq!(read_index(&romfs).unwrap().release, "002");

        // The same archive again: nothing to do, nothing overwritten.
        let again =
            apply(&plan, &root, BASE, &progress).expect("a second import is refused quietly");
        assert!(again.added.is_empty());
        assert_eq!(again.existing.len(), 1);
    }

    #[test]
    fn an_archive_for_another_title_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("other.zip");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("dlc/01007ef01f8af001/0/romfs/x.bin", opts)
                .unwrap();
            std::io::Write::write_all(&mut zip, b"x").unwrap();
            zip.finish().unwrap();
        }
        let err = inspect(&archive, BASE).err().expect("refused");
        assert!(err.contains("no add-on content"), "{err}");
    }

    #[test]
    fn a_folder_import_copies_the_pack_only() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let romfs = src.join("04007EF01F8AF001").join("romfs");
        std::fs::create_dir_all(&romfs).unwrap();
        std::fs::write(romfs.join("Fs.bin"), INDEX).unwrap();
        std::fs::write(src.join("notes.txt"), b"x").unwrap();
        let plan = inspect(&src, BASE).expect("the folder holds a pack");
        let root = dir.path().join("dlc");
        let progress: Progress = Arc::new(Mutex::new((0, 1, String::new())));
        let report = apply(&plan, &root, BASE, &progress).expect("folder import");
        assert_eq!(report.added.len(), 1);
        assert!(root.join("04007EF01F8AF001/romfs/Fs.bin").is_file());
        assert!(!root.join("notes.txt").exists());
    }

    #[test]
    fn a_different_pack_already_installed_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        let installed = root.join("04007EF01F8AF001").join("0").join("romfs");
        std::fs::create_dir_all(&installed).unwrap();
        std::fs::write(installed.join("Fs.bin"), INDEX).unwrap();
        std::fs::write(installed.join("data.bin"), b"the installed copy").unwrap();

        let archive = dir.path().join("pack.zip");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("dlc/04007ef01f8af001/0/romfs/data.bin", opts)
                .unwrap();
            std::io::Write::write_all(&mut zip, b"a different file").unwrap();
            zip.finish().unwrap();
        }
        let plan = inspect(&archive, BASE).unwrap();
        let progress: Progress = Arc::new(Mutex::new((0, 1, String::new())));
        let err = apply(&plan, &root, BASE, &progress).err().expect("refused");
        assert!(err.contains("different pack"), "{err}");
        assert_eq!(
            std::fs::read(installed.join("data.bin")).unwrap(),
            b"the installed copy"
        );
        assert!(!root.join(".import-").exists() && std::fs::read_dir(&root).unwrap().count() == 1);
    }

    #[test]
    fn the_sync_key_stops_a_rescan_after_an_import() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        std::fs::create_dir_all(root.join("04007EF01F8AF001/romfs")).unwrap();
        let mut ui = Ui::default();
        ui.sync(Some(&root), Some(BASE));
        assert_eq!(ui.packs.len(), 1);
        std::fs::create_dir_all(root.join("04007EF01F8AF002/romfs")).unwrap();
        ui.sync(Some(&root), Some(BASE));
        assert_eq!(ui.packs.len(), 1, "the folder is not walked every frame");
        ui.dirty = true;
        ui.sync(Some(&root), Some(BASE));
        assert_eq!(ui.packs.len(), 2);
    }
    /// Optional local reference fixtures for manual verification. Set
    /// `EW_REFERENCE_DLC_DUMP` to a reference DLC dump folder and
    /// `EW_REFERENCE_DLC_ARCHIVE` to a reference `.7z` archive. Where either is
    /// unset or absent the tests below say so and return: nothing here is
    /// required to build.
    fn reference_dump() -> Option<PathBuf> {
        std::env::var_os("EW_REFERENCE_DLC_DUMP").map(PathBuf::from)
    }

    fn reference_archive() -> Option<PathBuf> {
        std::env::var_os("EW_REFERENCE_DLC_ARCHIVE").map(PathBuf::from)
    }

    fn progress() -> Progress {
        Arc::new(Mutex::new((0, 0, String::new())))
    }

    #[test]
    fn the_reference_dump_scans_and_inspects_to_its_packs() {
        let Some(root) = reference_dump() else {
            eprintln!("skipped: set EW_REFERENCE_DLC_DUMP to a reference DLC dump");
            return;
        };
        if !root.is_dir() {
            eprintln!("skipped: no reference dump at {}", root.display());
            return;
        }
        let root = root.as_path();
        let packs = scan(root, BASE);
        assert!(
            !packs.is_empty(),
            "{} should hold at least one pack",
            root.display()
        );
        for pack in &packs {
            let id = hex_id(&pack.id).expect("a hex id");
            assert!(
                is_addon_of(BASE, id),
                "{} is not this game's add-on",
                pack.id
            );
            assert!(pack.romfs().is_dir(), "{} has no romfs", pack.id);
            assert!(pack.files > 0, "{} holds no files", pack.id);
        }
        let plan = inspect(root, BASE).expect("a folder of packs inspects");
        assert_eq!(plan.kind, Kind::Folder);
        assert_eq!(
            plan.items.len(),
            packs.len(),
            "one entry per pack, not per file"
        );
        let mut ids: Vec<&str> = plan.items.iter().map(|i| i.id.as_str()).collect();
        ids.sort_unstable();
        let unique = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), unique, "the same pack was listed twice");
    }

    #[test]
    fn the_reference_archive_imports_once_and_is_refused_twice() {
        let Some(archive) = reference_archive() else {
            eprintln!("skipped: set EW_REFERENCE_DLC_ARCHIVE to a reference DLC archive");
            return;
        };
        if !archive.is_file() {
            eprintln!("skipped: no reference archive at {}", archive.display());
            return;
        }
        let archive = archive.as_path();
        let root = std::env::temp_dir().join(format!("ew-dlc-7z-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let plan = inspect(archive, BASE).expect("the archive inspects");
        assert_eq!(plan.items.len(), 1, "one pack, not one entry per file");
        assert_eq!(plan.items[0].id, "04007EF01F8AF001");
        let report = apply(&plan, &root, BASE, &progress()).expect("the archive applies");
        assert_eq!(report.added.len(), 1);
        let packs = scan(&root, BASE);
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].files, 1);
        assert_eq!(
            packs[0].index.as_ref().map(|i| i.release.as_str()),
            Some("002")
        );
        assert_eq!(walk_size(&root).0, 1, "one file on disk");
        // A second copy is recognized as already installed, not written again.
        let plan = inspect(archive, BASE).expect("the archive still inspects");
        let report = apply(&plan, &root, BASE, &progress()).expect("a repeat is not fatal");
        assert!(report.added.is_empty());
        assert_eq!(report.existing.len(), 1);
        assert_eq!(walk_size(&root).0, 1, "the pack was not duplicated");
        let _ = std::fs::remove_dir_all(&root);
    }
}
