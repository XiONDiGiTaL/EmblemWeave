//! Source-independent classification of a mod package.
//!
//! A package is classified from its files, never from where it came from: a
//! GameBanana download, a ZIP from a forum, a folder a user assembled and a
//! project built on this PC all go through this one function. It reads only
//! relative paths (`romfs/…`, `exefs/…`, `lib/…`, lower case) and a probe for a
//! code library's entry point, so the same rules run in EmblemWeave and in Trinity.
//!
//! The file is mirrored in Trinity's `integrations/launcher-plugins/mod_compat.rs`.
//! Keep the two copies identical; `tools/check_mod_compat.py` compares them.

/// Export names a code mod must carry. The runtime loads a native library
/// (`.dll` on Windows, `.so` on Linux) only when it exports one of these; a
/// library without one is not a code mod.
pub const DLL_ENTRY_POINTS: [&[u8]; 3] = [b"nxp_get_plugin", b"nxmod_init", b"nxmod_early"];

/// Patch formats the build applies to its own copy of `main`.
pub const PATCH_EXTENSIONS: [&str; 3] = ["ips", "ips32", "pchtxt"];

/// What one part of a package is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Game files the engine lays over its own (`romfs/…`).
    RomFs,
    /// Code the runtime loads (`exefs/*.dll`, `exefs/*.so`, `lib/*.so`, `exefs/*.sites`).
    Code,
    /// A patch the build applies (`exefs/*.ips`, `*.ips32`, `*.pchtxt`).
    Patch,
}

impl Part {
    pub fn label(self) -> &'static str {
        match self {
            Part::RomFs => "game files",
            Part::Code => "code",
            Part::Patch => "patch",
        }
    }
}

/// One recognized part of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    pub part: Part,
    pub files: usize,
    /// A short phrase for the preview: "519 game files", "Trinity.dll", "IPS32 for build DB93…".
    pub detail: String,
    /// This part needs the game built again before it takes effect.
    pub needs_build: bool,
}

/// What a package holds, and what cannot be installed from it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub components: Vec<Component>,
    /// The game build a patch names, when one does.
    pub build: Option<String>,
    /// Files that are not a supported part. They are never installed.
    pub unsupported: Vec<String>,
    /// What else the package holds (its own data, a README): kept as the mod's files.
    pub notes: Vec<String>,
}

impl Report {
    pub fn has(&self, part: Part) -> bool {
        self.components.iter().any(|c| c.part == part)
    }

    /// At least one part can be installed. A package with only unsupported
    /// files is refused, not installed as an empty mod.
    pub fn installable(&self) -> bool {
        !self.components.is_empty()
    }

    pub fn needs_build(&self) -> bool {
        self.components.iter().any(|c| c.needs_build)
    }

    /// The classification the Mods page shows.
    pub fn kind_label(&self) -> &'static str {
        match (
            self.has(Part::RomFs),
            self.has(Part::Code),
            self.has(Part::Patch),
        ) {
            (true, false, false) => "RomFS",
            (false, true, false) => "Code mod",
            (false, false, true) => "Patch",
            (false, false, false) => "Unknown",
            _ => "RomFS + code",
        }
    }

    /// One line for the preview: "RomFS + code: 519 game files, Trinity.dll".
    pub fn summary(&self) -> String {
        let parts: Vec<String> = self.components.iter().map(|c| c.detail.clone()).collect();
        if parts.is_empty() {
            return "nothing this launcher can install".to_string();
        }
        format!("{}: {}", self.kind_label(), parts.join(", "))
    }
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map(|(_, e)| e).unwrap_or("")
}

fn is_metadata(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    let low = base.to_ascii_lowercase();
    low == "plugin.json"
        || low == "emblemweave.json"
        || low == "mod.toml"
        || low.starts_with("readme")
        || low.starts_with("license")
        || low.starts_with("changelog")
        || low.ends_with(".md")
        || low.ends_with(".txt")
}

/// A build ID a patch file name carries: 32 or 40 hex digits.
pub fn build_from_name(name: &str) -> Option<String> {
    let stem = name.rsplit('/').next().unwrap_or(name);
    let stem = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(stem);
    let t = stem.trim().to_ascii_uppercase();
    ((t.len() == 32 || t.len() == 40) && t.chars().all(|c| c.is_ascii_hexdigit())).then_some(t)
}

/// The build a `.pchtxt` names in its `@nsobid-…` line.
pub fn build_from_pchtxt(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("@nsobid-") {
            let id = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_uppercase();
            // The NSO header field is 32 bytes, so a 64-digit ID may carry zero
            // padding after the 20-byte build ID; that padding is not part of it.
            let id = match id.split_at_checked(40) {
                Some((build, padding))
                    if padding.len() == 24 && padding.bytes().all(|b| b == b'0') =>
                {
                    build.to_string()
                }
                _ => id,
            };
            if (id.len() == 32 || id.len() == 40) && id.chars().all(|c| c.is_ascii_hexdigit()) {
                return Some(id);
            }
        }
    }
    None
}

/// A file the launcher never installs or runs, whatever folder it is in.
/// A valid code patch goes through the build's patcher instead.
pub fn is_executable(ext: &str) -> bool {
    matches!(
        ext,
        "exe" | "bat" | "cmd" | "com" | "msi" | "ps1" | "sh" | "py" | "js" | "elf" | "so" | "nro"
    )
}

/// Whether a native library exports a mod entry point. The export names are
/// ASCII in the export table or ELF dynamic string table, so a byte search
/// answers it without loading the library.
pub fn dll_has_entry(bytes: &[u8]) -> bool {
    DLL_ENTRY_POINTS
        .iter()
        .any(|n| bytes.windows(n.len()).any(|w| w == *n))
}

/// Classify a package from its relative paths. `dll_ok` is given the path of
/// each `exefs/*.dll`, `exefs/*.so` or `lib/*.so` and says whether it exports
/// a mod entry point.
pub fn classify(paths: &[String], dll_ok: &dyn Fn(&str) -> bool) -> Report {
    let mut report = Report::default();
    let (mut romfs, mut code, mut patches) = (0usize, 0usize, 0usize);
    let (mut dlls, mut sites, mut patch_detail) = (Vec::new(), 0usize, Vec::new());
    let mut builds: Vec<String> = Vec::new();
    for path in paths {
        let p = path.to_ascii_lowercase();
        if let Some(rel) = p.strip_prefix("romfs/") {
            romfs += 1;
            let _ = rel;
            continue;
        }
        let (rel, in_lib) = if let Some(rel) = p.strip_prefix("exefs/") {
            (rel, false)
        } else if let Some(rel) = p.strip_prefix("lib/") {
            (rel, true)
        } else {
            if !is_metadata(&p) {
                report
                    .notes
                    .push(format!("kept as the mod's own file: {path}"));
            }
            continue;
        };
        let ext = extension(rel);
        let is_library = (ext == "dll" && !in_lib) || ext == "so";
        if is_library {
            if dll_ok(path) {
                code += 1;
                dlls.push(rel.rsplit('/').next().unwrap_or(rel).to_string());
            } else {
                report.unsupported.push(format!(
                    "{path}: the library exports no mod entry point (nxp_get_plugin, nxmod_init or nxmod_early)"
                ));
            }
        } else if ext == "sites" && !in_lib {
            code += 1;
            sites += 1;
        } else if PATCH_EXTENSIONS.contains(&ext) {
            patches += 1;
            let format = match ext {
                "ips32" => "IPS32",
                "ips" => "IPS",
                _ => "PCHTXT",
            };
            let build = build_from_name(rel);
            if let Some(b) = &build {
                builds.push(b.clone());
            }
            patch_detail.push(match build {
                Some(b) => format!("{format} for build {b}"),
                None => format!("{format} patch"),
            });
        } else if ext == "nro" {
            report.unsupported.push(format!(
                "{path}: an NRO plugin runs only on an emulator's plugin loader"
            ));
        } else if is_executable(ext) {
            report.unsupported.push(format!(
                "{path}: an executable or script is never installed"
            ));
        } else {
            // A code mod's own settings or data, beside its DLL: copied with it.
            report.notes.push(format!("kept with the mod: {path}"));
        }
    }
    if romfs > 0 {
        report.components.push(Component {
            part: Part::RomFs,
            files: romfs,
            detail: format!("{romfs} game file{}", if romfs == 1 { "" } else { "s" }),
            needs_build: false,
        });
    }
    if code > 0 {
        let mut detail = Vec::new();
        if !dlls.is_empty() {
            detail.push(dlls.join(", "));
        }
        if sites > 0 {
            detail.push(format!(
                "{sites} hook-site file{}",
                if sites == 1 { "" } else { "s" }
            ));
        }
        report.components.push(Component {
            part: Part::Code,
            files: code,
            detail: detail.join(", "),
            needs_build: sites > 0,
        });
    }
    if patches > 0 {
        report.components.push(Component {
            part: Part::Patch,
            files: patches,
            detail: patch_detail.join(", "),
            needs_build: true,
        });
    }
    builds.sort();
    builds.dedup();
    match builds.len() {
        0 => {}
        1 => report.build = builds.pop(),
        _ => report.notes.push(format!(
            "the patches name several builds: {}",
            builds.join(", ")
        )),
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn yes(_: &str) -> bool {
        true
    }

    fn no(_: &str) -> bool {
        false
    }

    #[test]
    fn a_romfs_tree_is_a_data_mod() {
        let r = classify(
            &paths(&[
                "romfs/msg/usen/chapter.msbt.zst",
                "romfs/layout/textures/common.arc.zst",
            ]),
            &no,
        );
        assert_eq!(r.kind_label(), "RomFS");
        assert!(r.installable() && !r.needs_build());
        assert_eq!(r.components[0].files, 2);
        assert!(r.unsupported.is_empty());
    }

    #[test]
    fn a_dll_with_an_entry_point_is_a_code_mod() {
        let r = classify(&paths(&["exefs/trinity.dll"]), &yes);
        assert_eq!(r.kind_label(), "Code mod");
        assert!(r.installable() && !r.needs_build());
        assert_eq!(r.components[0].detail, "trinity.dll");
    }

    #[test]
    fn a_dll_without_an_entry_point_is_refused() {
        let r = classify(&paths(&["exefs/random.dll"]), &no);
        assert!(!r.installable(), "an arbitrary DLL is not a code mod");
        assert_eq!(r.kind_label(), "Unknown");
        assert!(r.unsupported[0].contains("no mod entry point"));
    }

    #[test]
    fn a_so_with_an_entry_point_is_a_code_mod() {
        let r = classify(&paths(&["exefs/trinity.so"]), &yes);
        assert_eq!(r.kind_label(), "Code mod");
        assert!(r.installable() && !r.needs_build());
        assert_eq!(r.components[0].detail, "trinity.so");
    }

    #[test]
    fn a_so_without_an_entry_point_is_refused() {
        let r = classify(&paths(&["exefs/random.so"]), &no);
        assert!(
            !r.installable(),
            "an arbitrary shared object is not a code mod"
        );
        assert_eq!(r.kind_label(), "Unknown");
        assert!(r.unsupported[0].contains("no mod entry point"));
    }

    #[test]
    fn a_lib_so_with_an_entry_point_is_a_code_mod() {
        let r = classify(&paths(&["lib/libTrinity.so"]), &yes);
        assert_eq!(r.kind_label(), "Code mod");
        assert!(r.installable() && !r.needs_build());
        assert_eq!(r.components[0].detail, "libtrinity.so");
    }

    #[test]
    fn hook_sites_are_code_that_needs_a_build() {
        let r = classify(&paths(&["exefs/mpr_testtools.sites"]), &no);
        assert_eq!(r.kind_label(), "Code mod");
        assert!(r.needs_build());
    }

    #[test]
    fn patches_name_their_build_and_need_a_build() {
        let r = classify(
            &paths(&["exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips"]),
            &no,
        );
        assert_eq!(r.kind_label(), "Patch");
        assert_eq!(
            r.build.as_deref(),
            Some("DB93B0125F4850601D61C3EDDE012F8EB2ECFE77")
        );
        assert!(r.needs_build());
        assert!(r.components[0].detail.contains("IPS for build"));
    }

    #[test]
    fn a_pchtxt_build_is_read_from_its_header() {
        let bytes = b"@nsobid-DB93B0125F4850601D61C3EDDE012F8EB2ECFE77\n@flag offset_shift 0x100\n";
        assert_eq!(
            build_from_pchtxt(bytes).as_deref(),
            Some("DB93B0125F4850601D61C3EDDE012F8EB2ECFE77")
        );
        let padded = format!(
            "@nsobid-DB93B0125F4850601D61C3EDDE012F8EB2ECFE77{}\n",
            "0".repeat(24)
        );
        assert_eq!(
            build_from_pchtxt(padded.as_bytes()).as_deref(),
            Some("DB93B0125F4850601D61C3EDDE012F8EB2ECFE77")
        );
        assert_eq!(build_from_pchtxt(b"@nsobid-xyz\n"), None);
    }

    #[test]
    fn a_combined_package_holds_both_parts() {
        let r = classify(
            &paths(&[
                "romfs/msg/usen/chapter.msbt.zst",
                "exefs/DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips",
            ]),
            &no,
        );
        assert_eq!(r.kind_label(), "RomFS + code");
        assert!(r.has(Part::RomFs) && r.has(Part::Patch));
        assert!(r.summary().starts_with("RomFS + code:"));
    }

    #[test]
    fn metadata_and_extras_are_not_unsupported() {
        let r = classify(
            &paths(&[
                "romfs/msg/usen/a.msbt.zst",
                "README.md",
                "plugin.json",
                "src/main.cpp",
            ]),
            &no,
        );
        assert!(r.installable());
        assert!(r.unsupported.is_empty());
        assert!(r.notes.iter().any(|n| n.contains("src/main.cpp")));
    }

    #[test]
    fn an_executable_or_script_is_never_a_mod_part() {
        let r = classify(
            &paths(&["exefs/setup.exe", "exefs/install.ps1", "exefs/plugin.nro"]),
            &yes,
        );
        assert!(!r.installable());
        assert_eq!(r.unsupported.len(), 3);
        assert!(r.unsupported.iter().any(|u| u.contains("NRO")));
    }

    #[test]
    fn a_code_mods_settings_are_kept_not_refused() {
        let r = classify(
            &paths(&["exefs/trinity.dll", "exefs/config.json", "exefs/quick.ini"]),
            &yes,
        );
        assert!(r.installable());
        assert!(r.unsupported.is_empty());
        assert_eq!(r.notes.len(), 2);
    }

    #[test]
    fn a_dll_entry_point_is_found_in_bytes() {
        assert!(dll_has_entry(b"\x00\x00nxp_get_plugin\x00\x00"));
        assert!(dll_has_entry(b"nxmod_init"));
        assert!(!dll_has_entry(b"some other export"));
    }
}
