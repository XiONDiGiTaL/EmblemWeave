//! Command-line startup parsing shared by the launcher, RecompLauncher setup and direct
//! start, `--play` and `--build-shaders`: the `--game` option.
//!
//! Normal startup must not depend on the `--play` gameplay probe. This module owns the
//! `--game` parser and applies the named dump the way Game Setup's detection does: a folder,
//! a `.nup` dump and a package all resolve to the ExeFS and RomFS pair.

use std::path::Path;

/// What `--game` says on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GameArg {
    /// No `--game` option.
    Absent,
    /// `--game` was given without a usable path (`--game`, `--game=`, or followed by another option).
    Missing,
    /// A non-empty path that is not another option.
    Path(String),
}

/// Parse `--game PATH` or `--game=PATH`. Another option after `--game` is not a path.
pub(crate) fn parse_game_arg(args: &[String]) -> GameArg {
    for (i, arg) in args.iter().enumerate() {
        if arg == "--game" {
            return match args.get(i + 1) {
                Some(path) if !path.trim().is_empty() && !path.starts_with("--") => {
                    GameArg::Path(path.clone())
                }
                _ => GameArg::Missing,
            };
        }
        if let Some(path) = arg.strip_prefix("--game=") {
            return if !path.trim().is_empty() && !path.starts_with("--") {
                GameArg::Path(path.to_string())
            } else {
                GameArg::Missing
            };
        }
    }
    GameArg::Absent
}

/// `--game PATH` when it names a path.
pub(crate) fn game_arg(args: &[String]) -> Option<String> {
    match parse_game_arg(args) {
        GameArg::Path(path) => Some(path),
        _ => None,
    }
}

/// Put the dump named by `--game` in place of the saved selection, the way Game Setup's
/// detection does. A failed pick leaves the saved selection untouched.
pub(crate) fn apply_game_arg(config: &mut crate::config::Config, game: &str) -> Result<(), String> {
    apply_game_arg_with(config, game, &mut |_, _| {})
}

/// [`apply_game_arg`], reporting how many bytes of a package have been unpacked and how many
/// there are, for callers that print progress while a large package is unpacked. The config
/// changes only when detection found a complete, valid dump; a failed pick leaves the saved
/// selection untouched.
pub(crate) fn apply_game_arg_with(
    config: &mut crate::config::Config,
    game: &str,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), String> {
    if !Path::new(game).exists() {
        return Err(format!("--game {game}: that path is not there"));
    }
    // The saved ExeFS, RomFS, DLC and metadata belong to the saved game. Detection keeps
    // an explicit path over what it finds, so they have to go or the old game would still
    // be used. Work on a copy so a bad pick cannot leave stale or partial paths behind.
    let mut paths = config.paths.clone();
    paths.game_root = game.to_string();
    paths.exefs.clear();
    paths.romfs.clear();
    paths.dlc.clear();
    paths.nacp.clear();
    paths.decoded.clear();
    let found = crate::gamedata::detect_with(&paths, progress, &|| false);
    // A corrupt package or unreadable file is the useful cause; report it before the generic
    // missing-folder messages. The generic "not found" checks still produce those messages.
    if let Some(blocking) = found.checks.iter().find(|c| {
        c.severity == crate::gamedata::Severity::Error
            && c.label != "Decoded module"
            && c.label != "Game folder"
            && !c.detail.starts_with("not found")
    }) {
        return Err(format!(
            "--game {game}: {}: {}",
            blocking.label, blocking.detail
        ));
    }
    let Some(exefs) = found.exefs.clone() else {
        return Err(format!(
            "--game {game}: no ExeFS folder under that path; choose a .nup, .nx, .nsp, .xci or an extracted game folder"
        ));
    };
    let Some(romfs) = found.romfs.clone() else {
        return Err(format!(
            "--game {game}: no RomFS folder under that path; the game dump is incomplete"
        ));
    };
    // A valid ExeFS has a readable `main` module; a dump with a wrong or incomplete ExeFS
    // must fail here instead of reaching the engine with a broken selection.
    if !found.has_main_module() {
        let detail = found
            .checks
            .iter()
            .find(|c| c.severity == crate::gamedata::Severity::Error && c.label == "ExeFS")
            .map(|c| c.detail.clone())
            .unwrap_or_else(|| format!("{} has no readable main module", exefs.display()));
        return Err(format!("--game {game}: ExeFS: {detail}"));
    }
    if let Some(blocking) = found
        .checks
        .iter()
        .find(|c| c.severity == crate::gamedata::Severity::Error && c.label != "Decoded module")
    {
        return Err(format!(
            "--game {game}: {}: {}",
            blocking.label, blocking.detail
        ));
    }
    paths.exefs = exefs.display().to_string();
    paths.romfs = romfs.display().to_string();
    if let Some(dlc) = found.dlc {
        paths.dlc = dlc.display().to_string();
    }
    if let Some(nacp) = found.nacp {
        paths.nacp = nacp.display().to_string();
    }
    // Keep an already decoded module only when it matches this dump's module header;
    // stale segments from another dump are left for the build/preparation step to remake.
    if found.segments.iter().all(|segment| segment.ok()) {
        if let Some(decoded) = found.decoded {
            paths.decoded = decoded.display().to_string();
        }
    }
    config.paths = paths;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// A minimal readable NSO0 module named `app`, enough for an ExeFS scan.
    fn synthetic_nso() -> Vec<u8> {
        let mut v = vec![0u8; 0x200];
        v[0..4].copy_from_slice(b"NSO0");
        let put = |v: &mut [u8], off: usize, val: u32| {
            v[off..off + 4].copy_from_slice(&val.to_le_bytes());
        };
        put(&mut v, 0x10, 0x104); // text.file_offset, just past the name
        put(&mut v, 0x1C, 0x100); // header_size
        put(&mut v, 0x2C, 4); // name_len
        v[0x100..0x104].copy_from_slice(b"app\0");
        v
    }

    /// An extracted game dump with a readable `main` module and a non-empty RomFS.
    fn game_dump(root: &Path) {
        let exefs = root.join("exefs");
        let romfs = root.join("romfs");
        std::fs::create_dir_all(&exefs).unwrap();
        std::fs::create_dir_all(&romfs).unwrap();
        std::fs::write(exefs.join("main"), synthetic_nso()).unwrap();
        std::fs::write(romfs.join("Fs.bin.zst"), b"index").unwrap();
    }

    #[test]
    fn game_argument_accepts_equals_form_and_reports_missing_value() {
        assert_eq!(game_arg(&args(&["--game=/x/y"])).as_deref(), Some("/x/y"));
        assert_eq!(
            game_arg(&args(&["--game", "/x/y"])).as_deref(),
            Some("/x/y")
        );
        assert_eq!(parse_game_arg(&args(&["--game"])), GameArg::Missing);
        assert_eq!(parse_game_arg(&args(&["--game="])), GameArg::Missing);
        assert_eq!(
            parse_game_arg(&args(&["--game", "--direct"])),
            GameArg::Missing
        );
        assert_eq!(parse_game_arg(&args(&["--game", "  "])), GameArg::Missing);
        assert_eq!(parse_game_arg(&args(&["other"])), GameArg::Absent);

        // A Windows path after `--game` is kept as written.
        assert_eq!(
            game_arg(&args(&[
                "EmblemWeave.exe",
                "--game",
                r"C:\Games\FortunesWeave.nup"
            ])),
            Some(r"C:\Games\FortunesWeave.nup".to_string())
        );
        assert_eq!(game_arg(&args(&["EmblemWeave.exe"])), None);
        assert_eq!(game_arg(&args(&["EmblemWeave.exe", "--game"])), None);
        assert_eq!(
            game_arg(&args(&["EmblemWeave.exe", "--game", "--page", "Overview"])),
            None
        );
    }

    #[test]
    fn the_game_argument_names_the_exefs_and_romfs_of_that_dump() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        game_dump(root);
        let mut config = crate::config::Config::default();
        config.paths.exefs = "/saved/exefs".into();
        config.paths.romfs = "/saved/romfs".into();
        config.paths.dlc = "/saved/dlc".into();
        config.paths.nacp = "/saved/control.nacp".into();
        apply_game_arg(&mut config, root.to_str().unwrap()).unwrap();
        assert_eq!(config.paths.game_root, root.display().to_string());
        assert_eq!(Path::new(&config.paths.exefs), root.join("exefs"));
        assert_eq!(Path::new(&config.paths.romfs), root.join("romfs"));
        assert!(config.paths.dlc.is_empty(), "stale DLC path kept");
        assert!(config.paths.nacp.is_empty(), "stale control.nacp kept");

        let missing = root.join("not-a-dump");
        let err = apply_game_arg(&mut config, missing.to_str().unwrap()).unwrap_err();
        assert!(err.contains("is not there"), "{err}");

        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        let err = apply_game_arg(&mut config, empty.to_str().unwrap()).unwrap_err();
        assert!(err.contains("no ExeFS"), "{err}");
    }

    #[test]
    fn a_game_path_with_spaces_and_non_ascii_characters_is_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("My Game Dump ü 日本");
        game_dump(&root);
        let mut config = crate::config::Config::default();
        apply_game_arg(&mut config, root.to_str().unwrap()).unwrap();
        assert_eq!(config.paths.game_root, root.display().to_string());
        assert_eq!(Path::new(&config.paths.exefs), root.join("exefs"));
        assert_eq!(Path::new(&config.paths.romfs), root.join("romfs"));
    }

    #[test]
    fn a_corrupt_package_reports_its_game_file_cause_not_missing_exefs() {
        let dir = tempfile::tempdir().unwrap();
        let cases: [(&str, &[u8], &str); 2] = [
            ("corrupt.nup", b"NUP\x01", "reading the .nup superblock"),
            ("corrupt.nsp", b"PFS0", "too small to be a .nsp"),
        ];
        for (name, bytes, cause) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            let mut config = crate::config::Config::default();
            config.paths.game_root = "/saved/game".into();
            config.paths.exefs = "/saved/exefs".into();
            config.paths.romfs = "/saved/romfs".into();
            let err = apply_game_arg(&mut config, path.to_str().unwrap()).unwrap_err();
            assert!(
                err.starts_with(&format!("--game {}: Game file: ", path.display())),
                "{err}"
            );
            assert!(err.contains(cause), "{err}");
            assert!(
                !err.contains("no ExeFS"),
                "generic missing-ExeFS message hid the cause: {err}"
            );
            assert_eq!(config.paths.game_root, "/saved/game");
            assert_eq!(config.paths.exefs, "/saved/exefs");
            assert_eq!(config.paths.romfs, "/saved/romfs");
        }
    }

    #[test]
    fn a_dump_missing_required_content_is_rejected_and_keeps_the_saved_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // ExeFS folder exists but has no readable `main` module.
        std::fs::create_dir_all(root.join("exefs")).unwrap();
        std::fs::create_dir_all(root.join("romfs")).unwrap();
        std::fs::write(root.join("romfs").join("Fs.bin.zst"), b"index").unwrap();
        let mut config = crate::config::Config::default();
        config.paths.game_root = "/saved/game".into();
        config.paths.exefs = "/saved/exefs".into();
        config.paths.romfs = "/saved/romfs".into();
        let err = apply_game_arg(&mut config, root.to_str().unwrap()).unwrap_err();
        assert!(err.contains("ExeFS") && err.contains("main"), "{err}");
        assert_eq!(config.paths.game_root, "/saved/game");
        assert_eq!(config.paths.exefs, "/saved/exefs");
        assert_eq!(config.paths.romfs, "/saved/romfs");

        // ExeFS is valid, RomFS is empty.
        let romfs_root = dir.path().join("wrong-romfs");
        game_dump(&romfs_root);
        std::fs::remove_dir_all(romfs_root.join("romfs")).unwrap();
        std::fs::create_dir_all(romfs_root.join("romfs")).unwrap();
        let err = apply_game_arg(&mut config, romfs_root.to_str().unwrap()).unwrap_err();
        assert!(err.contains("RomFS") && err.contains("empty"), "{err}");
        assert_eq!(config.paths.exefs, "/saved/exefs");
    }
}
