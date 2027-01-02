//! The player build path: a runtime compiled at release time (`weavecore.dll` and
//! its import library) plus the lifted game code compiled with Zig.
//!
//! The engine's `game-build/release/weavecore_build.py` builds the game this way for
//! the engine's own release. An EmblemWeave release package carries the same
//! payload under `engine/weavecore/tools/build/`, so a player never installs
//! Visual Studio, the Windows SDK, LLVM, CMake or Ninja: the release compiles
//! the runtime once, and the launcher downloads only the pinned Zig compiler
//! (through `portable.rs`) and compiles what depends on the player's own dump.
//!
//! A source checkout has no such payload, so it keeps the developer build in
//! `engine.rs` with the carried LLVM/CMake toolchain and the installed Visual
//! Studio C++ tools and Windows SDK.

use std::io::Read;
use std::path::{Path, PathBuf};

/// Pinned Zig compiler. Keep in step with `portable::PIECES` and the engine's
/// `game-build/scripts/make-release.ps1`; a unit test checks the three agree.
pub const ZIG_VERSION: &str = "0.17.0";
pub const ZIG_FILE: &str = "zig-x86_64-windows-0.17.0.zip";
pub const ZIG_URL: &str = "https://ziglang.org/download/0.17.0/zig-x86_64-windows-0.17.0.zip";
pub const ZIG_SHA256: &str = "b5663f69581dcf391293fbf16c06cb80d81d806545ce618b4d0bab7f0eb8c428";
pub const ZIG_BYTES: u64 = 100_268_137;

/// Files that together make the prebuilt player runtime usable. The script is
/// tracked in the engine tree; the rest is produced by the release pipeline
/// (`game-build/scripts/build_weavecore.ps1 -Target weavecore_rt -CMakeArgs "-DWEAVECORE_RT_DLL=ON"`).
pub const RUNTIME_FILES: &[&str] = &[
    "tools/build/weavecore.dll",
    "tools/build/sdk/weavecore.lib",
    "tools/build/sdk/weavecore_stub.cpp",
    "tools/build/sdk/weavecore_rt_api.h",
    "tools/build/sdk/weavecore_fma.c",
    "tools/build/sdk/weavecore.rc",
    "tools/build/sdk/weavecore.manifest",
    "tools/build/sdk/weavecore.ico",
    "game-build/release/weavecore_build.py",
];

/// A complete prebuilt runtime payload inside the engine tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runtime {
    /// The engine tree (`…/engine/weavecore`).
    pub root: PathBuf,
    /// The staged payload folder (`tools/build`).
    pub dir: PathBuf,
    /// `weavecore.dll`: the runtime, copied beside `weavecore.exe` when the game is built.
    pub dll: PathBuf,
    /// Import library and stub sources (`tools/build/sdk`).
    pub sdk: PathBuf,
    /// `game-build/release/weavecore_build.py`.
    pub script: PathBuf,
}

/// The first file of the payload that is missing, or `Ok(())` when all are
/// there. A checkout without the payload is not an error: it uses the developer
/// build. A partial payload is reported so a damaged release zip is not read as
/// "source checkout".
pub fn payload_problem(root: &Path) -> Result<(), String> {
    for rel in RUNTIME_FILES {
        let path = root.join(rel);
        if !path.is_file() {
            return Err(format!(
                "the bundled game runtime is incomplete: {} is missing",
                path.display()
            ));
        }
    }
    Ok(())
}

/// The prebuilt runtime payload, when this engine tree carries all of it.
pub fn runtime(root: &Path) -> Option<Runtime> {
    if payload_problem(root).is_err() {
        return None;
    }
    Some(Runtime {
        root: root.to_path_buf(),
        dir: root.join("tools").join("build"),
        dll: root.join("tools").join("build").join("weavecore.dll"),
        sdk: root.join("tools").join("build").join("sdk"),
        script: root
            .join("game-build")
            .join("release")
            .join("weavecore_build.py"),
    })
}

/// Whether any part of the payload is present: a partial payload means a
/// damaged package, while no payload at all means a source checkout.
pub fn payload_started(root: &Path) -> bool {
    RUNTIME_FILES
        .iter()
        .filter(|rel| rel.starts_with("tools/build/"))
        .any(|rel| root.join(rel).exists())
}

/// Whether this install is a player build: the engine tree carries the prebuilt runtime payload under
/// `tools/build`. A partial payload still counts, so a damaged release reports the missing file instead
/// of falling back to the developer toolchain's Visual Studio and Windows SDK.
pub fn player_mode() -> bool {
    cfg!(windows) && crate::engine::root().is_some_and(|root| payload_started(&root))
}

/// Make sure the managed Zig compiler is in place, downloading and hash-checking the pinned archive on first use.
/// Returns the path of `zig.exe`.
pub fn ensure_zig(
    root: &Path,
    progress: &dyn Fn(f32, String),
    canceled: &dyn Fn() -> bool,
) -> Result<PathBuf, String> {
    if let Some(zig) = zig_in(root) {
        return Ok(zig);
    }
    if !cfg!(windows) {
        return Err("the Zig compiler is provisioned only on Windows; on Linux install zig with your package manager".into());
    }
    let Some(piece) = crate::portable::piece("zig") else {
        return Err("this launcher has no pinned Zig compiler entry".into());
    };
    crate::portable::ensure_piece(piece, progress, canceled)?;
    zig_in(root).ok_or_else(|| {
        format!(
            "Zig {ZIG_VERSION} was unpacked but zig.exe is not in {}",
            crate::portable::bin_dir_for(root).display()
        )
    })
}

/// Where the managed Zig executable lives once `portable.rs` fetched it, or a
/// copy bundled by a package (`tools/build/zig/zig.exe`).
pub fn zig_in(root: &Path) -> Option<PathBuf> {
    [
        crate::portable::bin_dir_for(root).join("zig.exe"),
        root.join("tools").join("build").join("zig").join("zig.exe"),
        root.join("tools").join("bin").join("zig.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// The Zig compiler for this engine tree, if present.
pub fn zig(root: &Path) -> Option<PathBuf> {
    zig_in(root)
}

/// Copy the runtime files beside the executable a player build just wrote:
/// `weavecore.dll` (the executable imports it), the two fonts the runtime loads
/// from its own folder, and any ASTC decoder DLL the runtime build produced.
pub fn stage_runtime(exe: &Path, rt: &Runtime) -> Result<(), String> {
    let beside = exe
        .parent()
        .ok_or_else(|| format!("{} has no folder", exe.display()))?;
    std::fs::create_dir_all(beside).map_err(|e| format!("creating {}: {e}", beside.display()))?;
    let dst = beside.join("weavecore.dll");
    if rt.dll != dst {
        std::fs::copy(&rt.dll, &dst)
            .map_err(|e| format!("copying {} beside weavecore.exe: {e}", rt.dll.display()))?;
    }
    // Existing code-mod DLLs import the legacy runtime file name. The exports
    // are identical, so a copy beside the executable keeps those mods loading.
    let legacy_dst = beside.join("fefw_rt.dll");
    if legacy_dst != dst {
        std::fs::copy(&dst, &legacy_dst)
            .map_err(|e| format!("copying the legacy runtime name beside weavecore.exe: {e}"))?;
    }
    let fonts = beside.join("fonts");
    std::fs::create_dir_all(&fonts).map_err(|e| format!("creating {}: {e}", fonts.display()))?;
    for name in ["DejaVuSans.ttf", "Sora.ttf"] {
        let from = rt
            .root
            .join("runtime")
            .join("assets")
            .join("fonts")
            .join(name);
        if from.is_file() {
            std::fs::copy(&from, fonts.join(name))
                .map_err(|e| format!("copying font {name} beside weavecore.exe: {e}"))?;
        }
    }
    if let Ok(entries) = std::fs::read_dir(&rt.dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("astcdec-") && name.ends_with("-shared.dll") {
                let _ = std::fs::copy(entry.path(), beside.join(name.as_ref()));
            }
        }
    }
    Ok(())
}

/// Search a file for an ASCII marker without loading a 170 MB executable into
/// memory. Used to tell a player build (which imports `weavecore.dll`) from a
/// developer build (one self-contained executable).
pub fn file_contains_ascii(path: &Path, needle: &[u8]) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; 1 << 20];
    let mut carry: Vec<u8> = Vec::new();
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) | Err(_) => return false,
            Ok(n) => n,
        };
        let mut window = carry.clone();
        window.extend_from_slice(&buf[..n]);
        if window.windows(needle.len()).any(|w| w == needle) {
            return true;
        }
        let keep = needle.len().saturating_sub(1).min(window.len());
        carry = window[window.len() - keep..].to_vec();
    }
}

/// x64 machine type from a PE file's COFF header.
fn pe_machine(path: &Path) -> Result<u16, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut dos = [0u8; 64];
    file.read_exact(&mut dos).map_err(|_| {
        format!(
            "{} is truncated: it has no complete DOS header",
            path.display()
        )
    })?;
    if &dos[0..2] != b"MZ" {
        return Err(format!("{} is not a Windows program", path.display()));
    }
    let pe_at = u32::from_le_bytes([dos[0x3c], dos[0x3d], dos[0x3e], dos[0x3f]]) as u64;
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(pe_at))
        .map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut coff = [0u8; 6];
    file.read_exact(&mut coff).map_err(|_| {
        format!(
            "{} is truncated: it has no complete PE header",
            path.display()
        )
    })?;
    if &coff[0..4] != b"PE\0\0" {
        return Err(format!("{} is not a PE image", path.display()));
    }
    Ok(u16::from_le_bytes([coff[4], coff[5]]))
}

/// Whether an executable imports `weavecore.dll` and what stops it from starting
/// because of that: a missing DLL beside it, or one that is not an x64 image.
/// A self-contained developer build imports nothing like that and passes.
pub fn runtime_defect(exe: &Path) -> Option<String> {
    if !file_contains_ascii(exe, b"weavecore.dll") {
        return None;
    }
    let Some(dir) = exe.parent() else {
        return Some("has no folder for the weavecore.dll it needs".to_string());
    };
    let dll = dir.join("weavecore.dll");
    if !dll.is_file() {
        return Some(format!(
            "needs the bundled runtime {} beside it; press Build the game again so the launcher copies it there",
            dll.display()
        ));
    }
    match pe_machine(&dll) {
        Ok(0x8664) => None,
        Ok(machine) => Some(format!(
            "{} is for another processor (machine {machine:#06x}), not x64; press Build the game again",
            dll.display()
        )),
        Err(why) => Some(format!(
            "{} is damaged ({why}); press Build the game again",
            dll.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload_fixture(root: &Path) {
        for rel in RUNTIME_FILES {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"x").unwrap();
        }
    }

    fn fake_pe(machine: u16) -> Vec<u8> {
        let mut b = vec![0u8; 64];
        b[0..2].copy_from_slice(b"MZ");
        b[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
        b.extend_from_slice(b"PE\0\0");
        b.extend_from_slice(&machine.to_le_bytes());
        b.extend_from_slice(&[0u8; 16]);
        b
    }

    #[test]
    fn a_complete_payload_is_found_and_a_partial_one_is_named() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert!(runtime(root).is_none());
        assert!(!payload_started(root), "an empty tree is a source checkout");
        payload_fixture(root);
        let rt = runtime(root).expect("complete payload");
        assert_eq!(rt.dll, root.join("tools/build/weavecore.dll"));
        assert_eq!(rt.sdk, root.join("tools/build/sdk"));
        assert!(payload_started(root));
        std::fs::remove_file(root.join("tools/build/sdk/weavecore.lib")).unwrap();
        assert!(runtime(root).is_none());
        let why = payload_problem(root).unwrap_err();
        assert!(why.contains("weavecore.lib"), "{why}");
        assert!(
            payload_started(root),
            "a partial payload is not a source checkout"
        );
    }

    #[test]
    fn zig_is_found_in_the_managed_tools_folder_or_the_payload() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert!(zig(root).is_none());
        let managed = root.join("tools/bin/zig.exe");
        std::fs::create_dir_all(managed.parent().unwrap()).unwrap();
        std::fs::write(&managed, b"x").unwrap();
        assert_eq!(zig(root), Some(managed));
    }

    #[test]
    fn the_zig_pin_matches_the_portable_piece_and_the_engine_release_script() {
        let piece = crate::portable::piece("zig").expect("zig is a carried piece");
        assert_eq!(piece.version, ZIG_VERSION);
        assert_eq!(piece.file, ZIG_FILE);
        assert_eq!(piece.url, ZIG_URL);
        assert_eq!(piece.sha256, ZIG_SHA256);
        assert_eq!(piece.bytes, ZIG_BYTES);
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../engine/weavecore/game-build/scripts/make-release.ps1");
        let text = std::fs::read_to_string(&script).unwrap_or_default();
        assert!(
            text.contains(ZIG_VERSION),
            "make-release.ps1 pins another Zig version"
        );
        assert!(
            text.contains(ZIG_SHA256),
            "make-release.ps1 pins another Zig hash"
        );
    }

    #[test]
    fn a_player_executable_needs_a_real_x64_runtime_beside_it() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let exe = dir.join("weavecore.exe");
        // A self-contained developer build names no weavecore.dll and needs no sibling file.
        std::fs::write(&exe, fake_pe(0x8664)).unwrap();
        assert_eq!(runtime_defect(&exe), None);
        // A player build imports it: without the sibling DLL the game is not playable.
        std::fs::write(&exe, b"MZ ... weavecore.dll ...").unwrap();
        let why = runtime_defect(&exe).expect("missing runtime DLL");
        assert!(why.contains("weavecore.dll"), "{why}");
        // A truncated or foreign DLL is refused, an x64 PE is accepted.
        std::fs::write(dir.join("weavecore.dll"), b"not a dll").unwrap();
        assert!(runtime_defect(&exe).unwrap().contains("damaged"));
        std::fs::write(dir.join("weavecore.dll"), fake_pe(0x14c)).unwrap();
        assert!(runtime_defect(&exe).unwrap().contains("not x64"));
        std::fs::write(dir.join("weavecore.dll"), fake_pe(0x8664)).unwrap();
        assert_eq!(runtime_defect(&exe), None);
    }

    #[test]
    fn staging_copies_the_runtime_and_fonts_beside_the_executable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("engine");
        payload_fixture(&root);
        let rt = runtime(&root).unwrap();
        for name in ["DejaVuSans.ttf", "Sora.ttf"] {
            let p = root.join("runtime/assets/fonts").join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"font").unwrap();
        }
        std::fs::write(rt.dir.join("astcdec-avx2-shared.dll"), b"dll").unwrap();
        let out = temp.path().join("release/weavecore.exe");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        std::fs::write(&out, b"exe").unwrap();
        stage_runtime(&out, &rt).unwrap();
        let beside = out.parent().unwrap();
        assert!(beside.join("weavecore.dll").is_file());
        assert!(beside.join("fonts/Sora.ttf").is_file());
        assert!(beside.join("astcdec-avx2-shared.dll").is_file());
    }
}
