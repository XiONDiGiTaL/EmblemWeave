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
    /// NxModApi version the runtime offered; 0 when an older report did not say.
    #[serde(default)]
    pub api_version: u32,
    /// Host platform the runtime ran on ("windows" or "linux"); empty in older reports.
    #[serde(default)]
    pub platform: String,
    /// Whether the runtime offered the NxModApi notice entry point and nxp.notice.
    #[serde(default)]
    pub notices: bool,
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
    /// Started with no site hooks and no panels reported. This does NOT prove
    /// the mod does nothing: it may use vtable patches, file edits, frame
    /// callbacks or its own desktop UI that the report cannot see.
    Silent,
    /// Loaded, but `nxmod_init` has not run (no frame boundary, or the game stopped first).
    Waiting,
    Declined(i32),
    DeclinedAtLoad(i32),
    /// The DLL did not load at all; the message is the runtime's reason.
    Failed(String),
    Unknown(String),
}

impl Report {
    /// One line naming the NxModApi version, platform and notice capability this run had.
    /// Older runtime reports leave the fields out, which is said instead of guessed.
    pub fn capabilities_line(&self) -> String {
        let mut line = if self.api_version == 0 {
            "NxModApi version not recorded (older runtime report)".to_string()
        } else {
            format!("NxModApi v{}", self.api_version)
        };
        if !self.platform.is_empty() {
            line.push_str(&format!(" · host platform {}", self.platform));
        }
        if self.api_version > 0 || self.notices {
            line.push_str(if self.notices {
                " · host-rendered notices available"
            } else {
                " · host-rendered notices unavailable"
            });
        }
        line
    }

    /// The platform in the report when it is not the launcher's own, so a report
    /// copied from another machine is not read as this host's result.
    pub fn platform_mismatch(&self) -> Option<&str> {
        if self.platform.is_empty() || self.platform == std::env::consts::OS {
            None
        } else {
            Some(self.platform.as_str())
        }
    }
}

impl State {
    /// The short status a mod row can carry beside its installed metadata.
    pub fn phrase(&self) -> String {
        match self {
            State::Started => "initialized".into(),
            State::Silent => "initialized; no site hooks or panels reported".into(),
            State::Waiting => "loaded, not initialized".into(),
            State::Declined(code) => format!("initialization declined ({code})"),
            State::DeclinedAtLoad(code) => format!("declined at load ({code})"),
            State::Failed(why) => {
                if why.contains("Windows DLL") && cfg!(not(windows)) {
                    format!("unsupported on this platform: {why}")
                } else {
                    format!("failed to load: {why}")
                }
            }
            State::Unknown(s) => format!("unknown ({s})"),
        }
    }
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

    const SAMPLE: &str = r#"{"phase":"started","game":"fefw","dll_mods":true,"sites_known":true,"sites":5441,"api_version":7,"platform":"linux","notices":true,"mods":[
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
        assert_eq!(r.api_version, 7);
        assert_eq!(r.platform, "linux");
        assert!(r.notices);
    }

    #[test]
    fn the_report_names_its_api_and_notice_capability_and_flags_another_platform() {
        let r = sample();
        let line = r.capabilities_line();
        assert!(line.contains("NxModApi v7"), "{line}");
        assert!(line.contains("host platform linux"), "{line}");
        assert!(line.contains("notices available"), "{line}");
        if cfg!(not(target_os = "linux")) {
            assert_eq!(r.platform_mismatch(), Some("linux"));
        }
        let older: Report = serde_json::from_str(r#"{"phase":"started","mods":[]}"#).unwrap();
        assert!(older.capabilities_line().contains("older runtime report"));
        assert_eq!(older.platform_mismatch(), None);
    }

    #[test]
    fn a_failed_windows_dll_on_linux_says_unsupported() {
        let mut row = ModRow::default();
        row.status = "failed".into();
        row.error = "a Windows DLL cannot be loaded on native Linux".into();
        let phrase = row.state().phrase();
        if cfg!(windows) {
            assert!(phrase.contains("failed to load"), "{phrase}");
        } else {
            assert!(phrase.contains("unsupported on this platform"), "{phrase}");
        }
    }

    #[test]
    fn a_mod_with_no_site_hooks_or_panels_is_not_reported_as_verified_active() {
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
