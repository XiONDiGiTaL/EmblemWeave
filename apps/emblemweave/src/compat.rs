//! Asking Trinity what a mod package holds.
//!
//! The rules live in Trinity's `trinity-compat` (C++), not here: the launcher
//! runs the tool and shows its answer. That keeps one compatibility database
//! for every host, and means a package the launcher accepts is a package
//! Trinity's other hosts recognise. The tool reads a folder that the launcher
//! has already extracted; it never runs anything from the package and never
//! writes to it.
//!
//! A missing tool is reported, never guessed around: the page then says the
//! analysis is unavailable instead of inventing a second opinion.

use std::path::{Path, PathBuf};

/// The tool's name on disk.
pub const TOOL: &str = "trinity-compat";

fn exe_name() -> String {
    if cfg!(windows) {
        format!("{TOOL}.exe")
    } else {
        TOOL.to_string()
    }
}

/// Where the analysis tool is looked for, in order: the environment (a
/// developer or packager can point at a build), beside the launcher, the
/// launcher's `tools` folder, and the managed tools folder.
pub fn tool() -> Option<PathBuf> {
    let exe = exe_name();
    if let Some(set) = std::env::var_os("EMBLEMWEAVE_COMPAT").map(PathBuf::from) {
        if set.is_file() {
            return Some(set);
        }
    }
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        candidates.push(dir.join(&exe));
        candidates.push(dir.join("tools").join(&exe));
    }
    if let Some(dir) = crate::config::Config::dir() {
        candidates.push(dir.join("tools").join(TOOL).join(&exe));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// One part of a package, as Trinity reported it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Component {
    pub kind: String,
    pub status: String,
    pub reason: String,
}

/// Trinity's answer for one package.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub name: String,
    pub status: String,
    pub summary: String,
    pub installable: bool,
    pub platform: String,
    pub target_build: String,
    pub unsupported: Vec<String>,
    pub components: Vec<Component>,
}

impl Report {
    /// The status in the words a player reads, not the tool's own token.
    pub fn label(&self) -> &'static str {
        match self.status.as_str() {
            "direct" => "installs as it is",
            "preparation" => "needs preparation",
            "build-integration" => "needs the build",
            "runtime-integration" => "needs the runtime",
            "native-port-required" => "needs a native port",
            _ => "cannot be used",
        }
    }

    /// The report as lines: what the package is, then each part and its reason.
    pub fn text(&self) -> String {
        let mut out = format!("{}: {}\n  {}\n", self.name, self.label(), self.summary);
        for c in &self.components {
            out.push_str(&format!("  - {} ({}): {}\n", c.kind, c.status, c.reason));
        }
        for line in &self.unsupported {
            out.push_str(&format!("  ! {line}\n"));
        }
        out
    }
}

/// Ask Trinity about a folder. `host_build` is the executable build the
/// launcher has, so a patch made for another build is refused by name.
pub fn analyze(path: &Path, host_build: Option<&str>) -> Result<Report, String> {
    let tool = tool().ok_or_else(|| {
        format!("{TOOL} is not installed: the compatibility analysis is unavailable")
    })?;
    let mut command = std::process::Command::new(&tool);
    command.arg("analyze").arg(path).arg("--json");
    if let Some(build) = host_build.filter(|b| !b.is_empty()) {
        command.arg("--host-build").arg(build);
    }
    let output = command
        .output()
        .map_err(|e| format!("running {}: {e}", tool.display()))?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    if text.trim().is_empty() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{} answered nothing for {}: {}",
            TOOL,
            path.display(),
            err.trim()
        ));
    }
    parse_report(&text)
}

/// Read the tool's JSON. The shape is fixed by Trinity's `to_json`, and a
/// field that is missing leaves the default rather than failing the report.
pub fn parse_report(text: &str) -> Result<Report, String> {
    if !text.contains("\"api_version\"") {
        return Err("the tool's answer is not a compatibility report".to_string());
    }
    let mut report = Report {
        name: string_field(text, "name").unwrap_or_default(),
        status: string_field(text, "status").unwrap_or_default(),
        summary: string_field(text, "summary").unwrap_or_default(),
        installable: text.contains("\"installable\": true"),
        platform: string_field(text, "platform").unwrap_or_default(),
        target_build: string_field(text, "target_build").unwrap_or_default(),
        unsupported: array_field(text, "unsupported"),
        components: Vec::new(),
    };
    for object in objects_in(text, "components") {
        report.components.push(Component {
            kind: string_field(&object, "kind").unwrap_or_default(),
            status: string_field(&object, "status").unwrap_or_default(),
            reason: string_field(&object, "reason").unwrap_or_default(),
        });
    }
    Ok(report)
}

fn string_field(text: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let at = text.find(&needle)?;
    let colon = text[at + needle.len()..].find(':')? + at + needle.len();
    let open = text[colon..].find('"')? + colon;
    let mut value = String::new();
    let mut chars = text[open + 1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    value.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        other => other,
                    });
                }
            }
            '"' => return Some(value),
            other => value.push(other),
        }
    }
    None
}

fn array_field(text: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let Some(at) = text.find(&needle) else {
        return Vec::new();
    };
    let Some(open) = text[at..].find('[').map(|i| i + at) else {
        return Vec::new();
    };
    let Some(close) = text[open..].find(']').map(|i| i + open) else {
        return Vec::new();
    };
    let body = &text[open..close];
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else { break };
        out.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    out
}

/// The `{...}` objects inside the array that follows `key`.
fn objects_in(text: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let Some(at) = text.find(&needle) else {
        return Vec::new();
    };
    let Some(open) = text[at..].find('[').map(|i| i + at) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, c) in text[open..].char_indices() {
        match c {
            '{' => {
                if depth == 0 {
                    start = open + i;
                }
                depth += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    out.push(text[start..=open + i].to_string());
                }
            }
            ']' if depth == 0 => break,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
  "api_version": 1,
  "name": "birb",
  "root": "/tmp/birb",
  "source": "folder",
  "platform": "switch",
  "author": "eppielicious",
  "version": "1.0",
  "target_game": "",
  "target_build": "",
  "status": "runtime-integration",
  "installable": true,
  "summary": "a code mod + hook sites",
  "files": 3,
  "bytes": 100,
  "dependencies": [],
  "capabilities": [],
  "conversions": ["load the native module through the runtime"],
  "unsupported": [],
  "notes": [],
  "components": [
    {"kind": "exefs-code", "status": "runtime-integration", "needs_build": false, "needs_runtime": true, "bytes": 90, "detail": "a native module the runtime loads", "reason": "the module exports a mod entry point; the runtime loads it at start", "files": ["exefs/BirdTimeHelper.dll"]},
    {"kind": "hook-sites", "status": "build-integration", "needs_build": true, "needs_runtime": false, "bytes": 10, "detail": "hook sites in the original executable", "reason": "hook addresses belong to the original executable and must be mapped while the host builds", "files": ["exefs/BirdTimeHelper.sites"]}
  ]
}"#;

    #[test]
    fn a_report_reads_the_tools_json() {
        let report = parse_report(SAMPLE).expect("the sample parses");
        assert_eq!(report.name, "birb");
        assert_eq!(report.status, "runtime-integration");
        assert_eq!(report.label(), "needs the runtime");
        assert!(report.installable);
        assert_eq!(report.platform, "switch");
        assert_eq!(report.components.len(), 2);
        assert_eq!(report.components[0].kind, "exefs-code");
        assert!(report.components[1].reason.contains("hook addresses"));
        assert!(report.text().contains("needs the runtime"));
    }

    #[test]
    fn a_refused_package_is_not_installable() {
        let text = SAMPLE
            .replace("\"installable\": true", "\"installable\": false")
            .replace(
                "\"status\": \"runtime-integration\"",
                "\"status\": \"unsupported\"",
            );
        let report = parse_report(&text).expect("the sample parses");
        assert!(!report.installable);
        assert_eq!(report.label(), "cannot be used");
    }

    #[test]
    fn an_answer_that_is_not_a_report_is_refused() {
        assert!(parse_report("{\"hello\": 1}").is_err());
    }

    #[test]
    fn a_missing_tool_is_reported() {
        // Only meaningful when no tool is installed beside the test binary.
        if tool().is_some() {
            println!("SKIP a trinity-compat build is available here");
            return;
        }
        let error = analyze(Path::new("/tmp"), None).expect_err("no tool, no answer");
        assert!(error.contains(TOOL), "{error}");
    }

    #[test]
    fn a_real_package_is_analysed_when_the_tool_is_present() {
        let Some(_) = tool() else {
            println!("SKIP trinity-compat is not installed");
            return;
        };
        let dir = std::env::temp_dir().join("emblemweave-compat-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("romfs").join("GameData")).unwrap();
        std::fs::write(dir.join("romfs").join("GameData").join("Item.bin"), b"abcd").unwrap();
        let report = analyze(&dir, None).expect("the tool answers");
        assert!(report.installable, "{:?}", report);
        assert_eq!(report.status, "direct");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
