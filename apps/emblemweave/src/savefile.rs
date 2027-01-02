//! Fortune's Weave save slots: reading, editing and writing one slot file
//! (`Auto`, `Chapter_Ism_0_3`, ...).
//!
//! The container, as the game writes it:
//!
//! ```text
//! 0x000 u32 0xCDEFBCDD
//! 0x004 u32 length of the header checksum window (0xE0)
//! 0x008 u32 FNV-1a 32 over file[0x1F .. 0x1F + window]
//! 0x100 u32 file length - 0x104
//! 0x104 u32 0xCDEFBCDD
//! 0x108 u32 length of the zstd frame
//! 0x10C u32 FNV-1 32 over the decompressed payload
//! 0x110 u32 3 (zstd)
//! 0x124     zstd frame to the end of the file
//! ```
//!
//! The payload is the game's object tree. Its first u32 points (pointers are
//! `(v & 0xFFFFFF) - 32`) at a table of `(FNV-1 32 of the block name, pointer
//! to the block)` pairs; each block starts with a pointer to its end.
//! Game ids (people, classes, items) are stored as the low 32 bits of the
//! FNV-1 64 hash of their id string, such as `PID_カイ`. The strings come from
//! the player's own game data, so nothing of the game is shipped here.
//!
//! When EmblemWeave writes a slot it compresses the payload with zstd level 3,
//! the same frame shape the game writes. The first time a slot is written, the
//! untouched original is kept beside it as `<slot>.orig`.

pub mod gamedata;
pub mod reference;
pub mod report;

use ew_format::nup::{Nup, Package, PackageKind};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAGIC: u32 = 0xCDEF_BCDD;
const HDR_FNV_START: usize = 0x1F;
const HDR_FNV_LEN: usize = 0xE0;
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
const ZSTD_FRAME_TYPE: u32 = 3;
/// The game's account save buffer is 64 MiB. A slot whose payload is larger
/// than that could never load in the game, so the native check rejects it.
const NATIVE_SAVE_CAPACITY: usize = 64 * 1024 * 1024;
/// The container header is 0x124 bytes and the zstd frame starts there.
const SLOT_HEADER_LEN: usize = 0x124;
/// Largest slot file the game can write: its 64 MiB save buffer plus the header
/// and zstd's worst-case frame overhead for that payload (well under 1 MiB).
pub(crate) const MAX_SLOT_FILE_BYTES: usize = NATIVE_SAVE_CAPACITY + 4 * 1024 * 1024;

/// Reject a file that is larger than any slot the game can write, before it is
/// read into memory. A damaged or hostile file must stop Play, not exhaust it.
pub(crate) fn check_slot_size(len: u64) -> Result<(), String> {
    if len > MAX_SLOT_FILE_BYTES as u64 {
        return Err(format!(
            "the save file is {len} bytes, larger than the {MAX_SLOT_FILE_BYTES}-byte slot container the game can write"
        ));
    }
    Ok(())
}

pub fn fnv1a32(data: &[u8]) -> u32 {
    data.iter().fold(0x811C_9DC5u32, |h, &b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    })
}

pub fn fnv1_32(data: &[u8]) -> u32 {
    data.iter().fold(0x811C_9DC5u32, |h, &b| {
        h.wrapping_mul(0x0100_0193) ^ b as u32
    })
}

pub fn fnv1_64(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| {
        h.wrapping_mul(0x0000_0100_0000_01B3) ^ b as u64
    })
}

/// How the save stores a game id string.
pub fn id_hash(id: &str) -> u32 {
    fnv1_64(id.as_bytes()) as u32
}

/// The key of a support pair: FNV-1 32 of `RID_<a>_RID_<b>`, in the canonical
/// order of `GameData/Reliance.bin`. No bundled pair table is needed.
pub fn support_pair_hash(a: &str, b: &str) -> u32 {
    fnv1_32(format!("RID_{a}_RID_{b}").as_bytes())
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
}

/// Why header offset 0x110 names a frame type this build cannot decode, or
/// `None` for type 3 (zstd). Only type 3 is known.
fn frame_type_problem(raw: &[u8]) -> Option<String> {
    match u32_at(raw, 0x110) {
        Some(ZSTD_FRAME_TYPE) => None,
        Some(other) => Some(format!(
            "unsupported save frame type {other} (only type 3, zstd, is supported)"
        )),
        None => Some("the slot has no frame type".into()),
    }
}

fn ptr(v: u32) -> usize {
    ((v & 0x00FF_FFFF) as usize).wrapping_sub(32)
}

/// Named blocks of the payload, by the FNV-1 32 of their name.
pub const BLOCK_NAMES: [&str; 20] = [
    "Header",
    "GameSound",
    "GameSchedule",
    "GameUserData",
    "HubData",
    "GmapSpotMgr",
    "GmapTroopMgr",
    "GameGmapData",
    "GameRestartData",
    "SubquestData",
    "SideStoryData",
    "Calendar",
    "RecommendData",
    "Random",
    "UnitPool",
    "RidePool",
    "LegionPool",
    "Transporter",
    "HubSeq",
    "Data",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// One row of the fixed convoy store: the quantity and item tag/id offsets are
/// relative to the convoy itself. An empty row has `item_at == 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConvoySlot {
    pub qty_at: usize,
    pub tag_at: usize,
    pub item_at: usize,
}

/// The convoy block as ReWeaver and fefw-editor describe it: a count and a
/// fixed row of `[u16 quantity][item tag, id]` entries. Stackable items keep
/// their quantity here; gear uses one row per copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Convoy {
    pub at: usize,
    pub count: usize,
    pub slots: Vec<ConvoySlot>,
}

impl Convoy {
    /// The item id stored in one filled row, when the row is inside the
    /// payload. Empty rows have no item.
    pub fn item_id(&self, payload: &[u8], index: usize) -> Option<u32> {
        let slot = self.slots.get(index)?;
        if slot.item_at == 0 {
            return None;
        }
        let at = self.at.checked_add(slot.item_at)?;
        u32_at(payload, at)
    }

    /// A byte pattern that finds this convoy in the game's memory. It starts at
    /// the convoy pointer (which tells this `Transporter` copy apart from the
    /// restart and reliquary copies), keeps the row count and empty rows exact,
    /// and leaves the first filled row's quantity wild so a later pickup still
    /// matches. `None` when the convoy holds no items yet.
    pub fn pattern(&self, payload: &[u8]) -> Option<Vec<Option<u8>>> {
        let first = self.slots.iter().position(|s| s.item_at != 0)?;
        let end = self.slots[first].qty_at.checked_add(7)?;
        if self.at.checked_add(end)? > payload.len() {
            return None;
        }
        let mut out = Vec::with_capacity(end);
        for o in 0..end {
            if o >= self.slots[first].qty_at && o < self.slots[first].qty_at + 2 {
                out.push(None);
            } else {
                out.push(Some(payload[self.at + o]));
            }
        }
        Some(out)
    }
}

fn convoy_at(payload: &[u8], at: usize, end: usize, count: usize) -> Option<Convoy> {
    let mut i = at.checked_add(7)?;
    let mut slots = Vec::with_capacity(count);
    for _ in 0..count {
        if i + 2 > end {
            return None;
        }
        let qty_at = i - at;
        let qty = u16::from_le_bytes([payload[i], payload[i + 1]]);
        i += 2;
        let (tag_at, item_at) = if qty == 0 {
            (0, 0)
        } else {
            let tag = *payload.get(i)?;
            let size = match tag {
                0x41 => 5,
                0x61 => 13,
                _ => return None,
            };
            if i + size > end {
                return None;
            }
            (i - at, i + 1 - at)
        };
        slots.push(ConvoySlot {
            qty_at,
            tag_at,
            item_at,
        });
        i += if qty == 0 {
            0
        } else if payload[tag_at + at] == 0x61 {
            13
        } else {
            5
        };
    }
    // The node ends with at most three alignment bytes after the last row.
    (i <= end && end - i < 4).then_some(Convoy { at, count, slots })
}

/// Decode one zstd frame and stop at `limit` bytes, so a corrupt or hostile
/// frame cannot make the launcher allocate without bound. A payload larger
/// than the game's save buffer could never load in the game.
fn decode_payload(frame: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let decoder = ruzstd::decoding::StreamingDecoder::new(std::io::Cursor::new(frame))
        .map_err(|e| format!("decompressing: {e}"))?;
    let mut limited = decoder.take(limit as u64 + 1);
    let mut payload = Vec::new();
    limited
        .read_to_end(&mut payload)
        .map_err(|e| format!("decompressing: {e}"))?;
    if payload.len() > limit {
        return Err(format!(
            "the save payload is larger than the game's {limit}-byte save buffer"
        ));
    }
    Ok(payload)
}

/// One decoded slot.
#[derive(Debug, Clone)]
pub struct Slot {
    pub path: PathBuf,
    raw: Vec<u8>,
    zstd_at: usize,
    pub payload: Vec<u8>,
}

impl Slot {
    pub fn open(path: &Path) -> Result<Slot, String> {
        let meta =
            std::fs::metadata(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        check_slot_size(meta.len())?;
        let raw = std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
        Self::from_bytes(path, raw)
    }

    pub fn from_bytes(path: &Path, raw: Vec<u8>) -> Result<Slot, String> {
        if raw.is_empty() {
            return Err("not a Fortune's Weave save slot (the save file is empty)".into());
        }
        if raw.len() < SLOT_HEADER_LEN {
            return Err(format!(
                "not a Fortune's Weave save slot (the file is {} bytes, shorter than the {SLOT_HEADER_LEN}-byte slot header)",
                raw.len()
            ));
        }
        check_slot_size(raw.len() as u64)?;
        if u32_at(&raw, 0) != Some(MAGIC) {
            return Err(format!(
                "not a Fortune's Weave save slot (header magic 0x{:08X})",
                u32_at(&raw, 0).unwrap_or(0)
            ));
        }
        // The container header is 0x124 bytes and the zstd frame follows it.
        // Search only after the header, as the engine's own save guard does, so
        // header bytes that match the zstd magic cannot hide the real frame.
        // 0x110 names the frame type: only type 3 (zstd) is known. A zeroed
        // header with no frame is an incomplete write, not a future format.
        let frame_type = u32_at(&raw, 0x110).unwrap_or(0);
        if frame_type != 0 && frame_type != ZSTD_FRAME_TYPE {
            return Err(
                frame_type_problem(&raw).unwrap_or_else(|| "the slot has no frame type".into())
            );
        }
        let zstd_at = SLOT_HEADER_LEN
            + raw[SLOT_HEADER_LEN..]
                .windows(ZSTD_MAGIC.len())
                .position(|w| w == ZSTD_MAGIC)
                .ok_or("the slot holds no zstd frame")?;
        if frame_type != ZSTD_FRAME_TYPE {
            return Err(
                frame_type_problem(&raw).unwrap_or_else(|| "the slot has no frame type".into())
            );
        }
        let payload = decode_payload(&raw[zstd_at..], NATIVE_SAVE_CAPACITY)?;
        Ok(Slot {
            path: path.to_path_buf(),
            raw,
            zstd_at,
            payload,
        })
    }

    /// Decode the frame with the same zstd library and one-shot call the game's
    /// native hook uses. `ruzstd` accepts some frames native zstd rejects, most
    /// importantly a frame with a bad checksum but otherwise intact payload.
    pub fn native_payload(&self) -> Result<Vec<u8>, String> {
        // The game passes the compressed size from the slot header to zstd, so
        // decode exactly that slice. Decoding to the end of the file instead
        // would miss a damaged length field: a smaller length truncates the
        // frame at boot and a larger one reads past it, while both can still
        // look valid to a decoder that ignores the header (#77).
        let declared = u32_at(&self.raw, 0x108).ok_or("the slot has no frame length")? as usize;
        if declared == 0 {
            return Err("the slot's frame length is zero".into());
        }
        let end = self
            .zstd_at
            .checked_add(declared)
            .ok_or("the slot's frame length overflows")?;
        let frame = self.raw.get(self.zstd_at..end).ok_or_else(|| {
            format!(
                "the slot says its frame is {declared} bytes, but only {} bytes follow the frame start",
                self.raw.len().saturating_sub(self.zstd_at)
            )
        })?;
        // The native output must match the payload ruzstd read. Giving the
        // one-shot call exactly that size catches a frame that expands to a
        // different length, and avoids allocating the game's full 64 MiB save
        // buffer for every launch. A payload beyond that buffer could never
        // load in the game either.
        if self.payload.len() > NATIVE_SAVE_CAPACITY {
            return Err(format!(
                "the slot's payload is {} bytes, larger than the game's save buffer",
                self.payload.len()
            ));
        }
        // The game passes the header's frame length to one zstd frame; the
        // engine's save guard requires that length to be exactly one complete
        // frame, so trailing bytes inside the declared length are damage too.
        match zstd::zstd_safe::find_frame_compressed_size(frame) {
            Ok(n) if n == frame.len() => {}
            Ok(n) => {
                return Err(format!(
                    "native zstd: the slot's frame length is {declared} bytes, but its zstd frame is {n} bytes"
                ));
            }
            Err(_) => {
                return Err(format!(
                    "native zstd: the slot's {declared}-byte frame is not a complete zstd frame"
                ));
            }
        }
        zstd::bulk::decompress(frame, self.payload.len().max(1))
            .map_err(|e| format!("native zstd: {e}"))
    }

    /// Reject a frame the game's native decoder would reject, and require the
    /// native payload to match the one the launcher read.
    pub fn native_check(&self) -> Result<(), String> {
        let native = self.native_payload()?;
        if native != self.payload {
            return Err(format!(
                "native zstd decoded {} bytes, the slot's decoder decoded {}",
                native.len(),
                self.payload.len()
            ));
        }
        Ok(())
    }

    /// Problems with the slot's checksums and container markers, empty when it
    /// is intact. These are the same fields the engine's save guard checks, so
    /// a slot accepted here is one the game can open.
    pub fn verify(&self) -> Vec<String> {
        let mut out = Vec::new();
        if u32_at(&self.raw, 0x104) != Some(MAGIC) {
            out.push("slot marker at 0x104 mismatch".into());
        }
        let window = u32_at(&self.raw, 4).map(|w| w as usize).unwrap_or(0);
        let header = if window == 0 {
            None
        } else {
            HDR_FNV_START
                .checked_add(window)
                .and_then(|end| self.raw.get(HDR_FNV_START..end))
        };
        if header.map(fnv1a32) != u32_at(&self.raw, 8) {
            out.push(if window == 0 {
                "header checksum window is zero".into()
            } else {
                "header checksum mismatch".into()
            });
        }
        if u32_at(&self.raw, 0x10C) != Some(fnv1_32(&self.payload)) {
            out.push("payload checksum mismatch".into());
        }
        if let Some(problem) = frame_type_problem(&self.raw) {
            out.push(problem);
        }
        out
    }

    /// The slot file with the current payload and fresh checksums.
    ///
    /// The payload is compressed with the same zstd the game writes. An
    /// earlier version stored it in raw (uncompressed) blocks: valid zstd that
    /// every decoder reads, but the game refused such a slot on load, so the
    /// written frame now matches the shape of the game's own frame.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.raw[..self.zstd_at].to_vec();
        out.extend(
            zstd::bulk::compress(&self.payload, 3)
                .unwrap_or_else(|_| raw_zstd_frame(&self.payload)),
        );
        let n = out.len();
        out[0x100..0x104].copy_from_slice(&((n - 0x104) as u32).to_le_bytes());
        out[0x104..0x108].copy_from_slice(&MAGIC.to_le_bytes());
        out[0x108..0x10C].copy_from_slice(&((n - self.zstd_at) as u32).to_le_bytes());
        out[0x10C..0x110].copy_from_slice(&fnv1_32(&self.payload).to_le_bytes());
        out[0x110..0x114].copy_from_slice(&3u32.to_le_bytes());
        // A zero or out-of-range window is not a slot the engine's save guard
        // accepts, and hashing past the header would panic, so the header
        // written back always names a window that stays inside the slot.
        let window = u32_at(&out, 4)
            .map(|w| w as usize)
            .filter(|&w| {
                w > 0
                    && HDR_FNV_START
                        .checked_add(w)
                        .is_some_and(|end| end <= out.len())
            })
            .unwrap_or(HDR_FNV_LEN);
        out[4..8].copy_from_slice(&(window as u32).to_le_bytes());
        let sum = fnv1a32(&out[HDR_FNV_START..HDR_FNV_START + window]);
        out[8..12].copy_from_slice(&sum.to_le_bytes());
        out
    }

    /// Decode `bytes` and require the checksums and the native decoder to
    /// accept them. `what` names the copy in the error: the edited slot or the
    /// kept original.
    fn checked(path: &Path, bytes: Vec<u8>, what: &str) -> Result<Slot, String> {
        let slot = Slot::from_bytes(path, bytes)?;
        let problems = slot.verify();
        if !problems.is_empty() {
            return Err(format!(
                "the {what} failed validation: {}",
                problems.join(", ")
            ));
        }
        slot.native_check()?;
        Ok(slot)
    }

    /// Problems with the payload's block table, empty when it is intact. Every
    /// block must start and end inside the payload and no two may overlap.
    /// `blocks()` already drops entries that do not resolve; this catches a
    /// table that still parses but describes overlapping or out-of-range
    /// regions, which the game's loader would follow into unrelated objects.
    pub fn structure_problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut prev_end = 0usize;
        for b in self.blocks() {
            if b.start < 4 || b.end > self.payload.len() || b.start >= b.end {
                out.push(format!(
                    "block {} at 0x{:X}-0x{:X} is outside the {}-byte payload",
                    b.name,
                    b.start,
                    b.end,
                    self.payload.len()
                ));
            }
            if b.start < prev_end {
                out.push(format!(
                    "block {} at 0x{:X} overlaps the block before it",
                    b.name, b.start
                ));
            }
            prev_end = prev_end.max(b.end);
        }
        out
    }

    /// Write the slot back. The first write keeps the untouched original as
    /// `<slot>.orig` and every later write keeps the file it replaces as the
    /// next `<slot>.bakN`, so repeated edits stay recoverable one step back.
    /// The new file is written beside the slot, checked with the same decoder
    /// and checksums the game uses, and only then swapped in.
    pub fn save(&mut self) -> Result<(), String> {
        // The bytes this slot was opened from (or last saved as) still have to
        // be the bytes on disk. A game autosave or a second editor between the
        // open and the save would otherwise be silently overwritten, and the
        // offsets this editor holds would no longer describe the file.
        if self.path.is_file() {
            let on_disk = std::fs::read(&self.path)
                .map_err(|e| format!("reading {}: {e}", self.path.display()))?;
            if on_disk != self.raw {
                return Err(format!(
                    "{} changed on disk since the editor opened it, so nothing was written. Close and reopen the slot to edit the current save",
                    self.path.display()
                ));
            }
        }
        // Every current edit writes in place. A payload that changed length
        // means an edit resized the object tree, which moves every block after
        // it and leaves the game reading pointers into the wrong bytes.
        let opened = Self::from_bytes(&self.path, self.raw.clone()).ok();
        if let Some(before) = &opened {
            if before.payload.len() != self.payload.len() {
                return Err(format!(
                    "the edited payload is {} bytes, but this slot's is {}; the edit resized the object tree, so nothing was written",
                    self.payload.len(),
                    before.payload.len()
                ));
            }
            // A block table that was intact before the edit and is not now was
            // written into by one of the edits. Refuse it rather than hand the
            // game a container whose pointers disagree with its bytes.
            if before.structure_problems().is_empty() && !self.structure_problems().is_empty() {
                return Err(format!(
                    "the edit damaged the save's block table ({}), so nothing was written. Reopen the slot and try again",
                    self.structure_problems().join("; ")
                ));
            }
        }
        let bytes = self.to_bytes();
        // Validate exactly what will land on disk before replacing the slot. A
        // checksum or frame that the game's native decoder rejects must never
        // be written, even if the in-memory payload looked readable.
        let check = Self::checked(&self.path, bytes.clone(), "edited slot")?;
        // Only a slot that passed validation may leave a backup behind: a
        // refused save must not create .orig for a file it never wrote.
        let orig = with_suffix(&self.path, ".orig");
        let first_save = !orig.exists();
        if self.path.is_file() && first_save {
            crate::saves::copy_new_file(&self.path, &orig)
                .map_err(|e| format!("keeping the original: {e}"))?;
        } else if self.path.is_file() {
            // The first save's predecessor is `.orig`; every later save keeps
            // what it replaces as the next numbered backup, which the Saves
            // page already lists and restores.
            crate::saves::keep_slot_backup(&self.path)
                .map_err(|e| format!("keeping the previous save: {e}"))?;
        }
        // The bytes that are on disk right now, so a failed read-back can put them back exactly.
        let previous = self.raw.clone();
        replace_slot_file(&self.path, &bytes)?;
        // A written file is not a valid slot until it has been read back from disk and parsed. The checks above ran on the
        // bytes in memory; a short write, a failing disk or another program touching the file would not show up there. If
        // the read-back fails or holds a different payload, the bytes from before the save are put back, so a save either
        // lands verified or leaves the slot as it was.
        let read_back = std::fs::read(&self.path)
            .map_err(|e| format!("reading back {}: {e}", self.path.display()))
            .and_then(|raw| Self::checked(&self.path, raw, "saved slot"));
        let saved = match read_back {
            Ok(slot) if slot.payload == check.payload => slot,
            Ok(_) => {
                if let Err(rb) = replace_slot_file(&self.path, &previous) {
                    return Err(format!(
                        "the saved slot read back from disk with a different payload, and putting the file from before the save back also failed: {rb}"
                    ));
                }
                return Err(
                    "the saved slot read back from disk with a different payload, so the file from before the save was put back"
                        .into(),
                );
            }
            Err(e) => {
                if let Err(rb) = replace_slot_file(&self.path, &previous) {
                    return Err(format!(
                        "the saved slot did not read back from disk ({e}), and putting the file from before the save back also failed: {rb}"
                    ));
                }
                return Err(format!(
                    "the saved slot did not read back from disk ({e}), so the file from before the save was put back"
                ));
            }
        };
        self.zstd_at = self.zstd_at.min(bytes.len());
        self.raw = bytes;
        self.payload = saved.payload;
        Ok(())
    }

    /// Whether [`Slot::restore_original`] has a copy to restore.
    pub fn has_original(&self) -> bool {
        with_suffix(&self.path, ".orig").is_file()
    }

    /// Put the untouched copy kept by [`Slot::save`] back. The current file is
    /// first copied to `<slot>.pre-restore`, so restoring is itself reversible.
    /// Returns the number of bytes restored.
    pub fn restore_original(&mut self) -> Result<usize, String> {
        let orig = with_suffix(&self.path, ".orig");
        if !orig.is_file() {
            return Err("the original copy is not available for this slot".into());
        }
        let raw = std::fs::read(&orig).map_err(|e| format!("reading {}: {e}", orig.display()))?;
        let restored = Self::checked(&self.path, raw, "original copy")?;
        let before = with_suffix(&self.path, ".pre-restore");
        if self.path.is_file() {
            std::fs::copy(&self.path, &before)
                .map_err(|e| format!("keeping the edited slot: {e}"))?;
        }
        replace_slot_file(&self.path, &restored.raw)?;
        let n = restored.raw.len();
        *self = restored;
        Ok(n)
    }

    pub fn blocks(&self) -> Vec<Block> {
        let p = &self.payload;
        let Some(table) = u32_at(p, 0).map(ptr) else {
            return Vec::new();
        };
        if table == 0 || table >= p.len() {
            return Vec::new();
        }
        let names: HashMap<u32, &str> = BLOCK_NAMES
            .iter()
            .map(|n| (fnv1_32(n.as_bytes()), *n))
            .collect();
        let mut out = Vec::new();
        let mut i = table;
        while i + 8 <= p.len() {
            let (h, s) = (u32_at(p, i).unwrap(), ptr(u32_at(p, i + 4).unwrap()));
            if (4..p.len().saturating_sub(4)).contains(&s) {
                let e = ptr(u32_at(p, s).unwrap());
                if s < e && e <= p.len() {
                    out.push(Block {
                        name: names
                            .get(&h)
                            .map(|n| n.to_string())
                            .unwrap_or(format!("#{h:08X}")),
                        start: s,
                        end: e,
                    });
                }
            }
            i += 8;
        }
        out.sort_by_key(|b| b.start);
        out
    }

    pub fn block(&self, name: &str) -> Option<Block> {
        self.blocks().into_iter().find(|b| b.name == name)
    }

    /// The convoy store inside `Transporter`, when this slot has one.
    ///
    /// The game writes a fixed row of item quantities; the save editor calls
    /// its marker/count layout the convoy. Looking for that layout inside the
    /// block is what the editor does too, because the block's first bytes are
    /// its end pointer rather than the row count.
    /// Set the quantities of a convoy without moving any row. A quantity of
    /// zero is refused: an empty row has no tag or item bytes, so turning a
    /// filled row into one would change the row's size and every pointer after
    /// it. Use the game to remove an item.
    pub fn set_convoy_quantities(
        &mut self,
        c: &Convoy,
        quantities: &[u16],
    ) -> Result<usize, String> {
        if quantities.len() != c.slots.len() {
            return Err("the convoy changed while it was being edited; reopen the slot".into());
        }
        for (i, (slot, &qty)) in c.slots.iter().zip(quantities).enumerate() {
            if slot.item_at == 0 {
                if qty != 0 {
                    return Err(format!("row {i} is empty and cannot be given a quantity"));
                }
                continue;
            }
            if !(1..=9999).contains(&qty) {
                return Err(format!("row {i}: a quantity must be between 1 and 9999"));
            }
            let at = c.at + slot.qty_at;
            self.payload
                .get_mut(at..at + 2)
                .ok_or("the convoy row is outside the save payload")?
                .copy_from_slice(&qty.to_le_bytes());
        }
        Ok(c.slots.len())
    }

    pub fn convoy(&self) -> Option<Convoy> {
        let b = self.block("Transporter")?;
        let p = &self.payload;
        let end = b.end.min(p.len());
        let mut at = b.start;
        while at + 7 <= end {
            if p[at + 4] == 1 {
                let count = u16::from_le_bytes([p[at + 5], p[at + 6]]) as usize;
                if (16..=4096).contains(&count) {
                    if let Some(c) = convoy_at(p, at, end, count) {
                        return Some(c);
                    }
                }
            }
            at += 1;
        }
        None
    }

    /// The free-time clock the slot was saved at: year, month, day, hour,
    /// minute, second. The game mirrors this in `GameSchedule`; it is the value
    /// that advances in six-hour steps as free-time turns are spent.
    pub fn game_clock(&self) -> Option<[u8; 7]> {
        let b = self.block("GameSchedule")?;
        let p = &self.payload;
        if b.end - b.start != 24 || p.get(b.start + 4) != Some(&1) || b.start + 12 > p.len() {
            return None;
        }
        let mut clock = [0u8; 7];
        clock.copy_from_slice(&p[b.start + 5..b.start + 12]);
        let year = u16::from_le_bytes([clock[0], clock[1]]);
        if !(1000..=3000).contains(&year)
            || !(1..=12).contains(&clock[2])
            || !(1..=31).contains(&clock[3])
            || clock[4] >= 24
            || clock[5] >= 60
            || clock[6] >= 60
        {
            return None;
        }
        Some(clock)
    }

    /// The route lord the slot was saved on, from `GameUserData`'s route byte.
    /// This is the character whose route the player is in, not merely the first
    /// protagonist anywhere in the roster.
    pub fn route_lord(&self) -> Option<&'static str> {
        let at = self.user_data()?;
        route_lord_key(*self.payload.get(at + 3)?)
    }

    /// Eshmel's body type from the player-profile record in `GameUserData`.
    /// The record stores an Eshmel person id, then one of the game's own
    /// `PRF_イシュマール` portrait ids: the three base ids are Type A (male), and
    /// the three `（女性）` ids are Type B (female). A save with none of those
    /// ids is not guessed at; the caller keeps the existing fallback.
    pub fn eshmel_variant(&self) -> Option<EshmelVariant> {
        let b = self.block("GameUserData")?;
        eshmel_variant_in(&self.payload, b.start, b.end)
    }

    /// The player's custom name, when the slot stores one. The game writes it
    /// as `[0x03, 0x09, 0x00, len, name bytes, 0]` in the player data and in the
    /// restart/unit-pool copies, so every copy is found and changed together.
    pub fn character_name(&self) -> Option<String> {
        let (_, len, start) = self.character_name_fields().into_iter().next()?;
        let raw = &self.payload[start..start + len];
        let end = raw
            .iter()
            .rposition(|&b| b != 0 && b != b' ')
            .map(|i| i + 1)
            .unwrap_or(0);
        Some(String::from_utf8_lossy(&raw[..end]).into_owned())
    }

    /// The space the save reserves for the name. The field is fixed-length, so
    /// a replacement must fit in the same bytes; the rest is space padding.
    pub fn character_name_limit(&self) -> Option<usize> {
        self.character_name_fields()
            .into_iter()
            .map(|(_, len, _)| len)
            .min()
    }

    /// Rename the player in every copy of the name field. Returns how many
    /// copies changed. The layout is not resized: a shorter name is padded with
    /// spaces, which is what the game's fixed seven-byte field accepts; pointers
    /// and the slot's checksummed frame keep their offsets.
    pub fn set_character_name(&mut self, name: &str) -> Result<usize, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("the character name cannot be empty".into());
        }
        if name.contains('\0') {
            return Err("the character name cannot contain a NUL".into());
        }
        let fields = self.character_name_fields();
        if fields.is_empty() {
            return Err("this slot has no editable character name".into());
        }
        let limit = fields.iter().map(|(_, len, _)| *len).min().unwrap_or(0);
        if name.len() > limit {
            return Err(format!(
                "the character name is limited to {limit} bytes by this save"
            ));
        }
        let bytes = name.as_bytes();
        for (_, len, start) in &fields {
            self.payload[*start..*start + *len].fill(b' ');
            self.payload[*start..*start + bytes.len()].copy_from_slice(bytes);
        }
        Ok(fields.len())
    }

    /// Every stored player-name field: prefix offset, reserved length, and the
    /// first name byte.
    fn character_name_fields(&self) -> Vec<(usize, usize, usize)> {
        const TAG: [u8; 3] = [0x03, 0x09, 0x00];
        let p = &self.payload;
        let mut out = Vec::new();
        for i in 0..p.len().saturating_sub(5) {
            if p[i..i + 3] != TAG {
                continue;
            }
            let len = p[i + 3] as usize;
            if !(1..=64).contains(&len) || i + 4 + len >= p.len() {
                continue;
            }
            let start = i + 4;
            let raw = &p[start..start + len];
            // A shorter replacement is padded with spaces; an older edit may
            // still have NUL padding. Both are valid storage for the fixed field.
            if p[start + len] != 0 || raw.first() == Some(&0) || std::str::from_utf8(raw).is_err() {
                continue;
            }
            out.push((i, len, start));
        }
        out
    }

    /// Offset of the player data (gold and the like), when the slot has it.
    fn user_data(&self) -> Option<usize> {
        let b = self.block("GameUserData")?;
        (self.payload.get(b.start + 4) == Some(&23) && b.start + 4 + 19 <= self.payload.len())
            .then_some(b.start + 4)
    }

    pub fn player(&self) -> Option<Player> {
        let at = self.user_data()?;
        Some(Player {
            gold: u32_at(&self.payload, at + 6)?,
            renown: u32_at(&self.payload, at + 10)?,
            karma: u32_at(&self.payload, at + 15).unwrap_or(0),
        })
    }

    /// What the Saves page shows about a slot without changing it: gold and renown from the player record, the chapter and
    /// date from the header, and how many named flags the GameUserData block stores.
    ///
    /// The player record starts at GameUserData + 4, with gold at +6 and renown at +10; a flag list is a
    /// `[u32 next][u8 0][u16 count]` head followed by `[u32 name][value]` entries, the value one byte or, behind a 0xFF
    /// marker, an i32. Anything that cannot be read stays `None`.
    pub fn summary(&self) -> Summary {
        let p = &self.payload;
        let mut s = Summary::default();
        if let Some(player) = self.player() {
            s.gold = Some(player.gold);
            s.renown = Some(player.renown);
        }
        s.story = self.story();
        if let Some(b) = self.block("GameUserData") {
            s.flags = count_flags(p, b.start, b.end);
        }
        s
    }

    /// Where the story bytes live: the `Header` block, when it still starts with
    /// the fixed marker every real save carries.
    fn story_at(&self) -> Option<usize> {
        let b = self.block("Header")?;
        let at = b.start;
        if self.payload.get(at + 8..at + 12)? != STORY_MARKER.as_slice() {
            return None;
        }
        (at + 0x1B <= b.end && b.end <= self.payload.len()).then_some(at)
    }

    /// The story the slot resumes at.
    ///
    /// Checked against the real saves in one account: the three bytes at Header
    /// +0x0C, +0x0D and +0x0E are 3/1/1 to 3/1/4 in the five `Chapter_Seo_…`
    /// saves and 9/0/2 to 9/0/3 in the `Chapter_Ism_…` ones, exactly the three
    /// numbers the game puts in those file names, and the save whose chapter
    /// byte is 4 is the one the game's own slot card showed as Chapter 4. The
    /// five date bytes at Header +0x16 are the same in `GameSchedule` +5: the
    /// save the card showed as 3/1/1449 holds year 0x05A9 = 1449, month 3 and
    /// day 1. A header without the marker, or with a value that cannot be a
    /// story (chapter 0, month 13), reads as unknown rather than a guess.
    pub fn story(&self) -> Option<Story> {
        let at = self.story_at()?;
        let p = &self.payload;
        let s = Story {
            route: p[at + 0x0C],
            part: p[at + 0x0D],
            chapter: p[at + 0x0E],
            year: u16::from_le_bytes([p[at + 0x16], p[at + 0x17]]),
            month: p[at + 0x18],
            day: p[at + 0x19],
        };
        (s.route > 0
            && s.part < 16
            && (1..=99).contains(&s.chapter)
            && (1000..=3000).contains(&s.year)
            && (1..=12).contains(&s.month)
            && s.day >= 1
            && s.day <= days_in_month(s.year, s.month))
        .then_some(s)
    }

    /// Write the chapter and the in-game date in place.
    ///
    /// The three story bytes and the five date bytes never change length, so no
    /// block, pointer or table moves. The date is stored twice, in the header
    /// and at +5 of `GameSchedule`; both copies must agree before either is
    /// written, and both are written, so the game cannot read one and show the
    /// other. The route and the part are not written: they belong to the story
    /// branch, not to a save edit. The caller's save path then writes the frame
    /// and reads the file back, as with every other edit.
    pub fn set_story(&mut self, s: &Story) -> Result<(), String> {
        let at = self
            .story_at()
            .ok_or("this slot's header does not carry the story fields")?;
        if !(1..=99).contains(&s.chapter) {
            return Err("the chapter must be between 1 and 99".into());
        }
        if !(1000..=3000).contains(&s.year) {
            return Err("the year must be between 1000 and 3000".into());
        }
        if !(1..=12).contains(&s.month) {
            return Err("the month must be between 1 and 12".into());
        }
        let last_day = days_in_month(s.year, s.month);
        if s.day < 1 || s.day > last_day {
            return Err(format!(
                "day {} is not valid for {}/{}; that month has {} day(s)",
                s.day, s.month, s.year, last_day
            ));
        }
        if s.route != self.payload[at + 0x0C] || s.part != self.payload[at + 0x0D] {
            return Err("the route and the part are shown but not written".into());
        }
        let sch = self.block("GameSchedule").ok_or(
            "this slot has no GameSchedule block, so the other copy of the date cannot be found",
        )?;
        if sch.start + 10 > self.payload.len() {
            return Err("the GameSchedule block is too short for the date".into());
        }
        let header_date = &self.payload[at + 0x16..at + 0x1B];
        if &self.payload[sch.start + 5..sch.start + 10] != header_date {
            return Err(
                "the two copies of the in-game date disagree, so nothing was written; reopen the slot".into(),
            );
        }
        let mut date = [0u8; 5];
        date.copy_from_slice(header_date);
        date[0..2].copy_from_slice(&s.year.to_le_bytes());
        date[2] = s.month;
        date[3] = s.day;
        self.payload[at + 0x0E] = s.chapter;
        self.payload[at + 0x16..at + 0x1B].copy_from_slice(&date);
        self.payload[sch.start + 5..sch.start + 10].copy_from_slice(&date);
        Ok(())
    }

    pub fn set_player(&mut self, p: &Player) -> bool {
        let Some(at) = self.user_data() else {
            return false;
        };
        if at + 19 > self.payload.len() {
            return false;
        }
        self.payload[at + 6..at + 10].copy_from_slice(&p.gold.to_le_bytes());
        self.payload[at + 10..at + 14].copy_from_slice(&p.renown.to_le_bytes());
        self.payload[at + 15..at + 19].copy_from_slice(&p.karma.to_le_bytes());
        true
    }

    /// Every named flag list in `GameUserData`, with the exact byte of each
    /// value. Only values already present are exposed; adding or removing an
    /// entry would resize the list and move every pointer after it.
    pub fn flag_maps(&self) -> Vec<FlagMap> {
        let Some(b) = self.block("GameUserData") else {
            return Vec::new();
        };
        scan_flag_maps(&self.payload, b.start, b.end)
    }

    /// Change the values of existing flags in place. The flags must be the ones
    /// this slot returned: an entry is matched by list, hash and offset, so a
    /// stale editor list is rejected instead of writing at a guessed offset.
    /// A compact flag cannot be promoted to an i32 here (that would resize the
    /// list); use a value of 254 or less for it.
    pub fn set_flag_values(&mut self, flags: &[Flag]) -> Result<usize, String> {
        if flags.is_empty() {
            return Ok(0);
        }
        let maps = self.flag_maps();
        for flag in flags {
            if !(0..=0x7FFF_FFFF).contains(&flag.value) {
                return Err(format!(
                    "flag {:08x}: a value must be between 0 and 2147483647",
                    flag.hash
                ));
            }
            let map = maps
                .get(flag.map)
                .ok_or_else(|| format!("flag {:08x}: its list is no longer present", flag.hash))?;
            let hits: Vec<&Flag> = map.flags.iter().filter(|f| f.hash == flag.hash).collect();
            if hits.len() != 1 || hits[0].value_at != flag.value_at || hits[0].wide != flag.wide {
                return Err(format!(
                    "flag {:08x}: it is missing, duplicated or has moved; reopen the slot",
                    flag.hash
                ));
            }
            if !flag.wide && flag.value > 254 {
                return Err(format!(
                    "flag {:08x}: this save stores it in one byte, so the largest value is 254; wider values would move the list",
                    flag.hash
                ));
            }
        }
        for flag in flags {
            write_flag(&mut self.payload, flag)?;
        }
        Ok(flags.len())
    }

    /// Locate the dense support-point table in `GameUserData`. The pair hashes
    /// and names come from the player's own `Reliance.bin`; the save supplies
    /// the 12-byte rows. Only a complete table for the loaded game data is
    /// accepted, so a half-recognized region is never offered for editing.
    pub fn support_points(&self, ids: &Ids) -> Option<SupportTable> {
        let b = self.block("GameUserData")?;
        let known = ids.support_pair_hashes();
        scan_support_table(
            &self.payload,
            b.start,
            b.end,
            &known,
            &ids.support_people,
            &ids.support_ids,
        )
    }

    /// Write point values into the rows the editor returned. Every row is
    /// matched by offset and pair hash before anything is written, and the
    /// extra word and every other save field stay untouched.
    pub fn set_support_points(&mut self, table: &SupportTable) -> Result<usize, String> {
        if table.points.is_empty() {
            return Ok(0);
        }
        let end = table
            .at
            .checked_add(
                table
                    .points
                    .len()
                    .checked_mul(12)
                    .ok_or("the support table is too large")?,
            )
            .ok_or("the support table is too large")?;
        if end > self.payload.len() {
            return Err("the support table is outside the save payload".into());
        }
        // The rows must sit inside GameUserData, where `support_points` found
        // them. Matching pair hashes alone are not enough: the same sequence
        // can be copied elsewhere in the payload, or left over from a slot the
        // editor has since replaced, and writing there would corrupt an
        // unrelated block.
        let block = self
            .block("GameUserData")
            .ok_or("this save has no GameUserData block")?;
        if table.at < block.start || end > block.end {
            return Err(
                "the support table is not inside the GameUserData block; reopen the slot".into(),
            );
        }
        for (i, row) in table.points.iter().enumerate() {
            if row.points > SUPPORT_MAX_POINTS {
                return Err(format!(
                    "{} and {}: support points must be between 0 and {SUPPORT_MAX_POINTS}",
                    row.a, row.b
                ));
            }
            let at = table.at + i * 12;
            if u32_at(&self.payload, at) != Some(row.hash) {
                return Err(
                    "the support table changed while it was being edited; reopen the slot".into(),
                );
            }
        }
        for (i, row) in table.points.iter().enumerate() {
            let at = table.at + i * 12 + 4;
            self.payload[at..at + 4].copy_from_slice(&row.points.to_le_bytes());
        }
        Ok(table.points.len())
    }

    /// The units recorded in the slot: every place a known person id is
    /// followed by a known class id and a stat block. A unit can appear more
    /// than once (the party, a restart copy); each copy is listed.
    pub fn units(&self, ids: &Ids) -> Vec<Unit> {
        let p = &self.payload;
        let mut out = Vec::new();
        if ids.people.is_empty() {
            return out;
        }
        for o in 0..p.len().saturating_sub(80) {
            let person = u32_at(p, o).unwrap();
            let Some(name) = ids.people.get(&person) else {
                continue;
            };
            let class = u32_at(p, o + 4).unwrap();
            if !ids.classes.is_empty() && !ids.classes.contains_key(&class) {
                continue;
            }
            let class_name = ids
                .classes
                .get(&class)
                .cloned()
                .unwrap_or_else(|| format!("class {class:08x}"));
            if let Some(mut u) = parse_unit(p, o, name, class, class_name) {
                if let Some((table, m)) = find_masteries(p, u.level_at + 5) {
                    let mut after = table + 1 + 3 * m.len();
                    u.masteries = m;
                    if let Some((classes, next)) = find_classes(p, after, &ids.classes) {
                        u.classes = classes;
                        after = next;
                    }
                    if let Some((items, spells)) = find_items(p, after, &ids.items) {
                        u.items = items;
                        u.spells = spells;
                    }
                }
                out.push(u);
            }
        }
        out
    }

    /// Write the editable fields of `u` back into the payload, returning how
    /// many bytes were written. The unit must be one [`Slot::units`] returned:
    /// an offset that no longer fits the payload is refused instead of
    /// panicking, so a stale editor state cannot take the launcher down.
    pub fn write_unit(&mut self, u: &Unit) -> Result<usize, String> {
        // Validate every field before the first byte changes. A rejected edit leaves the slot payload
        // exactly as it was, and no input is silently clamped: the old code capped EXP at 99 and HP at
        // 255, which wrote a different value from the one the person entered.
        let who = if u.name.is_empty() {
            format!("unit record at {:#x}", u.at)
        } else {
            format!("unit {}", u.name)
        };
        if !(1..=99).contains(&u.level) {
            return Err(format!(
                "{who}: level {} is outside the valid range 1-99",
                u.level
            ));
        }
        if u.exp > 99 {
            return Err(format!(
                "{who}: EXP into the level {} is outside the valid range 0-99",
                u.exp
            ));
        }
        let (hp_min, hp_max) = match u.hp_width {
            4 | 2 => (5u16, 999u16),
            1 => (5u16, 255u16),
            other => {
                return Err(format!(
                    "{who}: HP width {other} is not a save format this editor writes"
                ))
            }
        };
        if u.max_hp < hp_min || u.max_hp > hp_max {
            return Err(format!(
                "{who}: max HP {} must be between {hp_min} and {hp_max} for HP width {}",
                u.max_hp, u.hp_width
            ));
        }
        if u.class == 0 {
            return Err(format!("{who}: class id 0 is not a valid class"));
        }
        for (i, v) in u.stats.iter().enumerate() {
            if *v > 255 {
                return Err(format!(
                    "{who}: stat {} value {} is outside the valid range 0-255",
                    STAT_NAMES.get(i).copied().unwrap_or("stat"),
                    v
                ));
            }
        }
        for &(_, k, v) in &u.masteries {
            if v > 9999 {
                return Err(format!(
                    "{who}: mastery {} experience {} is outside the valid range 0-9999",
                    MASTERY_NAMES.get(k as usize).copied().unwrap_or("mastery"),
                    v
                ));
            }
        }
        for &(o, id) in u.classes.iter().chain(&u.items).chain(&u.spells) {
            if id == 0 {
                return Err(format!(
                    "{who}: the id at offset {o} is 0, not a valid class, item or spell id"
                ));
            }
        }
        // Compute and check every target range before the first write, so an offset error in a
        // later field cannot leave the payload partly changed.
        let class_at =
            u.at.checked_add(4)
                .ok_or("the unit's class offset overflows")?;
        let exp_at = u
            .level_at
            .checked_add(1)
            .ok_or("the unit's experience offset overflows")?;
        let hp_at = u
            .level_at
            .checked_add(5)
            .ok_or("the unit's HP offset overflows")?;
        let hp_len = match u.hp_width {
            4 | 2 => u.hp_width as usize,
            1 => 1,
            other => {
                return Err(format!(
                    "{who}: HP width {other} is not a save format this editor writes"
                ))
            }
        };
        let mut spans: Vec<(usize, usize, &str)> = vec![
            (class_at, 4, "the unit's class"),
            (u.level_at, 1, "the unit's level"),
            (exp_at, 2, "the unit's experience"),
            (hp_at, hp_len, "the unit's max HP"),
        ];
        for i in 0..u.stats.len() {
            let at = u
                .stats_at
                .checked_add(2 * i)
                .ok_or("a stat offset overflows")?;
            spans.push((at, 2, "a unit stat"));
        }
        for &(o, _, _) in &u.masteries {
            spans.push((o, 2, "a mastery"));
        }
        for &(o, _) in u.classes.iter().chain(&u.items).chain(&u.spells) {
            spans.push((o, 4, "an item, spell or class id"));
        }
        let payload_len = self.payload.len();
        for (at, len, what) in spans {
            let end = at
                .checked_add(len)
                .ok_or_else(|| format!("{what}: the offset overflows"))?;
            if at > payload_len || end > payload_len {
                return Err(format!(
                    "{what}: the offset {at} is outside the save payload ({payload_len} bytes)"
                ));
            }
        }
        let p = &mut self.payload;
        let mut written = 0usize;
        // The person id at `at` is never changed; the class id directly after
        // it is. Learned classes are a separate list and are deliberately not
        // rewritten: changing one does not rebuild the class history.
        written += put(p, class_at, &u.class.to_le_bytes(), "the unit's class")?;
        for (i, v) in u.stats.iter().enumerate() {
            let at = u
                .stats_at
                .checked_add(2 * i)
                .ok_or("a stat offset overflows")?;
            written += put(p, at, &v.to_le_bytes(), "a unit stat")?;
        }
        written += put(p, u.level_at, &[u.level], "the unit's level")?;
        for &(o, _, v) in &u.masteries {
            written += put(p, o, &v.to_le_bytes(), "a mastery")?;
        }
        for &(o, id) in u.classes.iter().chain(&u.items).chain(&u.spells) {
            written += put(p, o, &id.to_le_bytes(), "an item, spell or class id")?;
        }
        let total = (u.level as u16 - 1) * 100 + u.exp as u16;
        written += put(p, exp_at, &total.to_le_bytes(), "the unit's experience")?;
        match u.hp_width {
            4 => {
                written += put(
                    p,
                    hp_at,
                    &(u.max_hp as u32).to_le_bytes(),
                    "the unit's max HP",
                )?
            }
            2 => written += put(p, hp_at, &u.max_hp.to_le_bytes(), "the unit's max HP")?,
            1 => written += put(p, hp_at, &[u.max_hp as u8], "the unit's max HP")?,
            other => {
                return Err(format!(
                    "{who}: HP width {other} is not a save format this editor writes"
                ))
            }
        }
        Ok(written)
    }

    /// Checks every class, item and spell id in `units` against the game data that was loaded. A save from a
    /// different game version, or a row edited to an unknown id, is refused before anything is staged. The
    /// check is skipped for a table the game data did not provide (empty map), so a missing RomFS never
    /// blocks an unrelated edit; the page already tells the person when the ids are unavailable.
    pub fn validate_unit_ids(&self, units: &[Unit], ids: &Ids) -> Result<(), String> {
        for u in units {
            let who = if u.name.is_empty() {
                format!("unit record at {:#x}", u.at)
            } else {
                format!("unit {}", u.name)
            };
            if !ids.classes.is_empty() && !ids.classes.contains_key(&u.class) {
                return Err(format!(
                    "{who}: class id {:#x} is not in the loaded game data",
                    u.class
                ));
            }
            if !ids.classes.is_empty() {
                for &(o, id) in &u.classes {
                    if !ids.classes.contains_key(&id) {
                        return Err(format!(
                            "{who}: registered class id {:#x} at offset {o} is not in the loaded game data",
                            id
                        ));
                    }
                }
            }
            if !ids.items.is_empty() {
                for &(o, id) in &u.items {
                    if !ids.items.contains_key(&id) {
                        return Err(format!(
                            "{who}: item id {:#x} at offset {o} is not in the loaded game data",
                            id
                        ));
                    }
                }
                // Spells are parsed from and shown with the item-id map (see Slot::units and the
                // editor picker), so they are validated against that same namespace.
                for &(o, id) in &u.spells {
                    if !ids.items.contains_key(&id) {
                        return Err(format!(
                            "{who}: spell id {:#x} at offset {o} is not in the loaded game data",
                            id
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

fn with_suffix(p: &Path, s: &str) -> PathBuf {
    let mut o = p.as_os_str().to_owned();
    o.push(s);
    PathBuf::from(o)
}

static SAVE_TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn temp_sibling(path: &Path, tag: &str) -> PathBuf {
    let seq = SAVE_TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "slot".into());
    path.with_file_name(format!(
        "{name}.emblemweave-{tag}-{}-{seq}.tmp",
        std::process::id()
    ))
}

fn write_synced_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = crate::saves::open_new_synced(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

fn rename_replace_durable(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let ok = unsafe {
            MoveFileExW(
                from.as_ptr(),
                to.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(from, to)?;
        // Flush the directory entry so a power loss after the replace cannot resurrect the old file.
        crate::saves::sync_parent_dir(to)
    }
}

/// Write validated slot bytes to a temporary sibling, flush them, and replace `path` with one durable rename.
pub(crate) fn replace_slot_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    for _ in 0..32 {
        let tmp = temp_sibling(path, "write");
        match write_synced_new(&tmp, bytes) {
            Ok(()) => {
                if let Err(e) = rename_replace_durable(&tmp, path) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("replacing {}: {e}", path.display()));
                }
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("writing {}: {e}", tmp.display()));
            }
        }
    }
    Err(format!(
        "writing a temporary copy of {}: no free temporary name",
        path.display()
    ))
}

/// Write `bytes` at `at`, refusing an offset that does not fit the payload.
fn put(p: &mut [u8], at: usize, bytes: &[u8], what: &str) -> Result<usize, String> {
    let end = at
        .checked_add(bytes.len())
        .ok_or_else(|| format!("{what}: the offset overflows"))?;
    let len = p.len();
    p.get_mut(at..end)
        .ok_or_else(|| {
            format!("{what}: the offset {at} is outside the save payload ({len} bytes)")
        })?
        .copy_from_slice(bytes);
    Ok(bytes.len())
}

/// The save's route code to the portrait key of its route lord. The codes are
/// the game's own: Cai 1, Dietrich 2, Theodora 3, Leda 4, Eshmel 9.
pub fn route_lord_key(code: u8) -> Option<&'static str> {
    match code {
        1 => Some("cai"),
        2 => Some("dietrich"),
        3 => Some("theodora"),
        4 => Some("leda"),
        9 => Some("eshmel"),
        _ => None,
    }
}

/// Which Eshmel body the player selected. The save records this as a portrait
/// profile id, not as a gender byte or a roster variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EshmelVariant {
    Male,
    Female,
}

/// `PID_イシュマール`, the player's person id in the profile record.
const ESHMEL_PID: u32 = 0x9940_8C08;

/// `PRF_イシュマール`, `PRF_イシュマール（第二部）`, `PRF_イシュマール（第三部）`.
const ESHMEL_MALE_PROFILES: [u32; 3] = [0x70EB_CDB9, 0x4C98_9ECD, 0xE920_8C4A];

/// The same three profiles with `（女性）` (female) in their game-data names.
const ESHMEL_FEMALE_PROFILES: [u32; 3] = [0xFAAD_4DB8, 0x8C18_55B2, 0xA4FB_BEEF];

/// Read the player-profile record without touching it. The marker is the
/// fixed `28 08 00` field head, followed by the unit number, `PID_イシュマール`
/// and the portrait id. Every real Eshmel profile checked (Part 3 route and
/// chapter saves) has this order, and the Theodora saves carry a different PRF
/// id in the same player record rather than an Eshmel id.
fn eshmel_variant_in(p: &[u8], start: usize, end: usize) -> Option<EshmelVariant> {
    let end = end.min(p.len());
    let mut at = start;
    while at + 15 <= end {
        if p[at..at + 3] == [0x28, 0x08, 0x00] && u32_at(p, at + 7) == Some(ESHMEL_PID) {
            let prf = u32_at(p, at + 11)?;
            if ESHMEL_MALE_PROFILES.contains(&prf) {
                return Some(EshmelVariant::Male);
            }
            if ESHMEL_FEMALE_PROFILES.contains(&prf) {
                return Some(EshmelVariant::Female);
            }
            return None;
        }
        at += 1;
    }
    None
}

/// A zstd frame holding `data` in raw blocks.
pub fn raw_zstd_frame(data: &[u8]) -> Vec<u8> {
    let mut out = ZSTD_MAGIC.to_vec();
    // Single segment, 4-byte content size, no checksum, no dictionary.
    out.push(0b1010_0000);
    out.extend((data.len() as u32).to_le_bytes());
    const MAX: usize = 128 * 1024;
    let mut chunks = data.chunks(MAX).peekable();
    if data.is_empty() {
        out.extend([1, 0, 0]);
    }
    while let Some(c) = chunks.next() {
        let last = chunks.peek().is_none() as u32;
        let h = last | ((c.len() as u32) << 3);
        out.extend(&h.to_le_bytes()[..3]);
        out.extend(c);
    }
    out
}

/// The read-only facts the Saves page reports for a slot. Every field is optional because a slot that does not carry that
/// part has to read as unknown; the page shows a gap rather than a zero.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub gold: Option<u32>,
    pub renown: Option<u32>,
    pub story: Option<Story>,
    pub flags: Option<usize>,
}

/// The fixed bytes that follow the story fields in the header of every real slot.
const STORY_MARKER: [u8; 4] = [0x0F, 0x02, 0x00, 0x00];

/// The story a slot resumes at, read from its `Header` block: the route, part and
/// chapter the game also names its chapter saves after, and the in-game date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Story {
    pub route: u8,
    pub part: u8,
    pub chapter: u8,
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

/// True for a Gregorian leap year (the calendar the game's in-game dates use).
pub fn is_leap_year(year: u16) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// The number of days in an in-game month. Returns 0 for a month outside 1-12.
pub fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// The word the game's own chapter file names use for a route id, from the saves
/// this was checked on (3 is `Seo`, 9 is `Ism`). An unknown route is named by
/// its number by the caller, never by a guess.
pub fn story_route_name(route: u8) -> Option<&'static str> {
    match route {
        3 => Some("Seo"),
        9 => Some("Ism"),
        _ => None,
    }
}

impl Story {
    /// The name the game gives a chapter save here (`Chapter_Seo_1_4`), when the
    /// route is one of the two the real saves named.
    pub fn file_name(&self) -> Option<String> {
        story_route_name(self.route).map(|r| format!("Chapter_{r}_{}_{}", self.part, self.chapter))
    }

    /// The in-game date as the game writes it.
    pub fn date(&self) -> String {
        format!("{}/{}/{}", self.month, self.day, self.year)
    }
}

/// Every named flag list between `start` and `end`. A list is a header whose
/// fifth byte is 0 and whose `u16` at +5 is its count; entries are a u32 name
/// plus either one byte of value or a 0xFF marker and an i32. A walk that runs
/// past the list's own end is abandoned, which is how a false hit on the
/// header pattern is skipped.
fn scan_flag_maps(p: &[u8], start: usize, end: usize) -> Vec<FlagMap> {
    let end = end.min(p.len());
    let mut out = Vec::new();
    let mut i = start;
    while i + 7 <= end {
        if p[i + 4] != 0 {
            i += 1;
            continue;
        }
        let count = u16::from_le_bytes([p[i + 5], p[i + 6]]) as usize;
        let next = u32_at(p, i).map(ptr).unwrap_or(0);
        if count == 0 || next <= i || next > end {
            i += 1;
            continue;
        }
        let mut at = i + 7;
        let mut flags = Vec::with_capacity(count);
        let mut ok = true;
        for _ in 0..count {
            if at + 5 > next {
                ok = false;
                break;
            }
            let hash = u32_at(p, at).unwrap();
            if p[at + 4] == 0xFF {
                if at + 9 > next {
                    ok = false;
                    break;
                }
                let value = i32::from_le_bytes(p[at + 5..at + 9].try_into().unwrap());
                flags.push(Flag {
                    map: out.len(),
                    hash,
                    value_at: at + 5,
                    wide: true,
                    value,
                });
                at += 9;
            } else {
                flags.push(Flag {
                    map: out.len(),
                    hash,
                    value_at: at + 4,
                    wide: false,
                    value: p[at + 4] as i32,
                });
                at += 5;
            }
        }
        if ok && at <= next && next - at <= 4 {
            out.push(FlagMap { start: i, flags });
            i = at;
        } else {
            i += 1;
        }
    }
    out
}

fn count_flags(p: &[u8], start: usize, end: usize) -> Option<usize> {
    let total: usize = scan_flag_maps(p, start, end)
        .iter()
        .map(|m| m.flags.len())
        .sum();
    (total > 0).then_some(total)
}

/// Find the dense `[hash][points][extra]` table. Its alignment differs between
/// saves, so the phase is taken from the recognized hashes themselves. A
/// result is returned only when the full cross-product of the loaded RID list
/// is present in one contiguous run.
fn scan_support_table(
    p: &[u8],
    start: usize,
    end: usize,
    known: &HashMap<u32, (usize, usize)>,
    names: &[String],
    raw_names: &[String],
) -> Option<SupportTable> {
    let end = end.min(p.len());
    let count = names.len();
    if count < 2 || known.len() != count * (count - 1) / 2 || start >= end {
        return None;
    }
    let mut hits = Vec::new();
    for at in start..end.saturating_sub(11) {
        if u32_at(p, at).is_some_and(|v| known.contains_key(&v)) {
            hits.push(at);
        }
    }
    if hits.len() < 3 {
        return None;
    }
    let mut phases = [0usize; 12];
    for &at in &hits {
        phases[(at - start) % 12] += 1;
    }
    let phase = (0..12).max_by_key(|&i| phases[i])?;
    let first = *hits.iter().find(|&&at| (at - start) % 12 == phase)?;
    let last = *hits.iter().rev().find(|&&at| (at - start) % 12 == phase)?;
    if (last - first) % 12 != 0 {
        return None;
    }
    let rows = (last - first) / 12 + 1;
    if rows != known.len() {
        return None;
    }
    let mut points = Vec::with_capacity(rows);
    for i in 0..rows {
        let at = first + i * 12;
        let hash = u32_at(p, at)?;
        let (a, b) = *known.get(&hash)?;
        points.push(SupportPoint {
            at,
            hash,
            points: u32_at(p, at + 4)?,
            extra: u32_at(p, at + 8)?,
            a: names.get(a).or_else(|| raw_names.get(a))?.clone(),
            b: names.get(b).or_else(|| raw_names.get(b))?.clone(),
        });
    }
    Some(SupportTable { at: first, points })
}

fn write_flag(p: &mut [u8], flag: &Flag) -> Result<(), String> {
    let width = if flag.wide { 4 } else { 1 };
    let value = p
        .get_mut(flag.value_at..flag.value_at + width)
        .ok_or_else(|| {
            format!(
                "flag {:08x}: its value is outside the save payload",
                flag.hash
            )
        })?;
    if flag.wide {
        value.copy_from_slice(&flag.value.to_le_bytes());
    } else {
        value[0] = flag.value as u8;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Player {
    pub gold: u32,
    pub renown: u32,
    /// Karma Shards, the currency the boon shrines spend. The player record has
    /// room for this word even in slots written before the editor exposed it;
    /// a slot that does not carry it reads as zero.
    pub karma: u32,
}

/// One entry in the save's named flag store (`GameUserData`). The value is
/// edited in place: a compact byte stays a byte and a wide entry stays an
/// i32, so no list, pointer or record changes size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flag {
    /// Index of the flag list this entry belongs to, in [`Slot::flag_maps`] order.
    pub map: usize,
    /// FNV-1 32 of the game's flag name.
    pub hash: u32,
    pub value_at: usize,
    /// A 0xFF marker followed by an i32, rather than one byte.
    pub wide: bool,
    pub value: i32,
}

/// One `[u32 next][u8 0][u16 count]` list of named flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagMap {
    pub start: usize,
    pub flags: Vec<Flag>,
}

/// The game's support point ceiling (level 5).
pub const SUPPORT_MAX_POINTS: u32 = 3200;

/// The cumulative points at which support levels 2-5 begin.
pub const SUPPORT_LEVEL_POINTS: [u32; 4] = [400, 1400, 2400, 3200];

pub fn support_level(points: u32) -> u8 {
    1 + SUPPORT_LEVEL_POINTS
        .iter()
        .filter(|&&need| points >= need)
        .count() as u8
}

pub fn support_next_level(points: u32) -> Option<u32> {
    SUPPORT_LEVEL_POINTS
        .iter()
        .copied()
        .find(|&need| points < need)
}

/// One `[u32 pair hash][u32 points][u32 extra]` support row. The pair hash is
/// derived from `Reliance.bin`; `extra` is never written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportPoint {
    pub at: usize,
    pub hash: u32,
    pub points: u32,
    pub extra: u32,
    pub a: String,
    pub b: String,
}

/// The dense support-point table inside `GameUserData`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupportTable {
    pub at: usize,
    pub points: Vec<SupportPoint>,
}

pub const STAT_NAMES: [&str; 9] = ["HP", "Str", "Mag", "Dex", "Spd", "Lck", "Def", "Res", "Cha"];

/// One copy of a unit's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub at: usize,
    pub name: String,
    pub class: u32,
    pub class_name: String,
    pub stats_at: usize,
    /// What each stat has gained from level-ups (the game adds the class and
    /// personal bases on top), current HP first.
    pub stats: [u16; 9],
    pub level_at: usize,
    pub level: u8,
    /// Experience into the current level (0-99).
    pub exp: u8,
    pub max_hp: u16,
    pub hp_width: u8,
    /// Weapon and movement masteries: (offset of the value, key, cumulative
    /// experience). Keys are [`MASTERY_NAMES`].
    pub masteries: Vec<(usize, u8, u16)>,
    /// Registered class history: (offset of the class id, class id). The list
    /// is fixed-length; editing an existing id cannot move the records after
    /// it. Adding or removing an entry is deliberately not supported.
    pub classes: Vec<(usize, u32)>,
    /// Carried items, then known spells: (offset of the item id, item id).
    pub items: Vec<(usize, u32)>,
    pub spells: Vec<(usize, u32)>,
}

/// Mastery keys, in the order the game stores them.
pub const MASTERY_NAMES: [&str; 13] = [
    "Sword",
    "Lance",
    "Axe",
    "Bow",
    "Fist",
    "Black magic",
    "White magic",
    "Other (7)",
    "Infantry",
    "Horse",
    "Armor",
    "Wing",
    "Flag",
];

/// Experience at which each mastery grade starts.
pub const GRADES: [(&str, u16); 12] = [
    ("E", 0),
    ("E+", 20),
    ("D", 35),
    ("D+", 80),
    ("C", 220),
    ("C+", 440),
    ("B", 690),
    ("B+", 910),
    ("A", 1215),
    ("A+", 1510),
    ("S", 1960),
    ("S+", 2560),
];

pub fn grade(exp: u16) -> &'static str {
    GRADES
        .iter()
        .rev()
        .find(|(_, t)| exp >= *t)
        .map(|(g, _)| *g)
        .unwrap_or("E")
}

/// The mastery table after a record's HP: a count byte, then (u8 key, u16
/// cumulative experience) entries with rising keys. The gap varies between
/// copies, so the longest table found in a short window wins.
fn find_masteries(p: &[u8], hp_at: usize) -> Option<(usize, Vec<(usize, u8, u16)>)> {
    let mut best: Option<(usize, Vec<(usize, u8, u16)>)> = None;
    for off in hp_at + 4..hp_at + 24 {
        let Some(&n) = p.get(off) else { break };
        if !(1..=13).contains(&n) || off + 1 + 3 * n as usize > p.len() {
            continue;
        }
        let mut v = Vec::new();
        let mut last: i32 = -1;
        for i in 0..n as usize {
            let o = off + 1 + 3 * i;
            let (k, val) = (p[o], u16::from_le_bytes([p[o + 1], p[o + 2]]));
            if k > 12 || (k as i32) <= last || val > 9999 {
                v.clear();
                break;
            }
            last = k as i32;
            v.push((o + 1, k, val));
        }
        if !v.is_empty() && best.as_ref().is_none_or(|(_, b)| v.len() > b.len()) {
            best = Some((off, v));
        }
    }
    best
}

/// The registered class history that follows the mastery table: a count byte,
/// then fixed 6-byte `[class id][class value][flags]` entries. The two trailing
/// bytes differ between real records, so they are preserved rather than
/// validated; the ids must come from the loaded game data. Only existing ids
/// are exposed for editing, because changing the count would resize the record.
fn find_classes(
    p: &[u8],
    at: usize,
    classes: &HashMap<u32, String>,
) -> Option<(Vec<(usize, u32)>, usize)> {
    let n = *p.get(at)? as usize;
    if n == 0 || n > 64 || at + 1 + 6 * n > p.len() {
        return None;
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let o = at + 1 + 6 * i;
        let id = u32_at(p, o)?;
        if !classes.contains_key(&id) {
            return None;
        }
        out.push((o, id));
    }
    Some((out, at + 1 + 6 * n))
}

/// The carried items and spells that follow the mastery table: a u32 marker,
/// a zero byte, the item and spell counts, then entries tagged 0x41 (an item
/// id) or 0x61 (an item id and 8 bytes of state, such as uses).
fn find_items(
    p: &[u8],
    from: usize,
    ids: &HashMap<u32, String>,
) -> Option<(Vec<(usize, u32)>, Vec<(usize, u32)>)> {
    for h in from..(from + 0x80).min(p.len().saturating_sub(7)) {
        let marker = u32_at(p, h)?;
        if !(1..0x0100_0000).contains(&marker) || p[h + 4] != 0 {
            continue;
        }
        let (ni, ns) = (p[h + 5] as usize, p[h + 6] as usize);
        if ni + ns == 0 || ni > 32 || ns > 64 {
            continue;
        }
        let mut o = h + 7;
        let mut all = Vec::new();
        let mut ok = true;
        for _ in 0..ni + ns {
            let size = match p.get(o) {
                Some(0x41) => 5,
                Some(0x61) => 13,
                _ => {
                    ok = false;
                    break;
                }
            };
            match u32_at(p, o + 1) {
                Some(id) if ids.contains_key(&id) => all.push((o + 1, id)),
                _ => {
                    ok = false;
                    break;
                }
            }
            o += size;
        }
        if ok {
            let spells = all.split_off(ni);
            return Some((all, spells));
        }
    }
    None
}

/// The level byte of a record: level 1-99, a zero byte at +4, then max HP as
/// a u32, a u16 or a byte. Returns HP and its width.
fn level_sig(p: &[u8], b: usize) -> Option<(u16, u8)> {
    if b + 9 > p.len() || !(1..=99).contains(&p[b]) || p[b + 4] != 0 {
        return None;
    }
    let hp32 = u32_at(p, b + 5)?;
    if (5..=999).contains(&hp32) {
        return Some((hp32 as u16, 4));
    }
    let hp16 = u16::from_le_bytes([p[b + 5], p[b + 6]]);
    if (5..=999).contains(&hp16) && p[b + 7] == 0 && p[b + 8] == 0 {
        return Some((hp16, 2));
    }
    // A one-byte HP field: the low value is a real low-HP ally (the Theodora rescue Citizen has 1 HP), so accept it
    // when the three following bytes are zero instead of requiring 5. High values keep the old range check.
    if p[b + 5] >= 1 && p[b + 6] == 0 && p[b + 7] == 0 && p[b + 8] == 0 {
        return Some((p[b + 5] as u16, 1));
    }
    (p[b + 5] >= 5 && p[b + 6] >= 5).then_some((p[b + 5] as u16, 1))
}

fn parse_unit(p: &[u8], o: usize, name: &str, class: u32, class_name: String) -> Option<Unit> {
    // The nine u16 stats, then up to four zero bytes, then the level byte, a
    // little past the person and class ids.
    for s in o + 16..o + 56 {
        let stats: Vec<u16> = (0..9)
            .map(|i| u16::from_le_bytes([p[s + 2 * i], p[s + 2 * i + 1]]))
            .collect();
        if stats.iter().any(|&v| v > 255) {
            continue;
        }
        for gap in 0..=4 {
            let b = s + 18 + gap;
            if p[s + 18..b].iter().any(|&z| z != 0) {
                break;
            }
            if let Some((hp, w)) = level_sig(p, b) {
                let level = p[b];
                let raw = u16::from_le_bytes([p[b + 1], p[b + 2]]);
                let into = raw as i32 - (level as i32 - 1) * 100;
                let exp = if (0..=99).contains(&into) {
                    into as u8
                } else {
                    (raw % 100) as u8
                };
                return Some(Unit {
                    at: o,
                    name: name.to_string(),
                    class,
                    class_name,
                    stats_at: s,
                    stats: stats.try_into().ok()?,
                    level_at: b,
                    level,
                    exp,
                    max_hp: hp,
                    hp_width: w,
                    masteries: Vec::new(),
                    classes: Vec::new(),
                    items: Vec::new(),
                    spells: Vec::new(),
                });
            }
        }
    }
    None
}

/// Game ids by hash, read from the player's RomFS `GameData`.
#[derive(Debug, Default, Clone)]
pub struct Ids {
    pub people: HashMap<u32, String>,
    pub classes: HashMap<u32, String>,
    pub items: HashMap<u32, String>,
    pub skills: HashMap<u32, String>,
    pub raw_people: HashMap<u32, String>,
    pub raw_classes: HashMap<u32, String>,
    pub raw_items: HashMap<u32, String>,
    pub raw_skills: HashMap<u32, String>,
    /// The `RID_` names from `GameData/Reliance.bin`, in the game's canonical
    /// order. Support pair hashes are derived from these, so the editor needs
    /// no bundled pair table.
    pub support_ids: Vec<String>,
    /// The same names after the game's message files are applied.
    pub support_people: Vec<String>,
    /// The language code the display maps were read in ("en" by default).
    pub lang: String,
    /// English names kept beside a non-English display language, so reference
    /// data (which is keyed by English name) still matches. Empty when the
    /// display maps are already English.
    pub en_people: HashMap<u32, String>,
    pub en_classes: HashMap<u32, String>,
    pub en_items: HashMap<u32, String>,
    pub en_skills: HashMap<u32, String>,
    pub texts_loaded: bool,
}

/// The table name of a message file below `dir`, from `.msbt` or `.msbt.zst`.
fn message_stem(rel: &str, dir: &str) -> Option<String> {
    let name = rel.strip_prefix(dir)?;
    if name.contains('/') {
        return None;
    }
    let stem = name.split(".msbt").next()?;
    (!stem.is_empty() && stem != name).then(|| stem.to_string())
}

/// The package whose RomFS the runtime reads: the highest-ranked base or
/// update package with a RomFS directory, first one wins on a tie.
fn best_romfs_package(nup: &Nup) -> Option<&Package> {
    let rank = |p: &Package| match p.kind {
        PackageKind::Base => Some(0),
        PackageKind::Update => Some(1u32.saturating_add(p.version)),
        _ => None,
    };
    let mut best: Option<&Package> = None;
    for pkg in &nup.packages {
        if (pkg.romfs as usize) >= nup.dirs.len() {
            continue;
        }
        let Some(r) = rank(pkg) else { continue };
        if best.map_or(true, |b| rank(b).is_none_or(|br| r > br)) {
            best = Some(pkg);
        }
    }
    best
}

impl Ids {
    /// Collect `PID_`, `JID_`, `IID_` and `SID_` strings from `GameData/*.bin`,
    /// then read the game's own English names for them.
    pub fn from_romfs(romfs: &Path) -> Ids {
        Self::from_romfs_in(romfs, "en")
    }

    /// The same read, with the game's names in `lang` (an EmblemWeave
    /// language code). English names are kept for reference matching when the
    /// language has its own message files.
    pub fn from_romfs_in(romfs: &Path, lang: &str) -> Ids {
        let mut ids = Ids::default();
        let code = gamedata::text_language_code(lang);
        ids.lang = code.to_string();
        let Ok(dir) = std::fs::read_dir(romfs.join("GameData")) else {
            return ids;
        };
        for e in dir.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("bin") {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            ids.harvest(&bytes);
            if path.file_name().and_then(|n| n.to_str()) == Some("Reliance.bin") {
                ids.harvest_reliance(&bytes);
            }
        }
        let texts = gamedata::Texts::load_lang(romfs, code);
        ids.localize(&texts);
        if code != "en" && ids.texts_loaded {
            let en_texts = gamedata::Texts::load_lang(romfs, "en");
            ids.localize_english(&en_texts);
        }
        ids
    }

    /// The same maps, read straight from a `.nup` package. The launcher's game
    /// data is usually the package itself rather than an extracted folder, so
    /// the editor reads the package's own `GameData` and message entries.
    pub fn from_nup(path: &Path) -> Ids {
        Self::from_nup_in(path, "en")
    }

    pub fn from_nup_in(path: &Path, lang: &str) -> Ids {
        let code = gamedata::text_language_code(lang);
        // Record the language before any early return: a failed package read
        // must look finished to the loader, or it would retry forever.
        let mut ids = Ids {
            lang: code.to_string(),
            ..Ids::default()
        };
        let Ok(nup) = Nup::open(path) else {
            return ids;
        };
        let Some(pkg) = best_romfs_package(&nup) else {
            return ids;
        };
        let target_dirs = gamedata::text_dirs_for(code);
        let english_dirs: &[&str] = &["EUen", "USen"];
        let (mut jp, mut target, mut en) = (Vec::new(), Vec::new(), Vec::new());
        for (rel, index) in nup.walk(pkg.romfs) {
            let game_bin = rel
                .strip_prefix("GameData/")
                .is_some_and(|name| !name.contains('/') && name.ends_with(".bin"));
            if game_bin {
                if let Ok(bytes) = nup.read(index) {
                    ids.harvest(&bytes);
                    if rel.ends_with("GameData/Reliance.bin") {
                        ids.harvest_reliance(&bytes);
                    }
                }
            } else if let Some(stem) = message_stem(&rel, "Msg/JPja/") {
                if let Ok(bytes) = nup.read(index) {
                    jp.push((stem, gamedata::message_text(&bytes)));
                }
            } else {
                let in_dir = |dirs: &[&str]| -> Option<String> {
                    dirs.iter()
                        .find_map(|d| message_stem(&rel, &format!("Msg/{d}/")))
                };
                if let Some(stem) = in_dir(target_dirs) {
                    if let Ok(bytes) = nup.read(index) {
                        target.push((stem, gamedata::message_text(&bytes)));
                    }
                } else if code != "en" {
                    if let Some(stem) = in_dir(english_dirs) {
                        if let Ok(bytes) = nup.read(index) {
                            en.push((stem, gamedata::message_text(&bytes)));
                        }
                    }
                }
            }
        }
        if !jp.is_empty() && !target.is_empty() {
            let texts = gamedata::Texts::from_maps(jp.clone(), target);
            ids.localize(&texts);
            if code != "en" && !en.is_empty() {
                ids.localize_english(&gamedata::Texts::from_maps(jp, en));
            }
        } else if !jp.is_empty() && code != "en" && !en.is_empty() {
            // The package has no message folder for the selected language:
            // fall back to its English names instead of raw Japanese ids.
            ids.localize(&gamedata::Texts::from_maps(jp, en));
        }
        ids
    }

    pub fn harvest(&mut self, bytes: &[u8]) {
        for (prefix, which) in [(&b"PID_"[..], 0), (b"JID_", 1), (b"IID_", 2), (b"SID_", 3)] {
            let mut i = 0;
            while let Some(k) = bytes[i..].windows(4).position(|w| w == prefix) {
                let start = i + k;
                let end = bytes[start..]
                    .iter()
                    .position(|&c| c == 0 || c < 0x20)
                    .map_or(bytes.len(), |n| start + n);
                if let Ok(s) = std::str::from_utf8(&bytes[start..end]) {
                    if s.len() > 4 && s.len() < 96 {
                        let h = id_hash(s);
                        let raw = s[4..].to_string();
                        let (map, raw_map) = match which {
                            0 => (&mut self.people, &mut self.raw_people),
                            1 => (&mut self.classes, &mut self.raw_classes),
                            2 => (&mut self.items, &mut self.raw_items),
                            _ => (&mut self.skills, &mut self.raw_skills),
                        };
                        map.entry(h).or_insert_with(|| raw.clone());
                        raw_map.entry(h).or_insert(raw);
                    }
                }
                i = end.max(start + 4);
            }
        }
    }

    /// Collect the `RID_` names in `GameData/Reliance.bin`. Their first-seen
    /// order is the canonical index order the support table uses.
    pub fn harvest_reliance(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while let Some(k) = bytes[i..].windows(4).position(|w| w == b"RID_") {
            let start = i + k;
            let end = bytes[start..]
                .iter()
                .position(|&c| c == 0 || c < 0x20)
                .map_or(bytes.len(), |n| start + n);
            if let Ok(s) = std::str::from_utf8(&bytes[start..end]) {
                let raw = &s[4..];
                if !raw.is_empty() && raw.len() < 96 && !self.support_ids.iter().any(|x| x == raw) {
                    self.support_ids.push(raw.to_string());
                }
            }
            i = end.max(start + 4);
        }
        self.support_people = self.support_ids.clone();
    }

    /// `RID_<a>_RID_<b>` hashed with the same FNV-1 32 the game uses for ids.
    /// `a` and `b` are in canonical order.
    pub fn support_pair_hashes(&self) -> HashMap<u32, (usize, usize)> {
        let mut out = HashMap::new();
        for a in 0..self.support_ids.len() {
            for b in a + 1..self.support_ids.len() {
                out.insert(
                    support_pair_hash(&self.support_ids[a], &self.support_ids[b]),
                    (a, b),
                );
            }
        }
        out
    }

    /// Replace the Japanese id parts with the game's own English text. When
    /// the message files are absent (a save copied without its game), the raw
    /// ids stay visible instead of turning into empty labels.
    fn localize(&mut self, texts: &gamedata::Texts) {
        if !texts.loaded() {
            return;
        }
        self.support_people = self
            .support_ids
            .iter()
            .map(|raw| gamedata::person_name(raw, texts))
            .collect();
        self.people = self
            .raw_people
            .iter()
            .map(|(&h, raw)| (h, gamedata::person_name(raw, texts)))
            .collect();
        self.classes = self
            .raw_classes
            .iter()
            .map(|(&h, raw)| (h, gamedata::class_name(raw, texts)))
            .collect();
        self.items = self
            .raw_items
            .iter()
            .map(|(&h, raw)| (h, gamedata::item_name(raw, texts)))
            .collect();
        self.skills = self
            .raw_skills
            .iter()
            .map(|(&h, raw)| (h, gamedata::skill_name(raw, texts)))
            .collect();
        self.texts_loaded = true;
    }

    /// Keep English names beside a non-English display language. Reference
    /// data and the class and item pickers match on English names.
    fn localize_english(&mut self, texts: &gamedata::Texts) {
        if !texts.loaded() {
            return;
        }
        self.en_people = self
            .raw_people
            .iter()
            .map(|(&h, raw)| (h, gamedata::person_name(raw, texts)))
            .collect();
        self.en_classes = self
            .raw_classes
            .iter()
            .map(|(&h, raw)| (h, gamedata::class_name(raw, texts)))
            .collect();
        self.en_items = self
            .raw_items
            .iter()
            .map(|(&h, raw)| (h, gamedata::item_name(raw, texts)))
            .collect();
        self.en_skills = self
            .raw_skills
            .iter()
            .map(|(&h, raw)| (h, gamedata::skill_name(raw, texts)))
            .collect();
    }

    /// The English name of a class id, for reference lookups. Falls back to
    /// the display map when the English maps were not loaded.
    pub fn class_en(&self, hash: u32) -> Option<&str> {
        self.en_classes
            .get(&hash)
            .or_else(|| self.classes.get(&hash))
            .map(String::as_str)
    }

    /// The English name of a person id, for reference lookups.
    pub fn person_en(&self, hash: u32) -> Option<&str> {
        self.en_people
            .get(&hash)
            .or_else(|| self.people.get(&hash))
            .map(String::as_str)
    }

    /// The English name of an item id, for reference lookups.
    pub fn item_en(&self, hash: u32) -> Option<&str> {
        self.en_items
            .get(&hash)
            .or_else(|| self.items.get(&hash))
            .map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_counts_the_flags_a_list_holds() {
        // One list at 32: a head of [next pointer][0][u16 count], then two entries of five bytes. A stored pointer is the
        // offset plus 32, the encoding the payload uses everywhere.
        let mut p = vec![0u8; 128];
        let start = 32usize;
        let next = start + 7 + 10;
        p[start..start + 4].copy_from_slice(&((next as u32 + 32) & 0x00FF_FFFF).to_le_bytes());
        p[start + 4] = 0;
        p[start + 5..start + 7].copy_from_slice(&2u16.to_le_bytes());
        for (i, at) in [start + 7, start + 12].into_iter().enumerate() {
            p[at..at + 4].copy_from_slice(&(0x10 + i as u32).to_le_bytes());
            p[at + 4] = 1; // one byte of value
        }
        assert_eq!(super::count_flags(&p, start, next), Some(2));

        // A wide entry (0xFF marker and an i32) is nine bytes, not five.
        let wide_start = next;
        let wide_next = wide_start + 7 + 9;
        p[wide_start..wide_start + 4]
            .copy_from_slice(&((wide_next as u32 + 32) & 0x00FF_FFFF).to_le_bytes());
        p[wide_start + 4] = 0;
        p[wide_start + 5..wide_start + 7].copy_from_slice(&1u16.to_le_bytes());
        p[wide_start + 11] = 0xFF;
        assert_eq!(super::count_flags(&p, wide_start, wide_next), Some(1));

        // A head that claims more entries than fit is not a list: the walk is abandoned and nothing is counted.
        p[wide_start + 5..wide_start + 7].copy_from_slice(&40u16.to_le_bytes());
        assert_eq!(super::count_flags(&p, wide_start, wide_next), None);
    }

    #[test]
    fn named_flags_are_scanned_and_rewritten_in_place() {
        let mut p = vec![0u8; 160];
        let start = 32usize;
        let next = start + 7 + 10;
        p[start..start + 4].copy_from_slice(&((next as u32 + 32) & 0x00FF_FFFF).to_le_bytes());
        p[start + 4] = 0;
        p[start + 5..start + 7].copy_from_slice(&2u16.to_le_bytes());
        for (i, at) in [start + 7, start + 12].into_iter().enumerate() {
            p[at..at + 4].copy_from_slice(&(0x10 + i as u32).to_le_bytes());
            p[at + 4] = i as u8 + 1;
        }
        let wide_start = next;
        let wide_next = wide_start + 7 + 9;
        p[wide_start..wide_start + 4]
            .copy_from_slice(&((wide_next as u32 + 32) & 0x00FF_FFFF).to_le_bytes());
        p[wide_start + 4] = 0;
        p[wide_start + 5..wide_start + 7].copy_from_slice(&1u16.to_le_bytes());
        p[wide_start + 7..wide_start + 11].copy_from_slice(&0x20u32.to_le_bytes());
        p[wide_start + 11] = 0xFF;
        p[wide_start + 12..wide_start + 16].copy_from_slice(&(-5i32).to_le_bytes());

        let maps = super::scan_flag_maps(&p, start, wide_next);
        assert_eq!(maps.len(), 2);
        assert_eq!(maps[0].flags.len(), 2);
        assert_eq!(
            (
                maps[0].flags[0].hash,
                maps[0].flags[0].value,
                maps[0].flags[0].wide
            ),
            (0x10, 1, false)
        );
        assert_eq!((maps[0].flags[1].hash, maps[0].flags[1].value), (0x11, 2));
        assert_eq!(
            (
                maps[1].flags[0].hash,
                maps[1].flags[0].value,
                maps[1].flags[0].wide
            ),
            (0x20, -5, true)
        );
        assert_eq!(maps[1].flags[0].map, 1);

        let mut compact = maps[0].flags[0];
        compact.value = 7;
        super::write_flag(&mut p, &compact).unwrap();
        assert_eq!(p[compact.value_at], 7);
        let mut wide = maps[1].flags[0];
        wide.value = 123_456;
        super::write_flag(&mut p, &wide).unwrap();
        assert_eq!(
            &p[wide.value_at..wide.value_at + 4],
            &123_456i32.to_le_bytes()
        );

        // A compact flag keeps its one-byte width; the value limit is enforced by set_flag_values before any write.
        compact.value = 255;
        assert_eq!(
            super::scan_flag_maps(&p, start, wide_next)[0].flags[0].value,
            7
        );
    }

    /// A payload with one GameUserData block holding two flag lists: two
    /// compact entries and one wide entry.
    fn payload_with_flag_lists() -> Vec<u8> {
        let mut p = vec![0u8; 0x200];
        let table = 0x20usize;
        p[..4].copy_from_slice(&((table + 32) as u32).to_le_bytes());
        p[table..table + 4].copy_from_slice(&super::fnv1_32(b"GameUserData").to_le_bytes());
        p[table + 4..table + 8].copy_from_slice(&((0x40usize + 32) as u32).to_le_bytes());
        p[0x40..0x44].copy_from_slice(&((0x180usize + 32) as u32).to_le_bytes());
        let start = 0x48usize;
        let next = start + 7 + 10;
        p[start..start + 4].copy_from_slice(&((next as u32 + 32) & 0x00FF_FFFF).to_le_bytes());
        p[start + 4] = 0;
        p[start + 5..start + 7].copy_from_slice(&2u16.to_le_bytes());
        for (i, at) in [start + 7, start + 12].into_iter().enumerate() {
            p[at..at + 4].copy_from_slice(&(0x10 + i as u32).to_le_bytes());
            p[at + 4] = i as u8 + 1;
        }
        let wide_start = next;
        let wide_next = wide_start + 7 + 9;
        p[wide_start..wide_start + 4]
            .copy_from_slice(&((wide_next as u32 + 32) & 0x00FF_FFFF).to_le_bytes());
        p[wide_start + 4] = 0;
        p[wide_start + 5..wide_start + 7].copy_from_slice(&1u16.to_le_bytes());
        p[wide_start + 7..wide_start + 11].copy_from_slice(&0x20u32.to_le_bytes());
        p[wide_start + 11] = 0xFF;
        p[wide_start + 12..wide_start + 16].copy_from_slice(&(-5i32).to_le_bytes());
        p
    }

    fn slot_with_flags() -> super::Slot {
        super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: payload_with_flag_lists(),
        }
    }

    #[test]
    fn set_flag_values_rejects_a_stale_list() {
        let mut slot = slot_with_flags();
        let mut moved = slot.flag_maps()[0].flags[0];
        assert!(!moved.wide);
        moved.value_at += 1;
        let err = slot.set_flag_values(&[moved]).unwrap_err();
        assert!(err.contains("missing, duplicated or has moved"), "{err}");

        let mut stale_map = slot.flag_maps()[0].flags[0];
        stale_map.map = 9;
        let err = slot.set_flag_values(&[stale_map]).unwrap_err();
        assert!(err.contains("its list is no longer present"), "{err}");
    }

    #[test]
    fn set_flag_values_rejects_a_compact_value_above_one_byte() {
        let mut slot = slot_with_flags();
        let before = slot.payload.clone();
        let mut flag = slot.flag_maps()[0].flags[0];
        assert!(!flag.wide);
        flag.value = 255;
        let err = slot.set_flag_values(&[flag]).unwrap_err();
        assert!(err.contains("largest value is 254"), "{err}");
        assert_eq!(slot.payload, before, "a refused flag must not write");
    }

    #[test]
    fn support_pair_hashes_follow_the_reliance_names() {
        // The first canonical pair in Reliance.bin: Eshmel, Cai.
        assert_eq!(
            super::support_pair_hash("イシュマール", "カイ"),
            681_462_366
        );
        assert_eq!(
            super::support_pair_hash("カイ", "イシュマール"),
            1_497_386_334
        );
        assert_eq!(super::support_level(0), 1);
        assert_eq!(super::support_level(399), 1);
        assert_eq!(super::support_level(400), 2);
        assert_eq!(super::support_level(3200), 5);
        assert_eq!(super::support_next_level(0), Some(400));
        assert_eq!(super::support_next_level(3200), None);
    }

    #[test]
    fn the_dense_support_table_is_found_and_only_points_are_written() {
        let (payload, table, _) = support_payload();
        let start = table.at;
        assert_eq!(start, 0x48);
        assert_eq!(table.points.len(), 6);
        assert_eq!(table.points[0].points, 100);
        let mut slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload,
        };
        let mut edited = table.clone();
        edited.points[0].points = 3200;
        assert_eq!(slot.set_support_points(&edited).unwrap(), 6);
        assert_eq!(&slot.payload[start + 4..start + 8], &3200u32.to_le_bytes());
        assert_eq!(
            &slot.payload[start + 8..start + 12],
            &table.points[0].extra.to_le_bytes()
        );
        edited.points[0].points = 3201;
        assert!(slot.set_support_points(&edited).is_err());
        edited.points[0].points = 1;
        edited.points[0].hash ^= 1;
        assert!(slot.set_support_points(&edited).is_err());
    }

    /// A payload with a GameUserData block holding a dense support table, and
    /// the same pair hashes copied outside the block.
    fn support_payload() -> (Vec<u8>, SupportTable, usize) {
        let names: Vec<String> = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
        let known: HashMap<u32, (usize, usize)> = (0..names.len())
            .flat_map(|a| (a + 1..names.len()).map(move |b| (a, b)))
            .map(|(a, b)| (super::support_pair_hash(&names[a], &names[b]), (a, b)))
            .collect();
        let mut payload = vec![0u8; 0x400];
        let table_at = 0x20usize;
        payload[..4].copy_from_slice(&((table_at + 32) as u32).to_le_bytes());
        payload[table_at..table_at + 4]
            .copy_from_slice(&super::fnv1_32(b"GameUserData").to_le_bytes());
        payload[table_at + 4..table_at + 8]
            .copy_from_slice(&((0x40usize + 32) as u32).to_le_bytes());
        payload[0x40..0x44].copy_from_slice(&((0x180usize + 32) as u32).to_le_bytes());
        let inside = 0x48usize;
        let mut rows = Vec::new();
        for (i, (&hash, &(a, b))) in known.iter().enumerate() {
            rows.extend_from_slice(&hash.to_le_bytes());
            rows.extend_from_slice(&(100 * (i as u32 + 1)).to_le_bytes());
            rows.extend_from_slice(&(0xAA00 + a as u32 * 16 + b as u32).to_le_bytes());
        }
        payload[inside..inside + rows.len()].copy_from_slice(&rows);
        let outside = 0x300usize;
        payload[outside..outside + rows.len()].copy_from_slice(&rows);
        let table =
            super::scan_support_table(&payload, 0x40, 0x180, &known, &names, &names).unwrap();
        (payload, table, outside)
    }

    #[test]
    fn set_support_points_refuses_a_table_outside_game_user_data() {
        let (payload, table, outside) = support_payload();
        let mut slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload,
        };
        let mut wrong = table.clone();
        // Every hash matches at this offset, but the rows are not in the block.
        wrong.at = outside;
        let before = slot.payload.clone();
        let err = slot.set_support_points(&wrong).unwrap_err();
        assert!(err.contains("not inside the GameUserData block"), "{err}");
        assert_eq!(
            slot.payload, before,
            "a refused support table must not write"
        );

        let mut edited = table.clone();
        edited.points[0].points = 1234;
        assert_eq!(slot.set_support_points(&edited).unwrap(), 6);
        assert_eq!(
            &slot.payload[table.at + 4..table.at + 8],
            &1234u32.to_le_bytes()
        );
    }

    #[test]
    fn raw_frames_decode() {
        for n in [0usize, 1, 1000, 128 * 1024, 300_000] {
            let data: Vec<u8> = (0..n).map(|i| (i * 7 % 251) as u8).collect();
            let frame = raw_zstd_frame(&data);
            let mut out = Vec::new();
            ruzstd::decoding::StreamingDecoder::new(std::io::Cursor::new(&frame[..]))
                .unwrap()
                .read_to_end(&mut out)
                .unwrap();
            assert_eq!(out, data, "{n} bytes");
        }
    }

    #[test]
    fn route_codes_map_to_portrait_keys() {
        assert_eq!(route_lord_key(1), Some("cai"));
        assert_eq!(route_lord_key(2), Some("dietrich"));
        assert_eq!(route_lord_key(3), Some("theodora"));
        assert_eq!(route_lord_key(4), Some("leda"));
        assert_eq!(route_lord_key(9), Some("eshmel"));
        assert_eq!(route_lord_key(0), None);
    }

    fn eshmel_profile_record(prf: u32) -> Vec<u8> {
        let mut p = vec![0u8; 9];
        p.extend([0x28, 0x08, 0x00]);
        p.extend(0xCA20_A8A6u32.to_le_bytes());
        p.extend(ESHMEL_PID.to_le_bytes());
        p.extend(prf.to_le_bytes());
        p.extend([0x93, 0x6D, 0x2D, 0xCB, 0x03]);
        p
    }

    #[test]
    fn eshmel_portrait_profile_ids_are_the_game_data_hashes() {
        for (got, name) in ESHMEL_MALE_PROFILES
            .iter()
            .zip([
                "PRF_イシュマール",
                "PRF_イシュマール（第二部）",
                "PRF_イシュマール（第三部）",
            ])
            .chain(ESHMEL_FEMALE_PROFILES.iter().zip([
                "PRF_イシュマール（女性）",
                "PRF_イシュマール（第二部・女性）",
                "PRF_イシュマール（第三部・女性）",
            ]))
        {
            assert_eq!(*got, id_hash(name), "{name}");
        }
    }

    #[test]
    fn eshmel_variant_comes_from_the_profile_id_and_never_from_a_guess() {
        for prf in ESHMEL_MALE_PROFILES {
            let p = eshmel_profile_record(prf);
            assert_eq!(eshmel_variant_in(&p, 0, p.len()), Some(EshmelVariant::Male));
        }
        for prf in ESHMEL_FEMALE_PROFILES {
            let p = eshmel_profile_record(prf);
            assert_eq!(
                eshmel_variant_in(&p, 0, p.len()),
                Some(EshmelVariant::Female)
            );
        }
        let unknown = eshmel_profile_record(0x1234_5678);
        assert_eq!(eshmel_variant_in(&unknown, 0, unknown.len()), None);
        let mut wrong_person = eshmel_profile_record(ESHMEL_FEMALE_PROFILES[0]);
        wrong_person[16..20].copy_from_slice(&0x1111_1111u32.to_le_bytes());
        assert_eq!(
            eshmel_variant_in(&wrong_person, 0, wrong_person.len()),
            None
        );
        assert_eq!(eshmel_variant_in(&[0u8; 32], 0, 32), None);
    }

    fn payload_with_name(name: &[u8]) -> Vec<u8> {
        let mut p = vec![0u8; 8];
        for _ in 0..4 {
            p.extend([0x03, 0x09, 0x00, name.len() as u8]);
            p.extend(name);
            p.push(0);
            p.extend([0x02, 0x03, 0x00]);
        }
        p
    }

    #[test]
    fn character_name_is_found_and_renamed_in_every_copy() {
        let mut s = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: payload_with_name(b"ccxcxcx"),
        };
        assert_eq!(s.character_name().as_deref(), Some("ccxcxcx"));
        assert_eq!(s.character_name_limit(), Some(7));
        assert_eq!(s.set_character_name("Eshmel").unwrap(), 4);
        assert_eq!(s.character_name().as_deref(), Some("Eshmel"));
        let hits = s
            .payload
            .windows(12)
            .filter(|w| &w[4..11] == b"Eshmel " && w[11] == 0)
            .count();
        assert_eq!(hits, 4);
    }

    #[test]
    fn character_name_refuses_a_name_that_does_not_fit() {
        let mut s = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: payload_with_name(b"ccxcxcx"),
        };
        assert!(s.set_character_name("Eshmel22").is_err());
        assert_eq!(s.character_name().as_deref(), Some("ccxcxcx"));
    }

    #[test]
    fn hashes_match_the_format() {
        assert_eq!(fnv1_32(b""), 0x811C_9DC5);
        assert_eq!(fnv1a32(b"a"), 0xE40C_292C);
        assert_eq!(fnv1_64(b"a"), 0xAF63_BD4C_8601_B7BE);
    }

    #[test]
    fn class_history_is_parsed_and_written_in_place() {
        let mut p = vec![0u8; 64];
        let at = 8usize;
        p[at] = 2;
        p[at + 1..at + 5].copy_from_slice(&0x1111_1111u32.to_le_bytes());
        p[at + 5] = 15;
        p[at + 6] = 4;
        p[at + 7..at + 11].copy_from_slice(&0x2222_2222u32.to_le_bytes());
        p[at + 11] = 27;
        p[at + 12] = 4;
        let classes = HashMap::from([(0x1111_1111, "A".into()), (0x2222_2222, "B".into())]);
        let (rows, next) = find_classes(&p, at, &classes).expect("a two-entry class history");
        assert_eq!(next, at + 13);
        assert_eq!(rows, vec![(at + 1, 0x1111_1111), (at + 7, 0x2222_2222)]);
        assert!(
            find_classes(&p, at, &HashMap::new()).is_none(),
            "unknown classes are not guessed at"
        );
        let mut slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: p,
        };
        let unit = Unit {
            at: 0,
            name: "Unit".into(),
            class: 0x1111_1111,
            class_name: "A".into(),
            stats_at: 16,
            stats: [0; 9],
            level_at: 40,
            level: 1,
            exp: 0,
            max_hp: 10,
            hp_width: 1,
            masteries: Vec::new(),
            classes: rows,
            items: Vec::new(),
            spells: Vec::new(),
        };
        slot.write_unit(&unit)
            .expect("the class history is written");
        assert_eq!(&slot.payload[at + 1..at + 5], &0x1111_1111u32.to_le_bytes());
        assert_eq!(
            &slot.payload[at + 7..at + 11],
            &0x2222_2222u32.to_le_bytes()
        );
    }

    #[test]
    fn convoy_quantities_are_changed_without_moving_rows() {
        let mut payload = vec![0u8; 64];
        payload[7..9].copy_from_slice(&3u16.to_le_bytes());
        payload[9] = 0x41;
        payload[10..14].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let convoy = Convoy {
            at: 0,
            count: 1,
            slots: vec![ConvoySlot {
                qty_at: 7,
                tag_at: 9,
                item_at: 10,
            }],
        };
        let mut slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload,
        };
        assert_eq!(convoy.item_id(&slot.payload, 0), Some(0x1234_5678));
        assert_eq!(slot.set_convoy_quantities(&convoy, &[42]).unwrap(), 1);
        assert_eq!(&slot.payload[7..9], &42u16.to_le_bytes());
        assert_eq!(&slot.payload[10..14], &0x1234_5678u32.to_le_bytes());
        assert!(slot.set_convoy_quantities(&convoy, &[0]).is_err());
    }

    #[test]
    fn a_unit_class_is_written_at_the_record_not_the_person_id() {
        let mut slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: vec![0u8; 64],
        };
        slot.payload[0..4].copy_from_slice(&0xAABB_CCDDu32.to_le_bytes());
        let unit = Unit {
            at: 0,
            name: "Unit".into(),
            class: 0x0102_0304,
            class_name: "Class".into(),
            stats_at: 16,
            stats: [1; 9],
            level_at: 34,
            level: 5,
            exp: 0,
            max_hp: 20,
            hp_width: 4,
            masteries: Vec::new(),
            classes: Vec::new(),
            items: Vec::new(),
            spells: Vec::new(),
        };
        slot.write_unit(&unit).expect("the unit is written");
        assert_eq!(&slot.payload[0..4], &0xAABB_CCDDu32.to_le_bytes());
        assert_eq!(&slot.payload[4..8], &0x0102_0304u32.to_le_bytes());
        assert_eq!(slot.payload[34], 5);
    }

    #[test]
    fn malformed_slots_are_rejected_before_editing() {
        let short = super::Slot::from_bytes(std::path::Path::new("bad"), vec![0u8; 32]);
        assert!(short.is_err());
        let mut garbage = vec![0u8; 512];
        garbage[0x104..0x108].copy_from_slice(&0u32.to_le_bytes());
        assert!(super::Slot::from_bytes(std::path::Path::new("bad"), garbage).is_err());
    }

    /// A slot file `save` can read back, with `payload` inside.
    fn slot_bytes(payload: &[u8]) -> Vec<u8> {
        let mut raw = vec![0u8; 0x124];
        raw[..4].copy_from_slice(&super::MAGIC.to_le_bytes());
        let zstd_at = raw.len();
        raw.extend(super::raw_zstd_frame(payload));
        let slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw,
            zstd_at,
            payload: payload.to_vec(),
        };
        slot.to_bytes()
    }

    /// A slot container around an exact frame, so a test can damage the frame
    /// without `to_bytes` compressing the payload again.
    fn raw_slot_bytes(payload: &[u8], frame: &[u8]) -> Vec<u8> {
        let mut raw = vec![0u8; super::SLOT_HEADER_LEN];
        raw[..4].copy_from_slice(&super::MAGIC.to_le_bytes());
        raw[4..8].copy_from_slice(&0xE0u32.to_le_bytes());
        raw[0x104..0x108].copy_from_slice(&super::MAGIC.to_le_bytes());
        raw[0x108..0x10C].copy_from_slice(&(frame.len() as u32).to_le_bytes());
        raw[0x10C..0x110].copy_from_slice(&super::fnv1_32(payload).to_le_bytes());
        raw[0x110..0x114].copy_from_slice(&3u32.to_le_bytes());
        raw.extend(frame);
        let sum = super::fnv1a32(&raw[0x1F..0x1F + 0xE0]);
        raw[8..12].copy_from_slice(&sum.to_le_bytes());
        raw
    }

    fn temp_slot(name: &str, payload: &[u8]) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ew-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Auto");
        std::fs::write(&file, slot_bytes(payload)).unwrap();
        (dir, file)
    }

    #[test]
    fn save_refuses_bytes_the_slot_cannot_read_and_leaves_the_file_alone() {
        let (dir, file) = temp_slot("save-refused", &[1, 2, 3, 4]);
        // No magic at offset 0: what save() builds cannot be read back as a slot. The file holds exactly what the slot
        // was opened from, so the check that runs is the serialization one, not the changed-on-disk one.
        let raw = vec![0u8; 0x124];
        std::fs::write(&file, &raw).unwrap();
        let before = std::fs::read(&file).unwrap();
        let mut slot = super::Slot {
            path: file.clone(),
            raw,
            zstd_at: 0x124,
            payload: vec![9; 4],
        };
        let err = slot.save().unwrap_err();
        assert!(err.contains("not a Fortune's Weave save slot"), "{err}");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            before,
            "the slot file must not change"
        );
        assert!(!super::with_suffix(&file, ".tmp").exists());
        assert!(
            !super::with_suffix(&file, ".orig").exists(),
            "a refused save must not keep an original"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A payload with the `Header` and `GameSchedule` blocks the real saves
    /// carry, so the story bytes have a home and the date has both copies.
    fn payload_with_story(chapter: u8, year: u16, month: u8, day: u8) -> Vec<u8> {
        const HEADER: usize = 0x100;
        const SCHEDULE: usize = 0x200;
        let mut p = vec![0u8; 0x300];
        let table = 0x20usize;
        p[..4].copy_from_slice(&((table + 32) as u32).to_le_bytes());
        p[table..table + 4].copy_from_slice(&super::fnv1_32(b"Header").to_le_bytes());
        p[table + 4..table + 8].copy_from_slice(&((HEADER + 32) as u32).to_le_bytes());
        p[table + 8..table + 12].copy_from_slice(&super::fnv1_32(b"GameSchedule").to_le_bytes());
        p[table + 12..table + 16].copy_from_slice(&((SCHEDULE + 32) as u32).to_le_bytes());
        p[HEADER..HEADER + 4].copy_from_slice(&((0x1DCusize + 32) as u32).to_le_bytes());
        p[SCHEDULE..SCHEDULE + 4].copy_from_slice(&((0x218usize + 32) as u32).to_le_bytes());
        p[HEADER + 8..HEADER + 12].copy_from_slice(&super::STORY_MARKER);
        p[HEADER + 0x0C] = 3;
        p[HEADER + 0x0D] = 1;
        p[HEADER + 0x0E] = chapter;
        p[HEADER + 0x16..HEADER + 0x18].copy_from_slice(&year.to_le_bytes());
        p[HEADER + 0x18] = month;
        p[HEADER + 0x19] = day;
        p[HEADER + 0x1A] = 0x0C;
        let date: Vec<u8> = p[HEADER + 0x16..HEADER + 0x1B].to_vec();
        p[SCHEDULE + 5..SCHEDULE + 10].copy_from_slice(&date);
        p
    }

    fn slot_with_story(chapter: u8, year: u16, month: u8, day: u8) -> super::Slot {
        super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: payload_with_story(chapter, year, month, day),
        }
    }

    #[test]
    fn the_story_fields_read_as_the_real_saves_store_them() {
        let s = slot_with_story(4, 1449, 3, 1);
        let story = s.story().expect("a story");
        assert_eq!((story.route, story.part, story.chapter), (3, 1, 4));
        assert_eq!((story.year, story.month, story.day), (1449, 3, 1));
        assert_eq!(story.file_name().as_deref(), Some("Chapter_Seo_1_4"));
        assert_eq!(story.date(), "3/1/1449");
    }

    #[test]
    fn a_header_without_the_marker_or_with_an_impossible_value_is_not_a_story() {
        let mut p = payload_with_story(4, 1449, 3, 1);
        p[0x100 + 8] = 0;
        assert!(super::Slot {
            payload: p,
            ..slot_with_story(1, 1449, 1, 1)
        }
        .story()
        .is_none());

        // Month 13 cannot be a date, and chapter 0 cannot be a chapter.
        assert!(slot_with_story(4, 1449, 13, 1).story().is_none());
        assert!(slot_with_story(0, 1449, 3, 1).story().is_none());
        assert!(slot_with_story(4, 999, 3, 1).story().is_none());
    }

    #[test]
    fn set_story_writes_the_chapter_and_both_date_copies() {
        let (dir, file) = temp_slot("story", &payload_with_story(4, 1449, 3, 1));
        let mut slot = super::Slot::open(&file).unwrap();
        let mut story = slot.story().expect("a story");
        story.chapter = 6;
        story.year = 1451;
        story.month = 11;
        story.day = 30;
        slot.set_story(&story).expect("a valid story is written");
        let sch = slot.block("GameSchedule").unwrap().start;
        let header = slot.block("Header").unwrap().start;
        assert_eq!(slot.payload[header + 0x0E], 6);
        assert_eq!(
            slot.payload[sch + 5..sch + 10],
            slot.payload[header + 0x16..header + 0x1B]
        );
        assert_eq!(
            slot.payload[header + 0x1A],
            0x0C,
            "the fifth date byte is not touched"
        );
        assert_eq!(slot.story(), Some(story));

        slot.save().expect("the save verifies");
        let back = super::Slot::open(&file).unwrap();
        assert_eq!(back.story(), Some(story));
        assert!(back.verify().is_empty(), "{:?}", back.verify());
        back.native_check().unwrap();
        assert!(super::with_suffix(&file, ".orig").is_file());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn set_story_refuses_a_bad_value_or_a_disagreeing_copy_without_writing() {
        let mut slot = slot_with_story(4, 1449, 3, 1);
        let story = slot.story().unwrap();

        assert!(slot
            .set_story(&super::Story { month: 13, ..story })
            .is_err());
        assert!(slot.set_story(&super::Story { day: 0, ..story }).is_err());
        assert!(slot
            .set_story(&super::Story {
                chapter: 0,
                ..story
            })
            .is_err());
        assert!(slot
            .set_story(&super::Story { year: 999, ..story })
            .is_err());
        // The route and the part belong to the story branch, not to a save edit.
        assert!(slot.set_story(&super::Story { route: 9, ..story }).is_err());
        assert!(slot.set_story(&super::Story { part: 0, ..story }).is_err());

        // One copy of the date changed behind the editor: neither is written.
        let sch = slot.block("GameSchedule").unwrap().start;
        slot.payload[sch + 7] = 9;
        let split = slot.payload.clone();
        assert!(slot
            .set_story(&super::Story {
                chapter: 7,
                ..story
            })
            .is_err());
        assert_eq!(slot.payload, split);

        // A slot without the schedule block cannot write the date at all.
        let mut no_schedule = slot_with_story(4, 1449, 3, 1);
        let mut p = no_schedule.payload.clone();
        p[0x20 + 8..0x20 + 12].copy_from_slice(&0u32.to_le_bytes());
        no_schedule.payload = p;
        assert!(no_schedule.set_story(&story).is_err());
    }

    /// A payload with one `GameUserData` block and a player record, so a gold
    /// or karma edit has a target and the block table is real.
    fn payload_with_player(gold: u32, karma: u32) -> Vec<u8> {
        let mut p = vec![0u8; 0x200];
        let table = 0x20usize;
        p[..4].copy_from_slice(&((table + 32) as u32).to_le_bytes());
        p[table..table + 4].copy_from_slice(&super::fnv1_32(b"GameUserData").to_le_bytes());
        p[table + 4..table + 8].copy_from_slice(&((0x100usize + 32) as u32).to_le_bytes());
        let gud = 0x100usize;
        p[gud..gud + 4].copy_from_slice(&((0x1A0usize + 32) as u32).to_le_bytes());
        p[gud + 4] = 23;
        p[gud + 10..gud + 14].copy_from_slice(&gold.to_le_bytes());
        p[gud + 14..gud + 18].copy_from_slice(&5u32.to_le_bytes());
        p[gud + 19..gud + 23].copy_from_slice(&karma.to_le_bytes());
        p
    }

    /// Editing the same slot again and again, reopening it from disk between edits so every cycle sees exactly what the
    /// game would, keeps it loadable: the checksums and frame stay valid, the block table does not move, and the value
    /// written in each cycle is the one that comes back.
    #[test]
    fn repeated_edits_keep_the_slot_loadable() {
        let (dir, file) = temp_slot("repeated", &payload_with_player(10, 0));
        let mut slot = super::Slot::open(&file).unwrap();
        let blocks = slot.blocks();
        assert_eq!(blocks.len(), 1);
        for cycle in 0..6u32 {
            let mut pl = slot.player().expect("a player record");
            pl.gold = 1_000 + cycle;
            pl.karma = 50 + cycle;
            assert!(slot.set_player(&pl));
            slot.save().unwrap_or_else(|e| panic!("cycle {cycle}: {e}"));
            slot = super::Slot::open(&file).unwrap();
            assert!(
                slot.verify().is_empty(),
                "cycle {cycle}: {:?}",
                slot.verify()
            );
            slot.native_check()
                .unwrap_or_else(|e| panic!("cycle {cycle}: {e}"));
            assert_eq!(slot.player().unwrap().gold, 1_000 + cycle, "cycle {cycle}");
            assert_eq!(slot.player().unwrap().karma, 50 + cycle, "cycle {cycle}");
            assert_eq!(
                slot.blocks(),
                blocks,
                "cycle {cycle}: the block table moved"
            );
            assert!(
                slot.structure_problems().is_empty(),
                "cycle {cycle}: {:?}",
                slot.structure_problems()
            );
        }
        assert!(super::with_suffix(&file, ".orig").is_file());
        assert!(
            !super::with_suffix(&file, ".tmp").exists(),
            "no staging file is left behind"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn replace_slot_file_cleans_its_temporary_file_when_replacement_fails() {
        let (dir, file) = temp_slot("replace-fail", b"old");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let err = super::replace_slot_file(&file, b"new bytes").unwrap_err();
        assert!(err.contains("replacing"), "{err}");
        assert!(file.is_dir(), "the existing target is untouched");
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".emblemweave-write-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "no staging file left behind: {leftovers:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Every save keeps the file it replaced: the untouched original once, then one numbered backup per save. The
    /// newest backup is the state the last save replaced, so a later edit that validates but still turns out wrong in
    /// the game can be rolled back one step instead of only all the way to the original.
    #[test]
    fn every_save_keeps_the_state_it_replaced() {
        let (dir, file) = temp_slot("backups", &payload_with_player(10, 0));
        let mut slot = super::Slot::open(&file).unwrap();
        let original = std::fs::read(&file).unwrap();
        let mut replaced = Vec::new();
        for cycle in 0..3u32 {
            replaced.push(std::fs::read(&file).unwrap());
            let mut pl = slot.player().unwrap();
            pl.gold = 2_000 + cycle;
            slot.set_player(&pl);
            slot.save().unwrap();
            slot = super::Slot::open(&file).unwrap();
        }
        let kept = crate::saves::slot_backups(&file);
        assert_eq!(
            kept.len(),
            3,
            "the original and one copy per later save: {kept:?}"
        );
        assert_eq!(std::fs::read(&kept[0]).unwrap(), original);
        assert_eq!(
            std::fs::read(kept.last().unwrap()).unwrap(),
            replaced[2],
            "the newest backup is the state the last save replaced"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An edit that resizes the payload is refused before anything is written: moving a block would leave the game
    /// reading pointers into the wrong bytes.
    #[test]
    fn an_edit_that_resizes_the_payload_is_refused() {
        let (dir, file) = temp_slot("resize", &payload_with_player(10, 0));
        let mut slot = super::Slot::open(&file).unwrap();
        let before = std::fs::read(&file).unwrap();
        slot.payload.push(0);
        let err = slot.save().unwrap_err();
        assert!(err.contains("resized the object tree"), "{err}");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            before,
            "the slot file must not change"
        );
        assert!(!super::with_suffix(&file, ".tmp").exists());
        assert!(
            !super::with_suffix(&file, ".orig").exists(),
            "a refused save must not keep an original"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A slot the game (or another editor) wrote after this editor opened it is not overwritten: the newer file is
    /// kept and the edit is refused with an explanation, so play progress is never silently replaced with stale state.
    #[test]
    fn a_slot_changed_on_disk_is_not_overwritten() {
        let (dir, file) = temp_slot("changed", &payload_with_player(10, 0));
        let mut slot = super::Slot::open(&file).unwrap();
        std::fs::write(&file, slot_bytes(&payload_with_player(999, 0))).unwrap();
        let newer = std::fs::read(&file).unwrap();
        let mut pl = slot.player().unwrap();
        pl.gold = 12_345;
        slot.set_player(&pl);
        let err = slot.save().unwrap_err();
        assert!(err.contains("changed on disk"), "{err}");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            newer,
            "the newer file is kept"
        );
        assert!(!super::with_suffix(&file, ".tmp").exists());
        assert!(!super::with_suffix(&file, ".orig").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A block table that describes overlapping or out-of-range regions is reported; an intact one is not.
    #[test]
    fn block_table_damage_is_reported() {
        let (ok_dir, ok_file) = temp_slot("structure-ok", &payload_with_player(1, 0));
        let clean = super::Slot::open(&ok_file).unwrap();
        assert!(
            clean.structure_problems().is_empty(),
            "{:?}",
            clean.structure_problems()
        );
        let _ = std::fs::remove_dir_all(ok_dir);

        // A second entry whose block starts inside the first one: the table parses, but the regions overlap.
        let mut p = payload_with_player(1, 0);
        let table = 0x20usize;
        p[table + 8..table + 12].copy_from_slice(&super::fnv1_32(b"Header").to_le_bytes());
        p[table + 12..table + 16].copy_from_slice(&((0x120usize + 32) as u32).to_le_bytes());
        p[0x120..0x124].copy_from_slice(&((0x1A0usize + 32) as u32).to_le_bytes());
        let (bad_dir, bad_file) = temp_slot("structure-bad", &p);
        let damaged = super::Slot::open(&bad_file).unwrap();
        assert!(
            !damaged.structure_problems().is_empty(),
            "overlapping blocks must be reported"
        );
        let _ = std::fs::remove_dir_all(bad_dir);
    }

    #[test]
    fn write_unit_refuses_a_stale_unit_without_writing() {
        let mut slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: vec![0u8; 64],
        };
        let before = slot.payload.clone();
        let unit = Unit {
            at: 60, // the class id at +4 is past the payload
            name: "Unit".into(),
            class: 1,
            class_name: "Class".into(),
            stats_at: 0,
            stats: [0; 9],
            level_at: 0,
            level: 1,
            exp: 0,
            max_hp: 10,
            hp_width: 1,
            masteries: Vec::new(),
            classes: Vec::new(),
            items: Vec::new(),
            spells: Vec::new(),
        };
        let err = slot.write_unit(&unit).unwrap_err();
        assert!(err.contains("outside the save payload"), "{err}");
        assert_eq!(slot.payload, before, "a refused unit must not write");

        // A later field's offset error must also refuse before the class write lands.
        let mut later = writable_unit();
        later.stats_at = 60; // 20 bytes of stats run past the 64-byte payload
        let err = slot.write_unit(&later).unwrap_err();
        assert!(err.contains("outside the save payload"), "{err}");
        assert_eq!(
            slot.payload, before,
            "a refused unit must not write any field"
        );
    }

    fn writable_unit() -> Unit {
        Unit {
            at: 10,
            name: "Unit".into(),
            class: 0x1111_1111,
            class_name: "Class".into(),
            stats_at: 20,
            stats: [1, 2, 3, 4, 5, 6, 7, 8, 9],
            level_at: 40,
            level: 5,
            exp: 27,
            max_hp: 34,
            hp_width: 4,
            masteries: Vec::new(),
            classes: Vec::new(),
            items: Vec::new(),
            spells: Vec::new(),
        }
    }

    #[test]
    fn write_unit_refuses_invalid_values_and_keeps_the_payload() {
        let mut slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: vec![0u8; 64],
        };
        let before = slot.payload.clone();
        let cases: Vec<(&str, Box<dyn Fn(&mut Unit)>)> = vec![
            ("level", Box::new(|u| u.level = 0)),
            ("level", Box::new(|u| u.level = 100)),
            ("EXP", Box::new(|u| u.exp = 100)),
            ("max HP", Box::new(|u| u.max_hp = 4)),
            ("max HP", Box::new(|u| u.max_hp = 1000)),
            (
                "max HP",
                Box::new(|u| {
                    u.hp_width = 1;
                    u.max_hp = 300;
                }),
            ),
            ("HP width", Box::new(|u| u.hp_width = 3)),
            ("class id 0", Box::new(|u| u.class = 0)),
            ("stat", Box::new(|u| u.stats[2] = 256)),
            ("mastery", Box::new(|u| u.masteries.push((0, 0, 10000)))),
            ("id at offset", Box::new(|u| u.items.push((0, 0)))),
        ];
        for (needle, change) in cases {
            let mut u = writable_unit();
            change(&mut u);
            let err = slot.write_unit(&u).unwrap_err();
            assert!(err.contains(needle), "{needle}: {err}");
            assert_eq!(
                slot.payload, before,
                "{needle}: a refused unit must not write"
            );
        }
    }

    #[test]
    fn write_unit_writes_level_exp_and_wide_hp_without_clamping() {
        let mut slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: vec![0u8; 64],
        };
        let u = writable_unit();
        slot.write_unit(&u).unwrap();
        assert_eq!(slot.payload[40], 5);
        assert_eq!(
            u16::from_le_bytes([slot.payload[41], slot.payload[42]]),
            427
        );
        assert_eq!(
            u32::from_le_bytes([
                slot.payload[45],
                slot.payload[46],
                slot.payload[47],
                slot.payload[48]
            ]),
            34
        );
        assert_eq!(
            u32::from_le_bytes([
                slot.payload[14],
                slot.payload[15],
                slot.payload[16],
                slot.payload[17]
            ]),
            0x1111_1111
        );
        // Two-byte HP and a byte HP accept the full advertised range.
        let mut u2 = writable_unit();
        u2.hp_width = 2;
        u2.max_hp = 999;
        slot.write_unit(&u2).unwrap();
        assert_eq!(
            u16::from_le_bytes([slot.payload[45], slot.payload[46]]),
            999
        );
        let mut u3 = writable_unit();
        u3.hp_width = 1;
        u3.max_hp = 255;
        slot.write_unit(&u3).unwrap();
        assert_eq!(slot.payload[45], 255);
    }

    #[test]
    fn validate_unit_ids_refuses_ids_missing_from_game_data() {
        let slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: vec![0u8; 64],
        };
        let mut ids = Ids::default();
        ids.classes.insert(0x1111_1111, "Lord".into());
        ids.items.insert(0x2222_2222, "Sword".into());
        // Spells use the item-id namespace in the parser and picker.
        ids.items.insert(0x3333_3333, "Spell".into());
        let mut u = writable_unit();
        u.items.push((0, 0x2222_2222));
        u.spells.push((0, 0x3333_3333));
        slot.validate_unit_ids(&[u.clone()], &ids).unwrap();
        let mut bad = u.clone();
        bad.class = 0x9999_9999;
        assert!(slot
            .validate_unit_ids(&[bad], &ids)
            .unwrap_err()
            .contains("class id"));
        let mut bad = u.clone();
        bad.items[0].1 = 0x9999_9999;
        assert!(slot
            .validate_unit_ids(&[bad], &ids)
            .unwrap_err()
            .contains("item id"));
        let mut bad = u.clone();
        bad.spells[0].1 = 0x9999_9999;
        assert!(slot
            .validate_unit_ids(&[bad], &ids)
            .unwrap_err()
            .contains("spell id"));
        let mut bad = u.clone();
        bad.classes.push((0, 0x9999_9999));
        assert!(slot
            .validate_unit_ids(&[bad], &ids)
            .unwrap_err()
            .contains("registered class id"));
        // Empty maps mean game data was not loaded, so this check must not block an edit.
        slot.validate_unit_ids(&[u], &Ids::default()).unwrap();
    }

    #[test]
    fn impossible_calendar_dates_are_refused() {
        assert_eq!(super::days_in_month(1449, 2), 28);
        assert_eq!(super::days_in_month(1448, 2), 29);
        assert_eq!(super::days_in_month(1900, 2), 28);
        assert_eq!(super::days_in_month(2000, 2), 29);
        assert_eq!(super::days_in_month(1449, 4), 30);
        assert_eq!(super::days_in_month(1449, 13), 0);
        let mut slot = slot_with_story(4, 1449, 3, 1);
        let before = slot.payload.clone();
        let good = slot.story().unwrap();
        let story = Story {
            month: 2,
            day: 31,
            ..good
        };
        let err = slot.set_story(&story).unwrap_err();
        assert!(err.contains("not valid"), "unexpected story error: {err}");
        assert_eq!(slot.payload, before, "a refused date must not write");
        assert!(slot
            .set_story(&Story {
                year: 1449,
                month: 2,
                day: 29,
                ..good
            })
            .is_err());
        slot.set_story(&Story {
            year: 1448,
            month: 2,
            day: 29,
            ..good
        })
        .expect("February 29 in a leap year is valid");
        assert_eq!(slot.story().unwrap().day, 29);
    }

    #[test]
    fn edited_bytes_with_bad_checksums_are_refused() {
        let path = std::path::Path::new("Auto");
        let mut header = slot_bytes(&[7, 8, 9]);
        header[8] ^= 1;
        let err = super::Slot::checked(path, header, "edited slot").unwrap_err();
        assert!(err.contains("header checksum mismatch"), "{err}");

        let mut payload = slot_bytes(&[7, 8, 9]);
        payload[0x10C] ^= 1;
        let err = super::Slot::checked(path, payload, "edited slot").unwrap_err();
        assert!(err.contains("payload checksum mismatch"), "{err}");
    }

    #[test]
    fn native_check_refuses_a_payload_the_frame_does_not_hold() {
        let bytes = slot_bytes(&[1, 2, 3, 4]);
        let mut slot = super::Slot::from_bytes(std::path::Path::new("Auto"), bytes).unwrap();
        slot.payload[0] ^= 0xFF;
        let err = slot.native_check().unwrap_err();
        assert!(err.contains("native zstd decoded"), "{err}");
    }

    #[test]
    fn from_bytes_ignores_a_zstd_magic_inside_the_header() {
        let path = std::path::Path::new("Auto");
        let payload = [7u8, 8, 9, 10];
        let mut raw = slot_bytes(&payload);
        // Bytes inside the 0x124-byte header that look like a zstd frame must
        // not hide the real frame: the engine's save guard starts its search
        // at 0x124.
        raw[0x20..0x24].copy_from_slice(&super::ZSTD_MAGIC);
        raw[0x24..0x28].copy_from_slice(&[0, 0, 0, 0]);
        let slot = super::Slot::from_bytes(path, raw).unwrap();
        assert_eq!(slot.payload, payload.to_vec());
        assert_eq!(slot.zstd_at, 0x124);
    }

    #[test]
    fn verify_requires_the_repeated_slot_magic_and_a_nonzero_header_window() {
        let path = std::path::Path::new("Auto");
        let good = slot_bytes(&[1, 2, 3]);
        let mut bad_marker = good.clone();
        bad_marker[0x104] ^= 1;
        let slot = super::Slot::from_bytes(path, bad_marker).unwrap();
        assert!(
            slot.verify().iter().any(|p| p.contains("marker at 0x104")),
            "{:?}",
            slot.verify()
        );
        assert!(
            slot.native_check().is_ok(),
            "the payload still decodes; the container marker is the defect"
        );

        let mut zero_window = good;
        zero_window[4..8].copy_from_slice(&0u32.to_le_bytes());
        let mut slot = super::Slot::from_bytes(path, zero_window).unwrap();
        assert!(
            slot.verify().iter().any(|p| p.contains("window is zero")),
            "{:?}",
            slot.verify()
        );
        // Writing the slot back names a nonzero window and rehashes the header.
        let rewritten = slot.to_bytes();
        slot = super::Slot::from_bytes(path, rewritten).unwrap();
        assert!(slot.verify().is_empty(), "{:?}", slot.verify());
    }

    #[test]
    fn empty_truncated_and_non_slot_files_name_what_is_wrong() {
        let path = std::path::Path::new("Auto");
        let empty = super::Slot::from_bytes(path, Vec::new()).unwrap_err();
        assert!(empty.contains("empty"), "{empty}");
        let short = super::Slot::from_bytes(path, vec![0u8; 64]).unwrap_err();
        assert!(
            short.contains("64 bytes") && short.contains("292-byte"),
            "{short}"
        );
        let mut wrong = vec![0u8; 0x124];
        wrong[..4].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        let wrong = super::Slot::from_bytes(path, wrong).unwrap_err();
        assert!(
            wrong.contains("not a Fortune's Weave save slot") && wrong.contains("12345678"),
            "{wrong}"
        );
        let mut no_frame = vec![0u8; 0x124];
        no_frame[..4].copy_from_slice(&super::MAGIC.to_le_bytes());
        let no_frame = super::Slot::from_bytes(path, no_frame).unwrap_err();
        assert!(no_frame.contains("no zstd frame"), "{no_frame}");
    }

    #[test]
    fn a_frame_with_bytes_after_its_zstd_frame_is_rejected() {
        let path = std::path::Path::new("Auto");
        let payload = [4u8, 5, 6];
        let mut raw = slot_bytes(&payload);
        let declared = u32::from_le_bytes(raw[0x108..0x10C].try_into().unwrap());
        raw.push(0);
        raw[0x108..0x10C].copy_from_slice(&(declared + 1).to_le_bytes());
        let slot = super::Slot::from_bytes(path, raw).unwrap();
        assert!(slot.verify().is_empty(), "{:?}", slot.verify());
        let err = slot.native_check().unwrap_err();
        assert!(
            err.contains("native zstd") && err.contains("frame length"),
            "{err}"
        );
    }

    #[test]
    fn zero_and_oversized_frame_lengths_are_rejected() {
        let path = std::path::Path::new("Auto");
        let payload = b"payload whose frame length can be damaged";
        let good = slot_bytes(payload);

        let mut zero = good.clone();
        zero[0x108..0x10C].copy_from_slice(&0u32.to_le_bytes());
        let slot = super::Slot::from_bytes(path, zero).unwrap();
        assert!(slot.verify().is_empty(), "{:?}", slot.verify());
        let err = slot.native_check().unwrap_err();
        assert!(err.contains("frame length is zero"), "{err}");

        let mut past_end = good;
        let remaining = (past_end.len() - 0x124) as u32;
        past_end[0x108..0x10C].copy_from_slice(&(remaining + 10).to_le_bytes());
        let slot = super::Slot::from_bytes(path, past_end).unwrap();
        let err = slot.native_check().unwrap_err();
        assert!(err.contains("bytes follow the frame start"), "{err}");
    }

    #[test]
    fn a_declared_decompressed_size_that_does_not_match_is_rejected() {
        let path = std::path::Path::new("Auto");
        let payload = b"payload with a declared decompressed size";
        let frame = super::raw_zstd_frame(payload);
        assert_eq!(&frame[..4], &super::ZSTD_MAGIC);
        let at = 5; // single-segment frame: 4-byte content size follows the descriptor
        let declared = u32::from_le_bytes(frame[at..at + 4].try_into().unwrap());
        assert_eq!(declared as usize, payload.len());

        // A frame that declares more bytes than it holds still decodes with
        // ruzstd, but native zstd refuses the size the game's buffer receives.
        let mut bigger = frame.clone();
        bigger[at..at + 4].copy_from_slice(&(declared + 5).to_le_bytes());
        let raw = raw_slot_bytes(payload, &bigger);
        let slot = super::Slot::from_bytes(path, raw).unwrap();
        assert_eq!(slot.payload, payload.to_vec());
        assert!(slot.verify().is_empty(), "{:?}", slot.verify());
        let err = slot.native_check().unwrap_err();
        assert!(err.contains("native zstd"), "{err}");

        // A frame that declares fewer bytes than it expands to is refused by
        // the decoder before the native check runs.
        let mut smaller = frame;
        smaller[at..at + 4].copy_from_slice(&(declared - 5).to_le_bytes());
        let raw = raw_slot_bytes(payload, &smaller);
        let err = super::Slot::from_bytes(path, raw).unwrap_err();
        assert!(err.contains("decompressing"), "{err}");
    }

    #[test]
    fn a_payload_larger_than_the_save_buffer_is_refused_while_decoding() {
        let frame = super::raw_zstd_frame(b"0123456789abcdef");
        let err = super::decode_payload(&frame, 8).unwrap_err();
        assert!(
            err.contains("larger than") && err.contains("8-byte"),
            "{err}"
        );
        assert_eq!(
            super::decode_payload(&frame, 16).unwrap(),
            b"0123456789abcdef".to_vec()
        );
    }

    #[test]
    fn an_oversized_slot_file_is_rejected_before_it_is_read() {
        let dir = std::env::temp_dir().join(format!("ew-slot-big-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Auto");
        let f = std::fs::File::create(&file).unwrap();
        f.set_len(super::MAX_SLOT_FILE_BYTES as u64 + 1).unwrap();
        drop(f);
        let err = super::Slot::open(&file).unwrap_err();
        assert!(
            err.contains("larger than") && err.contains("slot container"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unknown_frame_type_is_rejected_as_unsupported() {
        let (dir, file) = temp_slot("frame-type", b"payload");
        let good = std::fs::read(&file).unwrap();
        let mut raw = good.clone();
        raw[0x110..0x114].copy_from_slice(&4u32.to_le_bytes());
        let err = super::Slot::from_bytes(&file, raw).unwrap_err();
        assert!(err.contains("unsupported save frame type 4"), "{err}");
        // A decoded slot whose type field changes later must also fail verify().
        let mut slot = super::Slot::open(&file).unwrap();
        slot.raw[0x110..0x114].copy_from_slice(&4u32.to_le_bytes());
        let problems = slot.verify();
        assert!(
            problems
                .iter()
                .any(|p| p.contains("unsupported save frame type 4")),
            "{problems:?}"
        );
        // The known zstd type stays valid.
        let valid = super::Slot::open(&file).unwrap();
        assert!(valid.verify().is_empty(), "{:?}", valid.verify());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn to_bytes_replaces_a_header_window_that_would_run_past_the_header() {
        let path = std::path::Path::new("Auto");
        let payload = [4u8, 5, 6, 7];
        let good = slot_bytes(&payload);
        for window in [0x200u32, u32::MAX] {
            let mut raw = good.clone();
            raw[4..8].copy_from_slice(&window.to_le_bytes());
            let slot = super::Slot::from_bytes(path, raw).unwrap();
            assert!(
                !slot.verify().is_empty(),
                "window {window:#X} is invalid as read"
            );
            let written = slot.to_bytes();
            assert_eq!(
                super::u32_at(&written, 4),
                Some(super::HDR_FNV_LEN as u32),
                "an unusable window is replaced, not hashed past the header"
            );
            let reread = super::Slot::from_bytes(path, written).unwrap();
            assert_eq!(reread.payload, payload.to_vec());
            assert!(reread.verify().is_empty(), "{:?}", reread.verify());
            assert!(reread.native_check().is_ok());
        }
    }

    #[test]
    fn restore_refuses_a_missing_original() {
        let (dir, file) = temp_slot("restore-missing", &[1, 2, 3, 4]);
        let before = std::fs::read(&file).unwrap();
        let mut slot = super::Slot::open(&file).unwrap();
        let err = slot.restore_original().unwrap_err();
        assert!(err.contains("not available"), "{err}");
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert!(!super::with_suffix(&file, ".pre-restore").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_refuses_a_corrupt_original() {
        let (dir, file) = temp_slot("restore-corrupt", &[1, 2, 3, 4]);
        let mut corrupt = slot_bytes(&[1, 2, 3, 4]);
        corrupt[8] ^= 1;
        std::fs::write(super::with_suffix(&file, ".orig"), corrupt).unwrap();
        let before = std::fs::read(&file).unwrap();
        let mut slot = super::Slot::open(&file).unwrap();
        let err = slot.restore_original().unwrap_err();
        assert!(err.contains("original copy failed validation"), "{err}");
        assert!(err.contains("header checksum mismatch"), "{err}");
        assert_eq!(std::fs::read(&file).unwrap(), before);
        assert!(!super::with_suffix(&file, ".pre-restore").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn harvests_ids() {
        let mut ids = Ids::default();
        ids.harvest("..PID_カイ\0JID_剣士\0IID_鉄の剣\0".as_bytes());
        assert_eq!(
            ids.people.get(&id_hash("PID_カイ")).map(String::as_str),
            Some("カイ")
        );
        assert_eq!(ids.classes.len(), 1);
        assert_eq!(ids.items.len(), 1);
    }

    /// Reads the real slots when they are on this PC: they decode, verify,
    /// and survive a write unchanged apart from the frame.
    #[test]
    fn real_slots_round_trip() {
        let Some(dir) = crate::config::Config::save_dir() else {
            return;
        };
        let dir = crate::saves::account_dir(&dir).join("000");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().is_some() {
                continue;
            }
            let Ok(slot) = Slot::open(&p) else { continue };
            assert!(
                slot.verify().is_empty(),
                "{}: {:?}",
                p.display(),
                slot.verify()
            );
            let again = Slot::from_bytes(&p, slot.to_bytes()).unwrap();
            assert_eq!(again.payload, slot.payload);
            assert!(again.verify().is_empty());
        }
    }
}

#[cfg(test)]
mod edits {
    use super::Ids;
    use std::path::Path;

    /// The player's own slots, read-only: every one must decode, pass its checksums, satisfy the game's own zstd
    /// decoder and keep a consistent block table. Then one copy of the most-recently edited slot takes three gold
    /// edits in a row, reopening from disk between them, which is the reported "edit, then edit again" sequence.
    /// `#[ignore]`: it reads the configured save folder, which CI does not have.
    #[test]
    #[ignore]
    fn real_saves_validate_and_survive_repeated_edits() {
        let Some(save) = crate::config::Config::save_dir() else {
            return;
        };
        let dir = crate::saves::account_dir(&save).join("000");
        let mut checked = 0usize;
        let mut target: Option<std::path::PathBuf> = None;
        let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if name.contains('.') {
                continue; // .orig, .bakN, .tmp and friends are backups, not slots
            }
            let slot = match super::Slot::open(&path) {
                Ok(s) => s,
                Err(e) => {
                    println!("{name}: OPEN FAILED: {e}");
                    continue;
                }
            };
            checked += 1;
            let problems = slot.verify();
            let native = slot.native_check();
            println!(
                "{name}: {} bytes, payload {} bytes, {} block(s), checksums {}, native decoder {}, structure {}",
                slot.raw.len(),
                slot.payload.len(),
                slot.blocks().len(),
                if problems.is_empty() { "ok".to_string() } else { problems.join(", ") },
                match &native {
                    Ok(()) => "ok".to_string(),
                    Err(e) => format!("FAILED: {e}"),
                },
                if slot.structure_problems().is_empty() { "ok".to_string() } else { slot.structure_problems().join("; ") }
            );
            assert!(problems.is_empty(), "{name}: {problems:?}");
            assert!(native.is_ok(), "{name}: {native:?}");
            assert!(
                slot.structure_problems().is_empty(),
                "{name}: {:?}",
                slot.structure_problems()
            );
            if name.contains("Chapter") {
                target = Some(path);
            }
        }
        assert!(checked > 0, "no slot in {} was readable", dir.display());
        let Some(target) = target else { return };
        let copy_dir = std::env::temp_dir().join(format!("ew-real-repeat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&copy_dir);
        std::fs::create_dir_all(&copy_dir).unwrap();
        let copy = copy_dir.join("slot");
        std::fs::copy(&target, &copy).unwrap();
        let mut slot = super::Slot::open(&copy).unwrap();
        let blocks = slot.blocks();
        let opened = slot.payload.len();
        let start = slot.player().expect("a player record").gold;
        for cycle in 1..=3u32 {
            let mut pl = slot.player().unwrap();
            pl.gold = start.wrapping_add(cycle);
            slot.set_player(&pl);
            slot.save().unwrap_or_else(|e| panic!("cycle {cycle}: {e}"));
            slot = super::Slot::open(&copy).unwrap();
            assert!(
                slot.verify().is_empty(),
                "cycle {cycle}: {:?}",
                slot.verify()
            );
            slot.native_check().unwrap();
            assert_eq!(
                slot.payload.len(),
                opened,
                "cycle {cycle}: the payload changed size"
            );
            assert_eq!(
                slot.blocks(),
                blocks,
                "cycle {cycle}: the block table moved"
            );
            assert_eq!(
                slot.player().unwrap().gold,
                start.wrapping_add(cycle),
                "cycle {cycle}"
            );
            println!("repeat cycle {cycle}: gold {}", slot.player().unwrap().gold);
        }
        println!(
            "repeat: {} backup(s) kept {}",
            crate::saves::slot_backups(&copy).len(),
            crate::saves::slot_backups(&copy).len()
        );
        let _ = std::fs::remove_dir_all(copy_dir);
    }

    /// Edits a copy of the real Auto slot, when it is here: a class-history
    /// entry, a mastery, an item, gold and karma, a named flag, a convoy row
    /// and a support row survive a save and a reopen, with valid checksums.
    #[test]
    fn edits_survive_a_save() {
        let Ok(romfs) = std::env::var("EMBLEMWEAVE_ROMFS") else {
            return;
        };
        let romfs = Path::new(&romfs);
        let Some(save) = crate::config::Config::save_dir() else {
            return;
        };
        let auto = crate::saves::account_dir(&save).join("000").join("Auto");
        if !auto.is_file() || !romfs.is_dir() {
            return;
        }
        let ids = super::Ids::from_romfs(romfs);
        let dir = std::env::temp_dir().join(format!("ew-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join("Auto");
        std::fs::copy(&auto, &copy).unwrap();
        round_trip(super::Slot::open(&copy).unwrap(), &ids, &copy);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Creates an isolated, clearly named Save Editor test copy without touching the source. The copy receives one benign
    /// in-place player edit (gold + 1) through `set_player`/`save`, then is reopened and checked for checksums, native zstd
    /// decoding, structure and unchanged payload size/block table. It does not add, remove or synthesize route progression:
    /// the editor can only change existing flags in place and has no verified completed-route mapping.
    /// `EMBLEMWEAVE_TEST_SOURCE` and `EMBLEMWEAVE_TEST_DEST` must both be set, so a normal test run never writes a slot.
    #[test]
    #[ignore]
    fn make_isolated_editor_test_copy() {
        let Ok(source) = std::env::var("EMBLEMWEAVE_TEST_SOURCE") else {
            return;
        };
        let Ok(dest) = std::env::var("EMBLEMWEAVE_TEST_DEST") else {
            return;
        };
        let source = Path::new(&source);
        let dest = Path::new(&dest);
        let source = source.canonicalize().expect("resolve the source slot");
        let dest_name = dest
            .file_name()
            .expect("the destination must name a slot file");
        let dest_parent = dest.parent().expect("the destination must have a folder");
        std::fs::create_dir_all(dest_parent).expect("create the destination folder");
        let dest_parent = dest_parent
            .canonicalize()
            .expect("resolve the destination folder");
        let dest = dest_parent.join(dest_name);
        assert_ne!(
            source, dest,
            "the test copy must not replace the source slot"
        );
        assert_ne!(
            source.parent(),
            dest.parent(),
            "the test copy must not be written into the source slot folder"
        );
        if let Some(save_dir) = crate::config::Config::save_dir() {
            if let Ok(active) = save_dir.canonicalize() {
                assert!(
                    !dest.starts_with(&active),
                    "the test copy must not be written into the configured active save folder {}",
                    active.display()
                );
            }
        }
        let before = std::fs::read(&source).expect("read the source slot");
        std::fs::copy(&source, &dest).expect("copy the source slot");
        let original = super::Slot::open(&dest).expect("open the copied slot");
        let blocks = original.blocks();
        let payload_len = original.payload.len();
        let before_gold = original.player().expect("a player record").gold;
        let mut slot = original;
        let mut player = slot.player().expect("a player record");
        player.gold = before_gold.wrapping_add(1);
        assert!(slot.set_player(&player));
        slot.save().expect("the Save Editor writes the test copy");
        let reopened = super::Slot::open(&dest).expect("reopen the test copy");
        assert!(reopened.verify().is_empty(), "{:?}", reopened.verify());
        reopened
            .native_check()
            .expect("native zstd accepts the test copy");
        assert!(
            reopened.structure_problems().is_empty(),
            "{:?}",
            reopened.structure_problems()
        );
        assert_eq!(reopened.payload.len(), payload_len);
        assert_eq!(reopened.blocks(), blocks);
        assert_eq!(reopened.player().unwrap().gold, before_gold.wrapping_add(1));
        assert_ne!(std::fs::read(&dest).unwrap(), before);
        let mut orig = dest.as_os_str().to_owned();
        orig.push(".orig");
        assert_eq!(
            std::fs::read(std::path::PathBuf::from(orig)).unwrap(),
            before,
            "the .orig backup matches the untouched source"
        );
        assert_eq!(
            std::fs::read(&source).unwrap(),
            before,
            "the source slot was not modified"
        );
        println!(
            "test copy: {} (gold {} -> {})",
            dest.display(),
            before_gold,
            before_gold.wrapping_add(1)
        );
    }

    /// The same round trip on the synthetic fixture, so CI runs the flag,
    /// convoy and support edits without the player's save or romfs.
    #[test]
    fn synthetic_edits_survive_a_save() {
        let ids = synthetic_ids();
        let dir = std::env::temp_dir().join(format!("ew-synthetic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Auto");
        std::fs::write(&file, slot_bytes(&synthetic_payload())).unwrap();
        round_trip(super::Slot::open(&file).unwrap(), &ids, &file);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A save is reported as done only after the file has been read back from disk: the bytes on disk are the bytes the
    /// editor built, and they reopen with the edit in place.
    #[test]
    fn a_save_is_verified_by_reading_the_file_back() {
        let dir = std::env::temp_dir().join(format!("ew-readback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Auto");
        std::fs::write(&file, slot_bytes(&synthetic_payload())).unwrap();
        let mut s = super::Slot::open(&file).unwrap();
        let mut pl = s.player().expect("a player record");
        pl.gold = 987_654;
        s.set_player(&pl);
        s.save().expect("the save verifies");
        assert_eq!(
            std::fs::read(&file).unwrap(),
            s.to_bytes(),
            "the file holds the bytes the editor built"
        );
        let reopened = super::Slot::open(&file).unwrap();
        assert_eq!(reopened.player().unwrap().gold, 987_654);
        assert!(reopened.verify().is_empty(), "{:?}", reopened.verify());
        reopened
            .native_check()
            .expect("the game's decoder accepts the file");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Edit every layer, save, reopen and check each edit, then restore.
    fn round_trip(mut s: super::Slot, ids: &Ids, copy: &Path) {
        let original_gold = s.player().expect("a player record").gold;
        let mut u = s
            .units(ids)
            .into_iter()
            .find(|u| !u.masteries.is_empty() && u.items.len() >= 2)
            .expect("a unit with masteries and two items");
        let other = u.items[1].1;
        let &(class_at, old_class) = u.classes.first().expect("a class-history entry");
        let new_class = ids
            .classes
            .keys()
            .copied()
            .find(|id| *id != old_class)
            .unwrap_or(old_class);
        u.classes[0].1 = new_class;
        u.masteries[0].2 = 2560;
        u.items[0].1 = other;
        s.write_unit(&u).expect("the unit writes");
        let mut pl = s.player().unwrap();
        pl.gold = 123_456;
        pl.karma = 1234;
        s.set_player(&pl);
        // Change one existing flag in place. The value stays within the entry's
        // own width, so the list cannot move. The fixture is expected to have
        // one, so a silently skipped branch fails here.
        let mut flag = s
            .flag_maps()
            .into_iter()
            .flat_map(|m| m.flags)
            .next()
            .expect("a named flag to rewrite");
        flag.value = if flag.value == 1 { 0 } else { 1 };
        s.set_flag_values(&[flag]).unwrap();
        // The table is the full cross-product of the RID list. Change one
        // existing row's points; the table is dense, so no other byte moves.
        assert!(
            ids.support_ids.len() >= 2,
            "the fixture should provide support names"
        );
        let mut support_table = s
            .support_points(ids)
            .expect("the support table is locatable");
        assert_eq!(
            support_table.points.len(),
            ids.support_ids.len() * (ids.support_ids.len() - 1) / 2
        );
        let row = support_table.points.first_mut().expect("a support pair");
        row.points = super::SUPPORT_MAX_POINTS;
        let support_edit = (row.at, row.hash);
        s.set_support_points(&support_table).unwrap();
        let convoy = s.convoy().expect("a convoy");
        let mut quantities: Vec<u16> = convoy
            .slots
            .iter()
            .map(|slot| {
                if slot.item_at == 0 {
                    0
                } else {
                    u16::from_le_bytes([
                        s.payload[convoy.at + slot.qty_at],
                        s.payload[convoy.at + slot.qty_at + 1],
                    ])
                }
            })
            .collect();
        let index = convoy
            .slots
            .iter()
            .position(|slot| slot.item_at != 0)
            .expect("a filled convoy row");
        quantities[index] = quantities[index].saturating_add(1).max(1);
        s.set_convoy_quantities(&convoy, quantities.as_slice())
            .unwrap();
        s.save().unwrap();
        assert!(super::with_suffix(copy, ".orig").is_file());
        let again = super::Slot::open(copy).unwrap();
        assert!(again.verify().is_empty(), "{:?}", again.verify());
        assert_eq!(again.player().unwrap().gold, 123_456);
        assert_eq!(again.player().unwrap().karma, 1234);
        let flag_after = again
            .flag_maps()
            .into_iter()
            .flat_map(|m| m.flags)
            .find(|f| f.value_at == flag.value_at)
            .expect("the edited flag is still in its list");
        assert_eq!(flag_after.value, flag.value);
        let (at, hash) = support_edit;
        let table = again
            .support_points(ids)
            .expect("the support table is still locatable");
        let row = table
            .points
            .iter()
            .find(|p| p.at == at)
            .expect("the edited support row is still there");
        assert_eq!((row.hash, row.points), (hash, super::SUPPORT_MAX_POINTS));
        let v = again.units(ids).into_iter().find(|x| x.at == u.at).unwrap();
        assert_eq!(v.masteries[0].2, 2560);
        assert_eq!(v.items[0].1, other);
        assert_eq!(
            u32::from_le_bytes(again.payload[class_at..class_at + 4].try_into().unwrap()),
            new_class,
            "the existing class-history entry keeps its slot"
        );
        let convoy_after = again.convoy().expect("the convoy is still there");
        for (i, expected) in quantities.iter().enumerate() {
            let slot = &convoy_after.slots[i];
            let actual = if slot.item_at == 0 {
                0
            } else {
                u16::from_le_bytes([
                    again.payload[convoy_after.at + slot.qty_at],
                    again.payload[convoy_after.at + slot.qty_at + 1],
                ])
            };
            assert_eq!(actual, *expected);
        }
        let mut restored = super::Slot::open(copy).unwrap();
        assert!(restored.has_original());
        restored.restore_original().unwrap();
        assert_eq!(restored.player().unwrap().gold, original_gold);
        assert!(super::with_suffix(copy, ".pre-restore").is_file());
    }

    /// The ids the synthetic fixture stores: one person, two classes, two
    /// items, and four support names whose pairs form the dense table.
    fn synthetic_ids() -> Ids {
        let mut ids = Ids::default();
        ids.people.insert(super::id_hash("PID_Unit"), "Unit".into());
        ids.classes
            .insert(super::id_hash("JID_Hero"), "Hero".into());
        ids.classes
            .insert(super::id_hash("JID_Lord"), "Lord".into());
        ids.items
            .insert(super::id_hash("IID_Sword"), "Sword".into());
        ids.items
            .insert(super::id_hash("IID_Lance"), "Lance".into());
        ids.support_ids = ["A", "B", "C", "D"].iter().map(|s| s.to_string()).collect();
        ids.support_people = ids.support_ids.clone();
        ids
    }

    /// The committed synthetic fixture: a payload with a `GameUserData` block
    /// (player record, one named flag, the dense support table), a unit with
    /// three masteries, a class-history entry and two items, and a
    /// `Transporter` block with a convoy of sixteen rows, one of them filled.
    fn synthetic_payload() -> Vec<u8> {
        let mut p = vec![0u8; 0x500];
        let person = super::id_hash("PID_Unit");
        let hero = super::id_hash("JID_Hero");
        let sword = super::id_hash("IID_Sword");
        let lance = super::id_hash("IID_Lance");

        // The block table: GameUserData at 0x100, Transporter at 0x400.
        let table = 0x20usize;
        p[..4].copy_from_slice(&((table + 32) as u32).to_le_bytes());
        p[table..table + 4].copy_from_slice(&super::fnv1_32(b"GameUserData").to_le_bytes());
        p[table + 4..table + 8].copy_from_slice(&((0x100usize + 32) as u32).to_le_bytes());
        p[table + 8..table + 12].copy_from_slice(&super::fnv1_32(b"Transporter").to_le_bytes());
        p[table + 12..table + 16].copy_from_slice(&((0x400usize + 32) as u32).to_le_bytes());

        // GameUserData: end pointer, then the player record (marker 23 at +4).
        let gud = 0x100usize;
        p[gud..gud + 4].copy_from_slice(&((0x1A0usize + 32) as u32).to_le_bytes());
        p[gud + 4] = 23;
        p[gud + 10..gud + 14].copy_from_slice(&100u32.to_le_bytes());
        p[gud + 14..gud + 18].copy_from_slice(&5u32.to_le_bytes());
        p[gud + 19..gud + 23].copy_from_slice(&7u32.to_le_bytes());

        // One named flag: [next pointer][0][u16 count], then [hash][value].
        let flag = gud + 0x20;
        let flag_next = flag + 7 + 5;
        p[flag..flag + 4].copy_from_slice(&(((flag_next + 32) & 0x00FF_FFFF) as u32).to_le_bytes());
        p[flag + 4] = 0;
        p[flag + 5..flag + 7].copy_from_slice(&1u16.to_le_bytes());
        p[flag + 7..flag + 11].copy_from_slice(&0xAAu32.to_le_bytes());
        p[flag + 11] = 1;

        // The dense support table: every pair of the four names, in order.
        let names = ["A", "B", "C", "D"];
        let mut at = gud + 0x40;
        let mut points = 100u32;
        for a in 0..names.len() {
            for b in a + 1..names.len() {
                p[at..at + 4]
                    .copy_from_slice(&super::support_pair_hash(names[a], names[b]).to_le_bytes());
                p[at + 4..at + 8].copy_from_slice(&points.to_le_bytes());
                at += 12;
                points += 100;
            }
        }

        // The unit: person and class, nine stats, level 5 / 20 HP, three
        // masteries, one class-history entry, then two items.
        let u = 0x200usize;
        p[u..u + 4].copy_from_slice(&person.to_le_bytes());
        p[u + 4..u + 8].copy_from_slice(&hero.to_le_bytes());
        let stats = u + 16;
        for i in 0..9 {
            p[stats + 2 * i..stats + 2 * i + 2].copy_from_slice(&(10 + i as u16).to_le_bytes());
        }
        let level = stats + 18;
        p[level] = 5;
        p[level + 5..level + 9].copy_from_slice(&20u32.to_le_bytes());
        let mastery = level + 9;
        p[mastery] = 3;
        for (i, value) in [100u16, 200, 300].into_iter().enumerate() {
            p[mastery + 1 + 3 * i] = i as u8;
            p[mastery + 2 + 3 * i..mastery + 4 + 3 * i].copy_from_slice(&value.to_le_bytes());
        }
        let classes = mastery + 1 + 3 * 3;
        p[classes] = 1;
        p[classes + 1..classes + 5].copy_from_slice(&hero.to_le_bytes());
        let items = 0x250usize;
        p[items..items + 4].copy_from_slice(&1u32.to_le_bytes());
        p[items + 5] = 2;
        p[items + 7] = 0x41;
        p[items + 8..items + 12].copy_from_slice(&sword.to_le_bytes());
        p[items + 12] = 0x41;
        p[items + 13..items + 17].copy_from_slice(&lance.to_le_bytes());

        // Transporter: marker 1, a count of sixteen rows, then one 0x41 item
        // row followed by fifteen empty rows.
        let t = 0x400usize;
        let end = t + 7 + 7 + 15 * 2;
        p[t..t + 4].copy_from_slice(&((end + 32) as u32).to_le_bytes());
        p[t + 4] = 1;
        p[t + 5..t + 7].copy_from_slice(&16u16.to_le_bytes());
        p[t + 7..t + 9].copy_from_slice(&1u16.to_le_bytes());
        p[t + 9] = 0x41;
        p[t + 10..t + 14].copy_from_slice(&sword.to_le_bytes());
        p
    }

    /// A slot file `Slot::open` reads back, with `payload` inside.
    fn slot_bytes(payload: &[u8]) -> Vec<u8> {
        let mut raw = vec![0u8; 0x124];
        raw[..4].copy_from_slice(&super::MAGIC.to_le_bytes());
        let zstd_at = raw.len();
        raw.extend(super::raw_zstd_frame(payload));
        let slot = super::Slot {
            path: std::path::PathBuf::from("Auto"),
            raw,
            zstd_at,
            payload: payload.to_vec(),
        };
        slot.to_bytes()
    }
}

#[cfg(test)]
mod probe {
    /// Prints the chapter and date of every real slot in the account save folder,
    /// so the reader can be held against the game's own file names.
    #[test]
    #[ignore]
    fn print_story() {
        let dir =
            crate::saves::account_dir(&crate::config::Config::save_dir().unwrap()).join("000");
        let mut paths: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        paths.sort();
        for path in paths {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if name.ends_with(".bak") || name.ends_with(".orig") || name.ends_with(".tmp") {
                continue;
            }
            match super::Slot::open(&path) {
                Ok(slot) => match slot.story() {
                    Some(s) => println!(
                        "{name:18} route {} part {} chapter {} date {} file {}",
                        s.route,
                        s.part,
                        s.chapter,
                        s.date(),
                        s.file_name().unwrap_or_else(|| "-".into())
                    ),
                    None => println!("{name:18} no story"),
                },
                Err(e) => println!("{name:18} {e}"),
            }
        }
    }

    /// The real save path end to end, on a copy of the player's Auto: open it,
    /// change the chapter and the date, write it with `Slot::save`, reopen it
    /// from disk and read the values back. The account save is not touched.
    #[test]
    #[ignore]
    fn edit_a_copy_of_the_real_auto() {
        let dir =
            crate::saves::account_dir(&crate::config::Config::save_dir().unwrap()).join("000");
        let tmp = std::env::temp_dir().join(format!("ew-story-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let copy = tmp.join("Auto");
        std::fs::copy(dir.join("Auto"), &copy).unwrap();
        let mut slot = super::Slot::open(&copy).unwrap();
        let before = slot.story().expect("the real Auto carries a story");
        println!(
            "before: {} chapter {} date {}",
            before.file_name().unwrap_or_default(),
            before.chapter,
            before.date()
        );
        let mut edited = before;
        edited.chapter = before.chapter + 1;
        edited.day = if before.day == 1 { 2 } else { before.day - 1 };
        slot.set_story(&edited).unwrap();
        slot.save().unwrap();
        let back = super::Slot::open(&copy).unwrap();
        println!(
            "after:  {} chapter {} date {}",
            back.story().unwrap().file_name().unwrap_or_default(),
            back.story().unwrap().chapter,
            back.story().unwrap().date()
        );
        assert_eq!(back.story(), Some(edited));
        assert!(back.verify().is_empty(), "{:?}", back.verify());
        assert!(
            back.structure_problems().is_empty(),
            "{:?}",
            back.structure_problems()
        );
        back.native_check().unwrap();
        println!("the written slot reads back with the edit and decodes natively");
        let _ = std::fs::remove_dir_all(tmp);
    }

    /// Prints what the editor finds in the real Auto slot, when it is here.
    #[test]
    #[ignore]
    fn print_units() {
        let Ok(romfs) = std::env::var("EMBLEMWEAVE_ROMFS") else {
            return;
        };
        let ids = super::Ids::from_romfs(std::path::Path::new(&romfs));
        let dir =
            crate::saves::account_dir(&crate::config::Config::save_dir().unwrap()).join("000");
        let s = super::Slot::open(&dir.join("Auto")).unwrap();
        for u in s.units(&ids) {
            println!(
                "{} class {} lv{} hp{} at {} stats_at {} stats {:?} hp_width {}",
                u.name,
                ids.classes.get(&u.class).map(String::as_str).unwrap_or("?"),
                u.level,
                u.max_hp,
                u.at,
                u.stats_at,
                u.stats,
                u.hp_width
            );
            println!(
                "  bytes {:02x?}",
                &s.payload[u.at..(u.at + 64).min(s.payload.len())]
            );
            println!(
                "  masteries {:?}",
                u.masteries
                    .iter()
                    .map(|(_, k, v)| format!(
                        "{}={v}({})",
                        super::MASTERY_NAMES[*k as usize],
                        super::grade(*v)
                    ))
                    .collect::<Vec<_>>()
            );
            println!(
                "  classes {:?}",
                u.classes
                    .iter()
                    .map(|(_, c)| ids
                        .classes
                        .get(c)
                        .cloned()
                        .unwrap_or_else(|| format!("{c:08x}")))
                    .collect::<Vec<_>>()
            );
            println!(
                "  items {:?}",
                u.items
                    .iter()
                    .map(|(_, i)| ids.items.get(i).cloned().unwrap_or_default())
                    .collect::<Vec<_>>()
            );
            println!(
                "  spells {:?}",
                u.spells
                    .iter()
                    .map(|(_, i)| ids.items.get(i).cloned().unwrap_or_default())
                    .collect::<Vec<_>>()
            );
        }
    }

    /// Development probe: prints the block table and editor counts for real
    /// slots named in `EW_PROBE_SLOTS` (semicolon separated). Read-only.
    #[test]
    #[ignore]
    fn probe_real_slots() {
        let Ok(list) = std::env::var("EW_PROBE_SLOTS") else {
            return;
        };
        for path in list.split(';').filter(|s| !s.is_empty()) {
            let slot = super::Slot::open(std::path::Path::new(path)).expect("slot opens");
            println!(
                "== {path}\n   file {} payload {} problems {:?}",
                slot.raw.len(),
                slot.payload.len(),
                slot.verify()
            );
            println!(
                "   header 0x104..0x124 {:02x?}",
                &slot.raw[0x104..0x124.min(slot.raw.len())]
            );
            for b in slot.blocks() {
                let hash = if let Some(h) = b.name.strip_prefix('#') {
                    u32::from_str_radix(h, 16).unwrap_or(0)
                } else {
                    super::fnv1_32(b.name.as_bytes())
                };
                let head: Vec<String> = slot.payload[b.start..(b.start + 24).min(b.end)]
                    .iter()
                    .map(|x| format!("{x:02x}"))
                    .collect();
                println!(
                    "   block {:<16} hash {hash:08x} 0x{:04x}..0x{:04x} ({} bytes) head {}",
                    b.name,
                    b.start,
                    b.end,
                    b.end - b.start,
                    head.join(" ")
                );
            }
            println!(
                "   story {:?} player {:?} name {:?}",
                slot.story(),
                slot.player(),
                slot.character_name()
            );
            let convoy = slot.convoy();
            println!(
                "   convoy {:?} maps {}",
                convoy.as_ref().map(|c| (
                    c.at,
                    c.count,
                    c.slots.iter().filter(|s| s.item_at != 0).count()
                )),
                slot.flag_maps().len()
            );
            println!(
                "   flags_per_map {:?}",
                slot.flag_maps()
                    .iter()
                    .map(|m| m.flags.len())
                    .collect::<Vec<_>>()
            );
            println!(
                "   clock {:?} route_lord {:?} eshmel {:?}",
                slot.game_clock(),
                slot.route_lord(),
                slot.eshmel_variant()
            );
            if let Ok(romfs) = std::env::var("EMBLEMWEAVE_ROMFS") {
                let ids = super::Ids::from_romfs(std::path::Path::new(&romfs));
                let units = slot.units(&ids);
                println!(
                    "   units {} support {:?}",
                    units.len(),
                    slot.support_points(&ids).map(|t| t.points.len())
                );
                for u in units.iter().take(4) {
                    println!("     {} class {} lv {} exp {} hp {} stats {:?} masteries {} classes {} items {} spells {}", u.name, u.class_name, u.level, u.exp, u.max_hp, u.stats, u.masteries.len(), u.classes.len(), u.items.len(), u.spells.len());
                    for (id_at, id) in u.items.iter().chain(u.spells.iter()) {
                        let a = id_at - 2;
                        let hex: Vec<String> = slot.payload[a..(a + 13).min(slot.payload.len())]
                            .iter()
                            .map(|x| format!("{x:02x}"))
                            .collect();
                        println!(
                            "       entry {} {}",
                            ids.items.get(id).map(String::as_str).unwrap_or("?"),
                            hex.join(" ")
                        );
                    }
                }
                if let Some(c) = slot.convoy() {
                    let mut shown = 0;
                    for s in c.slots.iter().filter(|s| s.item_at != 0).take(4) {
                        let a = c.at + s.qty_at;
                        let size = if slot.payload[c.at + s.tag_at] == 0x61 {
                            15
                        } else {
                            7
                        };
                        let hex: Vec<String> = slot.payload[a..(a + size).min(slot.payload.len())]
                            .iter()
                            .map(|x| format!("{x:02x}"))
                            .collect();
                        let id = c.item_id(&slot.payload, shown).unwrap_or(0);
                        println!(
                            "       convoy {} {}",
                            ids.items.get(&id).map(String::as_str).unwrap_or("?"),
                            hex.join(" ")
                        );
                        shown += 1;
                    }
                }
            }
        }
    }

    /// The same units, with the names read straight from a `.nup` package:
    /// set `WEAVECORE_NUP` to the package the launcher is configured with.
    #[test]
    #[ignore]
    fn print_nup_units() {
        let Ok(nup) = std::env::var("WEAVECORE_NUP") else {
            return;
        };
        let ids = super::Ids::from_nup(std::path::Path::new(&nup));
        println!(
            "people {} classes {} items {} skills {} text {}",
            ids.people.len(),
            ids.classes.len(),
            ids.items.len(),
            ids.skills.len(),
            ids.texts_loaded
        );
        let Some(save) = crate::config::Config::save_dir() else {
            return;
        };
        let dir = crate::saves::account_dir(&save).join("000");
        let Ok(slot) = super::Slot::open(&dir.join("Auto")) else {
            return;
        };
        for u in slot.units(&ids) {
            println!(
                "{} class {} lv{} hp{}",
                u.name,
                ids.classes.get(&u.class).map(String::as_str).unwrap_or("?"),
                u.level,
                u.max_hp
            );
            println!(
                "  items {:?}",
                u.items
                    .iter()
                    .map(|(_, i)| ids.items.get(i).cloned().unwrap_or_default())
                    .collect::<Vec<_>>()
            );
        }
    }

    /// Development probe: read-only JSON report, self-comparison and
    /// comparison between the real saves named in `EW_PROBE_SLOTS` (first is
    /// the subject, second optional). Also checks that a second language and
    /// the English reference fallback read from the same RomFS.
    #[test]
    #[ignore]
    fn probe_report_compare() {
        let Ok(list) = std::env::var("EW_PROBE_SLOTS") else {
            return;
        };
        let paths: Vec<&str> = list.split(';').filter(|s| !s.is_empty()).collect();
        let Some(first) = paths.first() else {
            return;
        };
        let a = super::Slot::open(std::path::Path::new(first)).expect("first slot opens");
        let ids = match std::env::var("EMBLEMWEAVE_ROMFS") {
            Ok(romfs) => super::Ids::from_romfs(std::path::Path::new(&romfs)),
            Err(_) => super::Ids::default(),
        };
        let value = super::report::report_value(&a, &ids);
        assert_eq!(value["game_save"], false);
        let blocks = value["blocks"].as_array().unwrap();
        let unknown = blocks.iter().filter(|b| b["known"] == false).count();
        println!(
            "report: {} blocks, {unknown} unnamed, {} schema fields, {} units, {} flags",
            blocks.len(),
            value["schema"].as_array().unwrap().len(),
            value["units"].as_array().unwrap().len(),
            value["flags"].as_array().map(|m| m.len()).unwrap_or(0)
        );
        for b in blocks.iter().filter(|b| b["known"] == false) {
            println!(
                "  unnamed block {} at {:#x} ({} bytes)",
                b["name"],
                b["start"].as_u64().unwrap(),
                b["size"]
            );
        }
        let json = super::report::report_json(&a, &ids).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["kind"], "EmblemWeave save report");
        // Reading and reporting never change the save.
        let again = super::Slot::open(std::path::Path::new(first)).unwrap();
        assert_eq!(a.payload, again.payload);
        let self_diff = super::report::compare(&a, &a, &ids);
        assert!(
            self_diff.is_empty(),
            "a save must equal itself: {self_diff:?}"
        );
        if let Some(second) = paths.get(1) {
            let b = super::Slot::open(std::path::Path::new(second)).expect("second slot opens");
            let diffs = super::report::compare(&a, &b, &ids);
            println!("compare: {} differences", diffs.len());
            for d in diffs.iter().take(12) {
                println!("  [{}] {}: {} -> {}", d.area, d.field, d.first, d.second);
            }
            assert!(!diffs.is_empty());
            let text = super::report::compare_text("first", "second", &diffs);
            assert!(text.contains("difference"));
        }
        if let Ok(romfs) = std::env::var("EMBLEMWEAVE_ROMFS") {
            let romfs = std::path::Path::new(&romfs);
            let de = super::Ids::from_romfs_in(romfs, "de");
            if de.texts_loaded {
                let class = a.units(&ids).into_iter().next().map(|u| u.class);
                println!(
                    "language: en {:?} / de {:?} / en-reference {:?}",
                    class.and_then(|c| ids.classes.get(&c)),
                    class.and_then(|c| de.classes.get(&c)),
                    class.and_then(|c| de.class_en(c))
                );
                assert!(class.and_then(|c| de.class_en(c)).is_some());
                assert_eq!(de.lang, "de");
                let differing = ids
                    .items
                    .iter()
                    .filter(|(h, en)| de.items.get(*h).is_some_and(|name| name != *en))
                    .count();
                println!(
                    "language: {} items, {differing} item names differ from English; {} English reference names kept",
                    de.items.len(),
                    de.en_items.len()
                );
                assert_eq!(de.en_items.len(), ids.items.len());
            }
            let ru = super::Ids::from_romfs_in(romfs, "ru");
            assert_eq!(ru.lang, "en");
            assert_eq!(
                ru.classes.len(),
                super::Ids::from_romfs_in(romfs, "en").classes.len()
            );
        }
    }

    /// Development probe: edit a temp copy of a real save, write it with
    /// `Slot::save`, reopen it and check that only the player fields changed
    /// and that unnamed blocks survived byte for byte. The real save and its
    /// folder are never written.
    #[test]
    #[ignore]
    fn probe_roundtrip_copy() {
        let Ok(list) = std::env::var("EW_PROBE_SLOTS") else {
            return;
        };
        let Some(first) = list.split(';').find(|s| !s.is_empty()) else {
            return;
        };
        let tmp = std::env::temp_dir().join(format!("ew-roundtrip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let copy = tmp.join("Auto");
        std::fs::copy(first, &copy).unwrap();
        let mut edited = super::Slot::open(&copy).unwrap();
        let player = edited.player().expect("player record");
        let mut new_player = player;
        new_player.gold = if player.gold == 0 { 1 } else { player.gold - 1 };
        new_player.renown = if player.renown == 0 {
            2
        } else {
            player.renown - 1
        };
        new_player.karma = if player.karma == 0 {
            3
        } else {
            player.karma - 1
        };
        let before = edited.payload.clone();
        edited.set_player(&new_player);
        let unknown = |s: &super::Slot| -> Vec<Vec<u8>> {
            s.blocks()
                .iter()
                .filter(|b| b.name.starts_with('#'))
                .map(|b| s.payload[b.start..b.end].to_vec())
                .collect()
        };
        let unknown_before = unknown(&edited);
        edited.save().unwrap();
        let back = super::Slot::open(&copy).unwrap();
        assert_eq!(back.player(), Some(new_player));
        assert_eq!(back.payload.len(), before.len());
        assert!(back.verify().is_empty(), "{:?}", back.verify());
        assert!(
            back.structure_problems().is_empty(),
            "{:?}",
            back.structure_problems()
        );
        back.native_check().unwrap();
        let changed: Vec<usize> = before
            .iter()
            .zip(back.payload.iter())
            .enumerate()
            .filter(|(_, (x, y))| x != y)
            .map(|(i, _)| i)
            .collect();
        let unknown_after = unknown(&back);
        println!(
            "round trip: {} bytes changed at {:?}; {} unnamed blocks preserved; original backup {}",
            changed.len(),
            changed
                .iter()
                .take(12)
                .map(|i| format!("{i:#x}"))
                .collect::<Vec<_>>(),
            unknown_before.len(),
            back.has_original()
        );
        assert!(
            changed.len() <= 12,
            "only player fields may change: {changed:?}"
        );
        assert_eq!(unknown_before, unknown_after);
        assert!(back.has_original());
        let _ = std::fs::remove_dir_all(tmp);
    }
}
