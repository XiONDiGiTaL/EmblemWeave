//! Hook sites from mods.
//!
//! A code mod (a DLL in a mod's `exefs/`, the engine's `runtime/include/nxrt/mod_api.h`) can only hook an instruction the game
//! was lifted with as a site. A mod that needs sites of its own lists them in `exefs/<any name>.sites`, in the syntax of the
//! engine's `recomp/games/fortunesweave/main.sites`, with only the kinds that add a call into the runtime (`inline`, `midhook`,
//! `entryhook`) and one `@nsobid <main build ID>` line, so sites for another version of the game are left out:
//!
//! ```text
//! @nsobid DB93B0125F4850601D61C3EDDE012F8EB2ECFE77
//! midhook 0x7100e1d03c      # comment
//! ```
//!
//! Before the game code is compiled, the build merges `main.sites` with the installed mods' sites (switched-off mods included:
//! a site with no hook attached only passes through, so switching a mod needs no rebuild) and hands the list to the engine
//! (`WEAVECORE_SITES`). The list is rewritten only when it changes, and the engine lifts `main` again exactly then. The game build
//! puts the list it was lifted with next to `weavecore.exe` as `weavecore.sites`, which is how [`stale`] tells that installed mods
//! need the game built again, and what the runtime checks hooks against.

use std::path::{Path, PathBuf};

const MAIN_BASE: u64 = 0x71_0000_0000;
const NEXT_MODULE: u64 = 0x75_0000_0000;
const KINDS: [&str; 3] = ["inline", "midhook", "entryhook"];

/// One site a mod adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    /// `<mod>/exefs/<file>:<line>`, for messages.
    pub from: String,
    pub kind: String,
    pub addr: u64,
}

/// The engine's own site list.
pub fn base_list(root: &Path) -> PathBuf {
    root.join("recomp")
        .join("games")
        .join("fortunesweave")
        .join("main.sites")
}

/// Where the merged list goes (a fixed path, so the engine's cache keeps pointing at it).
pub fn merged_path(root: &Path) -> PathBuf {
    root.join("work")
        .join("build")
        .join("weavecore-mod-sites")
        .join("main.sites")
}

/// The list the built game was lifted with (`weavecore.sites` next to `weavecore.exe`).
pub fn built_list(root: &Path) -> PathBuf {
    let exe = crate::engine::game_exe(root);
    let new = exe.with_file_name("weavecore.sites");
    let legacy = exe.with_file_name("fefw.sites");
    if !new.is_file() && legacy.is_file() {
        legacy
    } else {
        new
    }
}

/// Write the built game's marker from the list this build was handed, after the build succeeded. The game build's CMake
/// copies it at configure time from the lifted libraries' folder, which is not the folder a short-path or external
/// recompile writes its merged list into: the copy then describes the previous build and the pages keep asking for a
/// rebuild that already happened (GameBanana 743476). The list handed to `WEAVECORE_SITES` is the one the lift reads, so it is
/// written once more beside the executable that was just built.
///
/// The marker names the main build it was lifted for (`@nsobid <build ID>`) when the list does not. The runtime reads
/// `weavecore.sites` to check code mods' hooks, and uses that line to tell which of a mod's `.sites` files belong to this
/// build: a mod that ships one list per game build (the RNC pack carries lists for two) would otherwise have the other
/// build's addresses counted as missing and be reported as "its hooks will not run" on every start.
pub fn stamp(root: &Path, list: &Path) -> Result<(), String> {
    let text = std::fs::read(list).map_err(|e| format!("{}: {e}", list.display()))?;
    let names_build = String::from_utf8_lossy(&text).lines().any(|l| {
        l.split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .next()
            .is_some_and(|t| t.eq_ignore_ascii_case("@nsobid"))
    });
    let mut want = Vec::with_capacity(text.len() + 64);
    if !names_build {
        if let Some(bid) = main_build_id(root) {
            want.extend_from_slice(format!("@nsobid {bid}\n").as_bytes());
        }
    }
    want.extend_from_slice(&text);
    let to = built_list(root);
    if std::fs::read(&to).ok().as_deref() == Some(want.as_slice()) {
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    std::fs::write(&to, &want).map_err(|e| format!("{}: {e}", to.display()))
}

/// The first 0x100 bytes of the prepared ExeFS's `main` (its NSO header). The
/// Mods page's hook-site checks run on every rescan and only need the header;
/// reading the whole ~35 MB file each time made the rescan hitch.
fn main_header(root: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let f = std::fs::File::open(crate::engine::lifted_main(root)).ok()?;
    let mut data = Vec::with_capacity(0x100);
    f.take(0x100).read_to_end(&mut data).ok()?;
    Some(data)
}

/// main's build ID from the prepared ExeFS (the NSO header's 32 bytes at 0x40), as upper-case hex without trailing zeros.
pub fn main_build_id(root: &Path) -> Option<String> {
    let data = main_header(root)?;
    let id = data.get(0x40..0x60)?;
    let hex: String = id.iter().map(|b| format!("{b:02X}")).collect();
    Some(hex.trim_end_matches('0').to_string()).filter(|h| !h.is_empty())
}

/// An `@nsobid` against main's build ID: a prefix of it, the rest zeros (as Atmosphere and the `.pchtxt` format match them).
pub fn bid_matches(text: &str, build_id: &str) -> bool {
    let t = text.trim().to_ascii_uppercase();
    let mut full = build_id.to_ascii_uppercase();
    while full.len() < 64 {
        full.push('0');
    }
    if t.len() < 16 || t.len() > 64 || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    full.starts_with(&t) && full[t.len()..].chars().all(|c| c == '0')
}

/// Parses one `.sites` file: its `@nsobid` and its sites, checked for kind and address.
pub fn parse(text: &str, from: &str) -> Result<(Option<String>, Vec<Site>), String> {
    let mut bid = None;
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let ln = n + 1;
        let t: Vec<&str> = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        if t.is_empty() {
            continue;
        }
        if t[0].eq_ignore_ascii_case("@nsobid") {
            if t.len() != 2 {
                return Err(format!("{from}:{ln}: @nsobid takes one build ID"));
            }
            bid = Some(t[1].to_string());
            continue;
        }
        if !KINDS.contains(&t[0]) {
            return Err(format!(
                "{from}:{ln}: \"{}\" is not a site a mod can add ({})",
                t[0],
                KINDS.join(", ")
            ));
        }
        let addr = (t.len() == 2)
            .then(|| {
                u64::from_str_radix(t[1].trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
            })
            .flatten()
            .ok_or_else(|| format!("{from}:{ln}: expected \"<kind> <guest address in hex>\""))?;
        if addr % 4 != 0 || !(MAIN_BASE..NEXT_MODULE).contains(&addr) {
            return Err(format!("{from}:{ln}: 0x{addr:x} is not an instruction address in main (main is at 0x{MAIN_BASE:x})"));
        }
        out.push(Site {
            from: format!("{from}:{ln}"),
            kind: t[0].to_string(),
            addr,
        });
    }
    Ok((bid, out))
}

/// The sites every mod in `mods` adds for main build `build_id`, switched-off mods included. A mod's `exefs` may sit up to
/// three folders deep, as the Mods page finds it.
pub fn collect(mods: &Path, build_id: &str) -> Result<Vec<Site>, String> {
    collect_from(&crate::mods::list(mods), build_id)
}

/// The same collection when the caller already has the installed list, so a
/// page does not walk every mod tree again just to read its `.sites` files.
pub fn collect_from(installed: &[crate::mods::Mod], build_id: &str) -> Result<Vec<Site>, String> {
    collect_for(installed, build_id, &std::collections::BTreeSet::new())
}

/// [`collect_from`], except that a site of a switched-off mod yields to an active ExeFS patch that writes the
/// instruction at the site's address (`dropped` holds those main addresses, from `patches::patched_words`). A patch
/// record and a site on one instruction cannot be combined; a mod that is switched off is not part of the active
/// configuration, so the patch wins and that site is left out of the build. Switching the mod on again makes its site
/// conflict again (the build refuses), and removing the patch brings the site back on the next build.
fn collect_for(
    installed: &[crate::mods::Mod],
    build_id: &str,
    dropped: &std::collections::BTreeSet<u64>,
) -> Result<Vec<Site>, String> {
    let mut out = Vec::new();
    for m in installed {
        // A mod whose Windows DLL needs the runtime DLL this build does not ship
        // cannot load: its hook sites would only lengthen the build for nothing.
        if crate::mods::uses_unshipped_runtime_dll(&m.path) {
            continue;
        }
        for exefs in crate::mods::exefs_dirs(&m.path) {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&exefs)
                .map(|d| {
                    d.flatten()
                        .map(|e| e.path())
                        .filter(|p| has_ext(p, "sites"))
                        .collect()
                })
                .unwrap_or_default();
            files.sort();
            for f in files {
                let from = format!(
                    "{}/exefs/{}",
                    m.name,
                    f.file_name().unwrap_or_default().to_string_lossy()
                );
                let text = std::fs::read_to_string(&f).map_err(|e| format!("{from}: {e}"))?;
                let (bid, sites) = parse(&text, &from)?;
                let bid = bid.ok_or_else(|| {
                    format!(
                        "{from} has no @nsobid line (the build ID of the main its sites are for)"
                    )
                })?;
                if bid_matches(&bid, build_id) {
                    out.extend(
                        sites
                            .into_iter()
                            .filter(|s| m.enabled || !dropped.contains(&s.addr)),
                    );
                }
            }
        }
    }
    Ok(out)
}

/// The instruction words the active ExeFS patches write, as main addresses, from the installed mods and the prepared
/// `main`: the same inputs `patches::inspect` reads, so the hook-site checks and the build see one active set.
fn active_patch_words(
    root: &Path,
    installed: &[crate::mods::Mod],
) -> std::collections::BTreeSet<u64> {
    let main = crate::engine::lifted_main(root);
    let size = std::fs::metadata(&main).ok().map(|m| m.len());
    // `patches::main_build_id`, not `sites::main_build_id`: the build checks patch file names against the 40-hex ID
    // exactly as `patches::inspect` does, and a trimmed ID would refuse a patch for this build.
    let ins = crate::patches::inspect_list(installed, crate::patches::main_build_id(&main), size);
    crate::patches::patched_words(&ins, &main)
        .into_iter()
        .collect()
}

/// One build-log line for each site a switched-off mod owns and an active ExeFS patch overrides. The patch wins over a
/// mod that is off; this makes it visible instead of leaving the mod's hooks silently absent from the build.
pub fn left_out_for_patches(root: &Path, installed: &[crate::mods::Mod]) -> Vec<String> {
    let words = active_patch_words(root, installed);
    if words.is_empty() {
        return Vec::new();
    }
    let Some(bid) = main_build_id(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in installed
        .iter()
        .filter(|m| !m.enabled && !crate::mods::uses_unshipped_runtime_dll(&m.path))
    {
        for exefs in crate::mods::exefs_dirs(&m.path) {
            for f in sites_files(&exefs) {
                let from = format!(
                    "{}/exefs/{}",
                    m.name,
                    f.file_name().unwrap_or_default().to_string_lossy()
                );
                let Ok(text) = std::fs::read_to_string(&f) else {
                    continue;
                };
                let Ok((Some(b), sites)) = parse(&text, &from) else {
                    continue;
                };
                if !bid_matches(&b, &bid) {
                    continue;
                }
                for s in sites {
                    if words.contains(&s.addr) {
                        out.push(format!(
                            "mod '{}' is switched off: its {} site 0x{:x} ({}) is left out of this build because an active ExeFS patch writes that instruction",
                            m.name, s.kind, s.addr, s.from
                        ));
                    }
                }
            }
        }
    }
    out
}

/// Every instruction site a lift of main uses: the engine's `main.sites` (all kinds except `noinline`, which does not hook or
/// patch an instruction) plus the sites the installed mods add for this build. ExeFS patches must not write any instruction
/// one of these sites names: the lifted hook or site was made for the unpatched instruction. A missing base list is skipped
/// (a test fixture or an incomplete checkout); a malformed mod `.sites` file is returned as the build's own error.
pub fn conflict_sites(root: &Path, mods: &Path) -> Result<Vec<crate::patches::SiteRef>, String> {
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(base_list(root)) {
        for line in text.lines() {
            let t: Vec<&str> = line
                .split('#')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            if t.len() < 2 || t[0].eq_ignore_ascii_case("@nsobid") || t[0] == "noinline" {
                continue;
            }
            if let Ok(addr) =
                u64::from_str_radix(t[1].trim_start_matches("0x").trim_start_matches("0X"), 16)
            {
                out.push(crate::patches::SiteRef {
                    kind: t[0].to_string(),
                    addr,
                    from: "main.sites".into(),
                });
            }
        }
    }
    let bid =
        main_build_id(root).ok_or("main's build ID cannot be read from game\\dump\\exefs\\main")?;
    let installed = crate::mods::list(mods);
    let dropped = active_patch_words(root, &installed);
    for s in collect_for(&installed, &bid, &dropped)? {
        out.push(crate::patches::SiteRef {
            kind: s.kind,
            addr: s.addr,
            from: s.from,
        });
    }
    Ok(out)
}

fn has_ext(p: &Path, ext: &str) -> bool {
    p.is_file()
        && p.extension()
            .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(ext))
}

/// Every `.sites` file directly in an `exefs` folder, by name.
fn sites_files(exefs: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(exefs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| has_ext(p, "sites"))
        .collect();
    files.sort();
    files
}

/// A mod's `.sites` list that this build cannot use because it was written for another game build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrongBuild {
    /// `<mod>/exefs/<file>`, for the message.
    pub from: String,
    /// The `@nsobid` the list names.
    pub build: String,
}

/// The mods whose hook sites are all for a game build other than `build_id`.
///
/// `collect_from` leaves those lists out, which is right (a site from another build is at no instruction this one has),
/// but leaving them out silently is how a mod installs, enables, rebuilds and then does nothing in game. A mod that also
/// carries a list for this build is not reported: the older lists beside it are normal.
pub fn wrong_build_for(installed: &[crate::mods::Mod], build_id: &str) -> Vec<WrongBuild> {
    let mut out = Vec::new();
    for m in installed {
        // A mod whose DLL cannot load needs no hook-site advice either.
        if crate::mods::uses_unshipped_runtime_dll(&m.path) {
            continue;
        }
        let mut matched = false;
        let mut others = Vec::new();
        for exefs in crate::mods::exefs_dirs(&m.path) {
            for f in sites_files(&exefs) {
                let from = format!(
                    "{}/exefs/{}",
                    m.name,
                    f.file_name().unwrap_or_default().to_string_lossy()
                );
                let Ok(text) = std::fs::read_to_string(&f) else {
                    continue;
                };
                let Ok((Some(bid), _)) = parse(&text, &from) else {
                    continue;
                };
                if bid_matches(&bid, build_id) {
                    matched = true;
                } else {
                    others.push(WrongBuild { from, build: bid });
                }
            }
        }
        if !matched {
            out.extend(others);
        }
    }
    out
}

/// One line naming a mod whose hook sites are for another game build, for the pages and the build log. None when every
/// installed `.sites` list is for this build or there are none.
pub fn wrong_build_note(root: &Path, installed: &[crate::mods::Mod]) -> Option<String> {
    let bid = main_build_id(root)?;
    let wrong = wrong_build_for(installed, &bid);
    let first = wrong.first()?;
    let mut out = format!(
        "{}: its hook sites are for game build {}, but this dump is {} — the mod cannot run in this build. Install the version of the mod for your game build, or use the dump the mod was made for.",
        first.from, first.build, bid
    );
    if wrong.len() > 1 {
        out.push_str(&format!(
            " ({} more site list(s) name another build.)",
            wrong.len() - 1
        ));
    }
    Some(out)
}

/// main.sites, plus the mods' sites that are not in it already (each checked to lie in main's code, from the prepared
/// ExeFS's NSO header when it is there). With no mod sites this is main.sites unchanged.
pub fn merged(root: &Path, sites: &[Site]) -> Result<String, String> {
    let base = std::fs::read_to_string(base_list(root))
        .map_err(|e| format!("{}: {e}", base_list(root).display()))?;
    if sites.is_empty() {
        return Ok(base);
    }
    let text = main_header(root).and_then(|d| {
        let u = |o: usize| {
            d.get(o..o + 4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64)
        };
        Some((u(0x14)?, u(0x18)?))
    });
    let mut have: std::collections::BTreeSet<(String, u64)> = base
        .lines()
        .filter_map(|l| {
            let t: Vec<&str> = l
                .split('#')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            (t.len() >= 2)
                .then(|| {
                    u64::from_str_radix(t[1].trim_start_matches("0x"), 16)
                        .ok()
                        .map(|a| (t[0].to_string(), a))
                })
                .flatten()
        })
        .collect();
    let mut lines = Vec::new();
    for s in sites {
        if let Some((off, size)) = text {
            let o = s.addr - MAIN_BASE;
            if o < off || o >= off + size {
                return Err(format!("{}: 0x{:x} is outside main's code", s.from, s.addr));
            }
        }
        if have.insert((s.kind.clone(), s.addr)) {
            lines.push(format!("{} 0x{:x}   # {}", s.kind, s.addr, s.from));
        }
    }
    Ok(format!(
        "{}\n\n# ---- added by mods (exefs/*.sites)\n{}\n",
        base.trim_end_matches(['\r', '\n']),
        lines.join("\n")
    ))
}

/// The site list for this build and whether mods add to it: writes the merged list (only when it changed, so the engine
/// lifts again only then) and returns the path to hand to the engine as `WEAVECORE_SITES`. With no mod sites that is the
/// engine's own main.sites, so a build without code mods is the same as before.
pub fn prepare(root: &Path, mods: &Path) -> Result<(PathBuf, Vec<Site>), String> {
    prepare_at(root, mods, &merged_path(root))
}

/// [`prepare`] writing the merged list to `path`, so a launcher-managed build can
/// put it beside its redirected build tree instead of in the engine checkout.
pub fn prepare_at(root: &Path, mods: &Path, path: &Path) -> Result<(PathBuf, Vec<Site>), String> {
    let bid =
        main_build_id(root).ok_or("main's build ID cannot be read from game\\dump\\exefs\\main")?;
    let installed = crate::mods::list(mods);
    let dropped = active_patch_words(root, &installed);
    let sites = collect_for(&installed, &bid, &dropped)?;
    if sites.is_empty() {
        return Ok((base_list(root), sites));
    }
    let text = merged(root, &sites)?;
    if std::fs::read_to_string(path).ok().as_deref() != Some(text.as_str()) {
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))
            .map_err(|e| e.to_string())?;
        std::fs::write(path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok((path.to_path_buf(), sites))
}

/// A problem in the installed mods' .sites files (the first one, with the build's message), which stops the build; None when
/// there is none or main's build ID cannot be read yet.
pub fn problem(root: &Path, mods: &Path) -> Option<String> {
    problem_for(root, &crate::mods::list(mods))
}

/// [`problem`] for a caller that already has the installed list.
pub fn problem_for(root: &Path, installed: &[crate::mods::Mod]) -> Option<String> {
    let bid = main_build_id(root)?;
    collect_from(installed, &bid)
        .and_then(|sites| merged(root, &sites))
        .err()
}

/// Whether the built game lacks hook sites the installed mods need: `Some(true)` when the game should be built again,
/// `Some(false)` when it has them all, `None` when that cannot be told (no game built yet, or built before weavecore.sites).
pub fn stale(root: &Path, mods: &Path) -> Option<bool> {
    stale_for(root, &crate::mods::list(mods))
}

/// [`stale`] for a caller that already has the installed list.
pub fn stale_for(root: &Path, installed: &[crate::mods::Mod]) -> Option<bool> {
    let built = std::fs::read_to_string(built_list(root)).ok()?;
    let bid = main_build_id(root)?;
    let dropped = active_patch_words(root, installed);
    let sites = collect_for(installed, &bid, &dropped).ok()?;
    let want = merged(root, &sites).ok()?;
    let norm = |s: &str| s.replace("\r\n", "\n").trim_end().to_string();
    if norm(&want) == norm(&built) {
        return Some(false);
    }
    // the built list may hold more (a mod since removed): only missing sites need a build
    let have: std::collections::BTreeSet<(String, u64)> = built
        .lines()
        .filter_map(|l| {
            let t: Vec<&str> = l
                .split('#')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            (t.len() >= 2 && !t[0].eq_ignore_ascii_case("@nsobid"))
                .then(|| {
                    u64::from_str_radix(t[1].trim_start_matches("0x"), 16)
                        .ok()
                        .map(|a| (t[0].to_string(), a))
                })
                .flatten()
        })
        .collect();
    Some(
        sites
            .iter()
            .any(|s| !have.contains(&(s.kind.clone(), s.addr))),
    )
}

/// Whether one mod's sites are missing from the built game (for the Mods page).
pub fn mod_missing(root: &Path, mod_path: &Path) -> bool {
    !missing_for(root, mod_path).is_empty()
}

/// The sites one mod brings that the built game does not carry, so the Mods page can say what a build would add rather than
/// only that one is needed. Empty when nothing is missing, or when the built list or main's build ID cannot be read.
pub fn missing_for(root: &Path, mod_path: &Path) -> Vec<Site> {
    // These sites are left out of the build (collect_from), so they are never missing from it.
    if crate::mods::uses_unshipped_runtime_dll(mod_path) {
        return Vec::new();
    }
    let (Some(built), Some(bid)) = (
        std::fs::read_to_string(built_list(root)).ok(),
        main_build_id(root),
    ) else {
        return Vec::new();
    };
    let have: std::collections::BTreeSet<(String, u64)> = built
        .lines()
        .filter_map(|l| {
            let t: Vec<&str> = l
                .split('#')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            (t.len() >= 2 && !t[0].eq_ignore_ascii_case("@nsobid"))
                .then(|| {
                    u64::from_str_radix(t[1].trim_start_matches("0x"), 16)
                        .ok()
                        .map(|a| (t[0].to_string(), a))
                })
                .flatten()
        })
        .collect();
    // A site of a switched-off mod that an active ExeFS patch overrides is left out of the build on purpose
    // (collect_for): it is not missing, and a rebuild alone would not bring it back.
    let dropped: std::collections::BTreeSet<u64> = match mod_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
    {
        Some(folder) if folder.starts_with('_') || folder.starts_with('-') => mod_path
            .parent()
            .map(|mods| active_patch_words(root, &crate::mods::list(mods)))
            .unwrap_or_default(),
        _ => std::collections::BTreeSet::new(),
    };
    let mut out = Vec::new();
    for exefs in crate::mods::exefs_dirs(mod_path) {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&exefs)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| has_ext(p, "sites"))
            .collect();
        files.sort();
        for f in files {
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            let Ok((Some(b), sites)) = parse(&text, "") else {
                continue;
            };
            if !bid_matches(&b, &bid) {
                continue;
            }
            for s in sites {
                if dropped.contains(&s.addr) {
                    continue;
                }
                if !have.contains(&(s.kind.clone(), s.addr)) {
                    out.push(s);
                }
            }
        }
    }
    out
}

/// A build-log line naming installed mods whose hook sites were left out
/// because a Windows DLL imports the runtime DLL this build does not ship.
/// None when no installed mod is blocked that way.
pub fn blocked_note(installed: &[crate::mods::Mod]) -> Option<String> {
    let names: Vec<&str> = installed
        .iter()
        .filter(|m| crate::mods::uses_unshipped_runtime_dll(&m.path))
        .map(|m| m.name.as_str())
        .collect();
    if names.is_empty() {
        return None;
    }
    let who = if names.len() == 1 {
        format!("{}: its hook sites", names[0])
    } else {
        format!("{}: their hook sites", names.join(", "))
    };
    Some(format!(
        "{who} are left out of the build: a DLL imports {}, which this build does not ship, so the DLL cannot load",
        crate::compat::UNSHIPPED_RUNTIME_DLL
    ))
}

/// What the installed code mods need from the next build, for pages drawn every frame (Overview's Play): a problem in a .sites
/// file (its message), or a note that they bring sites the built game lacks; None when nothing is needed. The answer is kept
/// for two seconds, so the mods folder is not read on every frame.
pub fn installed_note() -> Option<String> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Option<String>)>> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap();
    if let Some((at, v)) = c.as_ref() {
        if at.elapsed() < Duration::from_secs(2) {
            return v.clone();
        }
    }
    let v = match (crate::engine::root(), crate::mods::dir()) {
        (Some(root), Some(dir)) if crate::mods::list(&dir).iter().any(|m| m.has_code) => problem(&root, &dir)
            .map(|e| format!("A code mod's hook sites cannot be used: {e}"))
            .or_else(|| {
                (stale(&root, &dir) == Some(true)).then(|| {
                    "Code mods bring hook sites the built game does not have yet: press Rebuild, or their code will not run.".to_string()
                })
            })
            // A mod whose sites are all for another game build installs and rebuilds cleanly and then never runs: say
            // so instead of leaving the report at "the mod does nothing".
            .or_else(|| wrong_build_note(&root, &crate::mods::list(&dir))),
        _ => None,
    };
    *c = Some((Instant::now(), v.clone()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const BID: &str = "DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";

    /// The build ID and code segment come from the NSO header alone, and a
    /// file too short for them reads as no build ID, as a whole-file read did.
    #[test]
    fn reads_only_main_header() {
        let root = std::env::temp_dir().join(format!("ew-sites-header-{}", std::process::id()));
        let exefs = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let mut nso = vec![0u8; 0x200];
        nso[0x40..0x54].copy_from_slice(&[
            0xDB, 0x93, 0xB0, 0x12, 0x5F, 0x48, 0x50, 0x60, 0x1D, 0x61, 0xC3, 0xED, 0xDE, 0x01,
            0x2F, 0x8E, 0xB2, 0xEC, 0xFE, 0x77,
        ]);
        std::fs::write(exefs.join("main"), &nso).unwrap();
        assert_eq!(main_build_id(&root).as_deref(), Some(BID));
        assert_eq!(main_header(&root).map(|h| h.len()), Some(0x100));
        // merged() checks a mod's site against the code segment from the header
        // (offset at 0x14, size at 0x18), here 0x100..0x1100.
        nso[0x14..0x18].copy_from_slice(&0x100u32.to_le_bytes());
        nso[0x18..0x1C].copy_from_slice(&0x1000u32.to_le_bytes());
        std::fs::write(exefs.join("main"), &nso).unwrap();
        let base = base_list(&root);
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(&base, "inline 0x7100000200\n").unwrap();
        let site = |addr| Site {
            from: "m/exefs/m.sites:1".into(),
            kind: "midhook".into(),
            addr,
        };
        assert!(merged(&root, &[site(MAIN_BASE + 0x104)]).is_ok());
        assert!(merged(&root, &[site(MAIN_BASE + 0x1100)])
            .unwrap_err()
            .contains("outside main's code"));
        std::fs::write(exefs.join("main"), &nso[..0x50]).unwrap();
        assert_eq!(main_build_id(&root), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The prompt after a build: the mod's site in the built game's list clears it, and only then. The mod is Bust Slider
    /// (GameBanana 743476), whose EmblemWeave download is one DLL and one `entryhook` site.
    #[test]
    fn a_built_game_with_the_mods_site_asks_for_no_rebuild() {
        let root = std::env::temp_dir().join(format!("ew-sites-built-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exefs = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let mut nso = vec![0u8; 0x100];
        nso[0x14..0x18].copy_from_slice(&0x100u32.to_le_bytes()); // .text file offset
        nso[0x18..0x1C].copy_from_slice(&0x0200_0000u32.to_le_bytes()); // .text size
        nso[0x40..0x54].copy_from_slice(&[
            0xDB, 0x93, 0xB0, 0x12, 0x5F, 0x48, 0x50, 0x60, 0x1D, 0x61, 0xC3, 0xED, 0xDE, 0x01,
            0x2F, 0x8E, 0xB2, 0xEC, 0xFE, 0x77,
        ]);
        std::fs::write(exefs.join("main"), &nso).unwrap();
        let base = base_list(&root);
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(&base, "inline 0x7100000200\n").unwrap();

        let mods = root.join("mods");
        let ex = mods.join("BustScaler").join("exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(ex.join("BustScaler.dll"), b"MZ").unwrap();
        std::fs::write(
            ex.join("BustScaler.sites"),
            "@nsobid DB93B0125F4850601D61C3EDDE012F8EB2ECFE77\nentryhook 0x71010a2280",
        )
        .unwrap();

        let installed = crate::mods::list(&mods);
        assert!(installed[0].has_code, "the DLL makes it a code mod");
        assert_eq!(
            problem_for(&root, &installed),
            None,
            "the mod's .sites parses and lies in main's code"
        );
        let (list, sites) = prepare_at(&root, &mods, &merged_path(&root)).unwrap();
        assert_eq!(sites.len(), 1, "one site, for this build ID");
        let text = std::fs::read_to_string(&list).unwrap();
        assert!(
            text.contains("entryhook 0x71010a2280"),
            "the build is handed the mod's site: {text}"
        );

        // The build puts the list it lifted with next to the exe; that file is what the pages compare against.
        let built = built_list(&root);
        std::fs::create_dir_all(built.parent().unwrap()).unwrap();
        std::fs::write(&built, "inline 0x7100000200\n").unwrap();
        assert_eq!(
            stale_for(&root, &installed),
            Some(true),
            "a build without the site asks for one"
        );
        assert!(mod_missing(&root, &installed[0].path));

        // Rebuilding with the merged list clears the ask, and it stays clear while the inputs do not change.
        std::fs::write(&built, &text).unwrap();
        assert_eq!(stale_for(&root, &installed), Some(false));
        assert!(!mod_missing(&root, &installed[0].path));
        assert_eq!(
            stale_for(&root, &installed),
            Some(false),
            "a later scan (a launcher restart) still asks nothing"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A successful build stamps the marker from the list it was handed, so a configure-time copy from another folder
    /// (the 0.1.46 prompt that survived every rebuild) cannot leave the pages asking again.
    #[test]
    fn a_successful_build_stamps_the_list_it_was_given() {
        let root = std::env::temp_dir().join(format!("ew-sites-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exefs = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let mut nso = vec![0u8; 0x100];
        nso[0x14..0x18].copy_from_slice(&0x100u32.to_le_bytes());
        nso[0x18..0x1C].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        nso[0x40..0x54].copy_from_slice(&[
            0xDB, 0x93, 0xB0, 0x12, 0x5F, 0x48, 0x50, 0x60, 0x1D, 0x61, 0xC3, 0xED, 0xDE, 0x01,
            0x2F, 0x8E, 0xB2, 0xEC, 0xFE, 0x77,
        ]);
        std::fs::write(exefs.join("main"), &nso).unwrap();
        let base = base_list(&root);
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(&base, "inline 0x7100000200\n").unwrap();

        let mods = root.join("mods");
        let ex = mods.join("BustScaler").join("exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(ex.join("BustScaler.dll"), b"MZ").unwrap();
        std::fs::write(
            ex.join("BustScaler.sites"),
            "@nsobid DB93B0125F4850601D61C3EDDE012F8EB2ECFE77\nentryhook 0x71010a2280",
        )
        .unwrap();

        let installed = crate::mods::list(&mods);
        let (list, _sites) = prepare_at(&root, &mods, &merged_path(&root)).unwrap();
        // What the game build's configure-time copy would leave behind: the previous build's list, without the site.
        let built = built_list(&root);
        std::fs::create_dir_all(built.parent().unwrap()).unwrap();
        std::fs::write(&built, "inline 0x7100000200\n").unwrap();
        assert_eq!(
            stale_for(&root, &installed),
            Some(true),
            "the old marker asks for a build"
        );

        stamp(&root, &list).unwrap();
        assert_eq!(
            stale_for(&root, &installed),
            Some(false),
            "the build just made carries the site"
        );
        assert!(!mod_missing(&root, &installed[0].path));
        let first = std::fs::read_to_string(&built).unwrap();
        stamp(&root, &list).unwrap();
        assert_eq!(
            std::fs::read_to_string(&built).unwrap(),
            first,
            "stamping twice changes nothing"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// The stamped marker names main's build ID so the runtime can tell which of
    /// a mod's `.sites` files (one per game build) belong to this build.
    #[test]
    fn the_stamped_list_names_the_build_it_was_lifted_for() {
        let (root, mods) = sites_fixture(
            "stamp-bid",
            "BustScaler",
            &[(
                "BustScaler.sites",
                &format!("@nsobid {BID}\nentryhook 0x71010a2280\n"),
            )],
            BID,
        );
        let base = base_list(&root);
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(&base, "inline 0x7100000200\n").unwrap();
        let (list, _) = prepare_at(&root, &mods, &merged_path(&root)).unwrap();
        let handed = std::fs::read_to_string(&list).unwrap();
        assert!(
            !handed.to_ascii_lowercase().contains("@nsobid"),
            "the list handed to the lifter carries no @nsobid line: {handed}"
        );
        stamp(&root, &list).unwrap();
        let built = std::fs::read_to_string(built_list(&root)).unwrap();
        assert_eq!(
            built.lines().next(),
            Some(format!("@nsobid {BID}").as_str()),
            "{built}"
        );
        assert!(built.contains("entryhook 0x71010a2280"), "{built}");
        let installed = crate::mods::list(&mods);
        assert_eq!(
            stale_for(&root, &installed),
            Some(false),
            "the @nsobid line is not a site and hides none"
        );
        assert!(
            missing_for(&root, &installed[0].path).is_empty(),
            "the site is in the stamped marker"
        );
        // A list that already names its build gets no second @nsobid line.
        let with_bid = root.join("with-bid.sites");
        std::fs::write(&with_bid, format!("@nsobid {BID}\ninline 0x7100000200\n")).unwrap();
        stamp(&root, &with_bid).unwrap();
        let built = std::fs::read_to_string(built_list(&root)).unwrap();
        assert_eq!(built.matches("@nsobid").count(), 1, "{built}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// The Mods page says what a build would add, not only that one is needed: the sites this mod brings that the built game
    /// lacks, and nothing once they are in the marker. Bust Slider's one `entryhook` is the case.
    #[test]
    fn missing_sites_name_what_a_build_would_add() {
        let root = std::env::temp_dir().join(format!("ew-sites-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exefs = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let mut nso = vec![0u8; 0x100];
        nso[0x14..0x18].copy_from_slice(&0x100u32.to_le_bytes());
        nso[0x18..0x1C].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        nso[0x40..0x54].copy_from_slice(&[
            0xDB, 0x93, 0xB0, 0x12, 0x5F, 0x48, 0x50, 0x60, 0x1D, 0x61, 0xC3, 0xED, 0xDE, 0x01,
            0x2F, 0x8E, 0xB2, 0xEC, 0xFE, 0x77,
        ]);
        std::fs::write(exefs.join("main"), &nso).unwrap();
        std::fs::create_dir_all(base_list(&root).parent().unwrap()).unwrap();
        std::fs::write(
            base_list(&root),
            "inline 0x7100000200
",
        )
        .unwrap();

        let mods = root.join("mods");
        let ex = mods.join("BustScaler").join("exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(ex.join("BustScaler.dll"), b"MZ").unwrap();
        std::fs::write(
            ex.join("BustScaler.sites"),
            "@nsobid DB93B0125F4850601D61C3EDDE012F8EB2ECFE77
entryhook 0x71010a2280",
        )
        .unwrap();

        let installed = crate::mods::list(&mods);
        let built = built_list(&root);
        std::fs::create_dir_all(built.parent().unwrap()).unwrap();
        std::fs::write(
            &built,
            "inline 0x7100000200
",
        )
        .unwrap();
        let missing = missing_for(&root, &installed[0].path);
        assert_eq!(missing.len(), 1, "one site, named: {missing:?}");
        assert_eq!(
            (missing[0].kind.as_str(), missing[0].addr),
            ("entryhook", 0x71010a2280)
        );
        assert!(mod_missing(&root, &installed[0].path));

        let (list, _) = prepare_at(&root, &mods, &merged_path(&root)).unwrap();
        let text = std::fs::read_to_string(&list).unwrap();
        std::fs::write(&built, &text).unwrap();
        assert!(
            missing_for(&root, &installed[0].path).is_empty(),
            "the marker now carries it"
        );
        assert!(!mod_missing(&root, &installed[0].path));
        let _ = std::fs::remove_dir_all(root);
    }

    /// A root whose prepared ExeFS carries `bid`, plus one installed code mod with the given `exefs` files.
    fn sites_fixture(
        tag: &str,
        mod_name: &str,
        files: &[(&str, &str)],
        bid: &str,
    ) -> (std::path::PathBuf, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("ew-sites-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exefs = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let mut nso = vec![0u8; 0x100];
        nso[0x14..0x18].copy_from_slice(&0x100u32.to_le_bytes());
        nso[0x18..0x1C].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        let raw = bid.as_bytes();
        for (i, pair) in raw.chunks(2).enumerate() {
            let hex = std::str::from_utf8(pair).unwrap();
            nso[0x40 + i] = u8::from_str_radix(hex, 16).unwrap();
        }
        std::fs::write(exefs.join("main"), &nso).unwrap();
        let mods = root.join("mods");
        let ex = mods.join(mod_name).join("exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(ex.join(format!("{mod_name}.dll")), b"MZ").unwrap();
        for (name, text) in files {
            std::fs::write(ex.join(name), text).unwrap();
        }
        (root, mods)
    }

    /// A mod whose only site list is for another game build is named instead of silently doing nothing in game.
    #[test]
    fn a_sites_list_for_another_build_is_reported() {
        const OTHER: &str = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
        let (root, mods) = sites_fixture(
            "wrong-build",
            "Firebird",
            &[(
                "firebird.sites",
                &format!("@nsobid {OTHER}\nentryhook 0x71010a2280\n"),
            )],
            BID,
        );
        let installed = crate::mods::list(&mods);
        assert!(installed[0].has_code, "the DLL makes it a code mod");
        let wrong = wrong_build_for(&installed, BID);
        assert_eq!(
            wrong.len(),
            1,
            "the list for another build is reported: {wrong:?}"
        );
        assert!(wrong[0].from.contains("Firebird"), "{}", wrong[0].from);
        assert_eq!(wrong[0].build, OTHER);
        assert!(
            collect_from(&installed, BID).unwrap().is_empty(),
            "and still not used"
        );
        let note = wrong_build_note(&root, &installed).expect("a note for the pages");
        assert!(
            note.contains("Firebird") && note.contains(OTHER) && note.contains(BID),
            "{note}"
        );

        // The same list for this build is not reported at all.
        std::fs::write(
            mods.join("Firebird").join("exefs").join("firebird.sites"),
            format!("@nsobid {BID}\nentryhook 0x71010a2280\n"),
        )
        .unwrap();
        assert!(wrong_build_for(&crate::mods::list(&mods), BID).is_empty());
        assert!(wrong_build_note(&root, &crate::mods::list(&mods)).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    /// One list for this build beside an older one is normal and is not reported: only a mod with no usable list is.
    #[test]
    fn an_old_list_beside_the_matching_one_is_not_reported() {
        const OTHER: &str = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
        let (root, mods) = sites_fixture(
            "mixed-build",
            "Mixed",
            &[
                (
                    "a.sites",
                    &format!("@nsobid {OTHER}\nentryhook 0x71010a2280\n"),
                ),
                (
                    "b.sites",
                    &format!("@nsobid {BID}\nentryhook 0x71010a2284\n"),
                ),
            ],
            BID,
        );
        let installed = crate::mods::list(&mods);
        assert!(wrong_build_for(&installed, BID).is_empty());
        assert_eq!(
            collect_from(&installed, BID).unwrap().len(),
            1,
            "the matching list is used"
        );
        assert!(wrong_build_note(&root, &installed).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    /// An older build wrote its hook-site marker as `fefw.sites`; it is still read when no current
    /// `weavecore.sites` marker exists, and the current marker wins when both are present.
    #[test]
    fn reads_legacy_sites_marker_until_current_marker_exists() {
        let root = std::env::temp_dir().join(format!("ew-sites-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = crate::engine::game_exe(&root);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let legacy = exe.with_file_name("fefw.sites");
        let current = exe.with_file_name("weavecore.sites");
        std::fs::write(&legacy, "inline 0x7100000200\n").unwrap();
        assert_eq!(built_list(&root), legacy);
        std::fs::write(&current, "inline 0x7100000204\n").unwrap();
        assert_eq!(built_list(&root), current);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn build_ids_match_like_atmosphere() {
        assert!(bid_matches(BID, BID));
        assert!(bid_matches(&BID.to_lowercase(), BID));
        assert!(!bid_matches(&BID[..16], BID)); // a shorter ID matches only when the rest is zeros
        assert!(bid_matches(&format!("{BID}000000"), BID));
        assert!(!bid_matches("0123456789ABCDEF", BID));
    }

    /// A problem in an installed mod's .sites file is reported with the build's message (for the Mods and Overview pages).
    #[test]
    fn problems_are_reported() {
        let root = std::env::temp_dir().join(format!("ew-sites-problem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exefs = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let mut nso = vec![0u8; 0x60];
        nso[0x18..0x1C].copy_from_slice(&0x0200_0000u32.to_le_bytes()); // .text size
        nso[0x40..0x48].copy_from_slice(&[0xDB, 0x93, 0xB0, 0x12, 0x5F, 0x48, 0x50, 0x60]);
        std::fs::write(exefs.join("main"), &nso).unwrap();
        std::fs::create_dir_all(base_list(&root).parent().unwrap()).unwrap();
        std::fs::write(base_list(&root), "inline 0x71007bf1c0\n").unwrap();
        let mods = root.join("mods");
        let ex = mods.join("Some_Mod").join("exefs");
        std::fs::create_dir_all(&ex).unwrap();
        std::fs::write(ex.join("a.dll"), b"MZ").unwrap();
        let f = ex.join("a.sites");

        std::fs::write(&f, "@nsobid DB93B0125F485060\nmidhook 0x71016f21f4\n").unwrap();
        let installed = crate::mods::list(&mods);
        assert_eq!(
            collect_from(&installed, BID).unwrap(),
            collect(&mods, BID).unwrap()
        );
        assert_eq!(problem_for(&root, &installed), problem(&root, &mods));
        assert_eq!(problem(&root, &mods), None);
        std::fs::write(&f, "midhook 0x71016f21f4\n").unwrap();
        assert!(problem(&root, &mods)
            .unwrap()
            .contains("Some_Mod/exefs/a.sites has no @nsobid line"));
        std::fs::write(&f, "@nsobid DB93B0125F485060\npatch 0x71016f21f4\n").unwrap();
        assert!(problem(&root, &mods)
            .unwrap()
            .contains("a.sites:2: \"patch\" is not a site a mod can add"));
        std::fs::write(&f, "@nsobid DB93B0125F485060\nmidhook 0x7104000000\n").unwrap();
        assert!(problem(&root, &mods)
            .unwrap()
            .contains("0x7104000000 is outside main's code"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_and_checks_sites() {
        let (bid, s) = parse(
            &format!("# x\n@nsobid {BID}\nmidhook 0x7100e1d03c # gate\nentryhook 7100DB9700\n"),
            "m/exefs/a.sites",
        )
        .unwrap();
        assert_eq!(bid.as_deref(), Some(BID));
        assert_eq!(s.len(), 2);
        assert_eq!(
            (s[0].kind.as_str(), s[0].addr, s[0].from.as_str()),
            ("midhook", 0x7100e1d03c, "m/exefs/a.sites:3")
        );
        assert_eq!(s[1].addr, 0x7100db9700);
        for (bad, why) in [
            ("patch 0x7100e1d03c 1 2", "not a site"),
            ("midhook 0x7100e1d03e", "not an instruction"),
            ("midhook 0x7500000000", "not an instruction"),
            ("midhook zz", "expected"),
        ] {
            let e = parse(bad, "f").unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    /// Firebird's Weave (issue #151): a DLL that imports weavecore.dll cannot
    /// load on this build, so its hook sites must not lengthen the build, ask
    /// for one or hide another mod's sites. A clean DLL's sites still count.
    #[test]
    fn a_dll_that_needs_legacy_rt_keeps_its_sites_out_of_the_build() {
        const OTHER: &str = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
        let root = std::env::temp_dir().join(format!("ew-sites-legacy-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exefs = root.join("game").join("dump").join("exefs");
        std::fs::create_dir_all(&exefs).unwrap();
        let mut nso = vec![0u8; 0x100];
        nso[0x14..0x18].copy_from_slice(&0x100u32.to_le_bytes());
        nso[0x18..0x1C].copy_from_slice(&0x0200_0000u32.to_le_bytes());
        nso[0x40..0x54].copy_from_slice(&[
            0xDB, 0x93, 0xB0, 0x12, 0x5F, 0x48, 0x50, 0x60, 0x1D, 0x61, 0xC3, 0xED, 0xDE, 0x01,
            0x2F, 0x8E, 0xB2, 0xEC, 0xFE, 0x77,
        ]);
        std::fs::write(exefs.join("main"), &nso).unwrap();
        let base = base_list(&root);
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(&base, "inline 0x7100000200\n").unwrap();
        let built = built_list(&root);
        std::fs::create_dir_all(built.parent().unwrap()).unwrap();
        std::fs::write(&built, "inline 0x7100000200\n").unwrap();

        let mods = root.join("mods");
        let blocked = mods.join("Firebird").join("exefs");
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::write(
            blocked.join("G0.dll"),
            crate::compat::test_pe(&["weavecore.dll"]),
        )
        .unwrap();
        std::fs::write(
            blocked.join("G0.sites"),
            format!("@nsobid {BID}\nentryhook 0x71010a2280\n"),
        )
        .unwrap();
        let clean = mods.join("Clean").join("exefs");
        std::fs::create_dir_all(&clean).unwrap();
        std::fs::write(
            clean.join("Clean.dll"),
            crate::compat::test_pe(&["KERNEL32.dll"]),
        )
        .unwrap();
        std::fs::write(
            clean.join("Clean.sites"),
            format!("@nsobid {BID}\nentryhook 0x71010a2290\n"),
        )
        .unwrap();

        let both = crate::mods::list(&mods);
        assert!(crate::mods::uses_unshipped_runtime_dll(
            &mods.join("Firebird")
        ));
        assert!(!crate::mods::uses_unshipped_runtime_dll(
            &mods.join("Clean")
        ));
        let sites = collect_from(&both, BID).unwrap();
        assert_eq!(sites.len(), 1, "{sites:?}");
        assert!(sites[0].from.starts_with("Clean/"), "{sites:?}");
        assert!(missing_for(&root, &mods.join("Firebird")).is_empty());
        assert!(!missing_for(&root, &mods.join("Clean")).is_empty());
        assert_eq!(
            stale_for(&root, &both),
            Some(true),
            "the clean mod still asks for a build"
        );
        assert!(
            blocked_note(&both).unwrap_or_default().contains("Firebird"),
            "the build log names the mod whose sites were left out"
        );

        // With only the blocked mod left, nothing asks for a build or hands its sites to one.
        std::fs::remove_dir_all(mods.join("Clean")).unwrap();
        let only = crate::mods::list(&mods);
        assert_eq!(only.len(), 1, "{only:?}");
        assert_eq!(stale_for(&root, &only), Some(false));
        assert_eq!(problem_for(&root, &only), None);
        let (list, mod_sites) = prepare_at(&root, &mods, &merged_path(&root)).unwrap();
        assert!(mod_sites.is_empty(), "{mod_sites:?}");
        assert_eq!(
            std::fs::read_to_string(&list).unwrap().trim(),
            "inline 0x7100000200",
            "the blocked mod's sites are not handed to the build"
        );
        // A list for another game build is not reported for code that cannot load.
        std::fs::write(
            blocked.join("G0.sites"),
            format!("@nsobid {OTHER}\nentryhook 0x71010a2280\n"),
        )
        .unwrap();
        let only = crate::mods::list(&mods);
        assert!(wrong_build_for(&only, BID).is_empty());
        assert!(wrong_build_note(&root, &only).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
