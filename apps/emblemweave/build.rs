//! Build metadata and Windows executable branding.
//!
//! Records the git revision for the About page and, on Windows, embeds the
//! EmblemWeave icon and version information into the executable.
//!
//! The launcher also carries the full commit as `ew-build-commit:<sha>` so a
//! deploy script can compare the exact artifact with HEAD (tools/check_exe_revision.ps1).
//! A stale revision cannot be noticed from the tree alone: after a rebase the
//! tree can be identical while HEAD names a different commit, and a reused
//! `target/` then ships the old binary. The deploy guard refuses that.

use std::path::PathBuf;
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Every path whose change moves HEAD. `../../.git` is the worktree pointer file in a linked worktree (`.worktrees/*`),
/// not a directory, so the ref is resolved through `git rev-parse --absolute-git-dir` instead of guessed. Cargo ignores
/// paths that do not exist yet and starts watching them once they appear.
fn watch_git() {
    let mut paths: Vec<PathBuf> = vec![
        PathBuf::from("../../.git/HEAD"),
        PathBuf::from("../../.git/index"),
        PathBuf::from("../../.git/packed-refs"),
    ];
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]).map(PathBuf::from) {
        paths.push(dir.join("HEAD"));
        paths.push(dir.join("index"));
        paths.push(dir.join("packed-refs"));
        paths.push(dir.join("refs"));
        if let Ok(head) = std::fs::read_to_string(dir.join("HEAD")) {
            if let Some(r) = head.trim().strip_prefix("ref: ") {
                paths.push(dir.join(r));
            }
        }
    }
    for p in paths {
        println!("cargo:rerun-if-changed={}", p.display());
    }
}

fn main() {
    let commit = git(&["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let short = git(&["rev-parse", "--short", "HEAD"])
        .unwrap_or_else(|| commit.chars().take(7).collect::<String>());
    println!("cargo:rustc-env=EW_GIT_REV={short}");
    println!("cargo:rustc-env=EW_BUILD_COMMIT={commit}");
    // One literal string a packager can find in the binary without running it, so
    // `tools/package_linux.py` can refuse a launcher built before the source it
    // ships. The `{}`-style line above leaves the hash in a separate literal, so
    // a byte scan cannot pair the marker with it.
    println!("cargo:rustc-env=EW_BUILD_STAMP=ew-build-commit:{commit}");
    watch_git();
    println!("cargo:rerun-if-changed=assets/icon.ico");

    // The compatibility tool travels with the launcher the way Trinity Core and trinity-modweave do: a clean install
    // analyses a package without anyone building Trinity first. The asset is per platform, and a missing one is a
    // warning rather than a build failure, so a source build still works; the page then says the analysis is
    // unavailable instead of shipping a binary the build does not have.
    // The paths are relative to this package (`apps/emblemweave`), so the shared
    // asset folder at the workspace root is two levels up, as `include_bytes!`
    // in `src/modweave.rs` already assumes.
    let compat_asset = if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        "../../assets/compat/trinity-compat.exe"
    } else {
        "../../assets/compat/trinity-compat"
    };
    println!("cargo:rerun-if-changed={compat_asset}");
    let asset_path = PathBuf::from(compat_asset);
    let bundled = if asset_path.is_file() {
        let absolute = asset_path
            .canonicalize()
            .unwrap_or_else(|_| asset_path.clone());
        format!("Some(include_bytes!({:?}))", absolute.display().to_string())
    } else {
        println!(
            "cargo:warning={compat_asset} is missing: the launcher will report the compatibility analysis as unavailable"
        );
        "None".to_string()
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    std::fs::write(
        out.join("compat_asset.rs"),
        format!(
            "/// The bundled trinity-compat for this platform, when the build has one.\npub const BUNDLED: Option<&[u8]> = {bundled};\n"
        ),
    )
    .expect("writing the compat asset include");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "EmblemWeave")
            .set(
                "FileDescription",
                "EmblemWeave: native PC recompilation launcher",
            )
            .set("CompanyName", "XiØN")
            .set(
                "LegalCopyright",
                "XiØN. Not affiliated with Nintendo or Intelligent Systems.",
            );
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the Windows resources: {e}");
        }
    }
}
