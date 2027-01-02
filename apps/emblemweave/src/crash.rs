//! Crash reports: when the launcher panics, it writes a bundle with what it
//! was doing, its settings and its version, so a report can be attached to an
//! issue without hunting for the pieces.

use crate::config::Config;
use std::path::PathBuf;
use std::sync::Mutex;

/// The last few things the launcher noted, kept for a crash report.
static RECENT: Mutex<Vec<String>> = Mutex::new(Vec::new());
const KEEP: usize = 40;

pub fn note(line: &str) {
    if let Ok(mut r) = RECENT.lock() {
        if r.len() >= KEEP {
            r.remove(0);
        }
        r.push(line.to_string());
    }
}

/// The most recent launcher notes, for an automatic crash report that is not the
/// launcher's own panic bundle.
pub fn recent() -> Vec<String> {
    RECENT.lock().map(|r| r.clone()).unwrap_or_default()
}

pub fn reports_dir() -> Option<PathBuf> {
    Config::dir().map(|d| d.join("crashes"))
}

pub fn reports() -> Vec<PathBuf> {
    let Some(dir) = reports_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out.reverse();
    out
}

/// Write a bundle beside the settings. Returns its folder.
pub fn write_bundle(summary: &str, location: &str) -> Option<PathBuf> {
    let dir = reports_dir()?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let bundle = dir.join(format!("crash-{stamp}"));
    std::fs::create_dir_all(&bundle).ok()?;

    let recent = RECENT.lock().map(|r| r.join("\n")).unwrap_or_default();
    let text = format!(
        "EmblemWeave crash report\n\
         ========================\n\
         version: {} ({})\n\
         built: {} {}\n\
         profile: {}\n\
         location: {location}\n\
         \n\
         {summary}\n\
         \n\
         Before it stopped:\n{recent}\n",
        env!("CARGO_PKG_VERSION"),
        env!("EW_GIT_REV"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
    );
    std::fs::write(bundle.join("summary.txt"), text).ok()?;

    if let Some(cfg) = Config::path() {
        let _ = std::fs::copy(&cfg, bundle.join("config.json"));
    }
    if let Some(play) = crate::engine::run_dir() {
        // `nxrt.log` is the log name used by older installations; include it as a
        // fallback when there is no current `weavecore.log` yet.
        let current_log = play.join("weavecore.log");
        let mut names = vec!["controls.ini", "emblemweave.ini", "weavecore.log"];
        if !current_log.is_file() {
            names.push("nxrt.log");
        }
        for name in names {
            let from = play.join(name);
            if from.is_file() {
                let _ = std::fs::copy(&from, bundle.join(name));
            }
        }
    }
    Some(bundle)
}

/// Turn panics into bundles. The previous hook still runs, so the message
/// reaches the console as before.
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown place".into());
        if let Some(dir) = write_bundle(&info.to_string(), &location) {
            eprintln!(
                "EmblemWeave stopped unexpectedly. A report is in {}",
                dir.display()
            );
        }
        previous(info);
    }));
}

/// A plain-text report the launcher can hand to the user on demand, so an
/// unexpected exit that is not a panic still has something to attach.
pub fn diagnostics_text() -> String {
    let mut s = format!(
        "EmblemWeave {} ({}) on {} {}\n",
        env!("CARGO_PKG_VERSION"),
        env!("EW_GIT_REV"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    if let Some(root) = crate::engine::root() {
        s.push_str(&format!("game files: {}\n", root.display()));
    }
    if let Some(play) = crate::engine::run_dir() {
        s.push_str(&format!("play folder: {}\n", play.display()));
    }
    if let Ok(r) = RECENT.lock() {
        s.push_str("\nBefore now:\n");
        s.push_str(&r.join("\n"));
        s.push('\n');
    }
    s.push_str(&environment_text());
    s
}

/// What the build needs, what this PC has, and the tail of the newest log: the
/// first things to look at when "Building the game" stops with an exit code.
/// Shared by the crash bundle and the report the Diagnostics page writes, so
/// both arrive with the same evidence.
pub fn environment_text() -> String {
    environment_text_with(crate::jobs::newest_log())
}

/// The same text for a named build log, so the section can be checked against a
/// log that reproduces a report without touching the logs folder.
fn environment_text_with(newest: Option<std::path::PathBuf>) -> String {
    let mut s = String::new();
    s.push_str("\n== build tools ==\n");
    // The versions matter as much as the presence: a Visual Studio too old for C++20 or a .NET runtime without a matching SDK
    // both pass a file-existence check and then fail the build (issues 10 and 11).
    let vs = crate::engine::vc_tools_any()
        .map(|(_, major)| format!("Visual Studio tools {major}"))
        .unwrap_or_else(|| "no Visual Studio C++ tools found".into());
    let dotnet = crate::engine::dotnet_sdk_major()
        .map(|m| format!(".NET SDK {m}"))
        .unwrap_or_else(|| "no .NET SDK".into());
    s.push_str(&format!("found: {vs}, {dotnet}\n"));
    let missing = crate::engine::missing_tools();
    if missing.is_empty() {
        s.push_str("all found\n");
    } else {
        let lines: Vec<String> = missing
            .iter()
            .map(|m| format!("missing: {m} (`{}`)", crate::engine::install_hint(m)))
            .collect();
        s.push_str(&lines.join("\n"));
        s.push('\n');
    }
    // The tail of the newest job log, where a failed step's own output is. A
    // report with no log leaves a failure as unexplained as before.
    {
        if let Some(path) = newest {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let all: Vec<&str> = text.lines().collect();
                let from = all.len().saturating_sub(60);
                s.push_str(&format!(
                    "\n== last log: {} ==\n",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ));
                s.push_str(&all[from..].join("\n"));
                s.push('\n');
                // The error that stopped the build can be thousands of lines above the tail: CMake keeps configuring
                // after an error in one directory and prints "Configuring incomplete" at the end, which is all a
                // report used to contain.
                if let Some(block) = crate::engine::first_error_block(&text) {
                    s.push_str("\n== first error in that log ==\n");
                    s.push_str(&block);
                    s.push('\n');
                }
            }
        }
    }
    // The game's own log. "Black screen but the sound works" cannot be answered
    // from the launcher's log: the engine is the only thing that knows whether a
    // frame was presented, which GPU it picked and which pipelines it built.
    if let Some(dir) = crate::engine::run_dir() {
        let path = dir.join("weavecore.log");
        if let Ok(text) = std::fs::read_to_string(&path) {
            let all: Vec<&str> = text.lines().collect();
            let from = all.len().saturating_sub(120);
            s.push_str("\n== game log: weavecore.log ==\n");
            s.push_str(&all[from..].join("\n"));
            s.push('\n');
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_keep_the_latest() {
        for i in 0..(KEEP + 10) {
            note(&format!("line {i}"));
        }
        let r = RECENT.lock().unwrap();
        assert_eq!(r.len(), KEEP);
        assert!(r.last().unwrap().ends_with(&format!("line {}", KEEP + 9)));
    }

    #[test]
    fn the_export_carries_the_error_that_is_buried_in_the_log() {
        // A log shaped like the 0.1.11 report: no error in the tail, the summary at the end, and the reason thousands of
        // lines above it.
        let mut text = String::from("-- populating imgui\n");
        for i in 0..2000 {
            text.push_str(&format!("-- step {i}\n"));
        }
        text.push_str("CMake Error at _deps/imgui-src/CMakeLists.txt:3 (message):\n  the sources are incomplete\n");
        for i in 0..2000 {
            text.push_str(&format!("-- later {i}\n"));
        }
        text.push_str("-- Configuring incomplete, errors occurred!\n");
        let path = std::env::temp_dir().join(format!("ew-diagnostics-{}.log", std::process::id()));
        std::fs::write(&path, &text).unwrap();

        let out = environment_text_with(Some(path.clone()));
        assert!(out.contains("== first error in that log =="), "{out}");
        assert!(
            out.contains("CMake Error at _deps/imgui-src/CMakeLists.txt:3"),
            "{out}"
        );
        assert!(out.contains("the sources are incomplete"), "{out}");
        assert!(out.contains("== last log: "), "the tail is still there");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_diagnostics_text_names_the_build() {
        let t = diagnostics_text();
        assert!(t.starts_with("EmblemWeave "));
        assert!(t.contains(env!("CARGO_PKG_VERSION")));
    }
}
