//! `cheats/units.txt`: the per-run unit list shared by the launcher and engine.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::Path;

use crate::file;
use crate::unit_config;

/// One unit as the shared file holds it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unit {
    pub addr: u64,
    pub hp: u32,
    pub max_hp: u32,
    pub level: u16,
    pub exp: u32,
    pub infinite_hp: bool,
    pub quick_level: bool,
    /// The game's person id, when the launcher knows it. The engine still checks the identity live, and a file
    /// written by an older build has 0 here.
    pub pid: u32,
}

/// The file's name inside the cheats folder.
pub const NAME: &str = "units.txt";

/// The file's text: a comment, the game's pid, then one unit per line.
pub fn encode(pid: u32, units: &[Unit]) -> String {
    let mut out = String::from(
        "# EmblemWeave unit cheats. The launcher and the engine both read and write this file.\n",
    );
    out.push_str(&format!("pid {pid}\n"));
    for u in units {
        out.push_str(&format!(
            "0x{:x} {} {} {} {} {} {} {}\n",
            u.addr,
            u.hp,
            u.max_hp,
            u.level,
            u.exp,
            u8::from(u.infinite_hp),
            u8::from(u.quick_level),
            u.pid
        ));
    }
    out
}

/// The units the text holds, when it was written for `pid`. A line that does not parse is skipped, so a half-written or
/// hand-edited file costs one row, not the list. A file with no pid line is not trusted: its addresses could be any run.
pub fn parse(text: &str, pid: u32) -> Vec<Unit> {
    let mut units = Vec::new();
    let mut seen_pid: Option<u32> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut f = line.split_whitespace();
        let Some(head) = f.next() else { continue };
        if head == "pid" {
            seen_pid = f.next().and_then(|v| v.parse().ok());
            continue;
        }
        let Some(addr) = head
            .strip_prefix("0x")
            .and_then(|h| u64::from_str_radix(h, 16).ok())
        else {
            continue;
        };
        let n = |i: usize| f.clone().nth(i).and_then(|v| v.parse::<u64>().ok());
        let (Some(hp), Some(max_hp), Some(level), Some(exp), Some(inf), Some(quick)) =
            (n(0), n(1), n(2), n(3), n(4), n(5))
        else {
            continue;
        };
        if !(1..=99).contains(&level) || hp > 999 || max_hp > 999 {
            continue;
        }
        let pid = n(6).unwrap_or(0).min(u64::from(u32::MAX)) as u32;
        units.push(Unit {
            addr,
            hp: hp as u32,
            max_hp: max_hp as u32,
            level: level as u16,
            exp: exp as u32,
            infinite_hp: inf != 0,
            quick_level: quick != 0,
            pid,
        });
    }
    if seen_pid != Some(pid) {
        return Vec::new();
    }
    units
}

/// Reads the newest text under the sidecar lock.
pub fn read_text(path: &Path) -> io::Result<String> {
    file::read_string(path)
}

/// Reads the file under its sidecar lock. A missing file or another run's file is an empty list.
pub fn load(path: &Path, pid: u32) -> Vec<Unit> {
    file::read(path)
        .ok()
        .flatten()
        .map(|text| parse(&text, pid))
        .unwrap_or_default()
}

fn merge_existing(latest: Unit, base: Unit, local: Unit) -> Unit {
    let mut out = latest;
    if local.hp != base.hp {
        out.hp = local.hp;
    }
    if local.max_hp != base.max_hp {
        out.max_hp = local.max_hp;
    }
    if local.level != base.level {
        out.level = local.level;
    }
    if local.exp != base.exp {
        out.exp = local.exp;
    }
    if local.pid != base.pid {
        out.pid = local.pid;
    }
    if local.infinite_hp != base.infinite_hp {
        out.infinite_hp = local.infinite_hp;
    }
    if local.quick_level != base.quick_level {
        out.quick_level = local.quick_level;
    }
    out
}

fn merge_units(
    baseline: &[Unit],
    local: &[Unit],
    latest: &[Unit],
    config: &BTreeMap<u32, [bool; 2]>,
) -> Vec<Unit> {
    let mut merged = latest.to_vec();
    let mut index: HashMap<u64, usize> = merged
        .iter()
        .enumerate()
        .map(|(i, u)| (u.addr, i))
        .collect();
    let base_by_addr: HashMap<u64, Unit> = baseline.iter().map(|u| (u.addr, *u)).collect();
    for &l in local {
        if let Some(&i) = index.get(&l.addr) {
            merged[i] = match base_by_addr.get(&l.addr) {
                Some(&b) => merge_existing(merged[i], b, l),
                None => l,
            };
        } else if base_by_addr.get(&l.addr).is_none_or(|b| *b != l) {
            index.insert(l.addr, merged.len());
            merged.push(l);
        }
    }
    let local_addrs: HashSet<u64> = local.iter().map(|u| u.addr).collect();
    let mut omitted: HashSet<u64> = HashSet::new();
    for (addr, base) in &base_by_addr {
        if local_addrs.contains(addr) {
            continue;
        }
        if let Some(&i) = index.get(addr) {
            if base.infinite_hp {
                merged[i].infinite_hp = false;
            }
            if base.quick_level {
                merged[i].quick_level = false;
            }
            omitted.insert(*addr);
        }
    }
    // Saved switches by person id are the persistent truth for named rows; unnamed rows keep the merged switches.
    for u in &mut merged {
        if u.pid != 0 {
            let on = config.get(&u.pid).copied().unwrap_or([false, false]);
            u.infinite_hp = on[0];
            u.quick_level = on[1];
        }
    }
    // A row this side omitted because both switches are off is dropped, unless the other side or saved config kept it on.
    if !omitted.is_empty() {
        merged.retain(|u| !(omitted.contains(&u.addr) && !u.infinite_hp && !u.quick_level));
    }
    merged
}

/// Writes the file under its lock, replacing it in one step so a reader never sees half of it. Rows only the other
/// side knows are kept, local field and switch changes are merged over the newest file, and saved switches by person
/// id are reconciled from `unit-config.txt` so a concurrent toggle cannot be reverted.
pub fn save_merged(
    path: &Path,
    pid: u32,
    baseline: &[Unit],
    units: &[Unit],
) -> io::Result<Vec<Unit>> {
    let config_path = path.with_file_name(unit_config::NAME);
    file::update(path, |existing| {
        let latest = existing.map(|text| parse(text, pid)).unwrap_or_default();
        let config = unit_config::read_map(&config_path).map_err(io::Error::other)?;
        let merged = merge_units(baseline, units, &latest, &config);
        Ok((Some(encode(pid, &merged)), merged))
    })
}

/// Writes the file under its lock. The newest file is read and merged so two writers cannot drop each other's rows.
pub fn save(path: &Path, pid: u32, units: &[Unit]) -> std::io::Result<()> {
    save_merged(path, pid, &[], units).map(|_| ())
}
