//! Asking Trinity what a mod package holds.
//!
//! The rules live in Trinity's `trinity-compat` (C++), not here: the launcher
//! asks Trinity and shows its answer. That keeps one compatibility database
//! for every host, and means a package the launcher accepts is a package
//! Trinity's other hosts recognize. The analysis reads a folder that the
//! launcher has already extracted; it never runs anything from the package and
//! never writes to it.
//!
//! Two ways to ask, one answer. When a native Trinity module is loaded, the
//! launcher calls `trinity.compat` through its registry, the same service a
//! plugin uses ([`crate::compat_runtime`]). Otherwise it runs the bundled tool.
//! Both return the same JSON, so the page cannot show a second opinion.
//!
//! A missing tool is reported, never guessed around: the page then says the
//! analysis is unavailable instead of inventing a second opinion.

use std::path::{Path, PathBuf};

/// The tool's name on disk.
pub const TOOL: &str = "trinity-compat";

/// The build for this platform, embedded the way Trinity Core and
/// trinity-modweave are, so a clean install analyses a package without anyone
/// building Trinity first. `build.rs` writes this: a platform whose asset is
/// missing gets `None`, and the page then says the analysis is unavailable.
include!(concat!(env!("OUT_DIR"), "/compat_asset.rs"));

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

/// Install the embedded copy where [`tool`] looks for it. `Ok(Some(message))`
/// means the file was written; `Ok(None)` means there is nothing to install
/// (no bundled build for this platform, or the installed copy already is the
/// bundled one). An error is a startup diagnostic, not a reason to stop the
/// launcher: the page then says the analysis is unavailable.
pub fn ensure_installed() -> Result<Option<String>, String> {
    let Some(bytes) = BUNDLED else {
        return Ok(None);
    };
    let dir = crate::config::Config::dir()
        .ok_or_else(|| "the launcher data folder is unavailable".to_string())?
        .join("tools")
        .join(TOOL);
    install_in(&dir, bytes)
}

/// The testable part: write `bytes` as the tool under `dir` unless that file
/// already holds exactly them. The launcher owns this folder, so a different
/// copy is replaced; a copy named by `EMBLEMWEAVE_COMPAT`, beside the launcher
/// or in its `tools` folder is never touched ([`tool`] uses it first).
fn install_in(dir: &Path, bytes: &[u8]) -> Result<Option<String>, String> {
    let name = exe_name();
    let target = dir.join(&name);
    if std::fs::read(&target)
        .map(|have| have == bytes)
        .unwrap_or(false)
    {
        return Ok(None);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let temporary = dir.join(format!("{name}.tmp"));
    std::fs::write(&temporary, bytes)
        .map_err(|e| format!("writing {}: {e}", temporary.display()))?;
    // The tool is run, not read: on a Unix host it must be executable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("making {} runnable: {e}", temporary.display()))?;
    }
    // Keep the copy being replaced until the new one is in place, so a failed
    // swap leaves a working tool rather than none.
    let updated = target.exists();
    let previous = dir.join(format!("{name}.old"));
    if updated {
        let _ = std::fs::remove_file(&previous);
        std::fs::rename(&target, &previous).map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            format!("replacing {}: {e}", target.display())
        })?;
    }
    if let Err(e) = std::fs::rename(&temporary, &target) {
        if updated {
            let _ = std::fs::rename(&previous, &target);
        }
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("moving the tool to {}: {e}", target.display()));
    }
    if updated {
        let _ = std::fs::remove_file(&previous);
    }
    Ok(Some(format!(
        "trinity-compat {} for the compatibility analysis ({})",
        if updated { "updated" } else { "installed" },
        target.display()
    )))
}

/// One part of a package, as Trinity reported it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Component {
    pub kind: String,
    pub status: String,
    pub reason: String,
    pub detail: String,
    pub platform: String,
    pub arch: String,
    pub binary_format: String,
    pub portability: String,
    pub portability_reason: String,
    pub selected: bool,
    pub files: Vec<String>,
}

/// One native module inspected inside a package. The fields mirror the bounded
/// binary report `trinity-compat` emits; older tools leave them empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Binary {
    pub file: String,
    pub format: String,
    pub arch: String,
    pub portability: String,
    pub portability_reason: String,
    pub compiler: String,
    pub dependencies: Vec<String>,
    pub exports: Vec<String>,
    pub imports: Vec<String>,
    pub unsupported: Vec<String>,
    pub actions: Vec<String>,
}

/// Where an answer came from, so a report that looks wrong is easy to trace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// The bundled tool answered.
    #[default]
    Tool,
    /// A loaded Trinity module answered, through `trinity.compat`.
    Runtime,
}

impl Source {
    /// The short word the page shows.
    pub fn label(self) -> &'static str {
        match self {
            Source::Runtime => "runtime",
            Source::Tool => "tool",
        }
    }

    /// The phrase the `--compat` output prints.
    pub fn phrase(self) -> &'static str {
        match self {
            Source::Runtime => "the loaded Trinity runtime",
            Source::Tool => "the bundled trinity-compat tool",
        }
    }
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
    pub host_platform: String,
    pub host_arch: String,
    pub selected_artifact: String,
    pub unsupported: Vec<String>,
    pub dependencies: Vec<String>,
    pub capabilities: Vec<String>,
    pub components: Vec<Component>,
    pub binaries: Vec<Binary>,
    /// Who answered. [`analyze`] sets it; the JSON document itself does not
    /// carry it.
    pub source: Source,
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

    /// The compatibility state on this host, using the page's status terms.
    /// A package with native modules but no artifact selected for this host is
    /// a platform-binary failure, not merely "unsupported"; a native port or
    /// rebuild requirement keeps its own label even when not installable yet.
    pub fn state_label(&self) -> &'static str {
        if !self.installable {
            if !self.host_platform.is_empty()
                && self.selected_artifact.is_empty()
                && !self.binaries.is_empty()
            {
                return "requires a different platform binary";
            }
            return match self.status.as_str() {
                "native-port-required" => "requires native port",
                "build-integration" => "requires rebuild",
                _ => "unsupported on this host",
            };
        }
        match self.status.as_str() {
            "direct" => "compatible",
            "preparation" => "compatible after preparation",
            "runtime-integration" => "compatible with runtime",
            "build-integration" => "requires rebuild",
            "native-port-required" => "requires native port",
            _ => "unsupported",
        }
    }

    /// The report as lines: what the package is, then each part and its reason,
    /// the host artifact choice, and the inspected native modules.
    pub fn text(&self) -> String {
        let mut out = format!("{}: {}\n  {}\n", self.name, self.label(), self.summary);
        if !self.host_platform.is_empty() {
            out.push_str(&format!(
                "  host: {}/{}\n",
                self.host_platform, self.host_arch
            ));
        }
        if !self.selected_artifact.is_empty() {
            out.push_str(&format!(
                "  selected artifact: {}\n",
                self.selected_artifact
            ));
        }
        for c in &self.components {
            let mut extra = String::new();
            if !c.binary_format.is_empty() {
                extra.push_str(&format!(" [{}", c.binary_format));
                if !c.arch.is_empty() {
                    extra.push_str(&format!(" {}", c.arch));
                }
                if !c.portability.is_empty() {
                    extra.push_str(&format!(", {}", c.portability));
                }
                if c.selected {
                    extra.push_str(", selected");
                }
                extra.push(']');
            }
            let sep = if extra.is_empty() { ": " } else { ":" };
            out.push_str(&format!(
                "  - {} ({}){}{}{}\n",
                c.kind, c.status, sep, extra, c.reason
            ));
            if !c.portability_reason.is_empty() && c.portability_reason != c.reason {
                out.push_str(&format!("      portability: {}\n", c.portability_reason));
            }
        }
        for b in &self.binaries {
            out.push_str(&format!(
                "  binary {}: {} {}, {}\n    {}\n",
                b.file, b.format, b.arch, b.portability, b.portability_reason
            ));
            if !b.compiler.is_empty() {
                out.push_str(&format!("    compiler: {}\n", b.compiler));
            }
            if !b.dependencies.is_empty() {
                out.push_str(&format!(
                    "    dependencies: {}\n",
                    b.dependencies.join(", ")
                ));
            }
            if !b.exports.is_empty() {
                out.push_str(&format!("    exports: {}\n", b.exports.join(", ")));
            }
            for u in &b.unsupported {
                out.push_str(&format!("    ! {u}\n"));
            }
        }
        for line in &self.unsupported {
            out.push_str(&format!("  ! {line}\n"));
        }
        out.push_str(&format!("  from: {}\n", self.source.phrase()));
        out
    }
}

/// Ask Trinity about a folder. `host_build` is the executable build the
/// launcher has, so a patch made for another build is refused by name.
///
/// A native Trinity module answers first, through `trinity.compat`, so the
/// launcher and a plugin read one report. When no module is present, or it
/// cannot answer, the tool does the work.
pub fn analyze(path: &Path, host_build: Option<&str>) -> Result<Report, String> {
    if let Some(module) = crate::compat_runtime::module() {
        if let Some(report) = crate::compat_runtime::report(&module, path, host_build) {
            return Ok(report);
        }
    }
    let mut report = tool_analyze(path, host_build)?;
    report.source = Source::Tool;
    Ok(report)
}

/// Run the bundled tool. This is the path a clean install uses, and the
/// fallback when the runtime is not loaded. A test compares it with the
/// runtime's answer, so it is reachable without going through [`analyze`].
pub(crate) fn tool_analyze(path: &Path, host_build: Option<&str>) -> Result<Report, String> {
    let tool = tool().ok_or_else(|| {
        format!("{TOOL} is not installed: the compatibility analysis is unavailable")
    })?;
    let mut command = std::process::Command::new(&tool);
    command.arg("analyze").arg(path).arg("--json");
    // No --host-platform/--host-arch here: the tool defaults to the platform it was built for, and an older installed
    // copy still accepts this command line until the next launcher start updates it.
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

/// Ask the bundled tool to inspect one binary (for example a Windows DLL) and
/// return its portability report. The tool only reads headers and tables; it
/// never executes the file.
pub fn inspect_tool(path: &Path) -> Result<String, String> {
    let tool = tool()
        .ok_or_else(|| format!("{TOOL} is not installed: the binary inspection is unavailable"))?;
    let mut command = std::process::Command::new(&tool);
    let output = command
        .arg("inspect")
        .arg(path)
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
    Ok(text)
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
        host_platform: string_field(text, "host_platform").unwrap_or_default(),
        host_arch: string_field(text, "host_arch").unwrap_or_default(),
        selected_artifact: string_field(text, "selected_artifact").unwrap_or_default(),
        unsupported: array_field(text, "unsupported"),
        dependencies: array_field(text, "dependencies"),
        capabilities: array_field(text, "capabilities"),
        components: Vec::new(),
        binaries: Vec::new(),
        source: Source::Tool,
    };
    for object in objects_in(text, "components") {
        report.components.push(Component {
            kind: string_field(&object, "kind").unwrap_or_default(),
            status: string_field(&object, "status").unwrap_or_default(),
            reason: string_field(&object, "reason").unwrap_or_default(),
            detail: string_field(&object, "detail").unwrap_or_default(),
            platform: string_field(&object, "platform").unwrap_or_default(),
            arch: string_field(&object, "arch").unwrap_or_default(),
            binary_format: string_field(&object, "binary_format").unwrap_or_default(),
            portability: string_field(&object, "portability").unwrap_or_default(),
            portability_reason: string_field(&object, "portability_reason").unwrap_or_default(),
            selected: object.contains("\"selected\": true"),
            files: array_field(&object, "files"),
        });
    }
    for object in objects_in(text, "binaries") {
        report.binaries.push(Binary {
            file: string_field(&object, "file").unwrap_or_default(),
            format: string_field(&object, "format").unwrap_or_default(),
            arch: string_field(&object, "arch").unwrap_or_default(),
            portability: string_field(&object, "portability").unwrap_or_default(),
            portability_reason: string_field(&object, "portability_reason").unwrap_or_default(),
            compiler: string_field(&object, "compiler").unwrap_or_default(),
            dependencies: array_field(&object, "dependencies"),
            exports: array_field(&object, "exports"),
            imports: array_field(&object, "imports"),
            unsupported: array_field(&object, "unsupported"),
            actions: array_field(&object, "actions"),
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
  "dependencies": ["RuntimePatcher"],
  "capabilities": ["nxmod-api-7"],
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
        assert_eq!(report.dependencies, vec!["RuntimePatcher"]);
        assert_eq!(report.capabilities, vec!["nxmod-api-7"]);
        assert_eq!(report.state_label(), "compatible with runtime");
        let mut foreign = report.clone();
        foreign.installable = false;
        foreign.selected_artifact.clear();
        foreign.host_platform = "linux".into();
        foreign.host_arch = "x64".into();
        foreign.binaries = vec![Binary {
            file: "exefs/birb.dll".into(),
            format: "pe32+".into(),
            arch: "x64".into(),
            ..Binary::default()
        }];
        assert_eq!(
            foreign.state_label(),
            "requires a different platform binary"
        );
        foreign.binaries.clear();
        foreign.status = "native-port-required".into();
        assert_eq!(foreign.state_label(), "requires native port");
        assert_eq!(report.components[0].kind, "exefs-code");
        assert!(report.components[1].reason.contains("hook addresses"));
        assert!(report.text().contains("needs the runtime"));
        assert!(
            report
                .text()
                .contains("from: the bundled trinity-compat tool"),
            "{}",
            report.text()
        );
    }

    #[test]
    fn the_source_says_who_answered() {
        let mut report = parse_report(SAMPLE).expect("the sample parses");
        assert_eq!(report.source, Source::Tool);
        report.source = Source::Runtime;
        assert!(report.text().contains("from: the loaded Trinity runtime"));
        assert_eq!(Source::Runtime.label(), "runtime");
        assert_eq!(Source::Tool.label(), "tool");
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
    fn the_bundled_tool_is_a_binary_for_this_platform() {
        let Some(bytes) = BUNDLED else {
            println!("SKIP this build has no bundled trinity-compat");
            return;
        };
        if cfg!(windows) {
            assert!(bytes.starts_with(b"MZ"), "a Windows build embeds a PE");
        } else {
            assert!(bytes.starts_with(b"\x7fELF"), "a Unix build embeds an ELF");
        }
    }

    #[test]
    fn the_bundled_tool_is_installed_once() {
        let Some(bytes) = BUNDLED else {
            println!("SKIP this build has no bundled trinity-compat");
            return;
        };
        let dir = std::env::temp_dir().join("emblemweave-compat-install");
        let _ = std::fs::remove_dir_all(&dir);
        let message = install_in(&dir, bytes).expect("the tool is written");
        assert!(message
            .unwrap_or_default()
            .starts_with("trinity-compat installed"));
        assert_eq!(std::fs::read(dir.join(exe_name())).unwrap(), bytes);
        // A second run finds the same bytes and writes nothing.
        assert!(install_in(&dir, bytes).unwrap().is_none());
        // A different copy is replaced, and the old one is not left behind.
        let message = install_in(&dir, b"MZ a newer build").expect("the tool is replaced");
        assert!(message
            .unwrap_or_default()
            .starts_with("trinity-compat updated"));
        assert_eq!(
            std::fs::read(dir.join(exe_name())).unwrap(),
            b"MZ a newer build"
        );
        assert!(!dir.join(format!("{}.old", exe_name())).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_tool_is_reported() {
        // Only meaningful when nothing else can answer.
        if tool().is_some() || crate::compat_runtime::module().is_some() {
            println!("SKIP a trinity-compat build or a runtime is available here");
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

    #[test]
    fn a_multi_platform_report_shows_host_selection_and_portability() {
        let text = r#"{
  "api_version": 1,
  "name": "dual",
  "platform": "native",
  "host_platform": "linux",
  "host_arch": "x64",
  "selected_artifact": "exefs/Dual.so",
  "status": "runtime-integration",
  "installable": true,
  "summary": "a code mod",
  "unsupported": [],
  "components": [
    {"kind": "exefs-code", "status": "runtime-integration", "detail": "a Linux shared object", "reason": "the runtime loads it at start",
     "files": ["exefs/Dual.so"], "platform": "linux", "arch": "x64", "binary_format": "elf64", "portability": "native-linux",
     "portability_reason": "ELF64 x64 shared object with nxmod_init", "selected": true}
  ],
  "binaries": [
    {"file": "exefs/Dual.so", "format": "elf64", "arch": "x64", "portability": "native-linux", "portability_reason": "ELF64 x64 shared object with nxmod_init",
     "compiler": "clang", "dependencies": ["libc.so.6"], "exports": ["nxmod_init"], "imports": [], "unsupported": [], "actions": []},
    {"file": "exefs/Dual.dll", "format": "pe32+", "arch": "x64", "portability": "shim-compatible", "portability_reason": "imports covered by the POSIX shim",
     "compiler": "msvc", "dependencies": ["KERNEL32.dll"], "exports": ["nxmod_init"], "imports": ["KERNEL32.dll!GetTickCount64"], "unsupported": [], "actions": ["recompile from source"]}
  ]
}"#;
        let report = parse_report(text).expect("the dual report parses");
        assert_eq!(report.host_platform, "linux");
        assert_eq!(report.host_arch, "x64");
        assert_eq!(report.selected_artifact, "exefs/Dual.so");
        assert_eq!(report.components.len(), 1);
        assert!(report.components[0].selected);
        assert_eq!(report.components[0].portability, "native-linux");
        assert_eq!(report.components[0].files, vec!["exefs/Dual.so"]);
        assert_eq!(report.binaries.len(), 2);
        assert_eq!(report.binaries[1].portability, "shim-compatible");
        assert_eq!(report.binaries[1].unsupported.len(), 0);
        let text = report.text();
        assert!(text.contains("host: linux/x64"), "{text}");
        assert!(text.contains("selected artifact: exefs/Dual.so"), "{text}");
        assert!(
            text.contains("binary exefs/Dual.dll: pe32+ x64, shim-compatible"),
            "{text}"
        );
        assert!(text.contains("dependencies: KERNEL32.dll"), "{text}");
    }
}
