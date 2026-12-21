//! `cheats/suspend.txt`: the process-scoped suspension shared by both cheat interfaces.

use std::path::Path;

use crate::file;

pub const NAME: &str = "suspend.txt";

pub fn encode(pid: u32, suspended: bool) -> String {
    format!("pid {pid}\nsuspended {}\n", u8::from(suspended))
}

/// `None` when the file belongs to another run or has no suspension line.
pub fn parse(text: &str, pid: u32) -> Option<bool> {
    let mut seen = None;
    let mut suspended = None;
    for line in text.lines() {
        let mut f = line.split_whitespace();
        match (f.next(), f.next()) {
            (Some("pid"), Some(v)) => seen = v.parse::<u32>().ok(),
            (Some("suspended"), Some(v)) => suspended = Some(v != "0"),
            _ => {}
        }
    }
    (seen == Some(pid)).then_some(suspended?).or(None)
}

pub fn load(path: &Path, pid: u32) -> bool {
    file::read(path)
        .ok()
        .flatten()
        .and_then(|text| parse(&text, pid))
        .unwrap_or(false)
}

pub fn save(path: &Path, pid: u32, suspended: bool) -> Result<(), String> {
    file::write(path, &encode(pid, suspended)).map_err(|e| e.to_string())
}
