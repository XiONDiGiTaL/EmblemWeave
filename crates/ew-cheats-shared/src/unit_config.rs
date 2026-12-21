//! `cheats/unit-config.txt`: persistent switches keyed by the game's person id.

use std::collections::BTreeMap;
use std::path::Path;

use crate::file;

pub const NAME: &str = "unit-config.txt";

pub fn encode(map: &BTreeMap<u32, [bool; 2]>) -> String {
    let mut out = String::from(
        "# EmblemWeave saved unit switches, keyed by the game's person id.\n# person-id infinite-hp quick-exp\n",
    );
    for (pid, on) in map {
        if *pid == 0 || (!on[0] && !on[1]) {
            continue;
        }
        out.push_str(&format!(
            "0x{pid:08x} {} {}\n",
            u8::from(on[0]),
            u8::from(on[1])
        ));
    }
    out
}

pub fn parse(text: &str) -> BTreeMap<u32, [bool; 2]> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut f = line.split_whitespace();
        let (Some(id), Some(inf), Some(quick)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let Ok(pid) = u32::from_str_radix(id.trim_start_matches("0x"), 16) else {
            continue;
        };
        let (Ok(inf), Ok(quick)) = (inf.parse::<u8>(), quick.parse::<u8>()) else {
            continue;
        };
        if pid == 0 {
            continue;
        }
        let on = [inf != 0, quick != 0];
        if on[0] || on[1] {
            out.insert(pid, on);
        }
    }
    out
}

pub fn load(path: &Path) -> BTreeMap<u32, [bool; 2]> {
    read_map(path).unwrap_or_default()
}

pub(crate) fn read_map(path: &Path) -> Result<BTreeMap<u32, [bool; 2]>, String> {
    file::read(path)
        .map(|existing| existing.as_deref().map(parse).unwrap_or_default())
        .map_err(|e| e.to_string())
}

pub fn save(path: &Path, map: &BTreeMap<u32, [bool; 2]>) -> Result<(), String> {
    file::write(path, &encode(map)).map_err(|e| e.to_string())
}

/// Merges one switch into the newest file under its lock. Other people's entries are kept unchanged, so a concurrent
/// save on the other side cannot be overwritten. A person with both switches off is removed from the file, so a
/// completed off action is not restored on the next launch.
pub fn set_switch(
    path: &Path,
    pid: u32,
    which: usize,
    on: bool,
) -> Result<BTreeMap<u32, [bool; 2]>, String> {
    file::update(path, |existing| {
        let mut map = existing.map(parse).unwrap_or_default();
        if pid == 0 {
            return Ok((None, map));
        }
        let entry = map.entry(pid).or_insert([false, false]);
        if which < 2 {
            entry[which] = on;
        }
        if !entry[0] && !entry[1] {
            map.remove(&pid);
        }
        let text = encode(&map);
        Ok((Some(text), map))
    })
    .map_err(|e| e.to_string())
}
