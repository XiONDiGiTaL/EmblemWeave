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
//! One rule is the launcher's own, because it is a fact about this build and
//! not about the host platform: a code-mod DLL that imports `weavecore.dll`
//! cannot load, because this single-executable build ships no such DLL. Both
//! answer paths go through [`parse_report`], which adds that finding.
//!
//! A missing tool is reported, never guessed around: the page then says the
//! analysis is unavailable instead of inventing a second opinion.

use std::path::{Path, PathBuf};

/// The tool's name on disk.
pub const TOOL: &str = "trinity-compat";

/// The shared runtime DLL that upstream fefw-recomp release packages ship
/// beside `weavecore.exe`. This build links the runtime into `weavecore.exe`
/// (`WEAVECORE_RT_DLL=OFF`) and ships no such DLL, so a code-mod DLL that imports
/// it fails to load with Windows error 126 (`ERROR_MOD_NOT_FOUND`).
pub const UNSHIPPED_RUNTIME_DLL: &str = "weavecore.dll";

/// The runtime DLL name older EmblemWeave developer/player builds exported.
/// A player build stages a copy under this name too, so code mods compiled
/// against the legacy runtime continue to load without a rebuild.
pub const LEGACY_RUNTIME_DLL: &str = "fefw_rt.dll";

fn is_runtime_dll(name: &str) -> bool {
    name.eq_ignore_ascii_case(UNSHIPPED_RUNTIME_DLL)
        || name.eq_ignore_ascii_case(LEGACY_RUNTIME_DLL)
}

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

impl Binary {
    /// Whether the module needs [`UNSHIPPED_RUNTIME_DLL`]: the DLL name is in
    /// its import table (with or without a `!symbol` suffix) or its dependency
    /// list. Names compare without case, as Windows resolves them.
    pub fn imports_unshipped_runtime(&self) -> bool {
        let names = |s: &str| {
            let name = s.split('!').next().unwrap_or("").trim();
            is_runtime_dll(name)
        };
        self.imports.iter().any(|i| names(i)) || self.dependencies.iter().any(|d| names(d))
    }

    /// Whether the module is a code-mod library the runtime loads on Windows:
    /// a `.dll` directly in the package's `exefs/` folder.
    pub fn is_exefs_dll(&self) -> bool {
        let file = normalized_path(&self.file);
        let Some(rest) = file.strip_prefix("exefs/") else {
            return false;
        };
        !rest.is_empty() && rest.ends_with(".dll") && !rest.contains('/')
    }
}

fn normalized_path(file: &str) -> String {
    file.replace('\\', "/").to_ascii_lowercase()
}

/// Whether the PE image at `path` names [`UNSHIPPED_RUNTIME_DLL`] in its
/// import table. A missing, unreadable or non-PE file returns false.
pub fn pe_imports_unshipped_runtime(path: &Path) -> bool {
    check_pe_imports(path).unwrap_or(false)
}

/// Read only the parts of a PE image an import check needs: the DOS and PE
/// headers, the section table, the import descriptors and their DLL names.
fn check_pe_imports(path: &Path) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut read = |offset: u64, size: usize| -> Option<Vec<u8>> {
        if offset.checked_add(size as u64)? > len {
            return None;
        }
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut buf = vec![0u8; size];
        file.read_exact(&mut buf).ok()?;
        Some(buf)
    };
    let le16 = |b: &[u8], o: usize| -> Option<u16> {
        let b = b.get(o..o + 2)?;
        Some(u16::from_le_bytes([b[0], b[1]]))
    };
    let le32 = |b: &[u8], o: usize| -> Option<u32> {
        let b = b.get(o..o + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let dos = read(0, 0x40)?;
    if &dos[0..2] != b"MZ" {
        return Some(false);
    }
    let pe = u64::from(le32(&dos, 0x3c)?);
    let coff = read(pe, 24)?; // "PE\0\0" and the COFF header
    if &coff[0..4] != b"PE\0\0" {
        return Some(false);
    }
    let sections = usize::from(le16(&coff, 6)?);
    let optional_size = usize::from(le16(&coff, 20)?);
    if sections == 0 || sections > 256 || optional_size < 2 {
        return Some(false);
    }
    let optional = read(pe + 24, optional_size.min(0x1000))?;
    let dirs = match le16(&optional, 0)? {
        0x10b => 96,
        0x20b => 112,
        _ => return Some(false),
    };
    let import_rva = le32(&optional, dirs + 8)?;
    if import_rva == 0 {
        return Some(false);
    }
    let table = read(pe + 24 + optional_size as u64, sections.checked_mul(40)?)?;
    let rva_to_offset = |rva: u32, span: u32| -> Option<u64> {
        for i in 0..sections {
            let s = table.get(i * 40..(i + 1) * 40)?;
            let virtual_size = le32(s, 8)?;
            let virtual_address = le32(s, 12)?;
            let raw_size = le32(s, 16)?;
            let raw_ptr = le32(s, 20)?;
            let mapped = virtual_size.max(raw_size);
            if rva < virtual_address || rva - virtual_address >= mapped {
                continue;
            }
            let delta = rva - virtual_address;
            if delta.checked_add(span)? > raw_size {
                return None;
            }
            return Some(u64::from(raw_ptr) + u64::from(delta));
        }
        None
    };
    let mut descriptor = rva_to_offset(import_rva, 20)?;
    for _ in 0..4096 {
        let d = read(descriptor, 20)?;
        let name_rva = le32(&d, 12)?;
        if name_rva == 0 {
            break;
        }
        if let Some(name_offset) = rva_to_offset(name_rva, 1) {
            let size = len.saturating_sub(name_offset).min(256) as usize;
            if size > 0 {
                if let Some(raw) = read(name_offset, size) {
                    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                    if is_runtime_dll(&String::from_utf8_lossy(&raw[..end])) {
                        return Some(true);
                    }
                }
            }
        }
        descriptor = descriptor.checked_add(20)?;
    }
    Some(false)
}

/// A minimal PE32+ DLL image with an import table naming `dlls`, for tests.
#[cfg(test)]
pub(crate) fn test_pe(dlls: &[&str]) -> Vec<u8> {
    const PE: usize = 0x40;
    const OPT: usize = PE + 24;
    const OPT_SIZE: usize = 0xf0;
    const SECTION: usize = OPT + OPT_SIZE;
    const RAW: usize = 0x200;
    let mut b = vec![0u8; RAW + 0x1000];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3c..0x40].copy_from_slice(&(PE as u32).to_le_bytes());
    b[PE..PE + 4].copy_from_slice(b"PE\0\0");
    b[PE + 4..PE + 6].copy_from_slice(&0x8664u16.to_le_bytes());
    b[PE + 6..PE + 8].copy_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    b[PE + 20..PE + 22].copy_from_slice(&(OPT_SIZE as u16).to_le_bytes());
    b[PE + 22..PE + 24].copy_from_slice(&0x2022u16.to_le_bytes()); // executable DLL
    b[OPT..OPT + 2].copy_from_slice(&0x20bu16.to_le_bytes()); // PE32+
    let import_size = (dlls.len() as u32 + 1) * 20;
    b[OPT + 112 + 8..OPT + 112 + 12].copy_from_slice(&0x2000u32.to_le_bytes());
    b[OPT + 112 + 12..OPT + 112 + 16].copy_from_slice(&import_size.to_le_bytes());
    b[SECTION..SECTION + 8].copy_from_slice(b".rdata\0\0");
    b[SECTION + 8..SECTION + 12].copy_from_slice(&0x1000u32.to_le_bytes());
    b[SECTION + 12..SECTION + 16].copy_from_slice(&0x2000u32.to_le_bytes());
    b[SECTION + 16..SECTION + 20].copy_from_slice(&0x1000u32.to_le_bytes());
    b[SECTION + 20..SECTION + 24].copy_from_slice(&(RAW as u32).to_le_bytes());
    let mut name = RAW + 20 * (dlls.len() + 1) + 16;
    for (i, dll) in dlls.iter().enumerate() {
        let d = RAW + i * 20;
        let rva = (0x2000 + (name - RAW)) as u32;
        b[d + 12..d + 16].copy_from_slice(&rva.to_le_bytes());
        b[name..name + dll.len()].copy_from_slice(dll.as_bytes());
        name += dll.len() + 1;
    }
    b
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
    /// Whether this build ships `weavecore.dll` beside `weavecore.exe` (a player build). Then a code-mod DLL that imports
    /// that DLL can load, unlike on a single-executable developer build that links the runtime inside `weavecore.exe`.
    pub runtime_dll_shipped: bool,
    /// Who answered. [`analyze`] sets it; the JSON document itself does not
    /// carry it.
    pub source: Source,
}

impl Report {
    /// Files of the code-mod DLLs this host would load whose import table
    /// needs [`UNSHIPPED_RUNTIME_DLL`]. A DLL left out for another platform
    /// (a package that also carries a Linux `.so`) is not counted.
    pub fn unshipped_runtime_dlls(&self) -> Vec<&str> {
        if self.runtime_dll_shipped {
            return Vec::new();
        }
        self.binaries
            .iter()
            .filter(|b| b.is_exefs_dll() && b.imports_unshipped_runtime() && self.loaded_on_host(b))
            .map(|b| b.file.as_str())
            .collect()
    }

    /// Whether at least one code-mod DLL this host would load needs
    /// [`UNSHIPPED_RUNTIME_DLL`].
    pub fn needs_unshipped_runtime_dll(&self) -> bool {
        !self.unshipped_runtime_dlls().is_empty()
    }

    /// Whether the host loads this module: it is the selected artifact, or a
    /// file of a selected component. An answer without selection data falls
    /// back to the host platform (Windows, or one that did not say).
    fn loaded_on_host(&self, b: &Binary) -> bool {
        let file = normalized_path(&b.file);
        let selected_artifact = normalized_path(&self.selected_artifact);
        if !selected_artifact.is_empty() && file == selected_artifact {
            return true;
        }
        let mut any_selection = !selected_artifact.is_empty();
        let mut listed = false;
        for c in &self.components {
            if !c.selected || c.files.is_empty() {
                continue;
            }
            any_selection = true;
            if c.files.iter().any(|f| normalized_path(f) == file) {
                listed = true;
            }
        }
        if listed {
            return true;
        }
        if any_selection {
            return false;
        }
        let host = self.host_platform.to_ascii_lowercase();
        host.is_empty() || host == "windows"
    }

    /// Add what only this launcher knows: this build links the runtime into
    /// `weavecore.exe` and ships no `weavecore.dll`, so a code-mod DLL that imports
    /// it cannot be used on the Windows host.
    fn add_unshipped_runtime_dlls(&mut self) {
        let files: Vec<String> = self
            .unshipped_runtime_dlls()
            .into_iter()
            .map(str::to_string)
            .collect();
        for file in files.into_iter().rev() {
            let prefix = format!("{file}: ");
            let prefix_low = prefix.to_ascii_lowercase();
            let already = self.unsupported.iter().any(|u| {
                let low = u.to_ascii_lowercase();
                low.starts_with(&prefix_low) && low.contains(UNSHIPPED_RUNTIME_DLL)
            });
            if !already {
                // First, so the review and `--compat` name the launcher's own
                // finding before Trinity's other unsupported files.
                self.unsupported.insert(
                    0,
                    format!(
                        "{prefix}imports {UNSHIPPED_RUNTIME_DLL}, which this single-executable build does not ship (the runtime is inside weavecore.exe); the DLL cannot load (Windows error 126)"
                    ),
                );
            }
        }
    }

    /// A player build copies `weavecore.dll` beside `weavecore.exe`, so a code mod that imports it is compatible: undo the
    /// single-executable finding and remember that the DLL ships.
    pub fn mark_runtime_shipped(&mut self) {
        self.runtime_dll_shipped = true;
        self.unsupported.retain(|u| {
            let low = u.to_ascii_lowercase();
            !(low.contains(UNSHIPPED_RUNTIME_DLL) && low.contains("does not ship"))
        });
    }

    /// The status in the words a player reads, not the tool's own token.
    pub fn label(&self) -> &'static str {
        if self.needs_unshipped_runtime_dll() {
            return "its code cannot be used";
        }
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
        if self.needs_unshipped_runtime_dll() {
            return "unsupported on this host";
        }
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
    let mut report = if let Some(module) = crate::compat_runtime::module() {
        if let Some(report) = crate::compat_runtime::report(&module, path, host_build) {
            report
        } else {
            own_report(path, host_build)?
        }
    } else {
        own_report(path, host_build)?
    };
    if crate::engine::root().is_some_and(|root| crate::player_build::runtime(&root).is_some()) {
        report.mark_runtime_shipped();
    }
    Ok(report)
}

/// The bundled tool's answer, marked as coming from the tool.
fn own_report(path: &Path, host_build: Option<&str>) -> Result<Report, String> {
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
        runtime_dll_shipped: false,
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
    report.add_unshipped_runtime_dlls();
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

    /// Firebird's Weave (issue #151): G0.dll imports weavecore.dll, which this
    /// single-executable build does not ship. Trinity's generic answer still
    /// says the package can be installed and needs a build; the launcher must
    /// show the code as unsupported instead.
    const RUNTIME_DLL_REPORT: &str = r#"{
  "api_version": 1,
  "name": "fefw_hn406_mod_10005_recomp",
  "platform": "switch",
  "host_platform": "windows",
  "host_arch": "x64",
  "selected_artifact": "",
  "status": "build-integration",
  "installable": true,
  "summary": "hook sites + 1 game file (1 part cannot be used)",
  "unsupported": ["exefs/G0.dll: imports Windows desktop/COM/graphics DLLs that the POSIX shim does not provide: SHELL32.dll, USER32.dll"],
  "components": [
    {"kind": "exefs-code", "status": "unsupported", "reason": "imports Windows desktop/COM/graphics DLLs that the POSIX shim does not provide: SHELL32.dll, USER32.dll",
     "files": ["exefs/G0.dll"], "platform": "windows", "arch": "x64", "binary_format": "pe32+", "portability": "blocked-windows-specific", "selected": true},
    {"kind": "hook-sites", "status": "build-integration", "reason": "hook addresses belong to the original executable and must be mapped while the host builds",
     "files": ["exefs/G0.sites"], "selected": true},
    {"kind": "romfs", "status": "direct", "reason": "a RomFS overlay is installed as it is", "files": ["romfs/GameData/Person.bin"], "selected": true}
  ],
  "binaries": [
    {"file": "exefs/G0.dll", "format": "pe32+", "arch": "x64", "portability": "blocked-windows-specific",
     "portability_reason": "imports Windows desktop/COM/graphics DLLs that the POSIX shim does not provide: SHELL32.dll, USER32.dll",
     "compiler": "", "dependencies": ["weavecore.dll", "SHELL32.dll", "bcrypt.dll", "USER32.dll", "KERNEL32.dll"],
     "exports": ["nxmod_early", "nxmod_init"], "imports": ["weavecore.dll!call_indirect", "SHELL32.dll!CommandLineToArgvW"],
     "unsupported": ["imports Windows desktop/COM/graphics DLLs that the POSIX shim does not provide: SHELL32.dll, USER32.dll"], "actions": []}
  ]
}"#;

    #[test]
    fn a_dll_that_imports_fefw_rt_is_unsupported_on_this_build() {
        let report = parse_report(RUNTIME_DLL_REPORT).expect("the report parses");
        assert_eq!(report.unshipped_runtime_dlls(), vec!["exefs/G0.dll"]);
        assert_eq!(report.state_label(), "unsupported on this host");
        assert_eq!(report.label(), "its code cannot be used");
        // Trinity's installable flag stays: its RomFS still installs, so
        // `--compat` keeps exit 0 and the label names the code, not the package.
        assert!(report.installable);
        let lines: Vec<&String> = report
            .unsupported
            .iter()
            .filter(|u| u.contains("weavecore.dll"))
            .collect();
        assert_eq!(
            lines.len(),
            1,
            "one added line, no duplicate: {:?}",
            report.unsupported
        );
        let line = lines[0];
        assert!(
            report.unsupported[0].contains("weavecore.dll"),
            "the launcher's line comes first: {:?}",
            report.unsupported
        );
        assert!(line.starts_with("exefs/G0.dll: "), "{line}");
        assert!(
            line.contains("this single-executable build does not ship"),
            "{line}"
        );
        assert!(line.contains("Windows error 126"), "{line}");
        let text = report.text();
        assert!(
            text.contains("fefw_hn406_mod_10005_recomp: its code cannot be used"),
            "{text}"
        );
        assert!(
            text.contains("weavecore.dll, which this single-executable build does not ship"),
            "{text}"
        );
    }

    #[test]
    fn an_unselected_windows_dll_is_not_flagged_on_linux() {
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
    {"kind": "exefs-code", "status": "runtime-integration", "reason": "the runtime loads it at start",
     "files": ["exefs/Dual.so"], "platform": "linux", "arch": "x64", "binary_format": "elf64", "portability": "native-linux",
     "portability_reason": "ELF64 x64 shared object with nxmod_init", "selected": true},
    {"kind": "exefs-code", "status": "direct", "reason": "kept for other platforms; linux/x64 selects another artifact",
     "files": ["exefs/Dual.dll"], "platform": "windows", "arch": "x64", "binary_format": "pe32+", "portability": "native-port-required",
     "portability_reason": "Windows DLL kept for other platforms", "selected": false}
  ],
  "binaries": [
    {"file": "exefs/Dual.so", "format": "elf64", "arch": "x64", "portability": "native-linux", "portability_reason": "ELF64 x64 shared object with nxmod_init",
     "compiler": "clang", "dependencies": ["libc.so.6"], "exports": ["nxmod_init"], "imports": [], "unsupported": [], "actions": []},
    {"file": "exefs/Dual.dll", "format": "pe32+", "arch": "x64", "portability": "native-port-required", "portability_reason": "Windows DLL kept for other platforms",
     "compiler": "msvc", "dependencies": ["weavecore.dll", "KERNEL32.dll"], "exports": ["nxmod_init"], "imports": ["weavecore.dll!call_indirect"], "unsupported": [], "actions": []}
  ]
}"#;
        let report = parse_report(text).expect("the dual report parses");
        assert!(report.unshipped_runtime_dlls().is_empty());
        assert!(report.unsupported.is_empty());
        assert_eq!(report.state_label(), "compatible with runtime");
        assert_eq!(report.label(), "needs the runtime");
    }

    #[test]
    fn a_player_build_that_ships_fefw_rt_allows_code_mods_that_import_it() {
        let mut report = parse_report(RUNTIME_DLL_REPORT).expect("the report parses");
        assert!(report.needs_unshipped_runtime_dll());
        report.mark_runtime_shipped();
        assert!(report.unshipped_runtime_dlls().is_empty());
        assert!(!report.needs_unshipped_runtime_dll());
        assert!(!report
            .unsupported
            .iter()
            .any(|u| u.contains("weavecore.dll")));
        // Other findings about the same DLL stay: only the runtime-DLL line is withdrawn.
        assert!(report.unsupported.iter().any(|u| u.contains("SHELL32.dll")));
    }

    #[test]
    fn only_loaded_exefs_dlls_that_name_fefw_rt_are_flagged() {
        let binary = |file: &str, imports: &[&str], dependencies: &[&str]| Binary {
            file: file.into(),
            imports: imports.iter().map(|s| s.to_string()).collect(),
            dependencies: dependencies.iter().map(|s| s.to_string()).collect(),
            ..Binary::default()
        };
        let report = Report {
            host_platform: "windows".into(),
            binaries: vec![
                binary("exefs/Upper.dll", &["FEFW_RT.DLL!call_indirect"], &[]),
                binary("lib/Other.dll", &["weavecore.dll!call_indirect"], &[]),
                binary(
                    "exefs/sub/Nested.dll",
                    &["weavecore.dll!call_indirect"],
                    &[],
                ),
                binary("exefs/Dep.dll", &[], &["weavecore.dll"]),
                binary(
                    "exefs/Clean.dll",
                    &["KERNEL32.dll!CloseHandle"],
                    &["KERNEL32.dll"],
                ),
                binary("exefs/Linux.so", &["weavecore.dll!call_indirect"], &[]),
            ],
            ..Report::default()
        };
        assert_eq!(
            report.unshipped_runtime_dlls(),
            vec!["exefs/Upper.dll", "exefs/Dep.dll"]
        );
        // An answer without selection data falls back to the host platform.
        let mut bare = report.clone();
        bare.components.clear();
        bare.selected_artifact.clear();
        bare.binaries = vec![binary(
            "exefs/Mod.dll",
            &["weavecore.dll!call_indirect"],
            &[],
        )];
        assert!(bare.needs_unshipped_runtime_dll());
        bare.host_platform = "linux".into();
        assert!(!bare.needs_unshipped_runtime_dll());
    }

    #[test]
    fn the_pe_reader_finds_the_runtime_dll_in_the_import_table() {
        let dir = std::env::temp_dir().join(format!("emblemweave-pe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        assert!(pe_imports_unshipped_runtime(&write(
            "needs.dll",
            &test_pe(&["weavecore.dll"])
        )));
        assert!(pe_imports_unshipped_runtime(&write(
            "upper.dll",
            &test_pe(&["KERNEL32.dll", "FEFW_RT.DLL"])
        )));
        assert!(!pe_imports_unshipped_runtime(&write(
            "clean.dll",
            &test_pe(&["KERNEL32.dll"])
        )));
        assert!(!pe_imports_unshipped_runtime(&write(
            "text.dll",
            b"MZ not a PE image"
        )));
        assert!(!pe_imports_unshipped_runtime(&dir.join("missing.dll")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
