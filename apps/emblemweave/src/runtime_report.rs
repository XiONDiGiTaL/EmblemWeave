//! The engine's mods report: `fefw.mods.json` beside the runtime's `fefw.log`
//! in the run folder, written when the code mod libraries are loaded and again once
//! their `nxmod_init` has run. The Mods page shows it, so a mod that installs
//! and starts but changes nothing can be told apart from one that never ran,
//! without reading the log.

use std::path::PathBuf;

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Report {
    /// `loaded` (nxmod_init has not run yet) or `started`.
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub game: String,
    #[serde(default = "on")]
    pub dll_mods: bool,
    /// Whether the build has `<exe>.sites`, which hook sites are checked against.
    #[serde(default)]
    pub sites_known: bool,
    /// How many hook sites this build was lifted with.
    #[serde(default)]
    pub sites: u64,
    #[serde(default)]
    pub mods: Vec<ModRow>,
}

fn on() -> bool {
    true
}

/// One loaded code-mod DLL: what it did in the last run.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ModRow {
    /// The installed mod's folder name.
    pub folder: String,
    /// `folder/exefs/Name.dll`, as the log names it.
    pub dll: String,
    /// `started`, `waiting`, `declined` or `declined-at-load`.
    pub status: String,
    /// `nxmod_early`'s answer; `None` when the DLL has no such export.
    pub early: Option<i32>,
    /// `nxmod_init`'s answer; `None` until it runs.
    pub init: Option<i32>,
    #[serde(default)]
    pub hooks: Hooks,
    #[serde(default)]
    pub panels: u64,
    /// Hook sites the mod lists that this build was not lifted with; -1 unknown.
    #[serde(default)]
    pub missing_sites: i64,
    /// Why the DLL could not be loaded at all (empty when it was).
    #[serde(default)]
    pub error: String,
}

#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
pub struct Hooks {
    #[serde(default)]
    pub inline: u64,
    #[serde(default)]
    pub midhook: u64,
    #[serde(default)]
    pub entryhook: u64,
}

impl Hooks {
    pub fn total(&self) -> u64 {
        self.inline + self.midhook + self.entryhook
    }
}

/// What a row says happened, in the terms the page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// `nxmod_init` returned 0.
    Started,
    /// Started, but hooked nothing and added no panel: installed, built, does nothing.
    Silent,
    /// Loaded, but `nxmod_init` has not run (no frame boundary, or the game stopped first).
    Waiting,
    Declined(i32),
    DeclinedAtLoad(i32),
    /// The DLL did not load at all; the message is the runtime's reason.
    Failed(String),
    Unknown(String),
}

impl ModRow {
    pub fn state(&self) -> State {
        if !self.error.is_empty() {
            return State::Failed(self.error.clone());
        }
        match self.status.as_str() {
            "started" if self.hooks.total() == 0 && self.panels == 0 => State::Silent,
            "started" => State::Started,
            "waiting" => State::Waiting,
            "declined" => State::Declined(self.init.unwrap_or(-1)),
            "declined-at-load" => State::DeclinedAtLoad(self.early.unwrap_or(-1)),
            other => State::Unknown(other.to_string()),
        }
    }
}

/// The last run's report, beside the runtime's `fefw.log` in the run folder.
///
/// The runtime writes it next to the log it is given, and Play runs the game with
/// the log at `<run folder>/fefw.log`, so the report is always `fefw.mods.json`
/// there. A launch that never reached play mode leaves an older file: the page
/// shows its name so a stale report is visible as one.
pub fn latest() -> Option<(PathBuf, Report)> {
    // Play gives fefw.log in the run folder; a game started by hand from its build folder writes one beside fefw.exe.
    let mut found: Option<(std::time::SystemTime, PathBuf)> = None;
    for candidate in [
        crate::engine::run_dir().map(|d| d.join("fefw.mods.json")),
        crate::engine::game_folder().map(|d| d.join("fefw.mods.json")),
    ]
    .into_iter()
    .flatten()
    {
        let Ok(at) = std::fs::metadata(&candidate).and_then(|m| m.modified()) else {
            continue;
        };
        if found.as_ref().map_or(true, |(seen, _)| at > *seen) {
            found = Some((at, candidate));
        }
    }
    let (_, path) = found?;
    let text = std::fs::read_to_string(&path).ok()?;
    let report = serde_json::from_str(&text).ok()?;
    Some((path, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"phase":"started","game":"fefw","dll_mods":true,"sites_known":true,"sites":5441,"mods":[
        {"folder":"Firebird's Weave - main","dll":"Firebird's Weave - main/exefs/G0.dll","status":"started","early":0,"init":0,
         "hooks":{"inline":634,"midhook":352,"entryhook":6},"panels":2,"missing_sites":0},
        {"folder":"Silent","dll":"Silent/exefs/Silent.dll","status":"started","early":null,"init":0,
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"panels":0,"missing_sites":0},
        {"folder":"Old","dll":"Old/exefs/Old.dll","status":"declined","early":0,"init":3,
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"panels":0,"missing_sites":4}]}"#;

    fn sample() -> Report {
        serde_json::from_str(SAMPLE).unwrap()
    }

    #[test]
    fn the_engine_report_reads_back() {
        let r = sample();
        assert_eq!(r.phase, "started");
        assert_eq!(r.sites, 5441);
        assert_eq!(r.mods.len(), 3);
        assert_eq!(r.mods[0].hooks.total(), 992);
        assert_eq!(r.mods[0].panels, 2);
        assert_eq!(r.mods[2].missing_sites, 4);
        assert_eq!(r.mods[1].early, None);
    }

    #[test]
    fn a_mod_that_started_but_did_nothing_is_not_reported_as_working() {
        let r = sample();
        assert_eq!(r.mods[0].state(), State::Started);
        assert_eq!(r.mods[1].state(), State::Silent);
        assert_eq!(r.mods[2].state(), State::Declined(3));
    }

    #[test]
    fn a_status_the_page_does_not_know_is_shown_as_it_came() {
        let mut row = ModRow {
            status: "half".into(),
            ..ModRow::default()
        };
        assert_eq!(row.state(), State::Unknown("half".into()));
        row.status = "declined-at-load".into();
        row.early = Some(7);
        assert_eq!(row.state(), State::DeclinedAtLoad(7));
        row.status = "waiting".into();
        assert_eq!(row.state(), State::Waiting);
    }

    #[test]
    fn a_dll_that_did_not_load_says_why() {
        let row = ModRow {
            status: "failed".into(),
            error: "no nxmod_init export".into(),
            ..ModRow::default()
        };
        assert_eq!(row.state(), State::Failed("no nxmod_init export".into()));
    }
}
