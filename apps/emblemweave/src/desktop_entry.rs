//! The launcher's own desktop entry and icons, installed for the current user on first run.
//!
//! A folder install has no package manager to place a `.desktop` file, so KDE and GNOME have
//! nothing to match the running window against and draw a generic icon in the taskbar. This module
//! writes the entry and the hicolor icons into `$XDG_DATA_HOME` (usually `~/.local/share`) the
//! first time the window opens, and again whenever the installed entry points at a different copy
//! of the launcher, so a moved folder repairs itself.
//!
//! It never fails a start: a read-only home or a missing cache tool only prints one line. The
//! entry and the icons are compiled in, so this works from a bare folder with no files beside the
//! executable. `tools/install_linux_desktop.py` does the same job for a scripted install.

use std::path::{Path, PathBuf};

/// The entry as the repository ships it. `Exec` and `TryExec` are rewritten to this copy.
const DESKTOP_ENTRY: &str = include_str!("../../../packaging/linux/emblemweave.desktop");

/// The hicolor icons, at the sizes a theme asks for.
const ICONS: &[(&str, &[u8])] = &[
    (
        "16x16",
        include_bytes!("../../../packaging/linux/icons/hicolor/16x16/apps/emblemweave.png"),
    ),
    (
        "24x24",
        include_bytes!("../../../packaging/linux/icons/hicolor/24x24/apps/emblemweave.png"),
    ),
    (
        "32x32",
        include_bytes!("../../../packaging/linux/icons/hicolor/32x32/apps/emblemweave.png"),
    ),
    (
        "48x48",
        include_bytes!("../../../packaging/linux/icons/hicolor/48x48/apps/emblemweave.png"),
    ),
    (
        "64x64",
        include_bytes!("../../../packaging/linux/icons/hicolor/64x64/apps/emblemweave.png"),
    ),
    (
        "128x128",
        include_bytes!("../../../packaging/linux/icons/hicolor/128x128/apps/emblemweave.png"),
    ),
    (
        "256x256",
        include_bytes!("../../../packaging/linux/icons/hicolor/256x256/apps/emblemweave.png"),
    ),
    (
        "512x512",
        include_bytes!("../../../packaging/linux/icons/hicolor/512x512/apps/emblemweave.png"),
    ),
];

/// Install the entry and the icons when they are missing or point somewhere else. Called once, just
/// before the window opens; every other platform has nothing to do.
#[cfg(target_os = "linux")]
pub fn ensure_installed() {
    if let Err(e) = install() {
        eprintln!("desktop entry: {e}");
    }
}

#[cfg(not(target_os = "linux"))]
pub fn ensure_installed() {}

#[cfg(target_os = "linux")]
fn install() -> Result<(), String> {
    // A mounted AppImage is read-only and gets a new mount path every run, so an entry pointing at it would break
    // after the first close. An unpacked AppDir is updated by replacing the package and keeps `Exec=emblemweave`
    // on PATH through AppRun, so it also leaves desktop entries alone. RecompLauncher manages its own shortcuts.
    if crate::updater::running_appimage() || crate::updater::unpacked_appimage_layout() {
        return Ok(());
    }
    if std::env::var("RECOMPLAUNCHER").is_ok_and(|v| v.trim() == "1") {
        return Ok(());
    }
    let exe =
        std::env::current_exe().map_err(|e| format!("finding this copy of the launcher: {e}"))?;
    // A symlink in `~/.local/bin` should point the entry at the real file, so moving the link does
    // not break the icon.
    let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
    let data = data_home()?;
    let entry = data.join("applications/emblemweave.desktop");
    let wanted = entry_text(&exe);

    let entry_current = std::fs::read_to_string(&entry)
        .map(|have| have == wanted)
        .unwrap_or(false);
    let icons_current = ICONS.iter().all(|(size, bytes)| {
        std::fs::read(icon_path(&data, size))
            .map(|have| have == *bytes)
            .unwrap_or(false)
    });
    if entry_current && icons_current {
        return Ok(());
    }

    for (size, bytes) in ICONS {
        let path = icon_path(&data, size);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
        }
        std::fs::write(&path, bytes).map_err(|e| format!("writing {}: {e}", path.display()))?;
    }
    if let Some(dir) = entry.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    std::fs::write(&entry, &wanted).map_err(|e| format!("writing {}: {e}", entry.display()))?;

    refresh_caches(&data);
    Ok(())
}

/// The entry with this copy's path in `Exec` and `TryExec`. The arguments the entry passes (`%U`)
/// stay, and a path with a space is quoted the way the desktop entry spec asks.
#[cfg(target_os = "linux")]
fn entry_text(exe: &Path) -> String {
    let path = exe.display().to_string();
    let quoted = if path.contains(' ') {
        format!("\"{path}\"")
    } else {
        path
    };
    let mut out = String::with_capacity(DESKTOP_ENTRY.len() + quoted.len() * 2);
    for line in DESKTOP_ENTRY.lines() {
        if let Some(rest) = line.strip_prefix("Exec=") {
            let args = rest.split_once(' ').map(|(_, a)| a).unwrap_or("");
            out.push_str("Exec=");
            out.push_str(&quoted);
            if !args.is_empty() {
                out.push(' ');
                out.push_str(args);
            }
        } else if line.starts_with("TryExec=") {
            out.push_str("TryExec=");
            out.push_str(&quoted);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

#[cfg(target_os = "linux")]
fn data_home() -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .ok_or("HOME is not set, so there is nowhere to put the desktop entry")?;
    Ok(PathBuf::from(home).join(".local/share"))
}

#[cfg(target_os = "linux")]
fn icon_path(data: &Path, size: &str) -> PathBuf {
    data.join("icons/hicolor")
        .join(size)
        .join("apps/emblemweave.png")
}

/// Ask the desktop to notice the new files. Each tool is optional, and none of them may hold up the
/// window, so they run detached and their failures are ignored.
#[cfg(target_os = "linux")]
fn refresh_caches(data: &Path) {
    use std::process::{Command, Stdio};
    let applications = data.join("applications");
    let icons = data.join("icons/hicolor");
    let runs: [&[&std::ffi::OsStr]; 4] = [
        &[
            std::ffi::OsStr::new("update-desktop-database"),
            applications.as_os_str(),
        ],
        &[
            std::ffi::OsStr::new("gtk-update-icon-cache"),
            icons.as_os_str(),
        ],
        &[std::ffi::OsStr::new("kbuildsycoca6")],
        &[std::ffi::OsStr::new("kbuildsycoca5")],
    ];
    // Run them on one background thread that waits for each child, so the optional cache helpers never open a
    // terminal, never hold up the window, and are reaped instead of being left as zombies or orphans.
    let jobs: Vec<(std::ffi::OsString, Vec<std::ffi::OsString>)> = runs
        .iter()
        .map(|run| {
            (
                run[0].to_os_string(),
                run[1..].iter().map(|a| a.to_os_string()).collect(),
            )
        })
        .collect();
    let _ = std::thread::Builder::new()
        .name("ew-desktop-cache".into())
        .spawn(move || {
            for (program, args) in jobs {
                let _ = Command::new(&program)
                    .args(&args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        });
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_entry_runs_this_copy_and_keeps_the_arguments() {
        let text = entry_text(Path::new("/opt/EmblemWeave/EmblemWeave"));
        assert!(
            text.contains("Exec=/opt/EmblemWeave/EmblemWeave %U"),
            "{text}"
        );
        assert!(
            text.contains("TryExec=/opt/EmblemWeave/EmblemWeave"),
            "{text}"
        );
        assert!(text.contains("StartupWMClass=EmblemWeave"), "{text}");
        assert!(text.contains("Icon=emblemweave"), "{text}");
    }

    #[test]
    fn a_path_with_a_space_is_quoted() {
        let text = entry_text(Path::new("/home/me/My Games/EmblemWeave"));
        assert!(
            text.contains("Exec=\"/home/me/My Games/EmblemWeave\" %U"),
            "{text}"
        );
    }

    #[test]
    fn every_icon_is_a_png() {
        for (size, bytes) in ICONS {
            assert!(bytes.starts_with(b"\x89PNG"), "{size} is not a PNG");
        }
    }
}
