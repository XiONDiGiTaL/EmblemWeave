//! `cheats/units-meta.txt`: names and maximum HP written by the launcher from the save.

use std::collections::HashMap;
use std::path::Path;

use crate::file;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub max_hp: u16,
}

pub const NAME: &str = "units-meta.txt";

/// One line per person: the id in hex, the maximum HP (0 when the game data does not state one), then the display name
/// (which may hold spaces). Copies of a person collapse to one line with the highest maximum, so a duplicate record cannot
/// change the name a player sees.
pub fn encode(units: &[(u32, u16, String)]) -> String {
    let mut by_pid: HashMap<u32, (u16, String)> = HashMap::new();
    for (pid, max, name) in units {
        if *pid == 0 || *max > 999 || name.trim().is_empty() {
            continue;
        }
        let e = by_pid
            .entry(*pid)
            .or_insert((*max, name.trim().to_string()));
        if *max > e.0 {
            e.0 = *max;
        }
    }
    let mut rows: Vec<_> = by_pid.into_iter().collect();
    rows.sort_by_key(|(pid, _)| *pid);
    let mut out = String::from(
        "# EmblemWeave unit names and maximum HP, written from the save and the game data.\n# person-id max-hp name\n",
    );
    for (pid, (max, name)) in rows {
        out.push_str(&format!("0x{pid:08x} {max} {name}\n"));
    }
    out
}

/// Reads the table. A malformed line costs one entry, never the file; an unknown id is absent, not guessed.
pub fn parse(text: &str) -> HashMap<u32, Entry> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(3, char::is_whitespace);
        let Some(id_text) = parts.next() else {
            continue;
        };
        let Some(max_text) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else { continue };
        let id_text = id_text.trim_start_matches("0x");
        let Ok(pid) = u32::from_str_radix(id_text, 16) else {
            continue;
        };
        let Ok(max_hp) = max_text.parse::<u16>() else {
            continue;
        };
        let name = name.trim();
        if pid == 0 || max_hp > 999 || name.is_empty() {
            continue;
        }
        out.insert(
            pid,
            Entry {
                name: name.to_string(),
                max_hp,
            },
        );
    }
    out
}

pub fn load(path: &Path) -> HashMap<u32, Entry> {
    file::read(path)
        .ok()
        .flatten()
        .map(|text| parse(&text))
        .unwrap_or_default()
}

/// Writes the table under its sidecar lock and returns how many people it holds.
pub fn write_to(path: &Path, units: &[(u32, u16, String)]) -> Result<usize, String> {
    let text = encode(units);
    file::write(path, &text).map_err(|e| format!("replacing {}: {e}", path.display()))?;
    Ok(parse(&text).len())
}
