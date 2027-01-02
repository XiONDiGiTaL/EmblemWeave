//! Save report, field schema and save comparison.
//!
//! Everything here is read-only: the report describes one slot, the schema
//! records how well each field is understood, and the comparison lists the
//! differences between two slots. No function in this file writes a save.

use super::{grade, support_level, Block, Flag, Ids, Slot, Story, Unit, MASTERY_NAMES, STAT_NAMES};
use serde::Serialize;
use serde_json::{json, Value};

/// How well a mapping is established. Only `Verified` fields are written by
/// the editor; the other levels are shown read-only or not shown at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// Confirmed against real saves and the game's own files or checks.
    Verified,
    /// Several independent sources agree: the real save bytes and the fefw
    /// decompilation. Editing has not been tried in a running game.
    StronglySupported,
    /// Some fields or relationships remain uncertain. Read-only.
    PartiallyUnderstood,
    /// Not understood. Preserved byte for byte and never exposed for editing.
    Unknown,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::Verified => "Verified",
            Confidence::StronglySupported => "Strongly supported",
            Confidence::PartiallyUnderstood => "Partially understood",
            Confidence::Unknown => "Unknown",
        }
    }
}

/// One row of the save schema. The editor's Advanced Data view and the JSON
/// report both read this table, so a new field is described in one place.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct FieldSpec {
    pub area: &'static str,
    pub field: &'static str,
    pub location: &'static str,
    pub kind: &'static str,
    pub range: &'static str,
    pub confidence: Confidence,
    pub editable: bool,
    pub basis: &'static str,
}

/// The field map, in the same order as the editor. `Not written here` marks
/// values that are recognized but stay read-only.
pub static SAVE_SCHEMA: &[FieldSpec] = &[
    FieldSpec { area: "Container", field: "Header magic and header checksum", location: "file 0x000..0x10F", kind: "u32 magic, u32 window, FNV-1a 32", range: "magic 0xCDEFBCDD", confidence: Confidence::Verified, editable: false, basis: "Written and re-checked by Slot::save; the game rejects a wrong header." },
    FieldSpec { area: "Container", field: "Frame length and payload checksum", location: "file 0x108, 0x10C", kind: "u32 length, FNV-1 32", range: "frame <= 64 MiB payload", confidence: Confidence::Verified, editable: false, basis: "FNV-1 32 is checked after unpacking; the game's native decoder must accept the frame." },
    FieldSpec { area: "Container", field: "Payload frame", location: "file 0x124..end", kind: "zstd frame", range: "level 3, verified read-back", confidence: Confidence::Verified, editable: false, basis: "Decoded with the game's native zstd call; raw blocks made the game return to the title screen." },
    FieldSpec { area: "Container", field: "Payload block table", location: "payload start", kind: "u32 pointer, (FNV-1 32 name, pointer) pairs", range: "20 known names, unknown names kept", confidence: Confidence::Verified, editable: false, basis: "Checked against real saves; every block must stay inside the payload and not overlap." },
    FieldSpec { area: "Header", field: "Story chapter (route and part read-only)", location: "Header +0x0C..+0x0E", kind: "u8 x3", range: "chapter 1-99; date must be real", confidence: Confidence::Verified, editable: true, basis: "Matches the game's chapter file names and slot card. Only the chapter is written; route and part are shown, not written.", },
    FieldSpec { area: "Header", field: "In-game date", location: "Header +0x16..+0x1A and GameSchedule +0x05..+0x09", kind: "u16 year, u8 month, u8 day (two copies)", range: "year 1000-3000, real calendar day", confidence: Confidence::Verified, editable: true, basis: "Both copies must agree; the editor writes both or neither." },
    FieldSpec { area: "Header", field: "Player name copies", location: "fixed [03 09 00 len] fields", kind: "fixed-length bytes, space padded", range: "1..len bytes, valid UTF-8", confidence: Confidence::Verified, editable: true, basis: "Every copy is found by its tag and changed together; the field never resizes." },
    FieldSpec { area: "Header", field: "Other header bytes", location: "Header block", kind: "mixed", range: "read-only", confidence: Confidence::PartiallyUnderstood, editable: false, basis: "Not mapped; preserved byte for byte." },
    FieldSpec { area: "GameSchedule", field: "Date copy", location: "GameSchedule +0x05..+0x09", kind: "u16 year, u8 month, u8 day", range: "same as Header", confidence: Confidence::Verified, editable: true, basis: "Written together with the Header copy." },
    FieldSpec { area: "GameSchedule", field: "Free-time clock", location: "GameSchedule +0x05..+0x0B", kind: "year, month, day, hour, minute, second", range: "read-only", confidence: Confidence::PartiallyUnderstood, editable: false, basis: "Displayed; the clock advances in six-hour steps and its write rules are not verified." },
    FieldSpec { area: "GameUserData", field: "Gold, Renown, Karma Shards", location: "GameUserData +0x0A, +0x0E, +0x13", kind: "u32 x3 behind the 0x17 record marker", range: "gold 0-9999999, renown 0-999999, karma 0-9999999", confidence: Confidence::Verified, editable: true, basis: "Gold cap matches the game's GameModeData::AddGold clamp; values read back from real saves." },
    FieldSpec { area: "GameUserData", field: "Named flag lists", location: "GameUserData flag maps", kind: "u32 hash + u8 value or 0xFF + i32", range: "byte 0-254, wide i32", confidence: Confidence::Verified, editable: true, basis: "Existing entries only, in place; adding or removing entries would move stored pointers." },
    FieldSpec { area: "GameUserData", field: "Flag name meanings", location: "flag hash names", kind: "FNV-1 32 of the game's flag name", range: "read-only", confidence: Confidence::PartiallyUnderstood, editable: false, basis: "No verified hash-to-meaning table; flags are listed by hash and map number." },
    FieldSpec { area: "GameUserData", field: "Support points", location: "dense 12-byte rows", kind: "u32 pair hash, u32 points, u32 extra", range: "0-3200, level 1-5", confidence: Confidence::Verified, editable: true, basis: "Pairs and hash come from Reliance.bin; only existing rows change, extra word untouched." },
    FieldSpec { area: "GameUserData", field: "Route lord byte", location: "GameUserData user record +0x03", kind: "u8", range: "read-only", confidence: Confidence::StronglySupported, editable: false, basis: "1 Cai, 2 Dietrich, 3 Theodora, 4 Leda, 9 Eshmel; agrees with real saves and the game's GameModeData::chapter_kind." },
    FieldSpec { area: "GameUserData", field: "Eshmel profile id", location: "player profile record", kind: "u32 portrait profile id", range: "read-only", confidence: Confidence::StronglySupported, editable: false, basis: "Three male and three female PRF ids read from real saves; not written." },
    FieldSpec { area: "GameUserData", field: "Other user data", location: "GameUserData +0x00..end", kind: "mixed records", range: "read-only", confidence: Confidence::Unknown, editable: false, basis: "Preserved byte for byte." },
    FieldSpec { area: "Units", field: "Person id and class id", location: "unit record", kind: "u32 FNV-1 64 low half of PID_/JID_", range: "loaded game-data ids", confidence: Confidence::Verified, editable: true, basis: "Class id and registered class ids are checked against loaded game data before a write." },
    FieldSpec { area: "Units", field: "Level and experience", location: "unit record level block", kind: "u8 level, u16 total experience", range: "level 1-99, exp 0-99", confidence: Confidence::Verified, editable: true, basis: "Total is (level - 1) * 100 + exp, so the record still passes the reader's layout check." },
    FieldSpec { area: "Units", field: "Max HP", location: "unit record level block", kind: "u32, u16 or u8 by record width", range: "5-999, or 5-255 for a one-byte field", confidence: Confidence::Verified, editable: true, basis: "The editorial field is the save's maximum HP, not current HP." },
    FieldSpec { area: "Units", field: "Stat gains (nine u16)", location: "unit record before the level block", kind: "u16 x9", range: "0-255 each", confidence: Confidence::Verified, editable: true, basis: "Gains stored in the save; the game adds class and personal bases on top. Labels follow the editor's existing order." },
    FieldSpec { area: "Units", field: "Weapon and movement masteries", location: "after max HP", kind: "count, then (u8 key, u16 cumulative exp)", range: "exp 0-9999, grade thresholds E..S+", confidence: Confidence::Verified, editable: true, basis: "Thirteen keys in fixed order; a grade picker writes the threshold value." },
    FieldSpec { area: "Units", field: "Registered class history", location: "after masteries", kind: "count, then 6-byte entries", range: "existing entries only", confidence: Confidence::Verified, editable: true, basis: "Fixed length: ids are swapped in place, entries are never added or removed." },
    FieldSpec { area: "Units", field: "Items and spells", location: "after class history", kind: "tag 0x41 (id) or 0x61 (id + 8 state bytes)", range: "ids from loaded game data", confidence: Confidence::Verified, editable: true, basis: "Id swap in place keeps the entry kind. Slots and lists are never resized." },
    FieldSpec { area: "Units", field: "0x61 item state (uses, flags, count/level)", location: "8 bytes after the item id", kind: "u16 row index, u8 uses, u8 flags, u32 bitfield", range: "read-only", confidence: Confidence::StronglySupported, editable: false, basis: "Matches the game's UnitItem (uses_, flags_ kFlagEquipped=0x01, Count/Level bitfield) in real saves; write behavior not validated in game." },
    FieldSpec { area: "Units", field: "Learned and equipped skills", location: "unit record skill lists", kind: "list of skill keys", range: "read-only", confidence: Confidence::PartiallyUnderstood, editable: false, basis: "The decompilation's unit.hpp describes the runtime lists; the save copy is not mapped." },
    FieldSpec { area: "Units", field: "Current HP and mount state", location: "unit record", kind: "mixed", range: "read-only", confidence: Confidence::Unknown, editable: false, basis: "Not safely separable from runtime-derived values." },
    FieldSpec { area: "Convoy", field: "Quantity per existing row", location: "Transporter convoy rows", kind: "u16", range: "1-9999", confidence: Confidence::Verified, editable: true, basis: "Fixed rows: quantities change in place, rows are never added or removed." },
    FieldSpec { area: "Convoy", field: "0x61 convoy row state", location: "8 bytes after the item id", kind: "same UnitItem state as carried items", range: "read-only", confidence: Confidence::StronglySupported, editable: false, basis: "Shown in the JSON report only." },
    FieldSpec { area: "Blocks", field: "Other named blocks", location: "HubData, Gmap*, SubquestData, SideStoryData, Calendar, RecommendData, Random, RidePool, LegionPool, UnitPool, GameRestartData, GameSound", kind: "object tree blocks", range: "read-only", confidence: Confidence::PartiallyUnderstood, editable: false, basis: "Offsets and sizes are listed; contents are preserved byte for byte." },
    FieldSpec { area: "Blocks", field: "Unnamed blocks", location: "block hash not in the known list", kind: "object tree block", range: "read-only", confidence: Confidence::Unknown, editable: false, basis: "Preserved byte for byte; shown by hash, offset and size only." },
];

/// One block as the report lists it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BlockReport {
    pub name: String,
    pub hash: String,
    pub start: usize,
    pub end: usize,
    pub size: usize,
    pub known: bool,
    pub editable: bool,
}

fn block_report(slot: &Slot, b: &Block) -> BlockReport {
    let (hash, known) = match b.name.strip_prefix('#') {
        Some(h) => (h.to_ascii_uppercase(), false),
        None => (format!("{:08X}", super::fnv1_32(b.name.as_bytes())), true),
    };
    BlockReport {
        name: b.name.clone(),
        hash,
        start: b.start,
        end: b.end,
        size: b.end.saturating_sub(b.start),
        known,
        editable: false,
    }
}

/// The blocks of a slot with their names, hashes and offsets. Unknown blocks
/// are included and marked; none of them is ever edited.
pub fn block_reports(slot: &Slot) -> Vec<BlockReport> {
    slot.blocks()
        .iter()
        .map(|b| block_report(slot, b))
        .collect()
}

/// The schema as JSON, for the report file.
pub fn schema_json() -> Value {
    serde_json::to_value(SAVE_SCHEMA).unwrap_or(Value::Null)
}

/// The tag byte of a carried item entry: 0x61 entries have 8 state bytes
/// after the id, 0x41 entries do not.
fn item_kind(slot: &Slot, id_at: usize) -> (u8, Option<String>) {
    let Some(tag) = id_at
        .checked_sub(1)
        .and_then(|at| slot.payload.get(at))
        .copied()
    else {
        return (0, None);
    };
    let state = (tag == 0x61)
        .then(|| {
            slot.payload
                .get(id_at + 4..id_at + 12)
                .map(|s| s.iter().map(|b| format!("{b:02x}")).collect::<String>())
        })
        .flatten();
    (tag, state)
}

/// One unit as the report lists it.
pub fn unit_json(slot: &Slot, ids: &Ids, u: &Unit) -> Value {
    let items: Vec<Value> = u
        .items
        .iter()
        .map(|(at, id)| {
            let (tag, state) = item_kind(slot, *at);
            json!({
                "id": format!("{id:08x}"),
                "name": ids.items.get(id).cloned().unwrap_or_else(|| format!("item {id:08x}")),
                "entry": format!("0x{tag:02x}"),
                "state_hex": state,
            })
        })
        .collect();
    let spells: Vec<Value> = u
        .spells
        .iter()
        .map(|(at, id)| {
            let (tag, state) = item_kind(slot, *at);
            json!({
                "id": format!("{id:08x}"),
                "name": ids.items.get(id).cloned().unwrap_or_else(|| format!("item {id:08x}")),
                "entry": format!("0x{tag:02x}"),
                "state_hex": state,
            })
        })
        .collect();
    let mut stats = serde_json::Map::new();
    for (k, v) in STAT_NAMES.iter().zip(u.stats.iter()) {
        stats.insert((*k).to_string(), json!(v));
    }
    let masteries: Vec<Value> = u
        .masteries
        .iter()
        .map(|(_, key, exp)| {
            json!({
                "key": MASTERY_NAMES.get(*key as usize).copied().unwrap_or("?"),
                "experience": exp,
                "grade": grade(*exp),
            })
        })
        .collect();
    let classes: Vec<Value> = u
        .classes
        .iter()
        .map(|(_, id)| {
            json!({
                "id": format!("{id:08x}"),
                "name": ids.classes.get(id).cloned().unwrap_or_else(|| format!("class {id:08x}")),
            })
        })
        .collect();
    json!({
        "record_offset": u.at,
        "name": u.name,
        "class_id": format!("{:08x}", u.class),
        "class": u.class_name,
        "level": u.level,
        "experience_into_level": u.exp,
        "max_hp": u.max_hp,
        "max_hp_width": u.hp_width,
        "stat_gains": stats,
        "masteries": masteries,
        "registered_classes": classes,
        "items": items,
        "spells": spells,
    })
}

/// The recognized contents of one slot as JSON. This is a report only: the
/// only file the game loads is the native slot written by `Slot::save`.
pub fn report_value(slot: &Slot, ids: &Ids) -> Value {
    let player = slot.player().map(|p| {
        json!({
            "gold": p.gold,
            "renown": p.renown,
            "karma_shards": p.karma,
        })
    });
    let story = slot.story().map(|s| {
        json!({
            "route": s.route,
            "route_file_name": super::story_route_name(s.route),
            "route_lord": slot.route_lord(),
            "part": s.part,
            "chapter": s.chapter,
            "chapter_file_name": s.file_name(),
            "year": s.year,
            "month": s.month,
            "day": s.day,
        })
    });
    let file_name = slot
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let native = slot
        .native_check()
        .err()
        .map(|e| json!({ "ok": false, "error": e }))
        .unwrap_or_else(|| json!({ "ok": true }));
    let convoy = slot.convoy().map(|c| {
        let rows: Vec<Value> = c
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                if s.item_at == 0 {
                    return None;
                }
                let id_at = c.at + s.item_at;
                let id = c.item_id(&slot.payload, i)?;
                let qty_at = c.at + s.qty_at;
                let qty = slot
                    .payload
                    .get(qty_at..qty_at + 2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .unwrap_or(0);
                let (tag, state) = item_kind(slot, id_at);
                Some(json!({
                    "row": i,
                    "quantity": qty,
                    "item_id": format!("{id:08x}"),
                    "item": ids.items.get(&id).cloned().unwrap_or_else(|| format!("item {id:08x}")),
                    "entry": format!("0x{tag:02x}"),
                    "state_hex": state,
                }))
            })
            .collect();
        json!({
            "offset": c.at,
            "slot_count": c.slots.len(),
            "filled_rows": rows.len(),
            "rows": rows,
        })
    });
    let flag_maps: Vec<Value> = slot
        .flag_maps()
        .iter()
        .enumerate()
        .map(|(m, map)| {
            let flags: Vec<Value> = map
                .flags
                .iter()
                .map(|f| {
                    json!({
                        "hash": format!("{:08x}", f.hash),
                        "wide": f.wide,
                        "value": f.value,
                    })
                })
                .collect();
            json!({ "map": m, "offset": map.start, "count": flags.len(), "flags": flags })
        })
        .collect();
    let supports = slot.support_points(ids).map(|t| {
        let rows: Vec<Value> = t
            .points
            .iter()
            .map(|p| {
                json!({
                    "pair_hash": format!("{:08x}", p.hash),
                    "a": p.a,
                    "b": p.b,
                    "points": p.points,
                    "level": support_level(p.points),
                })
            })
            .collect();
        json!({ "offset": t.at, "pairs": rows })
    });
    let units: Vec<Value> = slot
        .units(ids)
        .iter()
        .map(|u| unit_json(slot, ids, u))
        .collect();
    json!({
        "kind": "EmblemWeave save report",
        "game_save": false,
        "warning": "This file is a report, not a Fortune's Weave save. Only a native slot written by Save changes can be loaded by the game.",
        "file": file_name,
        "payload_bytes": slot.payload.len(),
        "integrity": {
            "checksum_problems": slot.verify(),
            "native_frame": native,
            "structure_problems": slot.structure_problems(),
            "has_original_backup": slot.has_original(),
        },
        "blocks": block_reports(slot),
        "story": story,
        "player": player,
        "name": slot.character_name(),
        "clock": slot.game_clock().map(|c| json!({
            "year": u16::from_le_bytes([c[0], c[1]]),
            "month": c[2], "day": c[3], "hour": c[4], "minute": c[5], "second": c[6],
        })),
        "units": units,
        "convoy": convoy,
        "flags": flag_maps,
        "supports": supports,
        "schema": schema_json(),
    })
}

pub fn report_json(slot: &Slot, ids: &Ids) -> Result<String, String> {
    serde_json::to_string_pretty(&report_value(slot, ids))
        .map_err(|e| format!("writing the report JSON: {e}"))
}

/// One difference between two slots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Difference {
    pub area: String,
    pub field: String,
    pub first: String,
    pub second: String,
}

fn diff(
    area: &str,
    field: impl Into<String>,
    first: impl Into<String>,
    second: impl Into<String>,
) -> Difference {
    Difference {
        area: area.to_string(),
        field: field.into(),
        first: first.into(),
        second: second.into(),
    }
}

/// Differences between two unit lists. Units are paired by person name and
/// order of appearance, so reordered records still compare field by field.
pub fn diff_units(a: &[Unit], b: &[Unit]) -> Vec<Difference> {
    let mut out = Vec::new();
    let key = |u: &Unit, seen: &mut Vec<(String, usize)>| -> (String, usize) {
        let n = seen.iter().filter(|(name, _)| name == &u.name).count();
        seen.push((u.name.clone(), n));
        (u.name.clone(), n)
    };
    let mut seen_a = Vec::new();
    let keys_a: Vec<(String, usize)> = a.iter().map(|u| key(u, &mut seen_a)).collect();
    let mut seen_b = Vec::new();
    let keys_b: Vec<(String, usize)> = b.iter().map(|u| key(u, &mut seen_b)).collect();
    for (i, ua) in a.iter().enumerate() {
        let k = &keys_a[i];
        let Some(j) = keys_b.iter().position(|x| x == k) else {
            out.push(diff(
                "Units",
                format!("{} (only in the first save)", ua.name),
                format!("Lv {} {} HP {}", ua.level, ua.class_name, ua.max_hp),
                "absent",
            ));
            continue;
        };
        let ub = &b[j];
        let label = |what: &str| format!("{}: {what}", ua.name);
        if ua.class != ub.class {
            out.push(diff(
                "Units",
                label("class"),
                &ua.class_name,
                &ub.class_name,
            ));
        }
        if ua.level != ub.level {
            out.push(diff(
                "Units",
                label("level"),
                ua.level.to_string(),
                ub.level.to_string(),
            ));
        }
        if ua.exp != ub.exp {
            out.push(diff(
                "Units",
                label("experience"),
                ua.exp.to_string(),
                ub.exp.to_string(),
            ));
        }
        if ua.max_hp != ub.max_hp {
            out.push(diff(
                "Units",
                label("max HP"),
                ua.max_hp.to_string(),
                ub.max_hp.to_string(),
            ));
        }
        for (k, (x, y)) in ua.stats.iter().zip(ub.stats.iter()).enumerate() {
            if x != y {
                out.push(diff(
                    "Units",
                    label(&format!(
                        "stat {}",
                        STAT_NAMES.get(k).copied().unwrap_or("?")
                    )),
                    x.to_string(),
                    y.to_string(),
                ));
            }
        }
        let mut ma: Vec<(u8, u16)> = ua.masteries.iter().map(|(_, k, v)| (*k, *v)).collect();
        let mut mb: Vec<(u8, u16)> = ub.masteries.iter().map(|(_, k, v)| (*k, *v)).collect();
        ma.sort_unstable();
        mb.sort_unstable();
        if ma != mb {
            let fmt = |m: &[(u8, u16)]| {
                m.iter()
                    .map(|(k, v)| {
                        format!(
                            "{} {} ({})",
                            MASTERY_NAMES.get(*k as usize).copied().unwrap_or("?"),
                            v,
                            grade(*v)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out.push(diff("Units", label("masteries"), fmt(&ma), fmt(&mb)));
        }
        let ca: Vec<u32> = ua.classes.iter().map(|(_, id)| *id).collect();
        let cb: Vec<u32> = ub.classes.iter().map(|(_, id)| *id).collect();
        if ca != cb {
            let fmt = |c: &[u32]| {
                c.iter()
                    .map(|id| format!("{id:08x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out.push(diff(
                "Units",
                label("registered classes"),
                fmt(&ca),
                fmt(&cb),
            ));
        }
        let ia: Vec<u32> = ua.items.iter().map(|(_, id)| *id).collect();
        let ib: Vec<u32> = ub.items.iter().map(|(_, id)| *id).collect();
        if ia != ib {
            let fmt = |c: &[u32]| {
                c.iter()
                    .map(|id| format!("{id:08x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out.push(diff("Units", label("items"), fmt(&ia), fmt(&ib)));
        }
        let sa: Vec<u32> = ua.spells.iter().map(|(_, id)| *id).collect();
        let sb: Vec<u32> = ub.spells.iter().map(|(_, id)| *id).collect();
        if sa != sb {
            let fmt = |c: &[u32]| {
                c.iter()
                    .map(|id| format!("{id:08x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out.push(diff("Units", label("spells"), fmt(&sa), fmt(&sb)));
        }
    }
    for (j, ub) in b.iter().enumerate() {
        if !keys_a.contains(&keys_b[j]) {
            out.push(diff(
                "Units",
                format!("{} (only in the second save)", ub.name),
                "absent",
                format!("Lv {} {} HP {}", ub.level, ub.class_name, ub.max_hp),
            ));
        }
    }
    out
}

/// Differences between two convoy rows, paired by row number.
pub fn diff_convoy(a: &[(u32, u16)], b: &[(u32, u16)], ids: &Ids) -> Vec<Difference> {
    let mut out = Vec::new();
    let name = |id: u32| {
        ids.items
            .get(&id)
            .cloned()
            .unwrap_or_else(|| format!("item {id:08x}"))
    };
    for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
        if x.0 != y.0 {
            out.push(diff(
                "Convoy",
                format!("row {} item", i + 1),
                name(x.0),
                name(y.0),
            ));
        }
        if x.1 != y.1 {
            out.push(diff(
                "Convoy",
                format!("row {} quantity ({})", i + 1, name(x.0)),
                x.1.to_string(),
                y.1.to_string(),
            ));
        }
    }
    if a.len() > b.len() {
        out.push(diff(
            "Convoy",
            "filled rows",
            format!("{} rows", a.len()),
            format!("{} rows", b.len()),
        ));
    } else if b.len() > a.len() {
        out.push(diff(
            "Convoy",
            "filled rows",
            format!("{} rows", a.len()),
            format!("{} rows", b.len()),
        ));
    }
    out
}

/// Differences between two flat flag lists keyed by (map, hash, wide).
pub fn diff_flags(a: &[Flag], b: &[Flag]) -> Vec<Difference> {
    let mut out = Vec::new();
    for fa in a {
        let key = |f: &Flag| (f.map, f.hash, f.wide);
        match b.iter().find(|fb| key(fb) == key(fa)) {
            Some(fb) if fb.value != fa.value => out.push(diff(
                "Flags",
                format!("flag #{:08x} (list {})", fa.hash, fa.map + 1),
                fa.value.to_string(),
                fb.value.to_string(),
            )),
            None => out.push(diff(
                "Flags",
                format!("flag #{:08x} (list {})", fa.hash, fa.map + 1),
                fa.value.to_string(),
                "absent",
            )),
            _ => {}
        }
    }
    for fb in b {
        let key = (fb.map, fb.hash, fb.wide);
        if !a.iter().any(|fa| (fa.map, fa.hash, fa.wide) == key) {
            out.push(diff(
                "Flags",
                format!("flag #{:08x} (list {})", fb.hash, fb.map + 1),
                "absent",
                fb.value.to_string(),
            ));
        }
    }
    out
}

/// Differences between two support tables, paired by row (and pair hash).
pub fn diff_supports(a: &[super::SupportPoint], b: &[super::SupportPoint]) -> Vec<Difference> {
    let mut out = Vec::new();
    for pa in a {
        match b.iter().find(|pb| pb.hash == pa.hash) {
            Some(pb) if pb.points != pa.points => out.push(diff(
                "Supports",
                format!("{} ↔ {}", pa.a, pa.b),
                format!("{} (Lv {})", pa.points, support_level(pa.points)),
                format!("{} (Lv {})", pb.points, support_level(pb.points)),
            )),
            None => out.push(diff(
                "Supports",
                format!("{} ↔ {}", pa.a, pa.b),
                format!("{} points", pa.points),
                "pair absent",
            )),
            _ => {}
        }
    }
    for pb in b {
        if !a.iter().any(|pa| pa.hash == pb.hash) {
            out.push(diff(
                "Supports",
                format!("{} ↔ {}", pb.a, pb.b),
                "pair absent",
                format!("{} points", pb.points),
            ));
        }
    }
    out
}

fn diff_story(a: Option<Story>, b: Option<Story>) -> Vec<Difference> {
    let mut out = Vec::new();
    match (a, b) {
        (Some(x), Some(y)) => {
            if x.route != y.route {
                out.push(diff(
                    "Story",
                    "route",
                    x.route.to_string(),
                    y.route.to_string(),
                ));
            }
            if x.part != y.part {
                out.push(diff(
                    "Story",
                    "part",
                    x.part.to_string(),
                    y.part.to_string(),
                ));
            }
            if x.chapter != y.chapter {
                out.push(diff(
                    "Story",
                    "chapter",
                    x.chapter.to_string(),
                    y.chapter.to_string(),
                ));
            }
            if (x.year, x.month, x.day) != (y.year, y.month, y.day) {
                out.push(diff("Story", "in-game date", x.date(), y.date()));
            }
        }
        (x, y) if x != y => out.push(diff(
            "Story",
            "story record",
            if x.is_some() { "readable" } else { "absent" },
            if y.is_some() { "readable" } else { "absent" },
        )),
        _ => {}
    }
    out
}

/// The differences between two slots in every recognized field.
pub fn compare(a: &Slot, b: &Slot, ids: &Ids) -> Vec<Difference> {
    let mut out = Vec::new();
    match (a.player(), b.player()) {
        (Some(x), Some(y)) => {
            if x.gold != y.gold {
                out.push(diff(
                    "Player",
                    "gold",
                    x.gold.to_string(),
                    y.gold.to_string(),
                ));
            }
            if x.renown != y.renown {
                out.push(diff(
                    "Player",
                    "renown",
                    x.renown.to_string(),
                    y.renown.to_string(),
                ));
            }
            if x.karma != y.karma {
                out.push(diff(
                    "Player",
                    "Karma Shards",
                    x.karma.to_string(),
                    y.karma.to_string(),
                ));
            }
        }
        (x, y) if x.is_some() != y.is_some() => out.push(diff(
            "Player",
            "player record",
            if x.is_some() { "readable" } else { "absent" },
            if y.is_some() { "readable" } else { "absent" },
        )),
        _ => {}
    }
    out.extend(diff_story(a.story(), b.story()));
    let na = a.character_name();
    let nb = b.character_name();
    if na != nb {
        out.push(diff(
            "Header",
            "main character name",
            na.as_deref().unwrap_or("absent"),
            nb.as_deref().unwrap_or("absent"),
        ));
    }
    out.extend(diff_units(&a.units(ids), &b.units(ids)));
    let convoy_rows = |s: &Slot| -> Vec<(u32, u16)> {
        let Some(c) = s.convoy() else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        for (i, slot) in c.slots.iter().enumerate() {
            if slot.item_at == 0 {
                continue;
            }
            let Some(id) = c.item_id(&s.payload, i) else {
                continue;
            };
            let qty_at = c.at + slot.qty_at;
            let qty = s
                .payload
                .get(qty_at..qty_at + 2)
                .map(|x| u16::from_le_bytes([x[0], x[1]]))
                .unwrap_or(0);
            rows.push((id, qty));
        }
        rows
    };
    if a.convoy().is_some() && b.convoy().is_some() {
        out.extend(diff_convoy(&convoy_rows(a), &convoy_rows(b), ids));
    }
    let flags =
        |s: &Slot| -> Vec<Flag> { s.flag_maps().into_iter().flat_map(|m| m.flags).collect() };
    out.extend(diff_flags(&flags(a), &flags(b)));
    match (a.support_points(ids), b.support_points(ids)) {
        (Some(x), Some(y)) => out.extend(diff_supports(&x.points, &y.points)),
        _ => {}
    }
    out
}

/// A readable plain-text comparison, one line per difference.
pub fn compare_text(a_name: &str, b_name: &str, diffs: &[Difference]) -> String {
    let mut out = format!("Comparison of {a_name} (first) and {b_name} (second)\n");
    if diffs.is_empty() {
        out.push_str("No differences in recognized fields.\n");
        return out;
    }
    out.push_str(&format!(
        "{} differences in recognized fields:\n",
        diffs.len()
    ));
    for d in diffs {
        out.push_str(&format!(
            "[{}] {}: {} -> {}\n",
            d.area, d.field, d.first, d.second
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::savefile::{FlagMap, Player, SupportPoint, SupportTable};

    fn unit(name: &str, level: u8, class: u32, class_name: &str) -> Unit {
        Unit {
            at: 0,
            name: name.to_string(),
            class,
            class_name: class_name.to_string(),
            stats_at: 0,
            stats: [1, 2, 3, 4, 5, 6, 7, 8, 9],
            level_at: 0,
            level,
            exp: 0,
            max_hp: 20,
            hp_width: 2,
            masteries: vec![(0, 0, 100)],
            classes: vec![(0, class)],
            items: vec![(0, 0x1111)],
            spells: Vec::new(),
        }
    }

    #[test]
    fn schema_marks_editable_fields_only_as_verified_and_names_the_core_fields() {
        assert!(SAVE_SCHEMA
            .iter()
            .all(|f| !f.editable || f.confidence == Confidence::Verified));
        for field in [
            "Gold, Renown, Karma Shards",
            "Support points",
            "Named flag lists",
            "Registered class history",
        ] {
            assert!(
                SAVE_SCHEMA.iter().any(|f| f.field == field && f.editable),
                "missing {field}"
            );
        }
        // Unknown data is listed read-only, never editable.
        for f in SAVE_SCHEMA {
            if matches!(
                f.confidence,
                Confidence::Unknown | Confidence::PartiallyUnderstood
            ) {
                assert!(!f.editable, "{} must not be editable", f.field);
            }
        }
    }

    #[test]
    fn unit_differences_report_each_changed_field_and_unmatched_units() {
        let a = vec![
            unit("Theodora", 6, 1, "Fighter"),
            unit("Tobias", 5, 1, "Fighter"),
        ];
        let mut b = a.clone();
        b[0].level = 7;
        b[0].stats[2] = 9;
        b[0].class_name = "Archer".into();
        b[0].class = 2;
        b.remove(1);
        let d = diff_units(&a, &b);
        assert!(d.iter().any(|x| x.area == "Units"
            && x.field == "Theodora: level"
            && x.first == "6"
            && x.second == "7"));
        assert!(d
            .iter()
            .any(|x| x.field == "Theodora: class" && x.first == "Fighter" && x.second == "Archer"));
        assert!(d
            .iter()
            .any(|x| x.field == "Theodora: stat Mag" && x.first == "3" && x.second == "9"));
        assert!(d
            .iter()
            .any(|x| x.field == "Tobias (only in the first save)"));
        let same = diff_units(&a, &a);
        assert!(same.is_empty(), "a save must not differ from itself");
    }

    #[test]
    fn convoy_flag_and_support_differences_use_readable_names() {
        let mut ids = Ids::default();
        ids.items.insert(0x10, "Vulnerary".into());
        let convoy = diff_convoy(&[(0x10, 3), (0x11, 1)], &[(0x10, 5), (0x11, 1)], &ids);
        assert_eq!(convoy.len(), 1);
        assert!(convoy[0].field.contains("Vulnerary") && convoy[0].second == "5");
        let flag = |v: i32| Flag {
            map: 0,
            hash: 0xAB,
            value_at: 0,
            wide: false,
            value: v,
        };
        let flags = diff_flags(&[flag(1)], &[flag(2)]);
        assert_eq!(flags.len(), 1);
        assert!(flags[0].field.contains("000000ab") && flags[0].second == "2");
        let row = |points: u32| SupportPoint {
            at: 0,
            hash: 42,
            points,
            extra: 0,
            a: "Eshmel".into(),
            b: "Cai".into(),
        };
        let sup = diff_supports(&[row(400)], &[row(1400)]);
        assert_eq!(sup.len(), 1);
        assert!(sup[0].first.contains("Lv 2") && sup[0].second.contains("Lv 3"));
        assert!(diff_supports(&[row(400)], &[row(400)]).is_empty());
    }

    /// Two tiny slots with a player record, a story header and one flag, so the
    /// report and comparison can run end to end without a real save.
    fn tiny_slot(gold: u32, chapter: u8, flag: i32) -> Slot {
        let mut p = vec![0u8; 0x300];
        let table = 0x20usize;
        p[..4].copy_from_slice(&((table + 32) as u32).to_le_bytes());
        // Header block at 0x60, 0x80 bytes long.
        let header = 0x60usize;
        let header_end = header + 0x80;
        p[0x20..0x24].copy_from_slice(&super::super::fnv1_32(b"Header").to_le_bytes());
        p[0x24..0x28].copy_from_slice(&((header + 32) as u32).to_le_bytes());
        p[header..header + 4].copy_from_slice(&((header_end + 32) as u32).to_le_bytes());
        p[header + 8..header + 12].copy_from_slice(&[0x0F, 0x02, 0x00, 0x00]);
        p[header + 0x0C..header + 0x0F].copy_from_slice(&[3, 1, chapter]);
        p[header + 0x16..header + 0x18].copy_from_slice(&1449u16.to_le_bytes());
        p[header + 0x18] = 3;
        p[header + 0x19] = 1;
        // GameUserData block at 0x100..0x2C0 with player record and one flag list.
        let gud = 0x100usize;
        let gud_end = 0x2C0usize;
        p[0x28..0x2C].copy_from_slice(&super::super::fnv1_32(b"GameUserData").to_le_bytes());
        p[0x2C..0x30].copy_from_slice(&((gud + 32) as u32).to_le_bytes());
        p[gud..gud + 4].copy_from_slice(&((gud_end + 32) as u32).to_le_bytes());
        let at = gud + 4;
        p[at] = 23;
        p[at + 3] = 3; // Theodora route
        p[at + 6..at + 10].copy_from_slice(&gold.to_le_bytes());
        p[at + 10..at + 14].copy_from_slice(&777u32.to_le_bytes());
        p[at + 15..at + 19].copy_from_slice(&55u32.to_le_bytes());
        // One flag list at 0x180 with one compact flag.
        let list = 0x180usize;
        let next = list + 7 + 5;
        p[list..list + 4].copy_from_slice(&((next as u32 + 32) & 0x00FF_FFFF).to_le_bytes());
        p[list + 4] = 0;
        p[list + 5..list + 7].copy_from_slice(&1u16.to_le_bytes());
        p[list + 7..list + 11].copy_from_slice(&0xABu32.to_le_bytes());
        p[list + 11] = flag as u8;
        Slot {
            path: std::path::PathBuf::from("Tiny"),
            raw: Vec::new(),
            zstd_at: 0,
            payload: p,
        }
    }

    #[test]
    fn compare_finds_player_story_and_flag_differences_between_two_slots() {
        let ids = Ids::default();
        let a = tiny_slot(100, 4, 1);
        let b = tiny_slot(200, 5, 2);
        let diffs = compare(&a, &b, &ids);
        assert!(diffs.iter().any(|d| d.area == "Player"
            && d.field == "gold"
            && d.first == "100"
            && d.second == "200"));
        assert!(diffs.iter().any(|d| d.area == "Story"
            && d.field == "chapter"
            && d.first == "4"
            && d.second == "5"));
        assert!(diffs.iter().any(|d| d.area == "Flags" && d.second == "2"));
        assert!(compare(&a, &a, &ids).is_empty());
        let text = compare_text("A", "B", &diffs);
        assert!(text.contains("difference") && text.contains("gold: 100 -> 200"));
        assert!(compare_text("A", "A", &[]).contains("No differences"));
    }

    #[test]
    fn the_report_is_json_marked_as_not_a_game_save_and_lists_blocks_schema_and_values() {
        let ids = Ids::default();
        let slot = tiny_slot(12345, 4, 9);
        let value = report_value(&slot, &ids);
        assert_eq!(value["kind"], "EmblemWeave save report");
        assert_eq!(value["game_save"], false);
        assert_eq!(value["player"]["gold"], 12345);
        assert_eq!(value["player"]["renown"], 777);
        assert_eq!(value["story"]["chapter"], 4);
        assert_eq!(value["story"]["route_lord"], "theodora");
        let blocks = value["blocks"].as_array().unwrap();
        assert!(blocks
            .iter()
            .any(|b| b["name"] == "Header" && b["known"] == true));
        let schema = value["schema"].as_array().unwrap();
        assert!(schema.len() > 20);
        assert!(schema
            .iter()
            .any(|f| f["field"] == "Support points" && f["editable"] == true));
        let text = report_json(&slot, &ids).unwrap();
        let parsed: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed["flags"][0]["flags"][0]["value"], 9);
    }

    #[test]
    fn unknown_block_names_are_labeled_by_hash_and_not_editable() {
        let mut slot = tiny_slot(0, 4, 0);
        // Add a third table entry naming block 0x33BD31C2 at 0x240..0x250.
        let p = &mut slot.payload;
        p[0x30..0x34].copy_from_slice(&0x33BD_31C2u32.to_le_bytes());
        p[0x34..0x38].copy_from_slice(&((0x240usize + 32) as u32).to_le_bytes());
        p[0x240..0x244].copy_from_slice(&((0x250usize + 32) as u32).to_le_bytes());
        let before = slot.payload.clone();
        let blocks = block_reports(&slot);
        let unknown = blocks
            .iter()
            .find(|b| b.hash == "33BD31C2")
            .expect("unknown block listed");
        assert!(!unknown.known && !unknown.editable);
        assert_eq!(unknown.name, "#33BD31C2");
        // Reading the block list never touches the payload, so the unknown
        // block's bytes are preserved.
        let _ = report_value(&slot, &Ids::default());
        assert_eq!(slot.payload, before, "a report must not modify the save");
        let _ = (
            Player {
                gold: 0,
                renown: 0,
                karma: 0,
            },
            FlagMap {
                start: 0,
                flags: Vec::new(),
            },
            SupportTable {
                at: 0,
                points: Vec::new(),
            },
        );
    }
}
