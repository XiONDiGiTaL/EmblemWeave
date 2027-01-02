//! The UNBURGER English retranslation, recognized as what it is.
//!
//! The public release (`rsc-pl/Fire-Emblem-Fortune-Weave-Unburger`, `v0.1.0`)
//! is a plain RomFS and ExeFS patch in the layout every mod uses, so nothing
//! here unpacks or converts it: the engine already lays a mod's `romfs/` over
//! the game's files and the launcher already applies an ExeFS patch to its own
//! copy of `main` (`mods.rs`, `patches.rs`).
//!
//! ```text
//! <archive>/FEFW-UNBURGER-<variant>/
//!   romfs/Msg/<language>/*.msbt.zst     the retranslated message tables
//!   romfs/Layout/Textures/*.arc.zst     the layouts whose text grew
//!   romfs/Sound/*.bin                   the Japanese voice table
//!   exefs/<main build ID>.ips           one code patch, IPS32
//! ```
//!
//! The game stores those files under the same `.zst` names, so each one
//! replaces a game file at the same path. The two variants hold the same paths
//! and differ only in their text: nothing in the bytes says which variant a
//! copy is, so the name the release gives it is the only source, and a copy
//! whose name says neither is reported as unknown rather than guessed at.
//!
//! This module only answers the questions the pages ask about that patch: is
//! this it, which variant is it, is it the patch for this game build, and are
//! both variants switched on at once. It reads no fixed version string, so a
//! later release with the same layout is recognized the same way.

use std::path::Path;

use crate::mods::{self, Kind, Mod};

/// A translation replaces hundreds of message tables; a mod that replaces a
/// handful is something else (a menu fix, a portrait pack).
const MIN_MESSAGES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Honorifics,
    NoHonorifics,
}

impl Variant {
    pub fn label(self) -> &'static str {
        match self {
            Variant::Honorifics => "Honorifics",
            Variant::NoHonorifics => "No Honorifics",
        }
    }

    /// The variant a folder, archive or title names. The release's own names
    /// are `FEFW-UNBURGER-Honorifics-…` and `FEFW-UNBURGER-No-Honorifics-…`;
    /// `No Honorifics` is checked first, because it also contains
    /// `Honorifics`.
    pub fn named(text: &str) -> Option<Variant> {
        let t = text.to_ascii_lowercase();
        let squashed: String = t.chars().filter(|c| c.is_alphanumeric()).collect();
        if squashed.contains("nohonorific")
            || t.contains("no honorific")
            || t.contains("no-honorific")
        {
            return Some(Variant::NoHonorifics);
        }
        (squashed.contains("honorific")).then_some(Variant::Honorifics)
    }
}

/// What a recognized copy holds, from its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shape {
    /// The variant its name gives, when the name gives one.
    pub variant: Option<Variant>,
    /// The build ID its ExeFS patch is named after, when one is.
    pub build: Option<String>,
    /// ExeFS patch files (`.ips`, `.ips32`, `.pchtxt`).
    pub patches: usize,
    /// Message tables under `Msg/`.
    pub messages: usize,
    /// Layout archives under `Layout/`.
    pub layouts: usize,
    /// Anything else it replaces (`Sound/`, a texture, a note).
    pub other: usize,
}

impl Shape {
    /// The code patch is part of the release: it forces the Japanese voices and
    /// carries the menu changes the text alone cannot make.
    pub fn complete(&self) -> bool {
        self.patches > 0
    }
}

/// The variant a copy is, from what the launcher recorded, else its title,
/// folder or the archive it came from.
pub fn variant_of(m: &Mod) -> Option<Variant> {
    [
        m.info.variant.as_str(),
        m.info.title.as_str(),
        m.info.file_name.as_str(),
        m.name.as_str(),
    ]
    .into_iter()
    .find_map(Variant::named)
}

/// Whether the name of a copy says it is the UNBURGER release, so an
/// incomplete one can be reported as such instead of guessed at.
pub fn named(m: &Mod) -> bool {
    [
        m.info.title.as_str(),
        m.info.file_name.as_str(),
        m.name.as_str(),
        m.info.author.as_str(),
    ]
    .into_iter()
    .any(|t| t.to_ascii_lowercase().contains("unburger"))
}

fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let Ok(t) = e.file_type() else { continue };
        if t.is_symlink() {
            continue;
        }
        if t.is_dir() {
            walk(&p, base, out);
        } else if t.is_file() {
            if let Ok(rel) = p.strip_prefix(base) {
                out.push(
                    rel.to_string_lossy()
                        .replace('\\', "/")
                        .to_ascii_lowercase(),
                );
            }
        }
    }
}

/// A `.msbt` message table, compressed (`.msbt.zst`) or not.
fn is_message(rel: &str) -> bool {
    let Some(rest) = rel.strip_prefix("msg/") else {
        return false;
    };
    rest.contains('/') && (rest.ends_with(".msbt") || rest.ends_with(".msbt.zst"))
}

/// A layout archive (`.arc`, or `.arc.zst` as the game stores it).
fn is_layout(rel: &str) -> bool {
    rel.starts_with("layout/")
        && (rel.ends_with(".arc") || rel.ends_with(".arc.zst") || rel.ends_with(".arc.pack"))
}

/// Whether a file name is an ExeFS patch.
fn patch_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.ends_with(".ips") || low.ends_with(".ips32") || low.ends_with(".pchtxt")
}

fn hex_build(stem: &str) -> Option<String> {
    let t = stem.trim().to_ascii_uppercase();
    ((t.len() == 32 || t.len() == 40) && t.chars().all(|c| c.is_ascii_hexdigit())).then_some(t)
}

/// The shape of a RomFS and ExeFS pair from its file paths, `romfs/…` and
/// `exefs/…` in lower case as `mods::Choice::paths` lists them. `None` when the
/// files are not this kind of patch.
pub fn shape_of(paths: &[String], variant: Option<Variant>) -> Option<Shape> {
    let (mut messages, mut layouts, mut other) = (0, 0, 0);
    let (mut patches, mut build) = (0, None);
    for path in paths {
        if let Some(rel) = path.strip_prefix("romfs/") {
            if is_message(rel) {
                messages += 1;
            } else if is_layout(rel) {
                layouts += 1;
            } else {
                other += 1;
            }
        } else if let Some(rel) = path.strip_prefix("exefs/") {
            if patch_name(rel) {
                patches += 1;
                if build.is_none() {
                    build = rel
                        .rsplit('/')
                        .next()
                        .and_then(|n| n.rsplit_once('.').map(|(stem, _)| stem))
                        .and_then(hex_build);
                }
            }
        }
    }
    let total = messages + layouts + other;
    if messages < MIN_MESSAGES || messages * 2 < total {
        return None;
    }
    Some(Shape {
        variant,
        build,
        patches,
        messages,
        layouts,
        other,
    })
}

/// What a mod's files say it is, when they say it is this kind of translation
/// patch: message tables from a RomFS, no code (a DLL would make it another
/// kind of mod), and messages making up most of what it replaces. `None` for
/// every other mod, so the pages can ask this of every row cheaply.
pub fn inspect(m: &Mod) -> Option<Shape> {
    if m.has_code || (m.kind != Kind::Combined && m.kind != Kind::RomFs) {
        return None;
    }
    let root = mods::romfs_root(m)?;
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    let mut paths: Vec<String> = files.into_iter().map(|f| format!("romfs/{f}")).collect();
    for dir in mods::exefs_dirs(&m.path) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            if e.file_type().is_ok_and(|t| t.is_file()) {
                paths.push(format!(
                    "exefs/{}",
                    e.file_name().to_string_lossy().to_ascii_lowercase()
                ));
            }
        }
    }
    shape_of(&paths, variant_of(m))
}

/// The variant an install must record for `choice`: its files must be the
/// release's, with its code patch, and the name the download gave it must say
/// which variant it is. Recorded in `emblemweave.json`, so a later rename of
/// the folder or title does not lose it.
pub fn variant_to_record(c: &crate::mods::Choice, info: &crate::mods::Info) -> Option<Variant> {
    if !shape_of(&c.paths, None)?.complete() {
        return None;
    }
    [
        info.variant.as_str(),
        info.title.as_str(),
        info.file_name.as_str(),
        c.label.as_str(),
    ]
    .into_iter()
    .find_map(Variant::named)
}

/// Whether two build IDs name the same build: the 40-hex form and its 32-hex
/// prefix do (`patches.rs` accepts both).
pub fn same_build(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_ascii_uppercase(), b.trim().to_ascii_uppercase());
    !a.is_empty() && !b.is_empty() && (a.starts_with(&b) || b.starts_with(&a))
}

/// One thing the Mods page must say about the installed translation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// Both variants are switched on: they replace the same files.
    BothVariants {
        honorifics: String,
        no_honorifics: String,
        files: usize,
    },
    /// Two copies of the same variant are switched on.
    Twice { variant: Variant, mods: Vec<String> },
    /// Its name says neither variant, so a clash cannot be named.
    UnknownVariant { mod_name: String },
    /// The release is for another game build: its code patch will not apply.
    WrongBuild {
        mod_name: String,
        for_build: String,
        game_build: String,
    },
    /// Message tables without the release's code patch.
    Incomplete { mod_name: String },
    /// Its name says UNBURGER, but its files are not the release's layout, so
    /// nothing about it is claimed.
    NotRecognised { mod_name: String },
}

impl Finding {
    /// The line the Mods page draws: a short label and one plain sentence.
    pub fn message(&self) -> (String, String) {
        match self {
            Finding::BothVariants { honorifics, no_honorifics, files } => (
                "Both translation variants are on".to_string(),
                format!(
                    "\u{201c}{honorifics}\u{201d} (Honorifics) and \u{201c}{no_honorifics}\u{201d} (No Honorifics) both replace the same {files} game files. The game reads the later folder last, so the text becomes a mix of both versions. Switch one off."
                ),
            ),
            Finding::Twice { variant, mods } => (
                "The same translation variant is installed twice".to_string(),
                format!(
                    "{} are both the {} variant and both replace the same game files. The later folder wins; remove one copy.",
                    mods.join(" and "),
                    variant.label()
                ),
            ),
            Finding::UnknownVariant { mod_name } => (
                "The translation variant is not named".to_string(),
                format!(
                    "{mod_name}: neither its folder nor the archive it came from says Honorifics or No Honorifics, so the launcher cannot tell which version it is or warn you when the other one is installed too."
                ),
            ),
            Finding::WrongBuild { mod_name, for_build, game_build } => (
                "The translation patch is for another game version".to_string(),
                format!(
                    "{mod_name} is the patch for game build {for_build} (game version 1.0). This game is {game_build}. The release says only version 1.0 is supported, and its code patch will not be applied to another build."
                ),
            ),
            Finding::Incomplete { mod_name } => (
                "The translation's code patch is missing".to_string(),
                format!(
                    "{mod_name} replaces the game's message tables but has no ExeFS patch. That patch is part of the release: without it the forced Japanese voices and the menu changes are missing. Install the whole archive again."
                ),
            ),
            Finding::NotRecognised { mod_name } => (
                "This is not the UNBURGER release layout".to_string(),
                format!(
                    "{mod_name} says UNBURGER, but its files are not the release's: it does not hold the release's message tables under romfs/Msg and one ExeFS patch named after the game build. The launcher does not claim it is a translation variant."
                ),
            ),
        }
    }
}

/// What the Mods page must say about the installed copies. `game_build` is the
/// build ID of the prepared `main` (`patches::main_build_id`); `None` when the
/// game's code is not prepared yet, which only leaves the version check out.
pub fn findings(installed: &[Mod], game_build: Option<&str>) -> Vec<Finding> {
    let mut out = Vec::new();
    let on: Vec<(&Mod, Shape)> = installed
        .iter()
        .filter(|m| m.enabled)
        .filter_map(|m| inspect(m).map(|s| (m, s)))
        .collect();
    let all: Vec<(&Mod, Shape)> = installed
        .iter()
        .filter_map(|m| inspect(m).map(|s| (m, s)))
        .collect();

    // An incomplete copy is reported whether it is on or not: switching it on
    // is the step that would leave the game half translated.
    for (m, s) in &all {
        if !s.complete() && named(m) {
            out.push(Finding::Incomplete {
                mod_name: m.info.title.clone(),
            });
        }
    }
    // A copy that says UNBURGER but is not the release's layout is named as
    // that, not taken for a variant it cannot prove it is.
    for m in installed
        .iter()
        .filter(|m| named(m) && inspect(m).is_none())
    {
        out.push(Finding::NotRecognised {
            mod_name: m.info.title.clone(),
        });
    }

    let mut by_variant: Vec<(Variant, Vec<&Mod>)> = Vec::new();
    for (m, s) in &on {
        let Some(v) = s.variant else {
            // A translation that never says which release it is cannot be
            // grouped with another, but only one that names the release is
            // worth a warning: a plain message mod is not a broken UNBURGER.
            if named(m) {
                out.push(Finding::UnknownVariant {
                    mod_name: m.info.title.clone(),
                });
            }
            continue;
        };
        match by_variant.iter_mut().find(|(x, _)| *x == v) {
            Some((_, list)) => list.push(m),
            None => by_variant.push((v, vec![m])),
        }
    }
    for (v, list) in &by_variant {
        if list.len() > 1 {
            out.push(Finding::Twice {
                variant: *v,
                mods: list.iter().map(|m| m.info.title.clone()).collect(),
            });
        }
    }
    let hon = by_variant.iter().find(|(v, _)| *v == Variant::Honorifics);
    let nohon = by_variant.iter().find(|(v, _)| *v == Variant::NoHonorifics);
    if let (Some((_, h)), Some((_, n))) = (hon, nohon) {
        let files = shared_files(h[0], n[0]);
        out.push(Finding::BothVariants {
            honorifics: h[0].info.title.clone(),
            no_honorifics: n[0].info.title.clone(),
            files,
        });
    }

    if let Some(game) = game_build {
        for (m, s) in &on {
            if let Some(for_build) = &s.build {
                if !same_build(for_build, game) {
                    out.push(Finding::WrongBuild {
                        mod_name: m.info.title.clone(),
                        for_build: for_build.clone(),
                        game_build: game.to_ascii_uppercase(),
                    });
                }
            }
        }
    }
    out
}

/// The pairs of copies that are two variants of one translation, as the page's
/// findings name them.
pub fn variant_pairs(findings: &[Finding]) -> Vec<(String, String)> {
    findings
        .iter()
        .filter_map(|f| match f {
            Finding::BothVariants {
                honorifics,
                no_honorifics,
                ..
            } => Some((honorifics.clone(), no_honorifics.clone())),
            _ => None,
        })
        .collect()
}

/// Whether a shared file's copies are two variants of one translation. Their
/// files are the same paths with different text, so Trinity's ModWeave cannot
/// merge them, and a composition per file would only repeat that for the
/// hundreds of message tables the pair shares. One variant must be switched
/// off instead.
pub fn variant_shared(c: &mods::Conflict, pairs: &[(String, String)]) -> bool {
    pairs
        .iter()
        .any(|(a, b)| c.mods.iter().any(|m| m == a) && c.mods.iter().any(|m| m == b))
}

/// How many paths two copies replace in common, so the warning names a count
/// instead of "many". Case-insensitive, as the game's file system is.
fn shared_files(a: &Mod, b: &Mod) -> usize {
    let paths = |m: &Mod| -> Vec<String> {
        let mut out = Vec::new();
        if let Some(root) = mods::romfs_root(m) {
            walk(&root, &root, &mut out);
        }
        out.sort();
        out
    };
    let (pa, pb) = (paths(a), paths(b));
    let have: std::collections::HashSet<&String> = pa.iter().collect();
    pb.iter().filter(|p| have.contains(p)).count()
}

/// Switch the translation to `to`: that variant on, every other recognized
/// copy off. Each copy is its own folder and a switched-off one is skipped by
/// the engine, so no file of the other variant stays in play. The ExeFS copy is
/// part of the folder too, so the build sees the variant that is left.
/// Returns the folders that changed.
pub fn switch(installed: &[Mod], to: Variant) -> Result<Vec<String>, String> {
    let mut changed = Vec::new();
    let mut failed = Vec::new();
    let copies: Vec<(&Mod, Shape)> = installed
        .iter()
        .filter_map(|m| inspect(m).map(|s| (m, s)))
        .collect();
    if !copies.iter().any(|(_, s)| s.variant == Some(to)) {
        return Err(format!("no installed copy is the {} variant", to.label()));
    }
    for (m, s) in copies {
        let on = s.variant == Some(to);
        if on == m.enabled {
            continue;
        }
        match mods::set_enabled(m, on) {
            Ok(path) => changed.push(path.display().to_string()),
            Err(e) => failed.push(e),
        }
    }
    if failed.is_empty() {
        Ok(changed)
    } else {
        Err(failed.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::Info;
    use std::path::PathBuf;

    const BID: &str = "DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";
    const OTHER: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

    fn temp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("ew-retranslation-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A mod folder in the release's layout: `messages` message tables (with the
    /// game's `.zst` name), one layout archive, one voice table, and `ips` an
    /// ExeFS patch named after a build.
    fn copy(root: &Path, name: &str, messages: usize, ips: Option<&str>) -> PathBuf {
        let folder = root.join(name);
        let msg = folder.join("romfs/Msg/USen");
        std::fs::create_dir_all(&msg).unwrap();
        for i in 0..messages {
            std::fs::write(
                msg.join(format!("{i:03}_Test.msbt.zst")),
                [0x28, 0xB5, 0x2F, 0xFD, i as u8],
            )
            .unwrap();
        }
        std::fs::create_dir_all(folder.join("romfs/Layout/Textures")).unwrap();
        std::fs::write(
            folder.join("romfs/Layout/Textures/Common.arc.zst"),
            [1, 2, 3],
        )
        .unwrap();
        std::fs::create_dir_all(folder.join("romfs/Sound")).unwrap();
        std::fs::write(folder.join("romfs/Sound/V_EN.bin"), [4, 5]).unwrap();
        if let Some(build) = ips {
            std::fs::create_dir_all(folder.join("exefs")).unwrap();
            std::fs::write(
                folder.join(format!("exefs/{build}.ips")),
                b"IPS32\x00\x00\x01\x00\x00\x01\x00EEOF",
            )
            .unwrap();
        }
        folder
    }

    fn listed(root: &Path, name: &str) -> Mod {
        mods::list(root)
            .into_iter()
            .find(|m| m.name == name)
            .expect("the copy is installed")
    }

    #[test]
    fn names_the_two_variants() {
        assert_eq!(
            Variant::named("FEFW-UNBURGER-Honorifics-build-fefw-patch-v1-mod-0.1.0-public-test"),
            Some(Variant::Honorifics)
        );
        assert_eq!(
            Variant::named("FEFW-UNBURGER-No-Honorifics-build-fefw-patch-v1-mod-0.1.0-public-test"),
            Some(Variant::NoHonorifics)
        );
        assert_eq!(
            Variant::named("UNBURGER No Honorifics"),
            Some(Variant::NoHonorifics)
        );
        assert_eq!(
            Variant::named("FEFW-UNBURGER-NoHonorifics"),
            Some(Variant::NoHonorifics)
        );
        assert_eq!(Variant::named("FEFW-UNBURGER"), None);
        assert_eq!(Variant::named("Translation"), None);
    }

    #[test]
    fn recognises_the_release_layout_and_its_variant() {
        let d = temp("shape");
        copy(&d, "FEFW-UNBURGER-Honorifics", 20, Some(BID));
        let m = listed(&d, "FEFW-UNBURGER-Honorifics");
        let s = inspect(&m).expect("the layout is the release's");
        assert_eq!(s.variant, Some(Variant::Honorifics));
        assert_eq!(s.build.as_deref(), Some(BID));
        assert_eq!(s.messages, 20);
        assert_eq!(s.layouts, 1);
        assert_eq!(s.other, 1);
        assert!(s.complete());
        assert!(findings(std::slice::from_ref(&m), Some(BID)).is_empty());
    }

    #[test]
    fn a_mod_that_is_not_a_retranslation_is_left_alone() {
        let d = temp("other");
        // A texture pack: a RomFS with no message tables and no patch.
        let folder = d.join("Textures");
        std::fs::create_dir_all(folder.join("romfs/Character")).unwrap();
        std::fs::write(folder.join("romfs/Character/Face.bin"), [1]).unwrap();
        // A message fix with too few tables to be a translation.
        copy(&d, "Menu fix", 3, None);
        let list = mods::list(&d);
        for m in &list {
            assert!(
                inspect(m).is_none(),
                "{} was taken for a translation",
                m.name
            );
        }
        assert!(findings(&list, Some(BID)).is_empty());
    }

    #[test]
    fn both_variants_on_is_one_finding_with_the_shared_count() {
        let d = temp("both");
        copy(&d, "FEFW-UNBURGER-Honorifics", 20, Some(BID));
        copy(&d, "FEFW-UNBURGER-No-Honorifics", 20, Some(BID));
        let list = mods::list(&d);
        let f = findings(&list, Some(BID));
        let both = f
            .iter()
            .find_map(|x| match x {
                Finding::BothVariants {
                    honorifics,
                    no_honorifics,
                    files,
                } => Some((honorifics.clone(), no_honorifics.clone(), *files)),
                _ => None,
            })
            .expect("both switched-on variants are reported");
        assert_eq!(both.0, "FEFW-UNBURGER-Honorifics");
        assert_eq!(both.1, "FEFW-UNBURGER-No-Honorifics");
        assert_eq!(both.2, 22, "20 messages, the layout and the voice table");
        // The message names both variants and says what to do.
        let (label, detail) = f
            .iter()
            .find(|x| matches!(x, Finding::BothVariants { .. }))
            .unwrap()
            .message();
        assert!(label.contains("Both") && detail.contains("Switch one off"));
    }

    #[test]
    fn switching_a_variant_turns_only_that_one_on() {
        let d = temp("switch");
        copy(&d, "FEFW-UNBURGER-Honorifics", 20, Some(BID));
        copy(&d, "FEFW-UNBURGER-No-Honorifics", 20, Some(BID));
        let list = mods::list(&d);
        // Both start on; the switch leaves one on and renames the other out of play.
        let changed = switch(&list, Variant::NoHonorifics).unwrap();
        assert_eq!(changed.len(), 1);
        let after = mods::list(&d);
        let nohon = after
            .iter()
            .find(|m| m.name == "FEFW-UNBURGER-No-Honorifics")
            .unwrap();
        let hon = after
            .iter()
            .find(|m| m.name == "FEFW-UNBURGER-Honorifics")
            .unwrap();
        assert!(nohon.enabled && !hon.enabled);
        assert!(d
            .join("_FEFW-UNBURGER-Honorifics/romfs/Msg/USen/000_Test.msbt.zst")
            .is_file());
        assert!(
            findings(&after, Some(BID)).is_empty(),
            "one variant on is not a clash"
        );
        // The other way round, and the copy that is off says which variant it is.
        switch(&after, Variant::Honorifics).unwrap();
        let back = mods::list(&d);
        assert!(
            back.iter()
                .find(|m| m.name == "FEFW-UNBURGER-Honorifics")
                .unwrap()
                .enabled
        );
        assert!(
            !back
                .iter()
                .find(|m| m.name == "FEFW-UNBURGER-No-Honorifics")
                .unwrap()
                .enabled
        );
        assert!(switch(&back, Variant::Honorifics).unwrap().is_empty());
    }

    #[test]
    fn the_same_variant_twice_and_an_unnamed_copy_are_reported() {
        let d = temp("twice");
        copy(&d, "UNBURGER Honorifics", 20, Some(BID));
        copy(&d, "UNBURGER Honorifics (2)", 20, Some(BID));
        copy(&d, "UNBURGER", 20, Some(BID));
        let list = mods::list(&d);
        let f = findings(&list, Some(BID));
        assert!(f.iter().any(|x| matches!(x, Finding::Twice { .. })));
        assert!(f
            .iter()
            .any(|x| matches!(x, Finding::UnknownVariant { .. })));
        let (label, detail) = f
            .iter()
            .find(|x| matches!(x, Finding::Twice { .. }))
            .unwrap()
            .message();
        assert!(label.contains("installed twice"), "{label}");
        assert!(
            detail.contains("UNBURGER Honorifics") && detail.contains("remove one copy"),
            "{detail}"
        );
    }

    #[test]
    fn another_game_build_and_a_missing_patch_are_reported() {
        let d = temp("build");
        copy(&d, "UNBURGER-honorifics", 20, Some(OTHER));
        let m = listed(&d, "UNBURGER-honorifics");
        let f = findings(std::slice::from_ref(&m), Some(BID));
        let wrong = f
            .iter()
            .find(|x| matches!(x, Finding::WrongBuild { .. }))
            .expect("the build is compared");
        let (_, detail) = wrong.message();
        assert!(detail.contains(OTHER) && detail.contains(BID) && detail.contains("1.0"));
        // No game code prepared yet: the version is not guessed at.
        assert!(!findings(std::slice::from_ref(&m), None)
            .iter()
            .any(|x| matches!(x, Finding::WrongBuild { .. })));

        let d2 = temp("incomplete");
        copy(&d2, "FEFW-UNBURGER-No-Honorifics", 20, None);
        let m2 = listed(&d2, "FEFW-UNBURGER-No-Honorifics");
        let s2 = inspect(&m2).expect("the messages alone still identify the patch");
        assert!(!s2.complete());
        let f2 = findings(std::slice::from_ref(&m2), Some(BID));
        assert!(f2.iter().any(|x| matches!(x, Finding::Incomplete { .. })));
        let (label, detail) = f2
            .iter()
            .find(|x| matches!(x, Finding::Incomplete { .. }))
            .unwrap()
            .message();
        assert!(label.contains("code patch is missing"), "{label}");
        assert!(
            detail.contains("ExeFS") && detail.contains("Install the whole archive again"),
            "{detail}"
        );
        // An unnamed message-only mod is a different kind of mod, not a broken release.
        let d3 = temp("unnamed");
        copy(&d3, "Message fix", 20, None);
        assert!(findings(&mods::list(&d3), Some(BID)).is_empty());
    }

    /// The variant is written into the installed `emblemweave.json`: the two
    /// variants ship the same paths, so nothing in the files gives it away after
    /// a folder or title is renamed.
    #[test]
    fn the_install_records_the_variant_so_a_later_rename_keeps_it() {
        let d = temp("record");
        let staged = copy(&d, "FEFW-UNBURGER-No-Honorifics", 20, Some(BID));
        let mods_dir = d.join("mods");
        let installed = mods::install_from(
            &staged,
            &mods_dir,
            &Info {
                title: "FEFW-UNBURGER-No-Honorifics".into(),
                ..Info::default()
            },
        )
        .expect("the copy installs");
        assert_eq!(
            installed.mods,
            vec!["FEFW-UNBURGER-No-Honorifics".to_string()]
        );
        let m = mods::list(&mods_dir)
            .into_iter()
            .next()
            .expect("it is listed");
        assert_eq!(m.info.variant, "No Honorifics");
        let manifest = std::fs::read_to_string(m.path.join("emblemweave.json")).unwrap();
        assert!(
            manifest.contains("\"variant\": \"No Honorifics\""),
            "{manifest}"
        );
        // The folder and the title no longer say which variant this is.
        std::fs::rename(&m.path, mods_dir.join("Retranslation")).unwrap();
        let mut after = mods::list(&mods_dir)
            .into_iter()
            .next()
            .expect("it is listed after the rename");
        after.info.title = "Retranslation".into();
        assert_eq!(after.info.variant, "No Honorifics");
        assert_eq!(variant_of(&after), Some(Variant::NoHonorifics));
        // It still clashes with the Honorifics copy, from what was recorded.
        let hon = copy(&d, "FEFW-UNBURGER-Honorifics", 20, Some(BID));
        mods::install_from(
            &hon,
            &mods_dir,
            &Info {
                title: "FEFW-UNBURGER-Honorifics".into(),
                ..Info::default()
            },
        )
        .expect("the other variant installs");
        let list = mods::list(&mods_dir);
        assert!(findings(&list, Some(BID))
            .iter()
            .any(|f| matches!(f, Finding::BothVariants { .. })));
    }

    /// Both variants share every message table. The page must not start a
    /// composition for each one: ModWeave has nothing to merge, and one variant
    /// has to be switched off.
    #[test]
    fn files_shared_by_two_variants_are_identified_for_skipping() {
        let d = temp("nocompose");
        copy(&d, "FEFW-UNBURGER-Honorifics", 20, Some(BID));
        copy(&d, "FEFW-UNBURGER-No-Honorifics", 20, Some(BID));
        let list = mods::list(&d);
        let pairs = variant_pairs(&findings(&list, Some(BID)));
        assert_eq!(pairs.len(), 1);
        let shared = mods::conflicts(&list);
        assert_eq!(
            shared.len(),
            22,
            "20 messages, the layout and the voice table"
        );
        assert!(
            shared.iter().all(|c| variant_shared(c, &pairs)),
            "every file the two variants share is one to leave to a switch"
        );
        assert!(!variant_shared(
            &mods::Conflict {
                file: "msg/usen/a.msbt.zst".into(),
                mods: vec!["A".into(), "B".into()]
            },
            &pairs
        ));
        // With one variant off nothing is shared, so nothing is skipped.
        switch(&list, Variant::Honorifics).unwrap();
        let after = mods::list(&d);
        assert!(mods::conflicts(&after).is_empty());
        assert!(variant_pairs(&findings(&after, Some(BID))).is_empty());
    }

    /// Each variant on its own is recognized and on, and is no clash at all.
    /// The build its patch is named after is the required build: the same copy
    /// against another build says which build it needs.
    #[test]
    fn each_variant_alone_is_identified_and_on_with_no_warning() {
        for (name, variant) in [
            ("FEFW-UNBURGER-Honorifics", Variant::Honorifics),
            ("FEFW-UNBURGER-No-Honorifics", Variant::NoHonorifics),
        ] {
            let d = temp(&format!("alone-{}", variant.label().replace(' ', "-")));
            copy(&d, name, 20, Some(BID));
            let m = listed(&d, name);
            assert!(m.enabled, "{name} is on after it is installed");
            assert_eq!(
                variant_of(&m),
                Some(variant),
                "{name} is the variant its name says"
            );
            let s = inspect(&m).expect("the layout is the release's");
            assert_eq!(s.variant, Some(variant), "{name}");
            assert_eq!(
                s.build.as_deref(),
                Some(BID),
                "{name}: the patch names the build it needs"
            );
            assert!(s.complete());
            assert!(
                findings(std::slice::from_ref(&m), Some(BID)).is_empty(),
                "{name} alone is no clash"
            );
            let f = findings(std::slice::from_ref(&m), Some(OTHER));
            let wrong = f
                .iter()
                .find_map(|x| match x {
                    Finding::WrongBuild {
                        for_build,
                        game_build,
                        ..
                    } => Some((for_build.as_str(), game_build.as_str())),
                    _ => None,
                })
                .expect("another game build is reported");
            assert_eq!(
                wrong.0, BID,
                "the required build is the one the patch names"
            );
            assert_eq!(wrong.1, OTHER);
        }
    }

    /// The page's two switching buttons come from the clash itself. Each one
    /// leaves its own variant on, the other copy off, and no finding behind.
    #[test]
    fn the_clash_offers_both_variants_and_each_choice_leaves_one_on() {
        let d = temp("buttons");
        copy(&d, "FEFW-UNBURGER-Honorifics", 20, Some(BID));
        copy(&d, "FEFW-UNBURGER-No-Honorifics", 20, Some(BID));
        let f = findings(&mods::list(&d), Some(BID));
        assert_eq!(
            variant_pairs(&f),
            vec![(
                "FEFW-UNBURGER-Honorifics".to_string(),
                "FEFW-UNBURGER-No-Honorifics".to_string()
            )],
            "the buttons name the two copies the clash found"
        );
        for (to, on, off) in [
            (
                Variant::Honorifics,
                "FEFW-UNBURGER-Honorifics",
                "FEFW-UNBURGER-No-Honorifics",
            ),
            (
                Variant::NoHonorifics,
                "FEFW-UNBURGER-No-Honorifics",
                "FEFW-UNBURGER-Honorifics",
            ),
        ] {
            switch(&mods::list(&d), to).unwrap();
            let after = mods::list(&d);
            let active: Vec<&str> = after
                .iter()
                .filter(|m| m.enabled)
                .map(|m| m.name.as_str())
                .collect();
            assert_eq!(
                active,
                vec![on],
                "{} leaves only its own copy on",
                to.label()
            );
            assert!(
                d.join(format!("_{off}/romfs/Msg/USen/000_Test.msbt.zst"))
                    .is_file(),
                "{} has no file in play",
                to.label()
            );
            assert!(
                findings(&after, Some(BID)).is_empty(),
                "one variant on is no clash"
            );
        }
    }

    /// A copy whose name gives no variant, and one that says UNBURGER but does
    /// not hold the release's layout, are reported as what they are. Neither is
    /// called a variant, and neither is a false clash.
    #[test]
    fn an_unnamed_or_oddly_built_copy_is_reported_not_guessed() {
        let d = temp("diagnostics");
        copy(&d, "UNBURGER Retranslation", 20, Some(BID));
        copy(&d, "UNBURGER Honorifics (broken)", 3, Some(BID));
        let f = findings(&mods::list(&d), Some(BID));
        let (label, detail) = f
            .iter()
            .find(|x| matches!(x, Finding::UnknownVariant { .. }))
            .expect("the unnamed copy is reported")
            .message();
        assert!(label.contains("not named"));
        assert!(detail.contains("UNBURGER Retranslation"), "{detail}");
        let (label, detail) = f
            .iter()
            .find(|x| matches!(x, Finding::NotRecognised { .. }))
            .expect("the copy without the release layout is reported")
            .message();
        assert!(label.contains("not the UNBURGER release layout"), "{label}");
        assert!(detail.contains("UNBURGER Honorifics (broken)"), "{detail}");
        assert!(
            !f.iter()
                .any(|x| matches!(x, Finding::BothVariants { .. } | Finding::Twice { .. })),
            "nothing is claimed to be two copies of a variant it does not name"
        );
        // A name that gives a variant is still not enough: the files must be
        // complete for an install to record it, and the name must give one.
        let mut paths: Vec<String> = (0..20)
            .map(|i| format!("romfs/msg/usen/{i:03}_test.msbt.zst"))
            .collect();
        let mut c = crate::mods::Choice {
            label: "UNBURGER Honorifics".into(),
            romfs: None,
            exefs: None,
            extra_exefs: Vec::new(),
            fit: 0,
            files: paths.len(),
            paths: paths.clone(),
            extras: Vec::new(),
            extras_error: None,
            report: crate::modclass::Report::default(),
            patch_issues: Vec::new(),
            layout_adaptations: Vec::new(),
            code_platforms: Vec::new(),
        };
        assert_eq!(
            variant_to_record(
                &c,
                &Info {
                    title: "UNBURGER Honorifics".into(),
                    ..Info::default()
                }
            ),
            None,
            "no code patch: the install records no variant"
        );
        paths.push(format!("exefs/{BID}.ips"));
        c.paths = paths;
        c.label = "UNBURGER Retranslation".into();
        assert_eq!(
            variant_to_record(
                &c,
                &Info {
                    title: "UNBURGER Retranslation".into(),
                    ..Info::default()
                }
            ),
            None,
            "its name gives no variant"
        );
        assert_eq!(
            variant_to_record(
                &c,
                &Info {
                    title: "UNBURGER Honorifics".into(),
                    ..Info::default()
                }
            ),
            Some(Variant::Honorifics)
        );
    }

    #[test]
    fn build_ids_match_by_their_common_prefix() {
        assert!(same_build(BID, BID));
        assert!(same_build(BID, &BID[..32]));
        assert!(same_build(&BID.to_ascii_lowercase(), BID));
        assert!(!same_build(OTHER, BID));
        assert!(!same_build("", BID));
    }

    /// The real `v0.1.0` archives, when the test run is given their paths:
    /// `EW_UNBURGER_HONORIFICS` and `EW_UNBURGER_NOHONORIFICS`. The launcher's
    /// own unpacker needs its data folder, so the archives are read with the
    /// `zip` crate here, and everything from `prepare` onward runs for real.
    /// With `EW_FORTUNESWEAVE_ROMFS` set to the user's extracted RomFS, every file the
    /// patch ships must replace a game file at the same path.
    #[test]
    fn the_real_release_archives_install_and_check_out() {
        let (Ok(hon), Ok(nohon)) = (
            std::env::var("EW_UNBURGER_HONORIFICS"),
            std::env::var("EW_UNBURGER_NOHONORIFICS"),
        ) else {
            eprintln!("skipped: set EW_UNBURGER_HONORIFICS and EW_UNBURGER_NOHONORIFICS to the v0.1.0 zips");
            return;
        };
        let d = temp("real");
        let mods_dir = d.join("mods");
        for zip_path in [&hon, &nohon] {
            let zip_path = Path::new(zip_path);
            let stage = d.join(format!(
                "staged-{}",
                zip_path.file_stem().unwrap_or_default().to_string_lossy()
            ));
            let file = std::fs::File::open(zip_path).expect("the release archive");
            let mut zip = zip::ZipArchive::new(file).expect("a zip");
            zip.extract(&stage).expect("the archive unpacks");
            // The release names its variant in the one folder the archive
            // holds, which is the title the dialog shows.
            let title = std::fs::read_dir(&stage)
                .expect("the unpacked archive")
                .flatten()
                .find(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .expect("the archive's folder");
            assert!(
                title.contains("Honorifics"),
                "the release names its variant: {title}"
            );
            let info = Info {
                title,
                ..Info::default()
            };
            let prepared = mods::prepare(&stage, info.clone()).expect("the archive is a mod");
            assert_eq!(
                prepared.choices.len(),
                1,
                "{info:?}: one romfs and one exefs"
            );
            assert!(!prepared.unusable_exefs);
            let installed = mods::finish(&prepared, &[0], &mods_dir).expect("it installs");
            assert_eq!(installed.mods.len(), 1);
            assert!(installed.needs_build, "the ExeFS patch needs a build");
            let m = mods::list(&mods_dir)
                .into_iter()
                .find(|m| m.info.title == installed.mods[0])
                .expect("the installed mod is listed");
            assert_eq!(m.kind, Kind::Combined);
            assert!(m.enabled, "{}: a new install is on", m.info.title);
            let s = inspect(&m).expect("the installed copy is recognized");
            assert_eq!(s.messages, 519, "the release's message tables");
            assert_eq!(
                s.build.as_deref(),
                Some(BID),
                "its patch is named after game build 1.0"
            );
            let variant = s.variant.expect("the release names its variant");
            assert_eq!(variant, Variant::named(&m.name).unwrap());
            assert_eq!(
                m.info.variant,
                variant.label(),
                "the installed emblemweave.json records the variant"
            );
            assert!(m.path.join("romfs/Msg/USen/Chapter.msbt.zst").is_file());
            assert!(m
                .path
                .join("romfs/Layout/Textures/Common.arc.zst")
                .is_file());
            assert!(m.path.join("romfs/Sound/V_EN.bin").is_file());
            assert!(m.path.join(format!("exefs/{BID}.ips")).is_file());
            if let Ok(romfs) = std::env::var("EW_FORTUNESWEAVE_ROMFS") {
                let base = Path::new(&romfs);
                let mut files = Vec::new();
                walk(&m.path.join("romfs"), &m.path.join("romfs"), &mut files);
                let added: Vec<&String> =
                    files.iter().filter(|f| !base.join(f).is_file()).collect();
                assert!(
                    added.is_empty(),
                    "files with no game path to replace: {added:?}"
                );
            }
        }
        let list = mods::list(&mods_dir);
        let hon = list
            .iter()
            .find(|m| {
                !m.info.title.contains("No-Honorifics") && m.info.title.contains("Honorifics")
            })
            .unwrap();
        let nohon = list
            .iter()
            .find(|m| m.info.title.contains("No-Honorifics"))
            .unwrap();
        assert_eq!(variant_of(hon), Some(Variant::Honorifics));
        assert_eq!(variant_of(nohon), Some(Variant::NoHonorifics));
        // Both are on after two separate installs: the clash is reported.
        let f = findings(&list, Some(BID));
        assert!(
            f.iter()
                .any(|x| matches!(x, Finding::BothVariants { files, .. } if *files > 500)),
            "the two variants replace the same files: {f:?}"
        );
        // Each switch leaves exactly the chosen variant on, with its own paths.
        for (to, expected) in [
            (Variant::NoHonorifics, nohon.info.title.clone()),
            (Variant::Honorifics, hon.info.title.clone()),
        ] {
            switch(&mods::list(&mods_dir), to).unwrap();
            let after = mods::list(&mods_dir);
            let on: Vec<&str> = after
                .iter()
                .filter(|m| m.enabled)
                .map(|m| m.info.title.as_str())
                .collect();
            assert_eq!(
                on,
                vec![expected.as_str()],
                "{} is the only variant on",
                to.label()
            );
            assert!(
                findings(&after, Some(BID)).is_empty(),
                "{} alone is no clash",
                to.label()
            );
        }
        let after = mods::list(&mods_dir);
        // The real patch names the build it needs, and no other.
        let ins_wrong = crate::patches::inspect(&mods_dir, Some(OTHER.to_string()), Some(24 << 20));
        assert!(
            !ins_wrong.can_build(),
            "a patch for another build must be refused"
        );
        let wrong = findings(&after, Some(OTHER));
        assert!(
            wrong.iter().any(|f| matches!(f, Finding::WrongBuild { for_build, .. } if for_build.eq_ignore_ascii_case(BID))),
            "the warning names the build the release needs: {wrong:?}"
        );
        // The real IPS parses, and applies to a main of the 1.0 build only.
        let ins = crate::patches::inspect(&mods_dir, Some(BID.to_string()), Some(24 << 20));
        assert!(ins.can_build(), "{:?}", ins.errors());
        assert_eq!(ins.patches.len(), 1);
        assert_eq!(
            ins.patches[0].records.len(),
            3,
            "the IPS32 has three records"
        );
        // Two extracted archives and their copies: leave nothing behind.
        let _ = std::fs::remove_dir_all(&d);
    }
}
