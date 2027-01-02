//! The engine's mods report: `weavecore.mods.json` beside the runtime's `weavecore.log`
//! in the run folder, written when the code mod libraries are loaded and again once
//! their `nxmod_init` has run. The Mods page shows it, so a mod that installs
//! and starts but changes nothing can be told apart from one that never ran,
//! without reading the log.
//!
//! The activation chain has five stages, kept apart here and in the runtime:
//! discovered (the folder is under the mods folder), enabled (its name was not
//! switched off with `_` or `-`), loaded (the code library opened), initialized
//! (`nxmod_init` returned 0) and operational (initialized with a live effect the
//! runtime can see: a runnable hook, a panel, a file edit or a frame callback).

use std::path::PathBuf;

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Report {
    /// `loaded` (nxmod_init has not run yet) or `started`.
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub game: String,
    /// Game build identity: `nso:<40 hex>` (authoritative NSO build ID), `exefs-fnv1a64:<16 hex>` (deterministic
    /// exefs fingerprint), or empty when unknown. Empty in older reports.
    #[serde(default)]
    pub game_build: String,
    /// Game version for a listed build; empty when unknown or unlisted.
    #[serde(default)]
    pub game_version: String,
    /// `nso-header`, `exefs-fingerprint`, or empty when unknown.
    #[serde(default)]
    pub game_build_source: String,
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
    /// Every mod folder the runtime discovered under its mods folder, enabled or
    /// not, in the order it walks them. Empty in older reports.
    #[serde(default)]
    pub discovered: Vec<Discovered>,
}

fn on() -> bool {
    true
}

/// One mod folder the runtime found under `[fs] mods` in that run.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct Discovered {
    /// Folder below the mods folder, with any `_` or `-` disabled prefix.
    pub folder: String,
    /// False: the folder was switched off and the runtime did not open it.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub has_romfs: bool,
    #[serde(default)]
    pub has_code: bool,
    /// Compatibility enforcement flags (missing in older reports): manifest read/validated, eligible to load, and
    /// rejected by a blocking compatibility finding.
    #[serde(default)]
    pub validated: Option<bool>,
    #[serde(default)]
    pub eligible: Option<bool>,
    #[serde(default)]
    pub rejected: Option<bool>,
    /// Manifest id when the runtime read one.
    #[serde(default)]
    pub id: String,
    /// Manifest version when the runtime read one.
    #[serde(default)]
    pub version: String,
    /// Manifest parse/type problem when the runtime found one.
    #[serde(default)]
    pub manifest_error: String,
    /// Manifest/API/runtime/dependency/conflict findings for this mod folder.
    #[serde(default)]
    pub compatibility_errors: Vec<String>,
    /// Unchecked requirements and manifest notes for this mod folder.
    #[serde(default)]
    pub compatibility_warnings: Vec<String>,
}

/// One code-mod library row: what the runtime saw of it in the last run.
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ModRow {
    /// The installed mod's folder name (the report's `folder`), which is the
    /// launcher's `Mod::name` and matches the row to the installed mod.
    pub folder: String,
    /// `folder/exefs/Name.dll` (or `.so`), as the log names it.
    pub dll: String,
    /// Legacy status: `started`, `waiting`, `declined`, `declined-at-load` or `failed`.
    #[serde(default)]
    pub status: String,
    /// Explicit activation stage: `operational`, `initialized`, `waiting`,
    /// `declined`, `declined-at-load` or `failed`. Empty in older reports.
    #[serde(default)]
    pub state: String,
    /// `nxmod_early`'s answer; `None` when the DLL has no such export.
    #[serde(default)]
    pub early: Option<i32>,
    /// `nxmod_init`'s answer; `None` until it runs.
    #[serde(default)]
    pub init: Option<i32>,
    #[serde(default)]
    pub hooks: Hooks,
    /// Hook registrations (inside `hooks`) whose site this build was not lifted
    /// with: they never run and are not counted as a live effect.
    #[serde(default)]
    pub hooks_missing: u64,
    #[serde(default)]
    pub panels: u64,
    /// File edits the mod still has registered (`edit_file`).
    #[serde(default)]
    pub edits: u64,
    /// Frame callbacks the mod registered (`on_frame`).
    #[serde(default)]
    pub frames: u64,
    /// Hook sites the mod lists that this build was not lifted with; -1 unknown.
    #[serde(default)]
    pub missing_sites: i64,
    /// True when the mod was rejected by compatibility enforcement before its library was loaded.
    #[serde(default)]
    pub rejected: bool,
    /// Why a requirement, cycle, `nxmod_early` or `nxmod_init` stopped the mod.
    #[serde(default)]
    pub declined_reason: String,
    /// Why the DLL could not be loaded at all (empty when it was). New runtimes
    /// name the missing imported DLL or symbol here.
    #[serde(default)]
    pub error: String,
    /// Declared mod id, or the manifest id when the mod declared none.
    #[serde(default)]
    pub id: String,
    /// Declared version, or the manifest version when the mod declared none.
    #[serde(default)]
    pub version: String,
    /// 1-based library load order; 0 for a load failure row or an older report.
    #[serde(default)]
    pub order: u32,
    /// Runtime callback/event exceptions caught for this mod.
    #[serde(default)]
    pub callback_errors: u64,
    /// Manifest parse/type problem when the runtime found one.
    #[serde(default)]
    pub manifest_error: String,
    /// Manifest/API/runtime/dependency/conflict/load findings for this mod.
    #[serde(default)]
    pub compatibility_errors: Vec<String>,
    /// Unchecked requirements, manifest notes and caught callback errors for this mod.
    #[serde(default)]
    pub compatibility_warnings: Vec<String>,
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
    /// nxmod_init returned 0 and the runtime saw a live effect: a runnable hook
    /// (at a site this build has), a panel, a file edit or a frame callback.
    Operational,
    /// nxmod_init returned 0, but no live effect was reported. This does NOT
    /// prove the mod does nothing: it may patch code in ways the report cannot see.
    Initialized,
    /// Loaded, but nxmod_init has not run (no frame boundary, or the game stopped first).
    Loaded,
    /// Loaded, but `nxmod_early`, an identity check or a dependency check declined
    /// it before init. `code` is `nxmod_early`'s answer, or -1 when no call decided
    /// it; `reason` names the cause.
    DeclinedAtLoad {
        code: i32,
        reason: String,
    },
    /// `nxmod_init` ran and declined, or a required provider did not start so it
    /// was never called. `code` is `nxmod_init`'s answer, or -1 when the mod stopped
    /// before the call; `reason` names the cause.
    Declined {
        code: i32,
        reason: String,
    },
    /// The DLL did not load at all; the message is the runtime's reason.
    Failed(String),
    /// Rejected by manifest compatibility enforcement before any library was loaded; `reasons` are the blocking findings.
    Rejected {
        reasons: Vec<String>,
    },
    Unknown(String),
}

impl State {
    /// The short status a mod row can carry beside its installed metadata.
    pub fn phrase(&self) -> String {
        match self {
            State::Operational => "operational".into(),
            State::Initialized => {
                "initialized; not operational (no runnable hooks, panels, file edits or frame callbacks reported)".into()
            }
            State::Loaded => "loaded, not initialized".into(),
            State::DeclinedAtLoad { reason, .. } => format!("declined at load: {reason}"),
            State::Declined { reason, .. } => format!("initialization declined: {reason}"),
            State::Failed(why) => {
                if why.contains("Windows DLL") && cfg!(not(windows)) {
                    format!("unsupported on this platform: {why}")
                } else {
                    format!("failed to load: {why}")
                }
            }
            State::Rejected { reasons } => {
                if reasons.is_empty() {
                    "rejected by compatibility check; not loaded".into()
                } else {
                    format!("rejected by compatibility check; not loaded: {}", reasons.join("; "))
                }
            }
            State::Unknown(s) => format!("unknown ({s})"),
        }
    }
}

/// The stages the runtime reached for one code-mod library in the last run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stages {
    pub loaded: bool,
    pub initialized: bool,
    pub operational: bool,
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

    /// The last run's row for an installed mod folder, when the runtime loaded a
    /// code library from it.
    pub fn row(&self, folder: &str) -> Option<&ModRow> {
        self.mods.iter().find(|row| row.folder == folder)
    }

    /// How many discovered mod folders the runtime was allowed to load in that run.
    pub fn discovered_enabled(&self) -> usize {
        self.discovered.iter().filter(|d| d.enabled).count()
    }

    /// How many discovered mod folders were switched off in that run.
    pub fn discovered_disabled(&self) -> usize {
        self.discovered.iter().filter(|d| !d.enabled).count()
    }

    /// How many discovered folders the runtime validated, found eligible, and rejected (None in older reports).
    pub fn discovered_stage_counts(&self) -> Option<(usize, usize, usize)> {
        if !self.discovered.iter().any(|d| d.validated.is_some()) {
            return None;
        }
        let validated = self
            .discovered
            .iter()
            .filter(|d| d.validated == Some(true))
            .count();
        let eligible = self
            .discovered
            .iter()
            .filter(|d| d.eligible == Some(true))
            .count();
        let rejected = self
            .discovered
            .iter()
            .filter(|d| d.rejected == Some(true))
            .count();
        Some((validated, eligible, rejected))
    }

    /// One line naming the game build identity this run used, and whether it can verify game version requirements.
    pub fn game_identity_line(&self) -> String {
        if self.game_build.is_empty() {
            return "unknown: game version requirements are not verified".into();
        }
        if self.game_build.starts_with("nso:") {
            let mut line = format!("{} (authoritative NSO build ID", self.game_build);
            if !self.game_version.is_empty() {
                line.push_str(&format!(", game version {}", self.game_version));
            } else {
                line.push_str(", not a listed game build");
            }
            line.push(')');
            line
        } else {
            format!(
                "{} (deterministic exefs fingerprint; not an authoritative build ID)",
                self.game_build
            )
        }
    }
}

impl ModRow {
    /// Hook registrations that can actually run in this build.
    pub fn live_hooks(&self) -> u64 {
        self.hooks.total().saturating_sub(self.hooks_missing)
    }

    /// Whether the row reports at least one live effect the runtime can check.
    pub fn has_live_effect(&self) -> bool {
        self.live_hooks() > 0 || self.panels > 0 || self.edits > 0 || self.frames > 0
    }

    /// Why a declined mod stopped: the runtime's own reason when it gave one,
    /// else a sentence built from the return code (for older reports).
    fn stopped_reason(&self, export: &str) -> String {
        if !self.declined_reason.is_empty() {
            return self.declined_reason.clone();
        }
        if export == "nxmod_early" {
            match self.early {
                Some(code) => format!("nxmod_early returned {code}"),
                None => "declined at load (no reason recorded)".into(),
            }
        } else {
            match self.init {
                Some(code) => format!("nxmod_init returned {code}"),
                None => "declined before nxmod_init (no reason recorded)".into(),
            }
        }
    }

    pub fn state(&self) -> State {
        if self.rejected || self.state == "rejected" || self.status == "rejected" {
            return State::Rejected {
                reasons: self.compatibility_errors.clone(),
            };
        }
        if !self.error.is_empty() {
            return State::Failed(self.error.clone());
        }
        // New runtimes write the stage explicitly; `status` is still read by older launchers.
        match self.state.as_str() {
            "operational" => return State::Operational,
            "initialized" => return State::Initialized,
            "waiting" | "loaded" => return State::Loaded,
            "declined" => {
                return State::Declined {
                    code: self.init.unwrap_or(-1),
                    reason: self.stopped_reason("nxmod_init"),
                }
            }
            "declined-at-load" => {
                return State::DeclinedAtLoad {
                    code: self.early.unwrap_or(-1),
                    reason: self.stopped_reason("nxmod_early"),
                }
            }
            "failed" => return State::Failed("load failed".into()),
            _ => {}
        }
        // Older reports carry only `status`.
        match self.status.as_str() {
            "started" if self.has_live_effect() => State::Operational,
            "started" => State::Initialized,
            "waiting" => State::Loaded,
            "declined" => State::Declined {
                code: self.init.unwrap_or(-1),
                reason: self.stopped_reason("nxmod_init"),
            },
            "declined-at-load" => State::DeclinedAtLoad {
                code: self.early.unwrap_or(-1),
                reason: self.stopped_reason("nxmod_early"),
            },
            other => State::Unknown(other.to_string()),
        }
    }

    /// The loaded -> initialized -> operational stages this row proves.
    pub fn stages(&self) -> Stages {
        match self.state() {
            State::Operational => Stages {
                loaded: true,
                initialized: true,
                operational: true,
            },
            State::Initialized => Stages {
                loaded: true,
                initialized: true,
                operational: false,
            },
            State::Loaded | State::Declined { .. } | State::DeclinedAtLoad { .. } => Stages {
                loaded: true,
                initialized: false,
                operational: false,
            },
            State::Failed(_) | State::Rejected { .. } | State::Unknown(_) => Stages::default(),
        }
    }
}

/// One installed mod's position in the activation chain, for its row on the Mods
/// page. `discovered` and `enabled` are the launcher's state now (`enabled`
/// applies at the next start); `loaded`, `initialized` and `operational` are
/// what the last run's report row for the same folder says.
pub fn activation_line(
    enabled: bool,
    has_code: bool,
    has_romfs: bool,
    row: Option<&ModRow>,
    report: Option<&Report>,
) -> String {
    let mut line = String::from("discovered");
    if !enabled {
        line.push_str("; disabled now");
        if !has_code && has_romfs {
            line.push_str(": its RomFS files are left out");
        } else if row.is_none() {
            line.push_str(": not loaded");
        }
    } else {
        line.push_str("; enabled");
        if !has_code {
            if let Some(row) = row {
                if let State::Rejected { reasons } = row.state() {
                    line.push_str("; last run: not loaded; ");
                    if reasons.is_empty() {
                        line.push_str("rejected by compatibility check");
                    } else {
                        line.push_str(&format!(
                            "rejected by compatibility check: {}",
                            reasons.join("; ")
                        ));
                    }
                    if has_romfs {
                        line.push_str("; its RomFS files are not applied");
                    }
                    return line;
                }
            }
            line.push_str(if has_romfs {
                "; data-only mod (no code library): its RomFS files apply when the game starts"
            } else {
                "; no code library and no RomFS overlay: nothing is loaded for it"
            });
            return line;
        }
    }
    let Some(row) = row else {
        if enabled {
            line.push_str(match report {
                None => "; no runtime report yet",
                Some(r) if !r.dll_mods => "; code mods were off in that run",
                Some(_) => "; last run: not loaded",
            });
        }
        return line;
    };
    line.push_str("; last run: ");
    line.push_str(&match row.state() {
        State::Operational => "loaded → initialized → operational".to_string(),
        State::Initialized => {
            "loaded → initialized; not operational (no runnable hooks, panels, file edits or frame callbacks reported)"
                .to_string()
        }
        State::Loaded => "loaded; not initialized".to_string(),
        State::DeclinedAtLoad { reason, .. } => format!("loaded; declined at load: {reason}"),
        State::Declined { reason, .. } => format!("loaded; initialization declined: {reason}"),
        State::Failed(why) => format!("not loaded: {why}"),
        State::Rejected { reasons } => {
            if reasons.is_empty() {
                "not loaded; rejected by compatibility check".to_string()
            } else {
                format!("not loaded; rejected by compatibility check: {}", reasons.join("; "))
            }
        }
        State::Unknown(s) => format!("unknown ({s})"),
    });
    line
}

/// The last run's report, beside the runtime's `weavecore.log` in the run folder.
///
/// The runtime writes it next to the log it is given, and Play runs the game with
/// the log at `<run folder>/weavecore.log`, so the report is always `weavecore.mods.json`
/// there. A launch that never reached play mode leaves an older file: the page
/// shows its name so a stale report is visible as one.
pub fn latest() -> Option<(PathBuf, Report)> {
    // Play gives weavecore.log in the run folder; a game started by hand from its build folder writes one beside weavecore.exe.
    let mut found: Option<(std::time::SystemTime, PathBuf)> = None;
    for candidate in [
        crate::engine::run_dir().map(|d| d.join("weavecore.mods.json")),
        crate::engine::game_folder().map(|d| d.join("weavecore.mods.json")),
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

    const SAMPLE: &str = r#"{"phase":"started","game":"fortunesweave","dll_mods":true,"sites_known":true,"sites":5441,"api_version":7,"platform":"linux","notices":true,"mods":[
        {"folder":"Firebird's Weave - main","dll":"Firebird's Weave - main/exefs/G0.dll","status":"started","early":0,"init":0,
         "hooks":{"inline":634,"midhook":352,"entryhook":6},"panels":2,"missing_sites":0},
        {"folder":"Silent","dll":"Silent/exefs/Silent.dll","status":"started","early":null,"init":0,
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"panels":0,"missing_sites":0},
        {"folder":"Old","dll":"Old/exefs/Old.dll","status":"declined","early":0,"init":3,
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"panels":0,"missing_sites":4}],
        "discovered":[{"folder":"Firebird's Weave - main","enabled":true,"has_romfs":true,"has_code":true},
                      {"folder":"_Off","enabled":false,"has_romfs":true,"has_code":false}]}"#;

    const NEW_SAMPLE: &str = r#"{"phase":"started","dll_mods":true,"mods":[
        {"folder":"Active","dll":"Active/exefs/A.dll","status":"started","early":0,"init":0,"state":"operational",
         "hooks":{"inline":2,"midhook":1,"entryhook":0},"hooks_missing":0,"panels":0,"edits":0,"frames":0,"missing_sites":0},
        {"folder":"Edits","dll":"Edits/exefs/E.dll","status":"started","early":0,"init":0,"state":"operational",
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"hooks_missing":0,"panels":0,"edits":3,"frames":1,"missing_sites":0},
        {"folder":"Quiet","dll":"Quiet/exefs/Q.dll","status":"started","early":0,"init":0,"state":"initialized",
         "hooks":{"inline":2,"midhook":0,"entryhook":0},"hooks_missing":2,"panels":0,"edits":0,"frames":0,"missing_sites":0},
        {"folder":"Waiting","dll":"Waiting/exefs/W.dll","status":"waiting","early":0,"init":null,"state":"waiting",
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"hooks_missing":0,"panels":0,"edits":0,"frames":0,"missing_sites":0},
        {"folder":"DeclinedAtLoad","dll":"DeclinedAtLoad/exefs/D.dll","status":"declined-at-load","early":0,"init":null,"state":"declined-at-load",
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"hooks_missing":0,"panels":0,"edits":0,"frames":0,"missing_sites":0,
         "declined_reason":"requires fixture.absent >= 1 (not available)"},
        {"folder":"Declined","dll":"Declined/exefs/I.dll","status":"declined","early":0,"init":4,"state":"declined",
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"hooks_missing":0,"panels":0,"edits":0,"frames":0,"missing_sites":0,
         "declined_reason":"nxmod_init returned 4"},
        {"folder":"Broken","dll":"Broken/exefs/B.dll","status":"failed","state":"failed",
         "hooks":{"inline":0,"midhook":0,"entryhook":0},"hooks_missing":0,"panels":0,"edits":0,"frames":0,"missing_sites":-1,
         "error":"Windows error 126 (The specified module could not be found): missing imported DLL weavecore.dll"}]}"#;

    fn sample() -> Report {
        serde_json::from_str(SAMPLE).unwrap()
    }

    fn new_sample() -> Report {
        serde_json::from_str(NEW_SAMPLE).unwrap()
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
        assert_eq!(r.discovered.len(), 2);
        assert_eq!(r.discovered_enabled(), 1);
        assert_eq!(r.discovered_disabled(), 1);
        assert_eq!(
            r.row("Silent").map(|row| row.folder.as_str()),
            Some("Silent")
        );
        assert!(r.row("missing").is_none());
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
        assert!(older.discovered.is_empty());
    }

    #[test]
    fn runtime_identity_load_order_and_callback_errors_are_optional_fields() {
        let r: Report = serde_json::from_str(
            r#"{"phase":"started","mods":[{"folder":"A","dll":"A/exefs/A.dll","status":"started","state":"operational","id":"org.example.a","version":"1.2","order":2,"callback_errors":3,"manifest_error":"manifest: dependencies has the wrong type","compatibility_errors":["missing dependency: core"],"compatibility_warnings":["game version requirement not checked by the runtime: 1.0.0"]}],"discovered":[{"folder":"A","enabled":true,"id":"org.example.a","version":"1.2","manifest_error":"x","compatibility_errors":["requires capability: nxp.future"]}]}"#,
        )
        .unwrap();
        assert_eq!(r.mods[0].id, "org.example.a");
        assert_eq!(r.mods[0].version, "1.2");
        assert_eq!(r.mods[0].order, 2);
        assert_eq!(r.mods[0].callback_errors, 3);
        assert!(r.mods[0].manifest_error.contains("dependencies"));
        assert_eq!(r.mods[0].compatibility_errors, ["missing dependency: core"]);
        assert_eq!(r.mods[0].compatibility_warnings.len(), 1);
        assert_eq!(r.discovered[0].id, "org.example.a");
        assert_eq!(r.discovered[0].version, "1.2");
        assert_eq!(
            r.discovered[0].compatibility_errors,
            ["requires capability: nxp.future"]
        );
        let older = sample();
        assert_eq!(older.mods[0].order, 0);
        assert_eq!(older.mods[0].callback_errors, 0);
        assert!(older.mods[0].id.is_empty());
        assert!(older.mods[0].compatibility_errors.is_empty());
        assert!(older.discovered[0].compatibility_warnings.is_empty());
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

    // Legacy reports (no `state` field) still separate operational from initialized,
    // and "started with hooks" counts as operational only when the hooks can run.
    #[test]
    fn a_legacy_report_separates_operational_initialized_and_declined() {
        let r = sample();
        assert_eq!(r.mods[0].state(), State::Operational);
        assert_eq!(r.mods[1].state(), State::Initialized);
        assert_eq!(
            r.mods[2].state(),
            State::Declined {
                code: 3,
                reason: "nxmod_init returned 3".into()
            }
        );
        let mut row = ModRow::default();
        row.status = "started".into();
        row.init = Some(0);
        row.hooks.inline = 2;
        row.hooks_missing = 2;
        assert_eq!(row.state(), State::Initialized);
        assert!(!row.stages().operational);
        row.edits = 1;
        assert_eq!(row.state(), State::Operational);
    }

    #[test]
    fn the_explicit_state_names_every_stage_and_its_cause() {
        let r = new_sample();
        assert_eq!(r.mods[0].state(), State::Operational);
        assert_eq!(
            r.mods[1].state(),
            State::Operational,
            "file edits and frame callbacks count"
        );
        assert_eq!(r.mods[2].state(), State::Initialized);
        assert_eq!(r.mods[2].live_hooks(), 0);
        assert_eq!(
            r.mods[3].state(),
            State::Loaded,
            "a waiting mod is loaded, not initialized"
        );
        assert_eq!(
            r.mods[4].state(),
            State::DeclinedAtLoad {
                code: 0,
                reason: "requires fixture.absent >= 1 (not available)".into()
            }
        );
        assert_eq!(
            r.mods[5].state(),
            State::Declined {
                code: 4,
                reason: "nxmod_init returned 4".into()
            }
        );
        assert!(matches!(&r.mods[6].state(), State::Failed(why) if why.contains("weavecore.dll")));
        assert_eq!(
            r.mods[0].stages(),
            Stages {
                loaded: true,
                initialized: true,
                operational: true
            }
        );
        assert_eq!(
            r.mods[2].stages(),
            Stages {
                loaded: true,
                initialized: true,
                operational: false
            }
        );
        assert_eq!(
            r.mods[3].stages(),
            Stages {
                loaded: true,
                initialized: false,
                operational: false
            }
        );
        assert_eq!(r.mods[6].stages(), Stages::default());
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
        assert_eq!(
            row.state(),
            State::DeclinedAtLoad {
                code: 7,
                reason: "nxmod_early returned 7".into()
            }
        );
        row.status = "waiting".into();
        assert_eq!(row.state(), State::Loaded);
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

    #[test]
    fn the_activation_line_separates_discovered_enabled_and_last_run_stages() {
        let report = new_sample();
        // No report yet: discovered and enabled are all the launcher knows.
        assert_eq!(
            activation_line(true, true, false, None, None),
            "discovered; enabled; no runtime report yet"
        );
        // Disabled now: the last run's result is still shown as the last run's, not as the current state.
        let active = report.row("Active").unwrap();
        let off = activation_line(false, true, false, Some(active), Some(&report));
        assert!(
            off.starts_with(
                "discovered; disabled now; last run: loaded → initialized → operational"
            ),
            "{off}"
        );
        // Enabled code mod with no row in a run where code mods were on.
        assert_eq!(
            activation_line(true, true, false, None, Some(&report)),
            "discovered; enabled; last run: not loaded"
        );
        let quiet = report.row("Quiet").unwrap();
        let line = activation_line(true, true, false, Some(quiet), Some(&report));
        assert!(
            line.contains("loaded → initialized; not operational"),
            "{line}"
        );
        let declined = report.row("DeclinedAtLoad").unwrap();
        let line = activation_line(true, true, false, Some(declined), Some(&report));
        assert!(
            line.contains("declined at load: requires fixture.absent >= 1 (not available)"),
            "{line}"
        );
        let broken = report.row("Broken").unwrap();
        let line = activation_line(true, true, false, Some(broken), Some(&report));
        assert!(line.contains("not loaded: Windows error 126"), "{line}");
        // A data-only mod has no code stage.
        assert_eq!(
            activation_line(true, false, true, None, Some(&report)),
            "discovered; enabled; data-only mod (no code library): its RomFS files apply when the game starts"
        );
        // A rejected data-only mod must not claim its RomFS overlay applies.
        let rejected_report: Report = serde_json::from_str(
            r#"{"phase":"loaded","mods":[{"folder":"DataBad","dll":"","status":"rejected","rejected":true,"state":"rejected","compatibility_errors":["invalid manifest: emblemweave.json"]}],"discovered":[]}"#,
        )
        .unwrap();
        let bad = rejected_report.row("DataBad").unwrap();
        let line = activation_line(true, false, true, Some(bad), Some(&rejected_report));
        assert!(
            line.contains("rejected by compatibility check: invalid manifest: emblemweave.json"),
            "{line}"
        );
        assert!(line.contains("RomFS files are not applied"), "{line}");
        assert!(!line.contains("apply when the game starts"), "{line}");
    }

    #[test]
    fn game_identity_is_parsed_and_described() {
        let r: Report = serde_json::from_str(
            r#"{"phase":"started","game_build":"nso:DB93B0125F4850601D61C3EDDE012F8EB2ECFE77","game_version":"131072","game_build_source":"nso-header","discovered":[{"folder":"A","enabled":true,"validated":true,"eligible":true,"rejected":false},{"folder":"B","enabled":true,"validated":true,"eligible":false,"rejected":true}],"mods":[]}"#,
        )
        .unwrap();
        assert_eq!(r.game_version, "131072");
        assert_eq!(r.game_build_source, "nso-header");
        assert!(r
            .game_identity_line()
            .contains("authoritative NSO build ID"));
        assert!(r.game_identity_line().contains("game version 131072"));
        assert_eq!(r.discovered_stage_counts(), Some((2, 1, 1)));
        let fp: Report = serde_json::from_str(
            r#"{"phase":"started","game_build":"exefs-fnv1a64:0123456789abcdef","game_build_source":"exefs-fingerprint","mods":[]}"#,
        )
        .unwrap();
        assert!(fp
            .game_identity_line()
            .contains("deterministic exefs fingerprint"));
        let unknown = sample();
        assert!(unknown.game_identity_line().starts_with("unknown"));
        assert!(unknown.game_identity_line().contains("not verified"));
        assert_eq!(unknown.discovered_stage_counts(), None);
    }

    #[test]
    fn rejected_rows_are_not_loaded_and_carry_blocking_reasons() {
        let r: Report = serde_json::from_str(
            r#"{"phase":"loaded","mods":[{"folder":"Bad","dll":"","status":"rejected","rejected":true,"state":"rejected","compatibility_errors":["requires NxModApi nxmod:1-3; this runtime provides NxModApi 7","requires runtime other"],"compatibility_warnings":["optional capability not provided: nxp.future (the mod may load with reduced function)"]}],"discovered":[]}"#,
        )
        .unwrap();
        let row = r.row("Bad").unwrap();
        let state = row.state();
        assert!(matches!(&state, State::Rejected { reasons } if reasons.len() == 2));
        assert!(state.phrase().contains("rejected by compatibility check"));
        assert!(state.phrase().contains("requires NxModApi nxmod:1-3"));
        assert_eq!(row.stages(), Stages::default());
        let line = activation_line(true, true, false, Some(row), Some(&r));
        assert!(
            line.starts_with(
                "discovered; enabled; last run: not loaded; rejected by compatibility check"
            ),
            "{line}"
        );
        assert!(!line.contains("loaded →"), "{line}");
        // Older runtime row without the explicit flag: state/status still say rejected.
        let legacy = ModRow {
            folder: "Old".into(),
            status: "rejected".into(),
            ..ModRow::default()
        };
        assert_eq!(legacy.state(), State::Rejected { reasons: vec![] });
    }
}
