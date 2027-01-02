//! Add-on content: the packs on disk, their content indices, archive
//! classification, safe importing and the persistent installation registry.
//!
//! A pack is `<dlc>/<16 hex add-on title id>/<n>/romfs/...`; the numbered
//! folder is the content slot (0 for the first pack, and packs without one sit
//! straight at `<id>/romfs`). A folder is a pack only when it holds a RomFS for
//! an id in this title's add-on range.
//!
//! Imports are classified before anything is written, extracted into staging,
//! verified against content hashes, checked for conflicts, then moved into
//! place and recorded. Existing packs are never overwritten.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const INDEX_NAMES: [&str; 2] = ["Fs.bin.zst", "Fs.bin"];
const INDEX_LIMIT: usize = 1 << 20;
const WALK_LIMIT: usize = 200_000;
const ENTRY_LIMIT: usize = 200_000;
const ARCHIVE_BYTE_LIMIT: u64 = 8 << 30;
pub const REGISTRY_FILE: &str = ".emblemweave-dlc.json";
pub const DUPLICATE_NOTICE: &str = "Contains Add-Ons already present in your files";
pub const MOD_NOTICE: &str =
    "This archive appears to contain a Mod. Please install it through the Mods page.";

pub(crate) fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_bytes(&Sha256::digest(bytes))
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("opening {}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex_bytes(&h.finalize()))
}

fn hex_id(name: &str) -> Option<u64> {
    (name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u64::from_str_radix(name, 16).ok())
        .flatten()
}

/// Whether `id` is an add-on title of the base program `base`: the next 0x1000
/// block with a non-zero low twelve bits, or the same program under another
/// title prefix (the 0x0100… base / 0x0400… add-on numbering).
pub fn is_addon_of(base: u64, id: u64) -> bool {
    if id == base || id & 0xFFF == 0 {
        return false;
    }
    let next_block = (base & !0xFFF)
        .checked_add(0x1000)
        .is_some_and(|group| id & !0xFFF == group);
    let program = 0x0000_FFFF_FFFF_F000u64;
    let same_program = (id & program) == (base & program) && (id >> 48) != (base >> 48);
    next_block || same_program
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Index {
    pub contents: String,
    pub release: String,
    pub version: Option<u32>,
}

/// One imported or existing add-on pack on disk.
#[derive(Debug, Clone)]
pub struct Pack {
    pub id: String,
    pub slot: String,
    pub dir: PathBuf,
    pub files: usize,
    pub bytes: u64,
    pub index: Option<Index>,
}

impl Pack {
    pub fn romfs(&self) -> PathBuf {
        self.dir.join("romfs")
    }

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
    read_limited_bytes(bytes, zstd)
}

fn read_limited_bytes(bytes: Vec<u8>, zstd: bool) -> Option<Vec<u8>> {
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

/// Every pack in `root` that belongs to `base`, sorted by id then slot.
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

/// The folder an import writes to: the one the detected packs live in, else
/// the add-on folder the settings name, else `dlc` beside the game data.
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

/// Reject an archive entry name that can escape an extraction folder.
fn safe_name(name: &str) -> Result<String, String> {
    let text = name.replace('\\', "/");
    if text.is_empty() {
        return Err("an archive entry has an empty name".into());
    }
    if text.starts_with('/')
        || text.starts_with("//")
        || (text.len() >= 2 && text.as_bytes()[1] == b':')
    {
        return Err(format!("\"{name}\" is an absolute path"));
    }
    let mut parts = Vec::new();
    for part in text.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(format!(
                "\"{name}\" points outside the folder it is unpacked into"
            ));
        }
        if part.contains('\0') {
            return Err(format!("\"{name}\" contains a NUL character"));
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return Err(format!("\"{name}\" has no usable name"));
    }
    Ok(parts.join("/"))
}

/// Split a relative path inside a DLC source into `(pack id, slot, path under romfs)`.
fn place(rel: &str) -> Option<(u64, String, String)> {
    let normalized = safe_name(rel).ok()?;
    let mut parts: Vec<&str> = normalized.split('/').collect();
    if parts.len() < 3 {
        return None;
    }
    let mut at = 0;
    if parts[at].eq_ignore_ascii_case("dlc") {
        at += 1;
    }
    let id = hex_id(*parts.get(at)?)?;
    at += 1;
    let mut slot = String::new();
    if let Some(next) = parts.get(at) {
        if !next.is_empty() && next.bytes().all(|b| b.is_ascii_digit()) {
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

// ---- archive inventory and classification ----------------------------------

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub slot: String,
    pub files: usize,
    pub bytes: u64,
    pub index: Option<Index>,
    pub inventory: Vec<FileRecord>,
    pub content_sha256: String,
}

impl Item {
    pub fn title(&self) -> String {
        match &self.index {
            Some(i) if !i.release.is_empty() => format!("Release {}", i.release),
            _ => format!("Add-on {}", self.id),
        }
    }

    pub fn version(&self) -> Option<u32> {
        self.index.as_ref().and_then(|i| i.version)
    }
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub kind: Kind,
    pub source: PathBuf,
    pub base: u64,
    pub items: Vec<Item>,
    pub skipped: Vec<String>,
    pub archive_sha256: Option<String>,
}

impl Plan {
    pub fn duplicate_of(&self, existing: &[Pack]) -> usize {
        self.items
            .iter()
            .filter(|i| existing.iter().any(|p| p.id == i.id && p.slot == i.slot))
            .count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedReason {
    UnsupportedFormat,
    Corrupted,
    Incomplete,
    MissingMetadata,
    OtherGame,
    Unsafe,
    TooLarge,
    Unknown,
}

impl UnsupportedReason {
    pub fn label(self) -> &'static str {
        match self {
            UnsupportedReason::UnsupportedFormat => "Unsupported archive format",
            UnsupportedReason::Corrupted => "Corrupted archive",
            UnsupportedReason::Incomplete => "Incomplete add-on archive",
            UnsupportedReason::MissingMetadata => "Missing add-on metadata",
            UnsupportedReason::OtherGame => "Content belongs to another game",
            UnsupportedReason::Unsafe => "Unsafe archive entry",
            UnsupportedReason::TooLarge => "Archive exceeds safe limits",
            UnsupportedReason::Unknown => "Unrecognized content",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Duplicate {
    pub id: String,
    pub slot: String,
    pub existing_version: Option<String>,
    pub incoming_version: Option<String>,
    pub conflict: bool,
}

#[derive(Debug, Clone)]
pub struct Analysis {
    pub plan: Plan,
    pub duplicates: Vec<Duplicate>,
    pub exact_archive: bool,
}

impl Analysis {
    pub fn duplicate_count(&self) -> usize {
        self.duplicates.iter().filter(|d| !d.conflict).count()
    }

    pub fn conflict_count(&self) -> usize {
        self.duplicates.iter().filter(|d| d.conflict).count()
    }

    pub fn new_count(&self) -> usize {
        self.plan.items.len().saturating_sub(self.duplicates.len())
    }

    pub fn all_duplicate(&self) -> bool {
        !self.plan.items.is_empty()
            && self.duplicates.len() == self.plan.items.len()
            && self.conflict_count() == 0
    }

    pub fn has_conflicts(&self) -> bool {
        self.conflict_count() > 0
    }

    pub fn can_install(&self) -> bool {
        self.new_count() > 0 && !self.has_conflicts()
    }

    pub fn duplicate_notice(&self) -> Option<String> {
        if self.conflict_count() > 0 {
            let names = self
                .duplicates
                .iter()
                .filter(|d| d.conflict)
                .map(|d| format!("{}/{}", d.id, d.slot))
                .collect::<Vec<_>>()
                .join(", ");
            return Some(format!(
                "Cannot install: an installed pack has different content for {names}. Nothing was overwritten."
            ));
        }
        if self.all_duplicate() || self.duplicate_count() > 0 {
            let mut text = DUPLICATE_NOTICE.to_string();
            if self.all_duplicate() {
                if self.exact_archive {
                    text.push_str(" (this archive was imported before)");
                }
                text.push('.');
            } else {
                text.push_str(&format!(
                    ". {} existing pack{} will be skipped and {} new pack{} can be imported.",
                    self.duplicate_count(),
                    if self.duplicate_count() == 1 { "" } else { "s" },
                    self.new_count(),
                    if self.new_count() == 1 { "" } else { "s" }
                ));
            }
            return Some(text);
        }
        None
    }
}

#[derive(Debug, Clone)]
pub enum Classification {
    AddOn(Analysis),
    Mod {
        detail: String,
    },
    Unsupported {
        reason: UnsupportedReason,
        detail: String,
    },
}

#[derive(Debug)]
enum Refusal {
    Unsafe(String),
    Corrupt(String),
    TooLarge(String),
}

impl Refusal {
    fn reason(&self) -> UnsupportedReason {
        match self {
            Refusal::Unsafe(_) => UnsupportedReason::Unsafe,
            Refusal::Corrupt(_) => UnsupportedReason::Corrupted,
            Refusal::TooLarge(_) => UnsupportedReason::TooLarge,
        }
    }
    fn detail(&self) -> &str {
        match self {
            Refusal::Unsafe(s) | Refusal::Corrupt(s) | Refusal::TooLarge(s) => s,
        }
    }
}

struct ItemBuilder {
    id: String,
    slot: String,
    files: BTreeMap<String, FileRecord>,
    index: Option<(String, Vec<u8>)>,
}

struct Collector {
    base: u64,
    items: BTreeMap<(String, String), ItemBuilder>,
    skipped: Vec<String>,
    other_paths: Vec<String>,
    entries: usize,
    entry_limit: usize,
    declared_total: u64,
    written_total: u64,
    byte_limit: u64,
    saw_addon_layout: bool,
    saw_other_title: Option<u64>,
}

impl Collector {
    fn new(base: u64) -> Self {
        Self::with_limits(base, ENTRY_LIMIT, ARCHIVE_BYTE_LIMIT)
    }

    fn with_limits(base: u64, entry_limit: usize, byte_limit: u64) -> Self {
        Self {
            base,
            items: BTreeMap::new(),
            skipped: Vec::new(),
            other_paths: Vec::new(),
            entries: 0,
            entry_limit,
            declared_total: 0,
            written_total: 0,
            byte_limit,
            saw_addon_layout: false,
            saw_other_title: None,
        }
    }

    fn count_entry(&mut self) -> Result<(), Refusal> {
        self.entries += 1;
        if self.entries > self.entry_limit {
            return Err(Refusal::TooLarge(format!(
                "archive holds more than {} entries",
                self.entry_limit
            )));
        }
        Ok(())
    }

    fn add_dir(&mut self, name: &str) -> Result<(), Refusal> {
        self.count_entry()?;
        let norm = safe_name(name).map_err(Refusal::Unsafe)?;
        let parts: Vec<&str> = norm.split('/').collect();
        if parts.iter().any(|p| p.eq_ignore_ascii_case("romfs")) {
            if let Some(id) = parts.iter().find_map(|p| hex_id(p)) {
                if is_addon_of(self.base, id) {
                    self.saw_addon_layout = true;
                } else {
                    self.saw_other_title.get_or_insert(id);
                }
            }
        }
        Ok(())
    }

    fn skip_file(&mut self, name: &str) -> Result<(), Refusal> {
        let norm = safe_name(name).map_err(Refusal::Unsafe)?;
        if self.skipped.len() < 500 {
            self.skipped.push(format!("{norm}: not add-on content"));
        }
        if self.other_paths.len() < ENTRY_LIMIT {
            self.other_paths.push(norm.to_ascii_lowercase());
        }
        Ok(())
    }

    fn note_other_title(&mut self, norm: &str, id: u64) {
        self.saw_other_title.get_or_insert(id);
        if self.skipped.len() < 500 {
            self.skipped
                .push(format!("{norm}: add-on {id:016X} is for another title"));
        }
        if self.other_paths.len() < ENTRY_LIMIT {
            self.other_paths.push(norm.to_ascii_lowercase());
        }
    }

    fn add_file(
        &mut self,
        name: &str,
        declared: u64,
        reader: &mut dyn Read,
        symlink: bool,
    ) -> Result<(), Refusal> {
        self.count_entry()?;
        if symlink {
            return Err(Refusal::Unsafe(format!(
                "\"{name}\" is a symbolic link, not a plain file"
            )));
        }
        let norm = safe_name(name).map_err(Refusal::Unsafe)?;
        self.declared_total = self.declared_total.saturating_add(declared);
        if self.declared_total > self.byte_limit {
            return Err(Refusal::TooLarge(format!(
                "archive unpacks to more than {} GiB",
                self.byte_limit >> 30
            )));
        }

        let target = place(&norm);
        let (id, slot, rest) = match target {
            Some((id, slot, rest)) if is_addon_of(self.base, id) => (id, slot, rest),
            Some((id, _, _)) => {
                self.note_other_title(&norm, id);
                drain(reader, &mut self.written_total)?;
                return Ok(());
            }
            None => {
                self.skip_file(&norm)?;
                drain(reader, &mut self.written_total)?;
                return Ok(());
            }
        };

        let key = (format!("{id:016X}"), slot.clone());
        let item = self.items.entry(key).or_insert_with(|| ItemBuilder {
            id: format!("{id:016X}"),
            slot: slot.clone(),
            files: BTreeMap::new(),
            index: None,
        });
        if item.files.contains_key(&rest) {
            return Err(Refusal::Corrupt(format!(
                "\"{norm}\" appears more than once in the archive"
            )));
        }
        let capture = INDEX_NAMES.iter().any(|n| rest.eq_ignore_ascii_case(n));
        let mut writer = HashWriter::new(capture);
        let remaining = self.byte_limit.saturating_sub(self.written_total);
        let mut limited = reader.take(remaining.saturating_add(1));
        std::io::copy(&mut limited, &mut writer)
            .map_err(|e| Refusal::Corrupt(format!("reading \"{norm}\": {e}")))?;
        if writer.bytes > remaining {
            return Err(Refusal::TooLarge(format!(
                "archive unpacks to more than {} GiB",
                self.byte_limit >> 30
            )));
        }
        self.written_total = self.written_total.saturating_add(writer.bytes);
        let (size, hash, captured) = writer.finish();
        if capture {
            if let Some(bytes) = captured {
                if item.index.is_none() {
                    item.index = Some((rest.clone(), bytes));
                }
            }
        }
        item.files.insert(
            rest.clone(),
            FileRecord {
                path: rest,
                size,
                sha256: hash,
            },
        );
        Ok(())
    }

    fn finish(self, kind: Kind, source: &Path, archive_sha256: Option<String>) -> RawInspection {
        let base = self.base;
        if self.items.is_empty() {
            if let Some(id) = self.saw_other_title {
                return RawInspection::Unsupported {
                    reason: UnsupportedReason::OtherGame,
                    detail: format!(
                        "{} holds no add-on content for this game (add-on {id:016X} is for another title)",
                        source.display()
                    ),
                };
            }
            if self.saw_addon_layout {
                return RawInspection::Unsupported {
                    reason: UnsupportedReason::Incomplete,
                    detail: format!(
                        "{} has an add-on folder layout but no files below romfs",
                        source.display()
                    ),
                };
            }
            if looks_like_mod(&self.other_paths) {
                let lower: Vec<String> = self.other_paths.clone();
                let report = crate::modclass::classify(&lower, &|_| true);
                let detail = if report.installable() {
                    report.summary()
                } else {
                    "files use a Mods page layout (romfs or exefs)".to_string()
                };
                return RawInspection::Mod { detail };
            }
            let first = self
                .skipped
                .first()
                .map(|s| format!(" ({s})"))
                .unwrap_or_default();
            return RawInspection::Unsupported {
                reason: UnsupportedReason::Unknown,
                detail: format!(
                    "{} holds no add-on content for this game{first}",
                    source.display()
                ),
            };
        }

        let mut items = Vec::new();
        for (_, b) in self.items {
            let index = b.index.and_then(|(name, bytes)| {
                read_limited_bytes(bytes, name.to_ascii_lowercase().ends_with(".zst"))
                    .and_then(|data| parse_index(&data))
            });
            let inventory: Vec<FileRecord> = b.files.into_values().collect();
            let has_index_file = inventory
                .iter()
                .any(|f| INDEX_NAMES.iter().any(|n| f.path.eq_ignore_ascii_case(n)));
            if has_index_file && index.is_none() {
                return RawInspection::Unsupported {
                    reason: UnsupportedReason::MissingMetadata,
                    detail: format!(
                        "{} pack {} has an unreadable content index (Fs.bin/Fs.bin.zst)",
                        source.display(),
                        b.id
                    ),
                };
            }
            let bytes = inventory.iter().map(|f| f.size).sum();
            let content_sha256 = digest_inventory(&inventory);
            items.push(Item {
                id: b.id,
                slot: b.slot,
                files: inventory.len(),
                bytes,
                index,
                inventory,
                content_sha256,
            });
        }
        RawInspection::AddOn(Plan {
            kind,
            source: source.to_path_buf(),
            base,
            items,
            skipped: self.skipped,
            archive_sha256,
        })
    }
}

fn looks_like_mod(paths: &[String]) -> bool {
    paths.iter().any(|p| {
        p.starts_with("romfs/")
            || p.starts_with("exefs/")
            || p.contains("/romfs/")
            || p.contains("/exefs/")
            || p == "plugin.json"
            || p == "emblemweave.json"
            || p.ends_with("/plugin.json")
            || p.ends_with(".ips")
            || p.ends_with(".ips32")
            || p.ends_with(".pchtxt")
            || p.ends_with(".sites")
    })
}

fn digest_inventory(files: &[FileRecord]) -> String {
    let mut sorted: Vec<&FileRecord> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let mut h = Sha256::new();
    h.update(b"emblemweave-dlc-inventory-1\0");
    for f in sorted {
        h.update(f.path.as_bytes());
        h.update([0]);
        h.update(f.size.to_le_bytes());
        h.update(f.sha256.as_bytes());
        h.update([0]);
    }
    hex_bytes(&h.finalize())
}

struct HashWriter {
    hasher: Sha256,
    bytes: u64,
    capture: Option<Vec<u8>>,
}

impl HashWriter {
    fn new(capture: bool) -> Self {
        Self {
            hasher: Sha256::new(),
            bytes: 0,
            capture: capture.then(Vec::new),
        }
    }
    fn finish(self) -> (u64, String, Option<Vec<u8>>) {
        let hash = hex_bytes(&self.hasher.finalize());
        (self.bytes, hash, self.capture)
    }
}

impl Write for HashWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.hasher.update(buf);
        self.bytes = self.bytes.saturating_add(buf.len() as u64);
        if let Some(out) = &mut self.capture {
            if out.len() < INDEX_LIMIT {
                let take = (INDEX_LIMIT - out.len()).min(buf.len());
                out.extend_from_slice(&buf[..take]);
            }
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn drain(reader: &mut dyn Read, total: &mut u64) -> Result<(), Refusal> {
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| Refusal::Corrupt(format!("reading archive: {e}")))?;
        if n == 0 {
            return Ok(());
        }
        *total = total.saturating_add(n as u64);
        if *total > ARCHIVE_BYTE_LIMIT {
            return Err(Refusal::TooLarge(format!(
                "archive unpacks to more than {} GiB",
                ARCHIVE_BYTE_LIMIT >> 30
            )));
        }
    }
}

enum RawInspection {
    AddOn(Plan),
    Mod {
        detail: String,
    },
    Unsupported {
        reason: UnsupportedReason,
        detail: String,
    },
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

fn is_7z_symlink(entry: &sevenz_rust2::ArchiveEntry) -> bool {
    if !entry.has_windows_attributes {
        return false;
    }
    let st_mode = entry.windows_attributes >> 16;
    st_mode & 0o170000 == 0o120000
}

fn inspect_raw(source: &Path, base: u64) -> RawInspection {
    let Some(kind) = kind_of(source) else {
        return RawInspection::Unsupported {
            reason: UnsupportedReason::UnsupportedFormat,
            detail: format!(
                "{} is not a supported add-on source: drop a .zip or .7z archive, a .nup, or a folder of packs",
                source.display()
            ),
        };
    };
    if !source.exists() {
        return RawInspection::Unsupported {
            reason: UnsupportedReason::Corrupted,
            detail: format!("{} does not exist", source.display()),
        };
    }
    let archive_sha256 = if kind == Kind::Folder {
        None
    } else {
        match sha256_file(source) {
            Ok(h) => Some(h),
            Err(e) => {
                return RawInspection::Unsupported {
                    reason: UnsupportedReason::Corrupted,
                    detail: e,
                }
            }
        }
    };
    let mut c = Collector::new(base);
    let read_result: Result<(), Refusal> = match kind {
        Kind::Zip => (|| {
            let file = std::fs::File::open(source)
                .map_err(|e| Refusal::Corrupt(format!("opening {}: {e}", source.display())))?;
            let mut zip = zip::ZipArchive::new(file)
                .map_err(|e| Refusal::Corrupt(format!("reading ZIP: {e}")))?;
            for at in 0..zip.len() {
                let mut entry = zip
                    .by_index(at)
                    .map_err(|e| Refusal::Corrupt(format!("reading entry {at}: {e}")))?;
                let name = entry
                    .name()
                    .map(|n| n.to_string())
                    .map_err(|e| Refusal::Corrupt(format!("reading entry {at} name: {e}")))?;
                let symlink = entry.is_symlink()
                    || entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000);
                if symlink {
                    return Err(Refusal::Unsafe(format!(
                        "\"{name}\" is a symbolic link, not a plain file"
                    )));
                }
                if entry.is_dir() {
                    c.add_dir(&name)?;
                    continue;
                }
                let declared = entry.size();
                c.add_file(&name, declared, &mut entry, false)?;
            }
            Ok(())
        })(),
        Kind::SevenZip => (|| {
            let file = std::fs::File::open(source)
                .map_err(|e| Refusal::Corrupt(format!("opening {}: {e}", source.display())))?;
            let mut reader =
                sevenz_rust2::ArchiveReader::new(file, sevenz_rust2::Password::empty())
                    .map_err(|e| Refusal::Corrupt(format!("reading 7z: {e}")))?;
            let mut failure: Option<Refusal> = None;
            let walked = reader.for_each_entries(|entry, input| {
                let step = if is_7z_symlink(entry) {
                    Err(Refusal::Unsafe(format!(
                        "\"{}\" is a symbolic link, not a plain file",
                        entry.name
                    )))
                } else if entry.is_directory() {
                    c.add_dir(&entry.name)
                } else {
                    c.add_file(&entry.name, entry.size(), input, false)
                };
                match step {
                    Ok(()) => Ok(true),
                    Err(r) => {
                        failure = Some(r);
                        Ok(false)
                    }
                }
            });
            if let Some(r) = failure {
                return Err(r);
            }
            walked.map_err(|e| Refusal::Corrupt(format!("reading 7z: {e}")))?;
            Ok(())
        })(),
        Kind::Folder => (|| {
            for entry in walkdir::WalkDir::new(source)
                .follow_links(false)
                .max_depth(8)
            {
                let entry = entry
                    .map_err(|e| Refusal::Corrupt(format!("reading {}: {e}", source.display())))?;
                if entry.path() == source {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(source)
                    .map_err(|e| Refusal::Corrupt(e.to_string()))?
                    .to_string_lossy()
                    .replace('\\', "/");
                if entry.file_type().is_symlink() {
                    return Err(Refusal::Unsafe(format!(
                        "\"{rel}\" is a symbolic link, not a plain file"
                    )));
                }
                if entry.file_type().is_dir() {
                    c.add_dir(&rel)?;
                    continue;
                }
                if !entry.file_type().is_file() {
                    continue;
                }
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let mut file = std::fs::File::open(entry.path()).map_err(|e| {
                    Refusal::Corrupt(format!("opening {}: {e}", entry.path().display()))
                })?;
                c.add_file(&rel, size, &mut file, false)?;
            }
            Ok(())
        })(),
        Kind::Nup => (|| {
            let nup = ew_format::nup::Nup::open(source)
                .map_err(|e| Refusal::Corrupt(format!("reading {}: {e}", source.display())))?;
            for pkg in &nup.packages {
                if pkg.kind != ew_format::nup::PackageKind::AddOn
                    || (pkg.romfs as usize) >= nup.dirs.len()
                {
                    continue;
                }
                if !is_addon_of(base, pkg.title_id) {
                    c.saw_other_title.get_or_insert(pkg.title_id);
                    continue;
                }
                let id = format!("{:016X}", pkg.title_id);
                for (rel, index) in nup.walk(pkg.romfs) {
                    let name = format!("{id}/romfs/{rel}");
                    let data = nup.read(index).map_err(|e| {
                        Refusal::Corrupt(format!("reading {rel} from {}: {e}", source.display()))
                    })?;
                    let mut cursor = std::io::Cursor::new(data);
                    c.add_file(&name, nup.files[index as usize].size, &mut cursor, false)?;
                }
            }
            Ok(())
        })(),
    };
    if let Err(r) = read_result {
        return RawInspection::Unsupported {
            reason: r.reason(),
            detail: r.detail().to_string(),
        };
    }
    c.finish(kind, source, archive_sha256)
}

/// Read a source and say what it holds. Nothing is written.
pub fn inspect(source: &Path, base: u64) -> Result<Plan, String> {
    match inspect_raw(source, base) {
        RawInspection::AddOn(plan) => Ok(plan),
        RawInspection::Mod { detail } => Err(format!("{MOD_NOTICE} ({detail})")),
        RawInspection::Unsupported { detail, .. } => Err(detail),
    }
}

// ---- registry ---------------------------------------------------------------

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageRecord {
    pub id: String,
    pub slot: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub contents_name: Option<String>,
    #[serde(default)]
    pub release_name: Option<String>,
    #[serde(default)]
    pub release_version: Option<u32>,
    #[serde(default)]
    pub source_archive: Option<String>,
    #[serde(default)]
    pub archive_sha256: Option<String>,
    #[serde(default)]
    pub installed_at: u64,
    #[serde(default)]
    pub inventory: Vec<FileRecord>,
    #[serde(default)]
    pub content_sha256: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub base_title: String,
}

impl PackageRecord {
    pub fn key(&self) -> (String, String) {
        (self.id.clone(), self.slot.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Registry {
    pub schema: u32,
    pub packages: Vec<PackageRecord>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            schema: 1,
            packages: Vec::new(),
        }
    }
}

impl Registry {
    pub fn path(root: &Path) -> PathBuf {
        root.join(REGISTRY_FILE)
    }

    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(Self::path(root))
            .ok()
            .and_then(|t| serde_json::from_str::<Registry>(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        std::fs::create_dir_all(root).map_err(|e| format!("creating {}: {e}", root.display()))?;
        let path = Self::path(root);
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).map_err(|e| format!("writing {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("replacing {}: {e}", path.display()))
    }

    pub fn get(&self, id: &str, slot: &str) -> Option<&PackageRecord> {
        self.packages
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(id) && p.slot == slot)
    }

    pub fn find_archive(&self, sha256: &str) -> Option<&PackageRecord> {
        self.packages.iter().find(|p| {
            p.archive_sha256
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(sha256))
        })
    }

    fn upsert(&mut self, record: PackageRecord) {
        if let Some(old) = self
            .packages
            .iter_mut()
            .find(|p| p.id.eq_ignore_ascii_case(&record.id) && p.slot == record.slot)
        {
            *old = record;
        } else {
            self.packages.push(record);
        }
        self.packages
            .sort_by(|a, b| (a.id.clone(), a.slot.clone()).cmp(&(b.id.clone(), b.slot.clone())));
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Add-on ids whose installed packs are all switched off, for any title in the
/// registry. The runtime excludes these ids from `[aoc] dir` through
/// `[aoc] exclude` and only lists the ones that belong to its own title.
pub fn disabled_ids_any(root: &Path) -> Vec<String> {
    let reg = Registry::load(root);
    let mut all: BTreeMap<String, bool> = BTreeMap::new();
    for p in &reg.packages {
        if let Some(id) = hex_id(&p.id) {
            let id = format!("{id:016X}");
            let entry = all.entry(id).or_insert(false);
            *entry |= p.enabled;
        }
    }
    all.into_iter()
        .filter_map(|(id, any_on)| (!any_on).then_some(id))
        .collect()
}

/// Add-on ids of one title whose installed packs are all switched off.
pub fn disabled_ids(root: &Path, base: u64) -> Vec<String> {
    disabled_ids_any(root)
        .into_iter()
        .filter(|id| hex_id(id).is_some_and(|id| is_addon_of(base, id)))
        .collect()
}

/// Switch an installed pack on or off in the registry without moving files.
pub fn set_enabled(root: &Path, base: u64, pack: &Pack, enabled: bool) -> Result<(), String> {
    let mut reg = Registry::load(root);
    if let Some(r) = reg
        .packages
        .iter_mut()
        .find(|p| p.id.eq_ignore_ascii_case(&pack.id) && p.slot == pack.slot)
    {
        r.enabled = enabled;
    } else {
        let index = pack.index.clone();
        reg.upsert(PackageRecord {
            id: pack.id.clone(),
            slot: pack.slot.clone(),
            display_name: pack.title(),
            contents_name: index.as_ref().map(|i| i.contents.clone()),
            release_name: index.as_ref().map(|i| i.release.clone()),
            release_version: index.as_ref().and_then(|i| i.version),
            source_archive: None,
            archive_sha256: None,
            installed_at: 0,
            inventory: Vec::new(),
            content_sha256: String::new(),
            enabled,
            status: "installed".into(),
            base_title: format!("{base:016X}"),
        });
    }
    reg.save(root)
}

// ---- duplicate comparison, recovery, install -------------------------------

fn item_matches_dir(item: &Item, romfs: &Path) -> bool {
    if !romfs.is_dir() {
        return false;
    }
    let mut seen = BTreeSet::new();
    for entry in walkdir::WalkDir::new(romfs).follow_links(false) {
        let Ok(entry) = entry else { return false };
        if entry.file_type().is_symlink() {
            return false;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(romfs) else {
            return false;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let Some(expected) = item.inventory.iter().find(|f| f.path == rel) else {
            return false;
        };
        let Ok(meta) = entry.metadata() else {
            return false;
        };
        if meta.len() != expected.size {
            return false;
        }
        let Ok(hash) = sha256_file(entry.path()) else {
            return false;
        };
        if !hash.eq_ignore_ascii_case(&expected.sha256) {
            return false;
        }
        seen.insert(rel);
    }
    seen.len() == item.inventory.len()
}

fn pack_path(root: &Path, id: &str, slot: &str) -> PathBuf {
    if slot.is_empty() {
        root.join(id)
    } else {
        root.join(id).join(slot)
    }
}

/// Classify a source against the packs already in `root`.
pub fn classify_source(source: &Path, base: u64, root: &Path) -> Classification {
    match inspect_raw(source, base) {
        RawInspection::AddOn(plan) => {
            let existing = scan(root, base);
            let reg = Registry::load(root);
            let exact_archive = plan
                .archive_sha256
                .as_deref()
                .is_some_and(|h| reg.find_archive(h).is_some());
            let mut duplicates = Vec::new();
            for item in &plan.items {
                if let Some(pack) = existing
                    .iter()
                    .find(|p| p.id.eq_ignore_ascii_case(&item.id) && p.slot == item.slot)
                {
                    let same = item_matches_dir(item, &pack.romfs());
                    duplicates.push(Duplicate {
                        id: item.id.clone(),
                        slot: item.slot.clone(),
                        existing_version: pack.index.as_ref().map(|i| i.release.clone()),
                        incoming_version: item.index.as_ref().map(|i| i.release.clone()),
                        conflict: !same,
                    });
                }
            }
            Classification::AddOn(Analysis {
                plan,
                duplicates,
                exact_archive,
            })
        }
        RawInspection::Mod { detail } => Classification::Mod { detail },
        RawInspection::Unsupported { reason, detail } => {
            Classification::Unsupported { reason, detail }
        }
    }
}

/// Remove staging folders left by an interrupted import. Safe to call at start
/// or whenever the pack list is first read.
pub fn recover_interrupted(root: &Path) -> usize {
    let Ok(rd) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with(".import-") && e.path().is_dir() {
            if std::fs::remove_dir_all(e.path()).is_ok() {
                removed += 1;
            }
        }
    }
    removed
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
                "Imported {} pack{} and verified its content",
                self.added.len(),
                if self.added.len() == 1 { "" } else { "s" }
            ));
        }
        if !self.existing.is_empty() {
            if self.added.is_empty() {
                parts.push(DUPLICATE_NOTICE.to_string());
            } else {
                parts.push(format!("{} already present", self.existing.len()));
            }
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

pub type Progress = Arc<Mutex<(usize, usize, String)>>;

fn step(progress: &Progress, done: usize, total: usize, label: &str) {
    if let Ok(mut p) = progress.lock() {
        *p = (done, total, label.to_string());
    }
}

/// Import `plan` into `root` through staging, hash verification, conflict
/// validation, atomic moves and registry registration.
pub fn apply(plan: &Plan, root: &Path, base: u64, progress: &Progress) -> Result<Report, String> {
    if plan.items.is_empty() {
        return Err("the source holds no add-on packs".into());
    }
    std::fs::create_dir_all(root).map_err(|e| format!("creating {}: {e}", root.display()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = root.join(format!(".import-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&staging).map_err(|e| format!("creating the staging folder: {e}"))?;
    let result = run_apply(plan, root, base, &staging, progress);
    let _ = std::fs::remove_dir_all(&staging);
    result
}

fn run_apply(
    plan: &Plan,
    root: &Path,
    base: u64,
    staging: &Path,
    progress: &Progress,
) -> Result<Report, String> {
    let total_files = plan
        .items
        .iter()
        .map(|i| i.files.max(1))
        .sum::<usize>()
        .max(1);
    step(progress, 0, total_files, "Validating archive contents");
    fill_staging(plan, staging, progress)?;
    let mut report = Report::default();
    step(
        progress,
        total_files,
        total_files,
        "Validating extracted files",
    );
    verify_staged(plan, staging)?;
    step(
        progress,
        total_files,
        total_files,
        "Checking installed packs",
    );

    let mut existing = Vec::new();
    for item in &plan.items {
        let dest = pack_path(root, &item.id, &item.slot);
        if dest.exists() {
            let romfs = dest.join("romfs");
            if item_matches_dir(item, &romfs) {
                existing.push((item.id.clone(), item.slot.clone()));
            } else {
                return Err(format!(
                    "{} already has a different pack at {}; nothing was overwritten. Remove that pack first if you mean to replace it.",
                    item.id,
                    dest.display()
                ));
            }
        }
    }

    let mut moved: Vec<PathBuf> = Vec::new();
    for (n, item) in plan.items.iter().enumerate() {
        if existing.contains(&(item.id.clone(), item.slot.clone())) {
            continue;
        }
        step(
            progress,
            total_files,
            total_files,
            &format!("Installing {}", item.title()),
        );
        let src = pack_path(staging, &item.id, &item.slot);
        let dest = pack_path(root, &item.id, &item.slot);
        if let Some(parent) = dest.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                rollback(&moved, root);
                return Err(format!("creating {}: {e}", parent.display()));
            }
        }
        if let Err(e) = move_dir(&src, &dest, staging, n) {
            rollback(&moved, root);
            prune_empty_parents(&dest, root);
            return Err(e);
        }
        moved.push(dest.clone());
        if !item_matches_dir(item, &dest.join("romfs")) {
            rollback(&moved, root);
            return Err(format!("installed pack {} failed verification", item.id));
        }
        report.added.push((item.id.clone(), item.slot.clone()));
    }

    for (id, slot) in &existing {
        report.existing.push((id.clone(), slot.clone()));
    }

    step(
        progress,
        total_files,
        total_files,
        "Verifying installed add-on",
    );
    for item in &plan.items {
        let dest = pack_path(root, &item.id, &item.slot);
        if !item_matches_dir(item, &dest.join("romfs")) {
            rollback(&moved, root);
            return Err(format!(
                "installed pack {} failed final verification",
                item.id
            ));
        }
    }

    step(
        progress,
        total_files,
        total_files,
        "Registering add-on package",
    );
    let mut reg = Registry::load(root);
    let source_name = plan
        .source
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    for item in &plan.items {
        let already = reg.get(&item.id, &item.slot);
        if already.is_some_and(|r| {
            r.content_sha256.eq_ignore_ascii_case(&item.content_sha256)
                && !r.content_sha256.is_empty()
        }) {
            continue;
        }
        let index = item.index.clone();
        reg.upsert(PackageRecord {
            id: item.id.clone(),
            slot: item.slot.clone(),
            display_name: item.title(),
            contents_name: index.as_ref().map(|i| i.contents.clone()),
            release_name: index.as_ref().map(|i| i.release.clone()),
            release_version: index.as_ref().and_then(|i| i.version),
            source_archive: source_name.clone(),
            archive_sha256: plan.archive_sha256.clone(),
            installed_at: unix_now(),
            inventory: item.inventory.clone(),
            content_sha256: item.content_sha256.clone(),
            enabled: true,
            status: "installed".into(),
            base_title: format!("{base:016X}"),
        });
    }
    if let Err(e) = reg.save(root) {
        rollback(&moved, root);
        return Err(format!("saving the add-on registry failed: {e}"));
    }
    if !plan.skipped.is_empty() {
        report.notes.push(format!(
            "{} file{} in the source {} not add-on content and {} skipped",
            plan.skipped.len(),
            if plan.skipped.len() == 1 { "" } else { "s" },
            if plan.skipped.len() == 1 {
                "was"
            } else {
                "were"
            },
            if plan.skipped.len() == 1 {
                "was"
            } else {
                "were"
            }
        ));
    }
    step(progress, total_files, total_files, "Done");
    Ok(report)
}

fn rollback(moved: &[PathBuf], root: &Path) {
    for dir in moved.iter().rev() {
        let _ = std::fs::remove_dir_all(dir);
        prune_empty_parents(dir, root);
    }
}

fn prune_empty_parents(path: &Path, root: &Path) {
    let mut parent = path.parent();
    while let Some(p) = parent {
        if p == root || !p.starts_with(root) || std::fs::remove_dir(p).is_err() {
            break;
        }
        parent = p.parent();
    }
}

fn move_dir(src: &Path, dest: &Path, staging: &Path, n: usize) -> Result<(), String> {
    match std::fs::rename(src, dest) {
        Ok(()) => Ok(()),
        Err(_) => {
            let tmp = staging.join(format!(".part-{n}"));
            let _ = std::fs::remove_dir_all(&tmp);
            copy_tree(src, &tmp)?;
            if let Err(e) = std::fs::rename(&tmp, dest) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(format!(
                    "moving the verified pack into {}: {e}",
                    dest.display()
                ));
            }
            Ok(())
        }
    }
}

fn fill_staging(plan: &Plan, staging: &Path, progress: &Progress) -> Result<(), String> {
    let total = plan
        .items
        .iter()
        .map(|i| i.files.max(1))
        .sum::<usize>()
        .max(1);
    let mut done = 0usize;
    let mut extract =
        |item: &Item, rest: &str, reader: &mut dyn Read, name: &str| -> Result<(), String> {
            let expected = item
                .inventory
                .iter()
                .find(|f| f.path == rest)
                .ok_or_else(|| format!("{name} is not in the verified inventory"))?;
            let dest = pack_path(staging, &item.id, &item.slot)
                .join("romfs")
                .join(rest);
            write_checked(reader, &dest, expected)?;
            done += 1;
            step(progress, done, total, &format!("Extracting {name}"));
            Ok(())
        };
    match plan.kind {
        Kind::Zip => {
            let file = std::fs::File::open(&plan.source)
                .map_err(|e| format!("opening {}: {e}", plan.source.display()))?;
            let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("reading ZIP: {e}"))?;
            for at in 0..zip.len() {
                let mut entry = zip
                    .by_index(at)
                    .map_err(|e| format!("reading entry {at}: {e}"))?;
                if entry.is_dir() || entry.is_symlink() {
                    continue;
                }
                let name = entry
                    .name()
                    .map(|n| n.to_string())
                    .map_err(|e| format!("reading entry {at}: {e}"))?;
                let norm = safe_name(&name)?;
                let Some((id, slot, rest)) = place(&norm) else {
                    continue;
                };
                let id = format!("{id:016X}");
                let Some(item) = plan
                    .items
                    .iter()
                    .find(|i| i.id.eq_ignore_ascii_case(&id) && i.slot == slot)
                else {
                    continue;
                };
                extract(item, &rest, &mut entry, &name)?;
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
                    if entry.is_directory() || is_7z_symlink(entry) {
                        return Ok(true);
                    }
                    let norm = match safe_name(&entry.name) {
                        Ok(n) => n,
                        Err(e) => {
                            failure = Some(e);
                            return Ok(false);
                        }
                    };
                    let Some((id, slot, rest)) = place(&norm) else {
                        return Ok(true);
                    };
                    let id = format!("{id:016X}");
                    let Some(item) = plan
                        .items
                        .iter()
                        .find(|i| i.id.eq_ignore_ascii_case(&id) && i.slot == slot)
                    else {
                        return Ok(true);
                    };
                    if let Err(e) = extract(item, &rest, data, &entry.name) {
                        failure = Some(e);
                        return Ok(false);
                    }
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
                .max_depth(8)
            {
                let entry = entry.map_err(|e| format!("reading {}: {e}", plan.source.display()))?;
                if entry.file_type().is_symlink() {
                    return Err(format!("{} is a symbolic link", entry.path().display()));
                }
                if !entry.file_type().is_file() {
                    continue;
                }
                let rel = entry
                    .path()
                    .strip_prefix(&plan.source)
                    .map_err(|e| e.to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                let Some((id, slot, rest)) = place(&rel) else {
                    continue;
                };
                let id = format!("{id:016X}");
                let Some(item) = plan
                    .items
                    .iter()
                    .find(|i| i.id.eq_ignore_ascii_case(&id) && i.slot == slot)
                else {
                    continue;
                };
                let mut file = std::fs::File::open(entry.path())
                    .map_err(|e| format!("opening {}: {e}", entry.path().display()))?;
                extract(item, &rest, &mut file, &rel)?;
            }
        }
        Kind::Nup => {
            crate::gamedata::unpack_addons(&plan.source, plan.base, staging)?;
            done = total;
            step(progress, done, total, "Unpacking .nup");
        }
    }
    Ok(())
}

fn write_checked(reader: &mut dyn Read, dest: &Path, expected: &FileRecord) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    let mut file =
        std::fs::File::create(dest).map_err(|e| format!("writing {}: {e}", dest.display()))?;
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("reading {}: {e}", dest.display()))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("writing {}: {e}", dest.display()))?;
        hasher.update(&buf[..n]);
        bytes = bytes.saturating_add(n as u64);
        if bytes > expected.size {
            return Err(format!(
                "{} is larger than its verified inventory size",
                expected.path
            ));
        }
    }
    if bytes != expected.size
        || !hex_bytes(&hasher.finalize()).eq_ignore_ascii_case(&expected.sha256)
    {
        return Err(format!(
            "{} failed content hash verification",
            expected.path
        ));
    }
    Ok(())
}

fn verify_staged(plan: &Plan, staging: &Path) -> Result<(), String> {
    for item in &plan.items {
        let dir = pack_path(staging, &item.id, &item.slot).join("romfs");
        if !item_matches_dir(item, &dir) {
            return Err(format!(
                "the extracted content for {} does not match the verified inventory",
                item.id
            ));
        }
    }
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
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("creating {}: {e}", parent.display()))?;
            }
            std::fs::copy(entry.path(), &dest)
                .map_err(|e| format!("copying {}: {e}", entry.path().display()))?;
        }
    }
    Ok(())
}

// ---- background import ------------------------------------------------------

pub enum JobOutcome {
    Classified(Classification),
    Installed(Report),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobMode {
    Inspect,
    Install,
}

pub struct Job {
    pub label: String,
    pub mode: JobMode,
    pub progress: Progress,
    done: Arc<AtomicBool>,
    result: Arc<Mutex<Option<Result<JobOutcome, String>>>>,
}

impl Job {
    pub fn inspect(source: PathBuf, root: PathBuf, base: u64) -> Job {
        let label = source_name(&source);
        let progress: Progress = Arc::new(Mutex::new((0, 1, "Inspecting archive".to_string())));
        let done = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let (p, d, r) = (progress.clone(), done.clone(), result.clone());
        std::thread::spawn(move || {
            step(&p, 0, 1, "Inspecting and classifying archive");
            let out = classify_source(&source, base, &root);
            step(&p, 1, 1, "Classification complete");
            if let Ok(mut slot) = r.lock() {
                *slot = Some(Ok(JobOutcome::Classified(out)));
            }
            d.store(true, Ordering::Relaxed);
        });
        Job {
            label,
            mode: JobMode::Inspect,
            progress,
            done,
            result,
        }
    }

    pub fn install(plan: Plan, root: PathBuf, base: u64) -> Job {
        let label = source_name(&plan.source);
        let progress: Progress = Arc::new(Mutex::new((0, 1, "Preparing import".to_string())));
        let done = Arc::new(AtomicBool::new(false));
        let result = Arc::new(Mutex::new(None));
        let (p, d, r) = (progress.clone(), done.clone(), result.clone());
        std::thread::spawn(move || {
            let out = apply(&plan, &root, base, &p).map(JobOutcome::Installed);
            if let Ok(mut slot) = r.lock() {
                *slot = Some(out);
            }
            d.store(true, Ordering::Relaxed);
        });
        Job {
            label,
            mode: JobMode::Install,
            progress,
            done,
            result,
        }
    }

    pub fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    pub fn take(&self) -> Option<Result<JobOutcome, String>> {
        self.result.lock().ok().and_then(|mut slot| slot.take())
    }

    pub fn snapshot(&self) -> (usize, usize, String) {
        self.progress
            .lock()
            .map(|p| p.clone())
            .unwrap_or((0, 1, String::new()))
    }
}

fn source_name(source: &Path) -> String {
    source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| source.display().to_string())
}

// ---- the page's own state ---------------------------------------------------

#[derive(Default)]
pub struct Ui {
    pub packs: Vec<Pack>,
    pub registry: Registry,
    scanned: Option<(u64, PathBuf)>,
    pub job: Option<Job>,
    pub dirty: bool,
    pub open: Option<(String, String)>,
    /// The classified archive waiting for the user's confirmation or notice.
    pub preview: Option<(PathBuf, Classification)>,
    /// The source currently being inspected or installed, for progress text.
    pub source: Option<PathBuf>,
}

impl Ui {
    pub fn sync(&mut self, root: Option<&Path>, base: Option<u64>) {
        let (Some(root), Some(base)) = (root, base) else {
            self.packs.clear();
            self.registry = Registry::default();
            self.scanned = None;
            return;
        };
        let key = (base, root.to_path_buf());
        if !self.dirty && self.scanned.as_ref() == Some(&key) {
            return;
        }
        let first = self.scanned.as_ref() != Some(&key);
        if first {
            let _ = recover_interrupted(root);
        }
        self.packs = scan(root, base);
        self.registry = Registry::load(root);
        self.scanned = Some(key);
        self.dirty = false;
    }

    pub fn is_enabled(&self, pack: &Pack) -> bool {
        self.registry
            .get(&pack.id, &pack.slot)
            .map(|r| r.enabled)
            .unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x0100_7EF0_1F8A_F000;
    const ADDON: u64 = 0x0400_7EF0_1F8A_F001;

    const INDEX: [u8; 50] = [
        0x83, 0xac, b'C', b'o', b'n', b't', b'e', b'n', b't', b's', b'N', b'a', b'm', b'e', 0xa3,
        b'd', b'l', b'c', 0xab, b'R', b'e', b'l', b'e', b'a', b's', b'e', b'N', b'a', b'm', b'e',
        0xa3, b'0', b'0', b'2', 0xae, b'R', b'e', b'l', b'e', b'a', b's', b'e', b'V', b'e', b'r',
        b's', b'i', b'o', b'n', 0x00,
    ];

    fn progress() -> Progress {
        Arc::new(Mutex::new((0, 0, String::new())))
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, bytes) in entries {
            zip.start_file(*name, opts).unwrap();
            std::io::Write::write_all(&mut zip, bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    fn write_7z(path: &Path, entries: &[(&str, &[u8])]) {
        let mut w = sevenz_rust2::ArchiveWriter::new(std::fs::File::create(path).unwrap()).unwrap();
        for (name, bytes) in entries {
            let entry = sevenz_rust2::ArchiveEntry::new_file(name);
            w.push_archive_entry(entry, Some(std::io::Cursor::new(bytes.to_vec())))
                .unwrap();
        }
        w.finish().unwrap();
    }

    #[test]
    fn the_content_index_names_the_release() {
        let index = parse_index(&INDEX).expect("the sample index parses");
        assert_eq!(index.contents, "dlc");
        assert_eq!(index.release, "002");
        assert_eq!(index.version, Some(0));
    }

    #[test]
    fn an_index_with_other_fields_still_reads() {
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
        assert!(place("dlc/04007ef01f8af001/0/x.bin").is_none());
        assert!(place("readme.txt").is_none());
        assert!(place("/dlc/04007ef01f8af001/0/romfs/x").is_none());
    }

    #[test]
    fn a_folder_of_packs_is_scanned_with_its_release() {
        let dir = tempfile::tempdir().unwrap();
        let romfs = dir.path().join("04007EF01F8AF001").join("0").join("romfs");
        std::fs::create_dir_all(&romfs).unwrap();
        std::fs::write(romfs.join("Fs.bin"), INDEX).unwrap();
        std::fs::write(romfs.join("data.bin"), b"x").unwrap();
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
        write_zip(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data/a.bin", b"abc"),
                ("README.txt", b"hello"),
            ],
        );
        let plan = inspect(&archive, BASE).expect("the archive holds a pack");
        assert_eq!(plan.items.len(), 1);
        assert_eq!(plan.items[0].files, 2);
        assert_eq!(plan.skipped.len(), 1, "{:?}", plan.skipped);
        let report = apply(&plan, &root, BASE, &progress()).expect("import writes the pack");
        assert_eq!(report.added.len(), 1);
        let romfs = root.join("04007EF01F8AF001").join("0").join("romfs");
        assert_eq!(std::fs::read(romfs.join("data/a.bin")).unwrap(), b"abc");
        assert_eq!(read_index(&romfs).unwrap().release, "002");
        let again = apply(&plan, &root, BASE, &progress()).expect("repeat is refused quietly");
        assert!(again.added.is_empty());
        assert_eq!(again.existing.len(), 1);
        let reg = Registry::load(&root);
        assert_eq!(reg.packages.len(), 1);
        assert_eq!(reg.packages[0].release_name.as_deref(), Some("002"));
        assert_eq!(reg.packages[0].source_archive.as_deref(), Some("pack.zip"));
        assert!(reg.packages[0].archive_sha256.is_some());
        assert_eq!(reg.packages[0].inventory.len(), 2);
    }

    #[test]
    fn an_archive_for_another_title_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("other.zip");
        write_zip(&archive, &[("dlc/01007ef01f8af001/0/romfs/x.bin", b"x")]);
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
        let report = apply(&plan, &root, BASE, &progress()).expect("folder import");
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
        write_zip(
            &archive,
            &[("dlc/04007ef01f8af001/0/romfs/data.bin", b"a different file")],
        );
        let plan = inspect(&archive, BASE).unwrap();
        let err = apply(&plan, &root, BASE, &progress())
            .err()
            .expect("refused");
        assert!(err.contains("different pack"), "{err}");
        assert_eq!(
            std::fs::read(installed.join("data.bin")).unwrap(),
            b"the installed copy"
        );
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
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

    #[test]
    fn a_mod_archive_is_classified_as_a_mod() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("mod.zip");
        write_zip(
            &archive,
            &[
                ("Bigger Bonuses/romfs/GameData/Variable.bin", b"game"),
                ("Bigger Bonuses/plugin.json", b"{}"),
            ],
        );
        let root = dir.path().join("dlc");
        match classify_source(&archive, BASE, &root) {
            Classification::Mod { .. } => {}
            other => panic!("expected Mod, got {other:?}"),
        }
        let err = inspect(&archive, BASE).unwrap_err();
        assert!(err.contains("Mods page"), "{err}");
        assert!(!root.exists());
    }

    #[test]
    fn unknown_and_corrupted_archives_are_not_mods() {
        let dir = tempfile::tempdir().unwrap();
        let unknown = dir.path().join("notes.zip");
        write_zip(&unknown, &[("readme.txt", b"hello")]);
        match classify_source(&unknown, BASE, &dir.path().join("dlc")) {
            Classification::Unsupported { reason, .. } => {
                assert_eq!(reason, UnsupportedReason::Unknown)
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
        let bad = dir.path().join("broken.zip");
        std::fs::write(&bad, b"not a zip").unwrap();
        match classify_source(&bad, BASE, &dir.path().join("dlc")) {
            Classification::Unsupported { reason, .. } => {
                assert_eq!(reason, UnsupportedReason::Corrupted)
            }
            other => panic!("expected Corrupted, got {other:?}"),
        }
        let format = dir.path().join("x.rar");
        std::fs::write(&format, b"x").unwrap();
        match classify_source(&format, BASE, &dir.path().join("dlc")) {
            Classification::Unsupported { reason, .. } => {
                assert_eq!(reason, UnsupportedReason::UnsupportedFormat)
            }
            other => panic!("expected UnsupportedFormat, got {other:?}"),
        }
    }

    #[test]
    fn path_traversal_absolute_paths_and_symlinks_are_refused() {
        // Synthetic archives only; these do not use a real Fortune's Weave DLC archive.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        for (name, entries) in [
            ("traversal.zip", vec![("../escape.txt", b"x".as_slice())]),
            ("absolute.zip", vec![("/abs.txt", b"x".as_slice())]),
            (
                "mixed.zip",
                vec![
                    ("dlc/04007ef01f8af001/0/romfs/Fs.bin", INDEX.as_slice()),
                    ("../escape.txt", b"x".as_slice()),
                ],
            ),
            (
                "nested.zip",
                vec![
                    ("dlc/04007ef01f8af001/0/romfs/Fs.bin", INDEX.as_slice()),
                    (
                        "dlc/04007ef01f8af001/0/romfs/../../escape.txt",
                        b"x".as_slice(),
                    ),
                ],
            ),
            (
                "backslash.zip",
                vec![(
                    "dlc\\04007ef01f8af001\\0\\romfs\\..\\..\\escape.txt",
                    b"x".as_slice(),
                )],
            ),
            ("drive.zip", vec![("C:\\escape.txt", b"x".as_slice())]),
            (
                "unc.zip",
                vec![("//server/share/escape.txt", b"x".as_slice())],
            ),
        ] {
            let archive = dir.path().join(name);
            write_zip(&archive, &entries);
            match classify_source(&archive, BASE, &root) {
                Classification::Unsupported { reason, .. } => {
                    assert_eq!(reason, UnsupportedReason::Unsafe, "{name}")
                }
                other => panic!("{name}: expected Unsafe, got {other:?}"),
            }
            assert!(
                inspect(&archive, BASE).is_err(),
                "{name}: inspect must refuse the archive"
            );
            assert!(!dir.path().join("escape.txt").exists());
        }
        let dir_traversal = dir.path().join("dir-traversal.zip");
        let file = std::fs::File::create(&dir_traversal).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.add_directory("../escape-dir/", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap();
        match classify_source(&dir_traversal, BASE, &root) {
            Classification::Unsupported { reason, .. } => {
                assert_eq!(reason, UnsupportedReason::Unsafe)
            }
            other => panic!("expected Unsafe, got {other:?}"),
        }
        assert!(!dir.path().join("escape-dir").exists());
        let archive7z = dir.path().join("traversal.7z");
        write_7z(&archive7z, &[("../escape.txt", b"x")]);
        match classify_source(&archive7z, BASE, &root) {
            Classification::Unsupported { reason, .. } => {
                assert_eq!(reason, UnsupportedReason::Unsafe)
            }
            other => panic!("expected Unsafe, got {other:?}"),
        }
        assert!(inspect(&archive7z, BASE).is_err());
        assert!(!dir.path().join("escape.txt").exists());
        let link = dir.path().join("link.zip");
        let file = std::fs::File::create(&link).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.add_symlink("dlc/04007ef01f8af001/0/romfs/link", "/etc/passwd", opts)
            .unwrap();
        zip.finish().unwrap();
        match classify_source(&link, BASE, &root) {
            Classification::Unsupported { reason, .. } => {
                assert_eq!(reason, UnsupportedReason::Unsafe)
            }
            other => panic!("expected Unsafe, got {other:?}"),
        }
        assert!(!root.exists());
    }

    #[test]
    fn an_unreadable_content_index_is_missing_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        let archive = dir.path().join("bad-index.zip");
        write_zip(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", b"not a message pack"),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"data"),
            ],
        );
        match classify_source(&archive, BASE, &root) {
            Classification::Unsupported { reason, .. } => {
                assert_eq!(reason, UnsupportedReason::MissingMetadata)
            }
            other => panic!("expected MissingMetadata, got {other:?}"),
        }
        assert!(!root.exists());
        // A pack without any editor-supplied index file still imports: the
        // index is optional in existing installations and folders.
        let no_index = dir.path().join("no-index.zip");
        write_zip(
            &no_index,
            &[("dlc/04007ef01f8af002/0/romfs/data.bin", b"data")],
        );
        assert!(matches!(
            classify_source(&no_index, BASE, &root),
            Classification::AddOn(_)
        ));
    }

    #[test]
    fn excessive_entry_counts_and_sizes_are_refused() {
        let mut c = Collector::with_limits(BASE, 2, 8);
        assert!(c.add_dir("dlc/04007ef01f8af001/0/romfs").is_ok());
        assert!(c.add_dir("dlc/04007ef01f8af001/0/romfs/sub").is_ok());
        assert!(matches!(c.count_entry(), Err(Refusal::TooLarge(_))));

        let mut c = Collector::with_limits(BASE, 10, 8);
        let mut data = &b"123456789"[..];
        let err = c
            .add_file(
                "dlc/04007ef01f8af001/0/romfs/too-big.bin",
                9,
                &mut data,
                false,
            )
            .unwrap_err();
        assert!(matches!(err, Refusal::TooLarge(_)), "{err:?}");

        // The same declared size that fits is read and hashed.
        let mut c = Collector::with_limits(BASE, 10, 8);
        let mut data = &b"12345678"[..];
        assert!(c
            .add_file("dlc/04007ef01f8af001/0/romfs/fits.bin", 8, &mut data, false)
            .is_ok());
    }

    #[test]
    fn importing_preserves_base_game_files_and_other_user_content() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        let base = dir.path().join("game");
        std::fs::create_dir_all(base.join("romfs")).unwrap();
        std::fs::write(base.join("romfs/Base.bin"), b"base").unwrap();
        std::fs::create_dir_all(root.join("unrelated")).unwrap();
        std::fs::write(root.join("unrelated/user.txt"), b"keep").unwrap();
        let archive = dir.path().join("pack.zip");
        write_zip(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"data"),
            ],
        );
        let plan = inspect(&archive, BASE).unwrap();
        apply(&plan, &root, BASE, &progress()).unwrap();
        assert_eq!(std::fs::read(base.join("romfs/Base.bin")).unwrap(), b"base");
        assert_eq!(
            std::fs::read(root.join("unrelated/user.txt")).unwrap(),
            b"keep"
        );
        assert!(root.join("04007EF01F8AF001/0/romfs/data.bin").is_file());
    }

    #[test]
    fn incomplete_addon_layout_and_other_metadata_are_distinguished() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("empty-folder");
        std::fs::create_dir_all(folder.join("dlc/04007ef01f8af001/0/romfs")).unwrap();
        match classify_source(&folder, BASE, &dir.path().join("dlc")) {
            Classification::Unsupported { reason, .. } => {
                assert_eq!(reason, UnsupportedReason::Incomplete)
            }
            other => panic!("expected Incomplete, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_detection_handles_renamed_archives_partial_overlap_and_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        let first = dir.path().join("first.zip");
        write_zip(
            &first,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"data"),
            ],
        );
        let c1 = classify_source(&first, BASE, &root);
        let Classification::AddOn(a1) = c1 else {
            panic!()
        };
        assert!(a1.can_install() && a1.new_count() == 1);
        apply(&a1.plan, &root, BASE, &progress()).unwrap();

        // Different filename, same content: duplicate by content, not by name.
        let renamed = dir.path().join("renamed.zip");
        std::fs::copy(&first, &renamed).unwrap();
        let Classification::AddOn(a2) = classify_source(&renamed, BASE, &root) else {
            panic!()
        };
        assert!(a2.all_duplicate());
        assert!(a2.duplicate_count() == 1);
        assert!(a2.duplicate_notice().unwrap().contains(DUPLICATE_NOTICE));
        assert!(!a2.can_install());

        // Different archive filename and bytes, same DLC content: still duplicate.
        let rezipped = dir.path().join("rezipped.zip");
        write_zip(
            &rezipped,
            &[
                ("04007ef01f8af001/0/romfs/data.bin", b"data"),
                ("04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
            ],
        );
        let Classification::AddOn(a3) = classify_source(&rezipped, BASE, &root) else {
            panic!()
        };
        assert!(a3.all_duplicate());
        assert!(!a3.exact_archive);

        // Partial overlap: one existing pack plus one new pack.
        let partial = dir.path().join("partial.zip");
        write_zip(
            &partial,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"data"),
                ("dlc/04007ef01f8af002/0/romfs/Fs.bin", &INDEX),
            ],
        );
        let Classification::AddOn(a4) = classify_source(&partial, BASE, &root) else {
            panic!()
        };
        assert!(a4.can_install());
        assert_eq!(a4.duplicate_count(), 1);
        assert_eq!(a4.new_count(), 1);
        let rep = apply(&a4.plan, &root, BASE, &progress()).unwrap();
        assert_eq!(rep.added.len(), 1);
        assert_eq!(rep.existing.len(), 1);
        assert!(root.join("04007EF01F8AF002/0/romfs/Fs.bin").is_file());

        // Same id/slot with different content is a conflict, not overwritten.
        let conflict = dir.path().join("conflict.zip");
        write_zip(
            &conflict,
            &[("dlc/04007ef01f8af001/0/romfs/data.bin", b"changed")],
        );
        let Classification::AddOn(a5) = classify_source(&conflict, BASE, &root) else {
            panic!()
        };
        assert!(a5.has_conflicts());
        assert!(!a5.can_install());
        assert!(apply(&a5.plan, &root, BASE, &progress()).is_err());
        assert_eq!(
            std::fs::read(root.join("04007EF01F8AF001/0/romfs/data.bin")).unwrap(),
            b"data"
        );
    }

    #[test]
    fn registry_excludes_disabled_packs_and_cleans_interrupted_staging() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        let archive = dir.path().join("pack.zip");
        write_zip(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"data"),
            ],
        );
        let plan = inspect(&archive, BASE).unwrap();
        apply(&plan, &root, BASE, &progress()).unwrap();
        let packs = scan(&root, BASE);
        set_enabled(&root, BASE, &packs[0], false).unwrap();
        assert_eq!(
            disabled_ids(&root, BASE),
            vec!["04007EF01F8AF001".to_string()]
        );
        let mut ui = Ui::default();
        ui.sync(Some(&root), Some(BASE));
        assert!(!ui.is_enabled(&packs[0]));
        set_enabled(&root, BASE, &packs[0], true).unwrap();
        assert!(disabled_ids(&root, BASE).is_empty());

        let stale = root.join(".import-123-stale");
        std::fs::create_dir_all(stale.join("04007EF01F8AF002/romfs")).unwrap();
        std::fs::write(stale.join("04007EF01F8AF002/romfs/x"), b"partial").unwrap();
        assert_eq!(recover_interrupted(&root), 1);
        assert!(!stale.exists());
    }

    #[test]
    fn a_failed_extraction_leaves_no_partial_pack_or_staging() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        let archive = dir.path().join("pack.zip");
        write_zip(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"data"),
            ],
        );
        let mut plan = inspect(&archive, BASE).unwrap();
        // Corrupt the expected hash after inspection: extraction verification
        // must fail and leave no installed pack or staging folder.
        plan.items[0].inventory[1].sha256 = "0".repeat(64);
        let err = apply(&plan, &root, BASE, &progress()).unwrap_err();
        assert!(err.contains("verification"), "{err}");
        assert!(!root.join("04007EF01F8AF001").exists());
        assert!(!std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(".import-")));
        assert!(Registry::load(&root).packages.is_empty());
    }

    #[test]
    fn a_mid_import_failure_rolls_back_the_moved_pack_and_preserves_user_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        std::fs::create_dir_all(root.join("unrelated")).unwrap();
        std::fs::write(root.join("unrelated/keep.txt"), b"keep").unwrap();
        // A synthetic multi-pack archive whose second pack cannot be moved
        // because a regular file occupies its title folder.
        std::fs::write(root.join("04007EF01F8AF002"), b"blocker").unwrap();
        let archive = dir.path().join("two-packs.zip");
        write_zip(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"first"),
                ("dlc/04007ef01f8af002/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af002/0/romfs/data.bin", b"second"),
            ],
        );
        let plan = inspect(&archive, BASE).unwrap();
        assert_eq!(plan.items.len(), 2);
        let err = apply(&plan, &root, BASE, &progress()).unwrap_err();
        assert!(err.contains("creating"), "{err}");
        assert!(!root.join("04007EF01F8AF001").exists());
        assert!(!root.join("04007EF01F8AF002/0").exists());
        assert_eq!(
            std::fs::read(root.join("04007EF01F8AF002")).unwrap(),
            b"blocker"
        );
        assert_eq!(
            std::fs::read(root.join("unrelated/keep.txt")).unwrap(),
            b"keep"
        );
        assert!(!Registry::path(&root).exists());
        assert!(!std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|e| { e.file_name().to_string_lossy().starts_with(".import-") }));
    }

    #[test]
    fn a_registry_save_failure_rolls_back_the_imported_pack() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        // A directory at the registry temp path makes Registry::save fail after
        // the synthetic pack has been moved into its final folder.
        std::fs::create_dir_all(root.join(".emblemweave-dlc.json.tmp")).unwrap();
        let archive = dir.path().join("pack.zip");
        write_zip(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"data"),
            ],
        );
        let plan = inspect(&archive, BASE).unwrap();
        let err = apply(&plan, &root, BASE, &progress()).unwrap_err();
        assert!(err.contains("saving the add-on registry failed"), "{err}");
        assert!(!root.join("04007EF01F8AF001").exists());
        assert!(!Registry::path(&root).exists());
        assert!(Registry::load(&root).packages.is_empty());
        assert!(root.join(".emblemweave-dlc.json.tmp").is_dir());
        assert!(!std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|e| { e.file_name().to_string_lossy().starts_with(".import-") }));
    }

    #[test]
    fn a_synthetic_archive_that_gains_a_traversal_entry_is_refused_during_staging() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dlc");
        let archive = dir.path().join("late-traversal.zip");
        write_zip(
            &archive,
            &[("dlc/04007ef01f8af001/0/romfs/data.bin", b"safe")],
        );
        let plan = inspect(&archive, BASE).unwrap();
        // Replace the inspected synthetic archive before extraction so the
        // staging pass must reject the added traversal entry itself.
        write_zip(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"safe"),
                ("dlc/04007ef01f8af001/0/romfs/../../escape.txt", b"escaped"),
            ],
        );
        let err = apply(&plan, &root, BASE, &progress()).unwrap_err();
        assert!(err.contains("outside"), "{err}");
        assert!(!dir.path().join("escape.txt").exists());
        assert!(!root.join("04007EF01F8AF001").exists());
        assert!(!Registry::path(&root).exists());
        assert!(!std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .any(|e| { e.file_name().to_string_lossy().starts_with(".import-") }));
    }

    #[test]
    fn seven_zip_packs_are_classified_and_installed() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("pack.7z");
        write_7z(
            &archive,
            &[
                ("dlc/04007ef01f8af001/0/romfs/Fs.bin", &INDEX),
                ("dlc/04007ef01f8af001/0/romfs/data.bin", b"data"),
            ],
        );
        let plan = inspect(&archive, BASE).unwrap();
        let root = dir.path().join("dlc");
        let report = apply(&plan, &root, BASE, &progress()).unwrap();
        assert_eq!(report.added.len(), 1);
        assert_eq!(
            read_index(&root.join("04007EF01F8AF001/0/romfs"))
                .unwrap()
                .release,
            "002"
        );
    }

    /// Optional local reference fixtures for manual verification.
    fn reference_dump() -> Option<PathBuf> {
        std::env::var_os("EW_REFERENCE_DLC_DUMP").map(PathBuf::from)
    }

    fn reference_archive() -> Option<PathBuf> {
        std::env::var_os("EW_REFERENCE_DLC_ARCHIVE").map(PathBuf::from)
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
        assert_eq!(plan.items.len(), packs.len());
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
        assert_eq!(
            plan.items[0].index.as_ref().map(|i| i.release.as_str()),
            Some("002")
        );
        let report = apply(&plan, &root, BASE, &progress()).expect("the archive applies");
        assert_eq!(report.added.len(), 1);
        let packs = scan(&root, BASE);
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].files, 1);
        assert_eq!(
            packs[0].index.as_ref().map(|i| i.release.as_str()),
            Some("002")
        );
        assert_eq!(
            walk_size(&pack_path(&root, "04007EF01F8AF001", "0")).0,
            1,
            "one pack file on disk"
        );
        let reg = Registry::load(&root);
        assert_eq!(reg.packages.len(), 1);
        assert_eq!(reg.packages[0].id, "04007EF01F8AF001");
        let plan = inspect(archive, BASE).expect("the archive still inspects");
        let report = apply(&plan, &root, BASE, &progress()).expect("a repeat is not fatal");
        assert!(report.added.is_empty());
        assert_eq!(report.existing.len(), 1);
        assert_eq!(
            walk_size(&pack_path(&root, "04007EF01F8AF001", "0")).0,
            1,
            "the pack was not duplicated"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
