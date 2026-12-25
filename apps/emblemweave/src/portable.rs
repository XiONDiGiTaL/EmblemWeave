//! The portable toolchain: clang-cl + lld-link, CMake, Ninja and a relocatable Python, fetched into
//! `engine/fefw-recomp/tools/bin`.
//!
//! `toolchain::tool_path` already puts that folder first on the PATH every probe and build step reads, so a piece that
//! lands there is found before anything installed on the PC, and the Requirements page reports it as carried rather than
//! installed. What is left is the download: one table of artifacts with their URLs, sizes and SHA-256, a curl per piece
//! with progress taken from the file's own size, a hash check that refuses a damaged file, and an unpack through the
//! `tar.exe` Windows ships (it reads zip) or the built-in zstd/tar stack for LLVM.
//!
//! Only the files the build actually runs are installed. LLVM's release archive holds every tool and static library
//! (about 3.4 GB unpacked); the compiler, linker, resource compiler, manifest tool and clang's resource headers are a
//! tenth of that. The 901 MB `.tar.xz` is also replaced by LLVM's 264 MB `.tar.zst`, so a first run downloads less and
//! leaves less behind.
//!
//! Visual Studio's C++ tools and the Windows SDK are not here on purpose: those headers and import libraries are
//! Microsoft's and are not ours to redistribute (`docs/INSTALL.md`).

use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

/// One archive the release carries.
#[derive(Debug, Clone, Copy)]
pub struct Piece {
    /// Stable identifier: the stamp file and the CLI use it.
    pub key: &'static str,
    /// What the Requirements row is called.
    pub name: &'static str,
    /// The download's file name.
    pub file: &'static str,
    pub url: &'static str,
    /// SHA-256 of the archive, pinned here: a truncated or substituted download is refused, not unpacked.
    pub sha256: &'static str,
    /// The archive's size, for the progress bar before the server answers.
    pub bytes: u64,
    /// The executable inside `tools/bin` that proves the piece is in place.
    pub exe: &'static str,
    /// The version the piece reports once it runs.
    pub version: &'static str,
    /// The files and folders the piece needs, relative to `tools`. They also select what to take from a `.tar.zst`
    /// archive; the small zip pieces are extracted whole, so for those this is the completeness check. Empty means the
    /// executable alone proves the piece is in place.
    pub keep: &'static [&'static str],
}

/// The LLVM release has a tool for every job. These are the ones the engine's CMake projects invoke, plus clang's
/// built-in resource headers. `clang.exe` is the C compiler the launcher's own recompiler may use when no `zig` is
/// present; `llvm-rc` is the resource compiler the runtime's `.rc` file needs.
const CLANG_KEEP: &[&str] = &[
    "bin/clang-cl.exe",
    "bin/clang.exe",
    "bin/lld-link.exe",
    "bin/llvm-lib.exe",
    "bin/llvm-rc.exe",
    "bin/llvm-mt.exe",
    "lib/clang/23/include/",
];

/// CMake's compiler-detection, compiler-specific and Ninja-generator modules live beside `tools/bin`. Without them every
/// configure fails before the project is read, so the files the engine's configure always loads are part of the piece; a
/// quarantine that took only part of the module tree is then caught like a missing `cmake.exe`.
const CMAKE_KEEP: &[&str] = &[
    "share/cmake-3.31/Modules/CMakeDetermineSystem.cmake",
    "share/cmake-3.31/Modules/CMakeDetermineCCompiler.cmake",
    "share/cmake-3.31/Modules/CMakeDetermineCXXCompiler.cmake",
    "share/cmake-3.31/Modules/CMakeCInformation.cmake",
    "share/cmake-3.31/Modules/CMakeCXXInformation.cmake",
    "share/cmake-3.31/Modules/CMakeTestCCompiler.cmake",
    "share/cmake-3.31/Modules/CMakeTestCXXCompiler.cmake",
    "share/cmake-3.31/Modules/CMakeNinjaFindMake.cmake",
    "share/cmake-3.31/Modules/Compiler/Clang.cmake",
    "share/cmake-3.31/Modules/Platform/Windows-Clang.cmake",
];

/// The Python piece is a full, relocatable CPython 3.12.8 (the `python` NuGet package): unlike the embeddable
/// distribution it ships `Lib`, `DLLs`, `venv`, `ensurepip` and pip, so it can make the build's virtual environment
/// without a system Python. These are the files that prove the unpack is complete and that the venv path exists;
/// the archive is extracted whole, so the rest of the stdlib travels with them.
const PYTHON_KEEP: &[&str] = &[
    "bin/python312.dll",
    "bin/python3.dll",
    "bin/vcruntime140.dll",
    "bin/vcruntime140_1.dll",
    "bin/Lib/os.py",
    "bin/Lib/venv/__init__.py",
    "bin/Lib/ensurepip/__init__.py",
    "bin/Lib/ensurepip/_bundled/pip-24.3.1-py3-none-any.whl",
    "bin/Lib/site-packages/pip/__init__.py",
    "bin/DLLs/_ssl.pyd",
    "bin/DLLs/_socket.pyd",
];

/// Zig is the player build's compiler: `game-build/release/fefw_build.py` compiles the lifted game code with
/// `zig c++` against the prebuilt runtime, so the archive must carry `zig.exe` and the standard library beside it.
const ZIG_KEEP: &[&str] = &[
    "bin/zig.exe",
    "bin/lib/std/std.zig",
    "bin/lib/std/start.zig",
    "bin/lib/compiler_rt.zig",
];

/// The carried pieces, at the versions the engine builds against. LLVM 23 is the release `MIN_CLANG_MAJOR` asks for;
/// CMake 3.31 is past the 3.25 the projects require; Python 3.12.8 is a full portable interpreter (not the embeddable
/// one, which cannot create a virtual environment); NASM 3.02 assembles dav1d's AV1 decoder; Zig 0.17.0 compiles the
/// lifted game code in a player build (no Visual Studio or Windows SDK needed).
pub const PIECES: &[Piece] = &[
    Piece {
        key: "clang",
        name: "LLVM (clang-cl, lld-link and llvm-rc)",
        file: "clang+llvm-23.1.5-x86_64-pc-windows-msvc.tar.zst",
        url: "https://github.com/llvm/llvm-project/releases/download/llvmorg-23.1.5/clang%2Bllvm-23.1.5-x86_64-pc-windows-msvc.tar.zst",
        sha256: "b2be33385ddc86e83511417a060de927ae8b09d1f3017cc3cdce5c73cd5029d7",
        bytes: 276368249,
        exe: "clang-cl.exe",
        version: "23.1.5",
        keep: CLANG_KEEP,
    },
    Piece {
        key: "cmake",
        name: "CMake",
        file: "cmake-3.31.6-windows-x86_64.zip",
        url: "https://github.com/Kitware/CMake/releases/download/v3.31.6/cmake-3.31.6-windows-x86_64.zip",
        sha256: "d163cd3ab4959b0a53fa8988f2ddbd2e6c501658201e6a154386bad9dbe4f836",
        bytes: 46473549,
        exe: "cmake.exe",
        version: "3.31.6",
        keep: CMAKE_KEEP,
    },
    Piece {
        key: "ninja",
        name: "Ninja",
        file: "ninja-win.zip",
        url: "https://github.com/ninja-build/ninja/releases/download/v1.13.1/ninja-win.zip",
        sha256: "26a40fa8595694dec2fad4911e62d29e10525d2133c9a4230b66397774ae25bf",
        bytes: 289808,
        exe: "ninja.exe",
        version: "1.13.1",
        keep: &[],
    },
    Piece {
        key: "nasm",
        name: "NASM",
        file: "nasm-3.02-win64.zip",
        url: "https://www.nasm.us/pub/nasm/releasebuilds/3.02/win64/nasm-3.02-win64.zip",
        sha256: "161d0bfaff53c2f9e9f3e69fd0672323ebabafd1268976a5cec11be92a19aee7",
        bytes: 641314,
        exe: "nasm.exe",
        version: "3.02",
        keep: &[],
    },
    Piece {
        key: "python",
        name: "Python",
        // The NuGet package is a full install layout (python.exe, Lib, DLLs, venv, ensurepip, pip) under `tools/`.
        // The embeddable zip has no venv and no ensurepip, which made every build stop at `No module named venv`.
        file: "python.3.12.8.nupkg",
        url: "https://globalcdn.nuget.org/packages/python.3.12.8.nupkg",
        sha256: "406856be971d957e0bee7a5cefe20a5ec78d70a495e9e33cd0e53d31faec049d",
        bytes: 14465481,
        exe: "python.exe",
        version: "3.12.8",
        keep: PYTHON_KEEP,
    },
    Piece {
        key: "zig",
        name: "Zig (compiler for the lifted game code)",
        // Only the player build uses it: the lifted game code is compiled with `zig c++` against the prebuilt runtime,
        // so no Visual Studio C++ tools or Windows SDK are installed for players. The source tree is merged into
        // `tools/bin`, where `zig.exe` finds `lib/` beside it.
        file: crate::player_build::ZIG_FILE,
        url: crate::player_build::ZIG_URL,
        sha256: crate::player_build::ZIG_SHA256,
        bytes: crate::player_build::ZIG_BYTES,
        exe: "zig.exe",
        version: crate::player_build::ZIG_VERSION,
        keep: ZIG_KEEP,
    },
];

/// One pinned source archive CMake's `FetchContent` needs. Unlike a [`Piece`] these are not executables and have no
/// manifest: CMake verifies each archive against the same SHA-256 from its own `URL_HASH`, and the launcher leaves a
/// valid archive in place so a later configure (including an offline one) does not download it again.
#[derive(Debug, Clone, Copy)]
pub struct FetchArchive {
    /// Stable identifier for progress and tests.
    pub key: &'static str,
    pub name: &'static str,
    /// The name CMake's `FetchContent` gives the file in `NXRT_DEPS_DIR` (`DOWNLOAD_NAME`, or the URL's last part).
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
}

/// The six archives the runtime's CMake configure fetches (runtime/cmake/{sdl,zstd,gfx}_deps.cmake). The URLs, names
/// and hashes are kept in step with those files by a unit test; a launcher that carried a different archive would let
/// CMake download the real one and could fail offline.
pub const FETCH_ARCHIVES: &[FetchArchive] = &[
    FetchArchive {
        key: "sdl3",
        name: "SDL 3.4.20",
        file: "SDL3-3.4.20.tar.gz",
        url: "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20.tar.gz",
        sha256: "f3bb06f55bed9557227a700af2ea62e49497ebdf58037732a731a5fb3ef8581f",
        bytes: 15656494,
    },
    FetchArchive {
        key: "zstd",
        name: "zstd 1.5.7",
        file: "zstd-1.5.7.tar.gz",
        url: "https://github.com/facebook/zstd/releases/download/v1.5.7/zstd-1.5.7.tar.gz",
        sha256: "eb33e51f49a15e023950cd7825ca74a4a2b43db8354825ac24fc1b7ee09e6fa3",
        bytes: 2434947,
    },
    FetchArchive {
        key: "imgui",
        name: "Dear ImGui 1.92.9b",
        file: "v1.92.9b.zip",
        url: "https://github.com/ocornut/imgui/archive/refs/tags/v1.92.9b.zip",
        sha256: "e1c46d676c2bcb7ced847ba27f50553e33a19db97b3cadaec7f8be64449139f8",
        bytes: 2318242,
    },
    FetchArchive {
        key: "vulkan_headers",
        name: "Vulkan-Headers 1.4.363.0",
        file: "vulkan-headers-vulkan-sdk-1.4.363.0.zip",
        url: "https://github.com/KhronosGroup/Vulkan-Headers/archive/refs/tags/vulkan-sdk-1.4.363.0.zip",
        sha256: "f4be95220ff0ee0b1c620301ff4fe9ae48592d71f4c30f2d5c571351a153ae81",
        bytes: 3453844,
    },
    FetchArchive {
        key: "volk",
        name: "volk 1.4.363.0",
        file: "volk-vulkan-sdk-1.4.363.0.zip",
        url: "https://github.com/zeux/volk/archive/refs/tags/vulkan-sdk-1.4.363.0.zip",
        sha256: "889b90fdcbe9cee7b118339d640c6895b7be5c920d309c44b744692063275b3d",
        bytes: 95980,
    },
    FetchArchive {
        key: "vma",
        name: "VulkanMemoryAllocator 3.4.0",
        file: "v3.4.0.zip",
        url: "https://github.com/GPUOpen-LibrariesAndSDKs/VulkanMemoryAllocator/archive/refs/tags/v3.4.0.zip",
        sha256: "ce9a61ea5e72284ac9ccc152c214eef381ab57bfd7383f20232e5a652e3afda6",
        bytes: 1232483,
    },
];

const STAMP_PREFIX: &str = ".carried-";
const LOCK_FILE: &str = ".toolchain.lock";

fn lock_pid(content: &str) -> Option<u32> {
    content
        .lines()
        .find_map(|line| line.strip_prefix("pid "))
        .and_then(|value| value.trim().parse().ok())
}

fn lock_key(tools: &Path, path: &Path) -> PathBuf {
    fs::canonicalize(tools)
        .map(|dir| dir.join(LOCK_FILE))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn in_process_locks() -> &'static std::sync::Mutex<std::collections::HashSet<PathBuf>> {
    static HELD: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
        std::sync::OnceLock::new();
    HELD.get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
}

/// One toolchain operation at a time in this process too, so an in-process repair and the
/// build cannot both hold the folder even where file locks are reentrant.
struct InProcessClaim {
    key: PathBuf,
}

impl InProcessClaim {
    fn acquire(key: PathBuf) -> Option<Self> {
        let mut held = in_process_locks().lock().unwrap_or_else(|e| e.into_inner());
        let inserted = held.insert(key.clone());
        drop(held);
        inserted.then_some(Self { key })
    }
}

impl Drop for InProcessClaim {
    fn drop(&mut self) {
        let mut held = in_process_locks().lock().unwrap_or_else(|e| e.into_inner());
        held.remove(&self.key);
    }
}

fn in_process_lock_held(key: &Path) -> bool {
    in_process_locks()
        .lock()
        .map(|held| held.contains(key))
        .unwrap_or(false)
}

fn busy_lock_message(path: &Path) -> String {
    format!(
        "another toolchain operation is running (lock file {}). Wait for it to finish, then try again. If no EmblemWeave is working, delete that file.",
        path.display()
    )
}

fn write_lock_info(file: &fs::File, content: &str) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    file.set_len(0)?;
    let mut handle = file;
    handle.seek(SeekFrom::Start(0))?;
    handle.write_all(content.as_bytes())?;
    handle.flush()
}

/// A cross-process lock for anything that changes `tools`. The first-run fetch,
/// a manual repair and the build's FetchContent preparation all write the same
/// folders; one lock keeps two of them from unpacking over each other. The
/// operating system's file lock holds it for the whole operation: a multi-hour
/// download stays locked, and a killed process drops the lock with its handle,
/// so there is no age timeout that could take a live operation's lock away.
struct ToolsLock {
    file: fs::File,
    _claim: InProcessClaim,
}

impl ToolsLock {
    fn acquire(tools: &Path) -> Result<Self, String> {
        fs::create_dir_all(tools).map_err(|e| format!("creating {}: {e}", tools.display()))?;
        let path = tools.join(LOCK_FILE);
        let key = lock_key(tools, &path);
        let claim = InProcessClaim::acquire(key).ok_or_else(|| busy_lock_message(&path))?;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("locking {}: {e}", path.display()))?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Err(busy_lock_message(&path)),
            Err(fs::TryLockError::Error(e)) => {
                return Err(format!("locking {}: {e}", path.display()));
            }
        }
        let content = format!("pid {}\n", std::process::id());
        if let Err(e) = write_lock_info(&file, &content) {
            let _ = file.unlock();
            return Err(format!("writing {}: {e}", path.display()));
        }
        Ok(Self {
            file,
            _claim: claim,
        })
    }
}

impl Drop for ToolsLock {
    fn drop(&mut self) {
        // Keep the lock file and release the OS lock; deleting it while unlocking could let
        // another process lock a different file at the same path.
        let _ = self.file.unlock();
    }
}

/// `engine/fefw-recomp/tools`: next to the engine the launcher runs.
pub fn dir() -> Option<PathBuf> {
    crate::engine::root().map(|r| r.join("tools"))
}

/// `engine/fefw-recomp/tools/bin`: the one folder `toolchain::tool_path` puts first.
pub fn bin_dir() -> Option<PathBuf> {
    dir().map(|d| d.join("bin"))
}

/// `engine/fefw-recomp/tools/cache/deps`: the archives the runtime's CMake `FetchContent` reads. Build scripts pass
/// this as `NXRT_DEPS_DIR` when it exists, so the sources travel with the install instead of coming from the user's
/// `%LOCALAPPDATA%` cache or the network.
pub fn fetchcontent_dir() -> Option<PathBuf> {
    dir().map(|d| d.join("cache").join("deps"))
}

const MANIFEST_SUFFIX: &str = ".manifest";

/// Why a required file failed its check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The path is not there at all.
    Missing,
    /// The path exists but is empty, the wrong size, not the bytes that were installed, or is not recorded in
    /// the manifest at all. An unrecorded required file is treated as damage: a manifest that lost entries (a
    /// truncated write, an interrupted copy, or a hand edit) must not turn hash checking off for the files it no
    /// longer names.
    Damaged,
}

/// One required path that failed its check.
#[derive(Debug, Clone)]
pub struct Problem {
    pub path: PathBuf,
    pub fault: Fault,
}

/// Every path a piece needs at run time. A `keep` entry ending in `/` is a folder whose files the build reads (clang's
/// resource headers); a deep check walks it, while the shallow check the Overview runs on every frame only looks at the
/// folder itself. Walking and hashing a thousand headers per frame would cost more than the page.
fn required_files(tools: &Path, piece: &Piece, deep: bool) -> Vec<PathBuf> {
    let mut out = vec![tools.join("bin").join(piece.exe)];
    for rel in piece.keep {
        let path = tools.join(rel);
        if rel.ends_with('/') {
            if deep {
                walk_files(&path, &mut out);
            }
        } else {
            out.push(path);
        }
    }
    out.sort();
    out.dedup();
    out
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// The manifest written after an install: one `sha256 size relative/path` line per required file. The stamp only records
/// that the archive was unpacked once, and an antivirus quarantine removes individual files while leaving the stamp, so
/// the manifest is what lets the check tell a whole file from a truncated or substituted one (issue #116).
#[derive(Debug, Clone)]
struct ManifestEntry {
    sha256: String,
    size: u64,
}

fn manifest_path(tools: &Path, piece: &Piece) -> PathBuf {
    tools
        .join("bin")
        .join(format!("{STAMP_PREFIX}{}{MANIFEST_SUFFIX}", piece.key))
}

fn relative_path(tools: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(tools)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
}

/// Records what was installed, after the archive's own hash has been checked and before the stamp is written. A required
/// file the archive did not contain fails the install here, so a partial extraction is never stamped as whole.
fn write_manifest(tools: &Path, piece: &Piece) -> Result<(), String> {
    let mut lines = Vec::new();
    let mut absent = Vec::new();
    for path in required_files(tools, piece, true) {
        if !path.is_file() {
            absent.push(path);
            continue;
        }
        let Some(rel) = relative_path(tools, &path) else {
            continue;
        };
        let size = fs::metadata(&path)
            .map_err(|e| format!("reading {}: {e}", path.display()))?
            .len();
        let sha256 = sha256_file(&path)?;
        lines.push(format!("{sha256} {size} {rel}"));
    }
    if !absent.is_empty() {
        let names = absent
            .iter()
            .filter_map(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "{} did not unpack {names}. Delete tools\\unpack and run the fetch again.",
            piece.file
        ));
    }
    lines.sort();
    fs::write(manifest_path(tools, piece), lines.join("\n") + "\n")
        .map_err(|e| format!("writing the toolchain manifest: {e}"))
}

/// A manifest path that stays inside `tools` on every platform. The manifest is generated by the launcher, but a
/// damaged or hand-edited one must not make verification read (or a caller later join) a path outside the toolchain.
fn safe_manifest_rel(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains('\\')
        && !rel.contains(':')
        && !rel.starts_with('/')
        && rel
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The recorded files, or None when there is no usable manifest. A file that exists but holds no valid entries is
/// None too: an empty manifest cannot verify anything, and treating it as "no recorded hashes" is what makes the
/// caller report the piece as unverified instead of intact.
fn read_manifest(tools: &Path, piece: &Piece) -> Option<Vec<(String, ManifestEntry)>> {
    let text = fs::read_to_string(manifest_path(tools, piece)).ok()?;
    let mut out = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, ' ');
        let sha256 = parts.next()?;
        let size = parts.next()?.parse().ok()?;
        let rel = parts.next()?;
        if sha256.len() != 64 || !safe_manifest_rel(rel) {
            return None;
        }
        out.push((
            rel.to_string(),
            ManifestEntry {
                sha256: sha256.to_string(),
                size,
            },
        ));
    }
    (!out.is_empty()).then_some(out)
}

/// The required files that are missing or no longer intact. `deep` also re-hashes every file against the manifest; the
/// shallow check compares sizes only, which is what the Overview can afford to run on every frame. An install from before
/// manifests existed has no recorded hashes: its files are still checked for presence and emptiness, and the report says
/// they are unverified rather than pretending they are whole.
fn problems_in(tools: &Path, piece: &Piece, deep: bool) -> Vec<Problem> {
    let manifest: Option<std::collections::HashMap<String, ManifestEntry>> =
        read_manifest(tools, piece).map(|entries| entries.into_iter().collect());
    let mut out: Vec<Problem> = Vec::new();
    // A manifest file that exists but cannot be used is damage, not a legacy install: letting it read as "no
    // recorded hashes" would pass the build gate with every hash unchecked.
    if manifest.is_none() && manifest_path(tools, piece).is_file() {
        out.push(Problem {
            path: manifest_path(tools, piece),
            fault: Fault::Damaged,
        });
    }
    // The stamp names the archive this install came from. A stamp from a different archive is stale even when
    // every current file happens to match the current manifest.
    if !stamp_matches(tools, piece) && stamp_path(tools, piece).is_file() {
        out.push(Problem {
            path: stamp_path(tools, piece),
            fault: Fault::Damaged,
        });
    }
    // A required folder that is gone has no files to walk, so name the folder itself.
    for rel in piece.keep {
        if rel.ends_with('/') && !tools.join(rel).is_dir() {
            out.push(Problem {
                path: tools.join(rel),
                fault: Fault::Missing,
            });
        }
    }
    for path in required_files(tools, piece, deep) {
        let fault = match fs::metadata(&path) {
            Err(_) => Some(Fault::Missing),
            Ok(meta) if !meta.is_file() => Some(Fault::Missing),
            Ok(meta) if meta.len() == 0 => Some(Fault::Damaged),
            Ok(meta) => match relative_path(tools, &path)
                .and_then(|rel| manifest.as_ref().map(|m| (rel, m)))
            {
                Some((rel, manifest)) => match manifest.get(&rel) {
                    Some(entry) if entry.size != meta.len() => Some(Fault::Damaged),
                    Some(entry) if deep => match sha256_file(&path) {
                        Ok(got) if got != entry.sha256 => Some(Fault::Damaged),
                        Ok(_) => None,
                        // Present but unreadable is damage, not a reason to pass it.
                        Err(_) => Some(Fault::Damaged),
                    },
                    Some(_) => None,
                    // A manifest that does not record a required file cannot vouch for it.
                    None => Some(Fault::Damaged),
                },
                None => None,
            },
        };
        if let Some(fault) = fault {
            if !out.iter().any(|p| p.path == path) {
                out.push(Problem { path, fault });
            }
        }
    }
    // A file inside a folder keep is not in `required_files` once it has been deleted, so the deep pass also walks the
    // manifest. That is how a quarantine that took one header out of clang's resource tree is named.
    if deep {
        if let Some(entries) = &manifest {
            for (rel, entry) in entries {
                let path = tools.join(rel);
                let fault = match fs::metadata(&path) {
                    Err(_) => Some(Fault::Missing),
                    Ok(meta) if !meta.is_file() => Some(Fault::Missing),
                    Ok(meta) if meta.len() != entry.size => Some(Fault::Damaged),
                    Ok(_) => match sha256_file(&path) {
                        Ok(got) if got != entry.sha256 => Some(Fault::Damaged),
                        Ok(_) => None,
                        Err(_) => Some(Fault::Damaged),
                    },
                };
                if let Some(fault) = fault {
                    if !out.iter().any(|p| p.path == path) {
                        out.push(Problem { path, fault });
                    }
                }
            }
        }
    }
    out
}

/// Whether this piece is in place: its stamp matches the archive, and every required file is present and the size the
/// install recorded. The stamp alone is not proof of anything (issue #116).
fn carried_in(tools: &Path, piece: &Piece) -> bool {
    problems_in(tools, piece, false).is_empty() && stamp_matches(tools, piece)
}

fn stamp_path(tools: &Path, piece: &Piece) -> PathBuf {
    tools
        .join("bin")
        .join(format!("{STAMP_PREFIX}{}", piece.key))
}

/// Whether the stamp names the pinned archive. The stamp is what says which archive produced the files; a
/// mismatched one is stale, even if the files themselves still match the current manifest.
fn stamp_matches(tools: &Path, piece: &Piece) -> bool {
    fs::read_to_string(stamp_path(tools, piece))
        .map(|s| s.trim() == piece.sha256)
        .unwrap_or(false)
}

/// Whether this piece is already in place, from the stamp the installer writes and the files it unpacked.
pub fn carried(piece: &Piece) -> bool {
    dir().is_some_and(|tools| carried_in(&tools, piece))
}

/// The carried piece with this key (`python`, `clang`, ...), for callers that need one piece rather than the set.
pub fn piece(key: &str) -> Option<&'static Piece> {
    PIECES.iter().find(|p| p.key == key)
}

/// Ensure one carried piece is in place. When another toolchain operation is running, wait for it and check the piece
/// again instead of failing: the background first-run fetch may already be downloading it.
pub fn ensure_piece(
    piece: &'static Piece,
    progress: &dyn Fn(f32, String),
    canceled: &dyn Fn() -> bool,
) -> Result<(), String> {
    if carried(piece) {
        return Ok(());
    }
    let started = std::time::Instant::now();
    let wait_limit = std::time::Duration::from_secs(30 * 60);
    loop {
        if canceled() {
            return Err("canceled".into());
        }
        match install(piece, progress) {
            Ok(()) => return Ok(()),
            Err(e) if e.contains("another toolchain operation is running") => {
                if started.elapsed() > wait_limit {
                    return Err(e);
                }
                progress(
                    0.0,
                    format!(
                        "Waiting for the running build-tool download to reach {}…",
                        piece.name
                    ),
                );
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            Err(e) => return Err(e),
        }
    }
}

/// One carried piece whose files are partly gone: enough to report on Overview and repair with one press.
#[derive(Debug, Clone)]
pub struct Damage {
    pub piece: &'static Piece,
    /// Required paths that are not there.
    pub missing: Vec<PathBuf>,
    /// Required paths that are there but empty, truncated, or not the bytes that were installed.
    pub damaged: Vec<PathBuf>,
}

impl Damage {
    fn from_problems(piece: &'static Piece, problems: Vec<Problem>) -> Option<Self> {
        if problems.is_empty() {
            return None;
        }
        let (damaged, missing) =
            problems
                .into_iter()
                .fold((Vec::new(), Vec::new()), |(mut d, mut m), p| {
                    if p.fault == Fault::Damaged {
                        d.push(p.path)
                    } else {
                        m.push(p.path)
                    }
                    (d, m)
                });
        Some(Damage {
            piece,
            missing,
            damaged,
        })
    }

    /// `LLVM (clang-cl, lld-link and llvm-rc): lld-link.exe (damaged)` for a one-line report.
    pub fn summary(&self) -> String {
        let names = |paths: &[PathBuf], mark: &str| {
            paths
                .iter()
                .filter_map(|p| p.file_name())
                .map(|n| format!("{}{mark}", n.to_string_lossy()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let missing = names(&self.missing, "");
        let damaged = names(&self.damaged, " (damaged)");
        let files = [missing, damaged]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        format!("{}: {files}", self.piece.name)
    }

    /// Every path the report names, missing first.
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.missing.iter().chain(self.damaged.iter())
    }

    /// Whether the piece's own executable is gone or unusable. If it is still there, the build's `NX_LLVM`/PATH finds
    /// that broken carried copy before an installed one, so installed tools cannot take its place.
    fn executable_missing(&self) -> bool {
        let exe = self.piece.exe;
        self.paths()
            .any(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(exe)))
    }

    fn blocks_build_with(&self, system_ready: bool) -> bool {
        match self.piece.key {
            // `find_clang` skips an incomplete carried folder, so a complete installed LLVM takes over even while the
            // damaged `clang-cl.exe` is still present.
            "clang" => !system_ready,
            // CMake, Ninja, NASM and Python are single executables: a present carried copy is found first and cannot
            // yield to an installed one, so only a missing executable makes the fall-through safe.
            _ => !self.executable_missing() || !system_ready,
        }
    }

    /// Whether this damage must stop Rebuild. A complete installed copy can take over when the carried executable is
    /// gone, or when it is LLVM and selection skips the incomplete folder. Otherwise the present carried copy shadows
    /// the installed one.
    pub fn blocks_build(&self) -> bool {
        self.blocks_build_with(system_ready(self.piece))
    }
}

/// The carried pieces whose stamp is still there but whose files are partly gone, with the missing paths. A piece that
/// was never carried is left to the first-run fetch, which installs it without being asked.
fn damage_in(tools: &Path, deep: bool) -> Vec<Damage> {
    let bin = tools.join("bin");
    PIECES
        .iter()
        .filter(|piece| bin.join(format!("{STAMP_PREFIX}{}", piece.key)).is_file())
        .filter_map(|piece| Damage::from_problems(piece, problems_in(tools, piece, deep)))
        .collect()
}

/// The pieces a repair has to fetch again, in the same order as [`PIECES`]. A repair checks hashes, not just sizes: the
/// player pressed the button because something is wrong, and a same-size substitution is exactly what a size check misses.
fn damaged_in(tools: &Path) -> Vec<&'static Piece> {
    damage_in(tools, true)
        .into_iter()
        .map(|d| d.piece)
        .collect()
}

/// The damage report for the engine this launcher runs, for the Overview. Sizes only: this runs on the UI thread, and a
/// truncated or quarantined file is the common case. Empty when every carried piece is whole.
pub fn damage() -> Vec<Damage> {
    dir()
        .map(|tools| damage_in(&tools, false))
        .unwrap_or_default()
}

/// The same report with every required file re-hashed. Used before a build starts and by `--verify-tools`, where a few
/// hundred megabytes of hashing is cheap next to the build itself and a same-size substitution must not pass.
pub fn damage_deep() -> Vec<Damage> {
    dir()
        .map(|tools| damage_in(&tools, true))
        .unwrap_or_default()
}

/// A line per carried piece for `--verify-tools`: what is intact, what is not, and whether an older install has no
/// manifest to check against.
pub fn verify_report() -> (String, bool) {
    if !cfg!(windows) {
        return (
            "the carried toolchain is the Windows clang-cl/CMake/Ninja/Python set; on Linux install the native \
             tools with the distribution package manager instead"
                .into(),
            false,
        );
    }
    let Some(tools) = dir() else {
        return (
            "the engine folder engine/fefw-recomp was not found".into(),
            false,
        );
    };
    let stamp = |piece: &Piece| stamp_path(&tools, piece).is_file();
    let carried: Vec<&Piece> = PIECES.iter().filter(|p| stamp(p)).collect();
    if carried.is_empty() {
        return (
            "no toolchain piece is carried; run EmblemWeave.exe --fetch-tools".into(),
            false,
        );
    }
    let damaged = damage_in(&tools, true);
    let mut verified = damaged.is_empty();
    let mut lines = Vec::new();
    for piece in carried {
        if !stamp_matches(&tools, piece) {
            verified = false;
            lines.push(format!(
                "{}: the install stamp does not match the pinned archive; run --fetch-tools to reinstall it",
                piece.name
            ));
            continue;
        }
        match damaged.iter().find(|d| d.piece.key == piece.key) {
            Some(d) => lines.push(format!("{}: {}", d.piece.name, d.summary())),
            None if read_manifest(&tools, piece).is_none() => {
                verified = false;
                lines.push(format!(
                    "{}: files are present and non-empty, but this install has no recorded hashes; run --fetch-tools to \
                     reinstall it with a manifest",
                    piece.name
                ));
            }
            None => lines.push(format!("{}: intact", piece.name)),
        }
    }
    (lines.join("\n"), verified)
}

/// Names the pieces whose files are partly gone, with the way back. None when the list is empty.
pub fn damage_note_for(damaged: &[Damage]) -> Option<String> {
    if damaged.is_empty() {
        return None;
    }
    let lines = damaged
        .iter()
        .map(|d| format!("  {}", d.summary()))
        .collect::<Vec<_>>();
    Some(format!(
        "files the toolchain EmblemWeave carried into tools\\bin needs are missing or damaged:\n{}\n\nAn antivirus \
         quarantine removes or truncates files like these and leaves the install stamp behind. Press Repair on Overview, \
         restore them from the quarantine, or run EmblemWeave.exe --fetch-tools, then press Rebuild.",
        lines.join("\n")
    ))
}

/// Whether the PC already has a tool this piece would supply. Checked in the background before the launcher downloads
/// anything: a player with LLVM 23, CMake, Ninja and Python installed gets no duplicate copy and no download.
fn system_ready(piece: &Piece) -> bool {
    match piece.key {
        "clang" => crate::toolchain::clang_candidates()
            .into_iter()
            .any(|exe| crate::toolchain::clang_is_ready(&exe)),
        "cmake" => crate::toolchain::cmake_version()
            .is_some_and(|version| crate::deps::compare(&version, &[3, 25])),
        "ninja" => crate::toolchain::ninja_version().is_some(),
        // Only a copy the PC owns counts here: the carried interpreter is installed by this module, and a stale or
        // incomplete carried copy must be replaced rather than excusing its own download (the old version check did
        // exactly that, leaving the embeddable Python without `venv` in place).
        "python" => crate::deps::system_python_ready(),
        "nasm" => crate::deps::system_nasm_ready(),
        _ => false,
    }
}

/// Downloads, checks and unpacks one piece. `progress` is told the fraction (0..1) and a line to show; it is called from
/// the downloading thread, so the UI can keep drawing. `force` re-fetches a piece that is already carried; the CLI's
/// `--fetch-tools` uses it so an install from before manifests existed can gain recorded hashes.
pub fn install(piece: &'static Piece, progress: &dyn Fn(f32, String)) -> Result<(), String> {
    let tools = dir().ok_or("the engine folder engine/fefw-recomp was not found")?;
    let _lock = ToolsLock::acquire(&tools)?;
    install_inner(piece, progress, false)
}

fn install_inner(
    piece: &'static Piece,
    progress: &dyn Fn(f32, String),
    force: bool,
) -> Result<(), String> {
    if !force && carried(piece) {
        progress(
            1.0,
            format!("{} {} is already carried", piece.name, piece.version),
        );
        return Ok(());
    }
    let tools = dir().ok_or("the engine folder engine/fefw-recomp was not found")?;
    let downloads = tools.join("download");
    let bin = tools.join("bin");
    fs::create_dir_all(&downloads).map_err(|e| format!("creating {}: {e}", downloads.display()))?;
    fs::create_dir_all(&bin).map_err(|e| format!("creating {}: {e}", bin.display()))?;

    let archive = downloads.join(piece.file);
    let good = archive.is_file() && sha256_file(&archive)? == piece.sha256;
    if !good {
        // Keep an interrupted or old download as `.part` so curl can resume it.
        let part = downloads.join(format!("{}.part", piece.file));
        if archive.is_file() {
            if !part.is_file() {
                let _ = fs::rename(&archive, &part);
            } else {
                let _ = fs::remove_file(&archive);
            }
        }
        let resumed = part.is_file();
        download(piece, &part, progress)?;
        progress(
            0.85,
            format!("checking {} against its pinned SHA-256", piece.file),
        );
        let mut got = sha256_file(&part)?;
        if got != piece.sha256 && resumed {
            // A stale partial from another install can resume to a full-size file
            // with the wrong bytes. Start over once before reporting damage.
            let _ = fs::remove_file(&part);
            progress(0.1, format!("restarting {} from the beginning", piece.file));
            download(piece, &part, progress)?;
            progress(
                0.85,
                format!("checking {} against its pinned SHA-256", piece.file),
            );
            got = sha256_file(&part)?;
        }
        if got != piece.sha256 {
            let _ = fs::remove_file(&part);
            return Err(format!(
                "{} did not match its hash: expected {}, got {got}. The download was damaged or replaced; try again.",
                piece.file, piece.sha256
            ));
        }
        let _ = fs::remove_file(&archive);
        fs::rename(&part, &archive).map_err(|e| format!("keeping {}: {e}", archive.display()))?;
    } else {
        progress(0.5, format!("{} is already downloaded", piece.file));
    }

    progress(0.9, format!("unpacking {} into tools\\bin", piece.file));
    let unpack = tools.join("unpack").join(piece.key);
    let _ = fs::remove_dir_all(&unpack);
    fs::create_dir_all(&unpack).map_err(|e| format!("creating {}: {e}", unpack.display()))?;
    if piece.file.ends_with(".tar.zst") {
        unpack_zstd(piece, &archive, &unpack)?;
    } else {
        let out = hidden(&mut Command::new(system_tool("tar.exe")))
            .arg("-xf")
            .arg(&archive)
            .arg("-C")
            .arg(&unpack)
            .output()
            .map_err(|e| format!("running tar: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "{} could not be unpacked: {}",
                piece.file,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
    }

    // The NuGet Python layout is `tools/python.exe`, with a second `python.exe` under
    // `tools/Lib/venv/scripts/nt` that `find_file` may reach first. That launcher would be merged into tools\bin and
    // every standard-library file would be left behind, so name the top-level executable exactly.
    let exe = if piece.key == "python" {
        let expected = unpack.join("tools").join("python.exe");
        if !expected.is_file() {
            return Err(format!(
                "{} does not contain tools/python.exe; the NuGet layout changed",
                piece.file
            ));
        }
        expected
    } else {
        find_file(&unpack, piece.exe, 5)
            .ok_or_else(|| format!("{} holds no {}", piece.file, piece.exe))?
    };
    let source = exe
        .parent()
        .ok_or("the archive's executable has no folder")?;
    merge_into(source, &bin)?;
    // A toolchain's `bin` sits beside the folders it needs at run time: LLVM's `lib/clang/<version>` headers and CMake's
    // `share/cmake-<version>` modules. They are carried beside `tools/bin` so the executables find them unchanged.
    if source
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
    {
        if let Some(root) = source.parent() {
            for sibling in ["lib", "share", "include"] {
                let from = root.join(sibling);
                if from.is_dir() {
                    merge_into(&from, &tools.join(sibling))?;
                }
            }
        }
    }
    let _ = fs::remove_dir_all(&unpack);

    // An older release carried the embeddable Python, whose `._pth` sits beside python.exe and switches Python to
    // isolated mode: after the full distribution is merged in, that file would hide its `Lib` and `venv` would still
    // fail. Remove the old layout's markers as part of the upgrade; the executable and DLLs are overwritten above.
    if piece.key == "python" {
        for legacy in [
            "python312._pth",
            "python311._pth",
            "python310._pth",
            "python312.zip",
            "python311.zip",
            "python310.zip",
        ] {
            let _ = fs::remove_file(bin.join(legacy));
        }
    }

    // Record the installed files before stamping the piece: the stamp says the archive was unpacked, the manifest says
    // what it produced. A required file the archive did not hold fails here instead of being stamped as carried.
    write_manifest(&tools, piece)?;
    fs::write(stamp_path(&tools, piece), format!("{}\n", piece.sha256))
        .map_err(|e| format!("writing the stamp: {e}"))?;
    // Keep the checked archive in tools\download. A repair after an antivirus quarantine or a damaged file can then
    // reuse it offline instead of downloading hundreds of megabytes again. Older archives are removed by cleanup.
    progress(1.0, format!("{} {} is carried", piece.name, piece.version));
    Ok(())
}

/// A subset of the pieces, for the background first-run fetch. The CLI's `--fetch-tools` uses [`install_all`].
fn install_selected(
    pieces: &[&'static Piece],
    progress: &dyn Fn(f32, String),
    force: bool,
) -> Result<(), String> {
    // Weight progress by each archive's size so the bar matches the megabytes
    // left instead of jumping by piece count (LLVM is most of the download).
    let total_bytes = pieces.iter().map(|p| p.bytes).sum::<u64>().max(1);
    let mut done = 0u64;
    for piece in pieces {
        let base = done as f32 / total_bytes as f32;
        let weight = piece.bytes as f32 / total_bytes as f32;
        install_inner(
            piece,
            &|f, line| progress((base + f * weight).min(1.0), line),
            force,
        )?;
        done += piece.bytes;
    }
    Ok(())
}

/// Every piece, in order, downloaded again even when its stamp is present: `--fetch-tools` is the documented way to get a
/// fresh, hash-verified toolchain and a manifest for an install from before manifests existed. Trims an existing full LLVM
/// install and removes stale archives while keeping the current pinned archives for offline repair.
pub fn install_all(progress: &dyn Fn(f32, String)) -> Result<(), String> {
    if !cfg!(windows) {
        return Err(
            "the carried toolchain is Windows-only. On Linux, install clang, clang++, CMake, Ninja, Python 3 and \
             bash with your distribution's package manager; the native build then uses them directly."
                .into(),
        );
    }
    let tools = dir().ok_or("the engine folder engine/fefw-recomp was not found")?;
    let _lock = ToolsLock::acquire(&tools)?;
    // A release package carries the prebuilt runtime: its player build needs only Python and Zig, so a repair must not
    // pull the developer-only LLVM/CMake/Ninja/NASM archives or the CMake source archives.
    let player_build =
        crate::engine::root().is_some_and(|root| crate::player_build::payload_started(&root));
    let pieces: Vec<&'static Piece> = PIECES
        .iter()
        .filter(|piece| !player_build || matches!(piece.key, "python" | "zig"))
        .collect();
    trim_after_fetch(install_selected(&pieces, progress, true))?;
    // `--fetch-tools` is the build machine's one preparation command. The six CMake sources are part of that
    // preparation: without them a machine that goes offline after this command still has its first configure try to
    // reach GitHub. The build also checks them, so an install that never ran this command fetches them there.
    if !player_build {
        ensure_fetchcontent_archives_locked(progress)?;
    }
    Ok(())
}

/// Trim whatever an older full LLVM install left behind, then remove stale archives only when every piece is in
/// place. A failed fetch keeps its partial file so the next attempt can resume it.
fn trim_after_fetch(r: Result<(), String>) -> Result<(), String> {
    tidy();
    if r.is_ok() {
        clean_downloads();
    }
    r
}

/// Re-fetch the carried pieces whose files are partly gone. Only those pieces are downloaded; a whole toolchain returns
/// without touching the network. `progress` covers the selected pieces, 0..1. This is what Overview's Repair runs, so a
/// player no longer needs `EmblemWeave.exe --fetch-tools` after an antivirus quarantine.
pub fn repair_damaged(progress: &dyn Fn(f32, String)) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("there is no carried Windows toolchain to repair on this platform".into());
    }
    let tools = dir().ok_or("the engine folder engine/fefw-recomp was not found")?;
    let _lock = ToolsLock::acquire(&tools)?;
    let damaged = damaged_in(&tools);
    if damaged.is_empty() {
        progress(1.0, "The carried toolchain is complete".into());
        return Ok(());
    }
    trim_after_fetch(install_selected(&damaged, progress, false))
}

/// The CMake source archives that are not valid in `deps`. A `.part` is not a
/// cache hit; the caller resumes it by URL.
fn missing_fetchcontent_archives_in(deps: &Path) -> Vec<&'static FetchArchive> {
    FETCH_ARCHIVES
        .iter()
        .filter(|archive| {
            let dest = deps.join(archive.file);
            !(dest.is_file() && sha256_file(&dest).is_ok_and(|got| got == archive.sha256))
        })
        .collect()
}

/// Downloads the six pinned CMake source archives into [`fetchcontent_dir`] and verifies each against its SHA-256.
/// A valid archive is never downloaded again, so a configure after the first one is offline. The caller runs this
/// before the runtime build; `build_fefw.ps1` passes the folder as `NXRT_DEPS_DIR` when it exists.
pub fn ensure_fetchcontent_archives(progress: &dyn Fn(f32, String)) -> Result<PathBuf, String> {
    let tools = dir().ok_or("the engine folder engine/fefw-recomp was not found")?;
    let _lock = ToolsLock::acquire(&tools)?;
    ensure_fetchcontent_archives_locked(progress)
}

fn ensure_fetchcontent_archives_locked(progress: &dyn Fn(f32, String)) -> Result<PathBuf, String> {
    let deps = fetchcontent_dir().ok_or("the engine folder engine/fefw-recomp was not found")?;
    fs::create_dir_all(&deps).map_err(|e| format!("creating {}: {e}", deps.display()))?;
    let missing = missing_fetchcontent_archives_in(&deps);
    if missing.is_empty() {
        progress(
            1.0,
            format!(
                "the {} pinned CMake sources are already carried",
                FETCH_ARCHIVES.len()
            ),
        );
        return Ok(deps);
    }
    let total: u64 = missing.iter().map(|a| a.bytes).sum::<u64>().max(1);
    let mut done = 0u64;
    for archive in &missing {
        let dest = deps.join(archive.file);
        // Download beside the final name: a dropped connection leaves a `.part`, never a truncated archive that a
        // later check could mistake for a cache hit. A `.part` from an earlier run is resumed, then verified.
        let part = deps.join(format!("{}.part", archive.file));
        if dest.is_file() {
            if !part.is_file() {
                let _ = fs::rename(&dest, &part);
            } else {
                let _ = fs::remove_file(&dest);
            }
        }
        let base = done as f32 / total as f32;
        let resumed = part.is_file();
        let report =
            |f: f32, line: String| progress(base + f * (archive.bytes as f32 / total as f32), line);
        download_url(archive.url, archive.file, archive.bytes, &part, &report)?;
        let mut got = sha256_file(&part)?;
        if got != archive.sha256 && resumed {
            let _ = fs::remove_file(&part);
            download_url(archive.url, archive.file, archive.bytes, &part, &report)?;
            got = sha256_file(&part)?;
        }
        if got != archive.sha256 {
            let _ = fs::remove_file(&part);
            return Err(format!(
                "{} did not match its hash: expected {}, got {got}. The download was damaged or replaced; press Build the game again.",
                archive.file, archive.sha256
            ));
        }
        fs::rename(&part, &dest).map_err(|e| format!("keeping {}: {e}", dest.display()))?;
        done += archive.bytes;
    }
    progress(
        1.0,
        format!(
            "the {} pinned CMake sources are carried",
            FETCH_ARCHIVES.len()
        ),
    );
    Ok(deps)
}

/// The state the first-run fetch reports to the setup guide and the Requirements page. Before this, progress
/// existed only in `tools/fetch.log`, so a player saw "missing" rows while a download was already running and
/// pressed Install for the same tools again.
#[derive(Clone, Debug, Default)]
pub struct FetchStatus {
    pub running: bool,
    pub fraction: f32,
    pub line: String,
    pub error: Option<String>,
    /// Short current phase: Checking, Downloading, Unpacking, Done or Failed.
    pub stage: String,
    /// Bytes counted so far and the expected total for this run.
    pub done_bytes: u64,
    pub total_bytes: u64,
}

static FETCH_STATUS: std::sync::OnceLock<std::sync::Mutex<FetchStatus>> =
    std::sync::OnceLock::new();
static FETCH_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Wakes build jobs that are waiting for the first-run fetch to finish. `finish_fetch` must signal
/// after it clears `running` and after the fetch releases its tools lock, so a woken build never
/// sees a half-finished fetch or contends with the lock it just released.
fn fetch_signal() -> &'static (std::sync::Mutex<()>, std::sync::Condvar) {
    static SIGNAL: std::sync::OnceLock<(std::sync::Mutex<()>, std::sync::Condvar)> =
        std::sync::OnceLock::new();
    SIGNAL.get_or_init(|| (std::sync::Mutex::new(()), std::sync::Condvar::new()))
}

fn stage_for_line(line: &str) -> &'static str {
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("downloading") {
        "Downloading"
    } else if lower.starts_with("unpacking") {
        "Unpacking"
    } else if lower.starts_with("checking") || lower.contains("already downloaded") {
        "Checking"
    } else if lower.contains("is carried") || lower.contains("sources are carried") {
        "Done"
    } else {
        "Preparing"
    }
}

fn fetch_cell() -> &'static std::sync::Mutex<FetchStatus> {
    FETCH_STATUS.get_or_init(|| std::sync::Mutex::new(FetchStatus::default()))
}

fn update_fetch(change: impl FnOnce(&mut FetchStatus)) {
    if let Ok(mut status) = fetch_cell().lock() {
        change(&mut status);
    }
}

/// A snapshot for the interface. A poisoned lock only means a previous update panicked; showing the
/// last known state is better than making the guide wait forever.
pub fn fetch_status() -> FetchStatus {
    fetch_cell().lock().map(|s| s.clone()).unwrap_or_default()
}

pub fn fetch_in_progress() -> bool {
    fetch_status().running
}

fn fetch_guard_note(status: &FetchStatus) -> Option<String> {
    if !status.running {
        return None;
    }
    let line = status.line.trim();
    Some(if line.is_empty() {
        "the launcher is still preparing the build tools. Wait for that download to finish, then press Build the game again.".to_string()
    } else {
        format!(
            "the launcher is still preparing the build tools ({line}). Wait for that download to finish, then press Build the game again."
        )
    })
}

fn lock_guard_note(tools: &Path) -> Option<String> {
    let lock_path = tools.join(LOCK_FILE);
    let key = lock_key(tools, &lock_path);
    if in_process_lock_held(&key) {
        return Some(
            "a build-tool operation is still running in this launcher. Wait for it to finish, then press Build the game again."
                .to_string(),
        );
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .ok()?;
    match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            None
        }
        Err(fs::TryLockError::WouldBlock) => {
            let pid = fs::read_to_string(&lock_path)
                .ok()
                .and_then(|content| lock_pid(&content));
            Some(match pid {
                Some(pid) if pid != 0 && pid != std::process::id() => format!(
                    "another EmblemWeave is preparing the build tools (process {pid}). Wait for it to finish, then press Build the game again."
                ),
                _ => "another EmblemWeave is preparing the build tools. Wait for it to finish, then press Build the game again.".to_string(),
            })
        }
        Err(fs::TryLockError::Error(_)) => None,
    }
}

/// Why a build must wait while the first-run fetch is writing `tools`, or None when it can start.
/// Checked before the build's damage scan so a click during the automatic download gets a clear
/// instruction instead of reading a half-installed toolchain as damaged or failing on the lock.
pub fn build_guard_note() -> Option<String> {
    let status = fetch_status();
    if let Some(note) = fetch_guard_note(&status) {
        return Some(note);
    }
    dir().and_then(|tools| lock_guard_note(&tools))
}

fn finish_fetch(error: Option<String>, line: String) {
    let signal = fetch_signal();
    let _guard = signal
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    update_fetch(|status| {
        status.running = false;
        status.fraction = 1.0;
        status.line = line;
        status.stage = if error.is_some() { "Failed" } else { "Done" }.into();
        status.error = error;
    });
    signal.1.notify_all();
}

/// Wait until the automatic build-tool fetch has finished, or the build job is canceled.
///
/// This runs on the job's own thread, never on the UI thread, and returns the final status. A
/// failed fetch is returned as `Ok(status)` with `status.error` set: the build logs the reason and
/// lets its stages retry the missing pieces, so a transient download failure gets a meaningful
/// error and a second Build click can try again. Cancellation wakes within 250 ms.
pub fn wait_for_fetch(
    canceled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(&FetchStatus),
) -> Result<FetchStatus, String> {
    let signal = fetch_signal();
    let mut guard = signal
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let started = std::time::Instant::now();
    loop {
        let status = fetch_status();
        if !status.running {
            return Ok(status);
        }
        if canceled() {
            return Err("canceled".into());
        }
        progress(&status);
        if started.elapsed() > std::time::Duration::from_secs(30 * 60) {
            return Err("the automatic build-tool download did not finish within 30 minutes. Check the network connection, then build the game again; the download resumes where it stopped.".into());
        }
        let (next, _) = signal
            .1
            .wait_timeout(guard, std::time::Duration::from_millis(250))
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard = next;
    }
}

fn wait_for_tools_idle_in(
    tools: &Path,
    canceled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(String),
) -> Result<(), String> {
    let started = std::time::Instant::now();
    let mut told = false;
    loop {
        if canceled() {
            return Err("canceled".into());
        }
        match ToolsLock::acquire(tools) {
            Ok(lock) => {
                drop(lock);
                return Ok(());
            }
            Err(e) if e.contains("another toolchain operation is running") => {
                if started.elapsed() > std::time::Duration::from_secs(30 * 60) {
                    return Err(e);
                }
                if !told {
                    progress("Waiting for another build-tool operation to finish…".into());
                    told = true;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Wait until no other toolchain operation holds the tools lock. The build calls this after the
/// automatic fetch, so a provision thread still finishing a piece cannot make the damage scan or a
/// tool probe read `tools` while it is being written.
pub fn wait_for_tools_idle(
    canceled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(String),
) -> Result<(), String> {
    match dir() {
        Some(tools) => wait_for_tools_idle_in(&tools, canceled, progress),
        None => Ok(()),
    }
}

/// Retry the first-run fetch after it failed. A running fetch is not started a
/// second time; the caller gets `false` so the button can stay harmless.
pub fn retry_fetch() -> bool {
    if fetch_in_progress() {
        return false;
    }
    FETCH_STARTED.store(false, std::sync::atomic::Ordering::SeqCst);
    auto_start();
    true
}

/// Starts the first-run fetch in the background, once. Only the pieces the PC does not already have are downloaded.
/// Progress is kept in [`FETCH_STATUS`] for the guide and Requirements page and mirrored to `tools/fetch.log`.
pub fn auto_start() {
    // These are Windows executables. A Linux launcher builds with the system clang/CMake/Ninja instead; downloading
    // 300 MB of PE binaries into tools/bin would be wasted and would put the wrong tools first on the build PATH.
    if !cfg!(windows) {
        return;
    }
    if FETCH_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    update_fetch(|status| {
        *status = FetchStatus {
            running: true,
            fraction: 0.0,
            line: "Checking which build tools can be carried…".into(),
            error: None,
            stage: "Checking".into(),
            done_bytes: 0,
            total_bytes: 0,
        };
    });
    std::thread::spawn(|| {
        let Some(tools) = dir() else {
            finish_fetch(
                Some("the engine folder engine/fefw-recomp was not found".into()),
                "The automatic build-tool download did not finish".into(),
            );
            return;
        };
        // A provision thread (for example the Python base during first-run setup) may hold the
        // tools lock while it installs its piece. Wait for it rather than failing this fetch; the
        // build job waits for this fetch, so both converge on one installation order. Repeat the
        // carried check after acquiring the lock because the other owner may have installed a piece.
        let lock = {
            let started = std::time::Instant::now();
            loop {
                match ToolsLock::acquire(&tools) {
                    Ok(lock) => break lock,
                    Err(e) if e.contains("another toolchain operation is running") => {
                        if started.elapsed() > std::time::Duration::from_secs(30 * 60) {
                            finish_fetch(
                                Some(e),
                                "The automatic build-tool download did not finish".into(),
                            );
                            return;
                        }
                        update_fetch(|status| {
                            status.stage = "Preparing".into();
                            status.line = "Waiting for another build-tool operation to finish…".into();
                        });
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                    Err(e) => {
                        finish_fetch(
                            Some(e),
                            "The automatic build-tool download did not finish".into(),
                        );
                        return;
                    }
                }
            }
        };
        // A release package carries the prebuilt runtime: the player build then needs only Python and the Zig
        // compiler. LLVM, CMake, Ninja, NASM and the CMake source archives belong to source builds and are not
        // downloaded here.
        let player_build =
            crate::engine::root().is_some_and(|root| crate::player_build::payload_started(&root));
        let wanted: Vec<&'static Piece> = PIECES
            .iter()
            .filter(|piece| {
                (!player_build || matches!(piece.key, "python" | "zig"))
                    && !carried(piece)
                    && !system_ready(piece)
            })
            .collect();
        let deps_dir = if player_build {
            None
        } else {
            fetchcontent_dir()
        };
        let missing_deps = deps_dir
            .as_deref()
            .map(missing_fetchcontent_archives_in)
            .unwrap_or_default();
        let piece_total: u64 = wanted.iter().map(|p| p.bytes).sum();
        let dep_total: u64 = missing_deps.iter().map(|a| a.bytes).sum();
        let total = (piece_total + dep_total).max(1);
        update_fetch(|status| {
            status.total_bytes = total;
            status.done_bytes = 0;
        });
        if wanted.is_empty() && missing_deps.is_empty() {
            let _ = trim_after_fetch(Ok(()));
            // Compute the new report before clearing `running`: the UI repaints while the fetch is in
            // progress, so this guarantees the frame that sees it stop already has the fresh rows.
            crate::deps::warm();
            update_fetch(|status| {
                status.done_bytes = total;
                status.total_bytes = total;
            });
            // Release the tools lock before waking a waiting build: it must be able to scan and
            // use the tools as soon as `running` becomes false.
            drop(lock);
            finish_fetch(
                None,
                if player_build {
                    "Every resource needed to build the game is available".into()
                } else {
                    "Every build tool is already available".into()
                },
            );
            return;
        }
        use std::io::Write;
        let log = std::cell::RefCell::new(fs::File::create(tools.join("fetch.log")).ok());
        let report = |frac: f32, line: String| {
            let frac = frac.clamp(0.0, 1.0);
            update_fetch(|status| {
                status.running = true;
                status.fraction = frac;
                status.line = line.clone();
                status.stage = stage_for_line(&line).into();
                status.total_bytes = total;
                status.done_bytes = (frac as f64 * total as f64) as u64;
            });
            if let Some(f) = log.borrow_mut().as_mut() {
                let _ = writeln!(f, "{:>3.0}% {line}", frac * 100.0);
                let _ = f.flush();
            }
        };
        let piece_share = piece_total as f32 / total as f32;
        let r = if wanted.is_empty() {
            Ok(())
        } else {
            install_selected(
                &wanted,
                &|frac, line| report(frac * piece_share, line),
                false,
            )
        };
        let r = match r {
            Ok(()) if !player_build => ensure_fetchcontent_archives_locked(&|frac, line| {
                report(piece_share + frac * (1.0 - piece_share), line)
            })
            .map(|_| ()),
            other => other,
        };
        if let Err(e) = &r {
            if let Some(f) = log.borrow_mut().as_mut() {
                let _ = writeln!(f, "failed: {e}");
            }
        }
        let r = trim_after_fetch(r);
        // The report is computed from what is now in tools/bin. Refresh it before clearing `running` so the
        // guide and Requirements page stop showing the old "missing" rows without the player pressing Check again.
        // A failed fetch is left for the retry control; it must not leave the UI stuck on "running".
        if r.is_ok() {
            crate::deps::warm();
            update_fetch(|status| {
                status.done_bytes = total;
                status.total_bytes = total;
            });
        }
        let finished = match &r {
            Ok(()) => (
                None,
                if player_build {
                    "Every resource needed to build the game is ready".into()
                } else {
                    "Build tools are ready".into()
                },
            ),
            Err(e) => (
                Some(e.clone()),
                "The automatic build-tool download did not finish".into(),
            ),
        };
        drop(lock);
        finish_fetch(finished.0, finished.1);
    });
}

/// Unpacks the LLVM `.tar.zst`, taking only the files in `piece.keep`. `zstd` needs `window_log_max(31)` because the
/// LLVM release is compressed with a 1 GiB window; the decoder is streamed into the tar reader, so the 3.4 GB archive
/// never lands on disk.
fn unpack_zstd(piece: &Piece, archive: &Path, unpack: &Path) -> Result<(), String> {
    let file =
        fs::File::open(archive).map_err(|e| format!("reading {}: {e}", archive.display()))?;
    let mut decoder = zstd::stream::read::Decoder::new(BufReader::new(file))
        .map_err(|e| format!("opening {} as zstd: {e}", archive.display()))?;
    decoder
        .window_log_max(31)
        .map_err(|e| format!("setting the zstd window: {e}"))?;
    let mut tar = tar::Archive::new(decoder);
    let entries = tar
        .entries()
        .map_err(|e| format!("reading {}: {e}", archive.display()))?;
    let mut files = 0usize;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("reading {}: {e}", archive.display()))?;
        let path = entry
            .path()
            .map_err(|e| format!("reading a path in {}: {e}", archive.display()))?
            .into_owned();
        let Some(rel) = archive_relative(&path) else {
            continue;
        };
        if !kept(piece, &rel) || !entry.header().entry_type().is_file() {
            continue;
        }
        let dest = unpack.join(&rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        entry
            .unpack(&dest)
            .map_err(|e| format!("unpacking {}: {e}", dest.display()))?;
        files += 1;
    }
    if files == 0 {
        return Err(format!(
            "{} held none of the files the build uses",
            piece.file
        ));
    }
    Ok(())
}

/// The path inside the archive with its single top folder removed. Absolute paths, parent components and empty paths
/// are refused, so an archive cannot write outside the unpack folder.
fn archive_relative(path: &Path) -> Option<PathBuf> {
    let mut components = path.components();
    match components.next()? {
        Component::Normal(_) => {}
        _ => return None,
    }
    let mut rel = PathBuf::new();
    for component in components {
        match component {
            Component::Normal(part) => rel.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!rel.as_os_str().is_empty()).then_some(rel)
}

/// Whether a relative archive path is one of the files this piece keeps.
fn kept(piece: &Piece, rel: &Path) -> bool {
    if piece.keep.is_empty() {
        return true;
    }
    let text = rel.to_string_lossy().replace('\\', "/");
    piece.keep.iter().any(|entry| {
        if let Some(dir) = entry.strip_suffix('/') {
            text.get(..dir.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(dir))
                && text.as_bytes().get(dir.len()) == Some(&b'/')
        } else {
            text.eq_ignore_ascii_case(entry)
        }
    })
}

/// Removes what the old, full LLVM archive left in `tools`, plus an interrupted unpack folder. It leaves CMake, Python
/// and Ninja alone: those share `tools/bin` with LLVM, so only LLVM's own tool names are removed. Download cleanup belongs
/// to the fetch that knows the result, not here.
fn tidy() {
    let Some(tools) = dir() else { return };
    let _ = fs::remove_dir_all(tools.join("unpack"));
    let bin = tools.join("bin");
    if bin.join("clang-cl.exe").is_file() {
        trim_include(&tools.join("include"));
        trim_lib(&tools.join("lib"));
        trim_share(&tools.join("share"));
        trim_bin(&bin);
    }
}

fn trim_include(include: &Path) {
    let Ok(entries) = fs::read_dir(include) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if [
            "clang", "clang-c", "llvm", "llvm-c", "lld", "lldb", "mlir", "polly", "profile",
        ]
        .iter()
        .any(|dir| name == *dir)
        {
            remove_path(&entry.path());
        }
    }
}

fn trim_lib(lib: &Path) {
    let Ok(entries) = fs::read_dir(lib) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case("clang")
        {
            remove_path(&entry.path());
        }
    }
}

fn trim_share(share: &Path) {
    let Ok(entries) = fs::read_dir(share) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.to_ascii_lowercase().starts_with("cmake") {
            remove_path(&entry.path());
        }
    }
}

fn trim_bin(bin: &Path) {
    let Ok(entries) = fs::read_dir(bin) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if (is_llvm_tool(&name) && !bin_kept(&name)) || is_llvm_library(&name) {
            remove_path(&entry.path());
        }
    }
}

fn bin_kept(name: &str) -> bool {
    CLANG_KEEP
        .iter()
        .filter_map(|path| path.strip_prefix("bin/"))
        .any(|kept| kept.eq_ignore_ascii_case(name))
}

fn is_llvm_tool(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("clang")
        || name.starts_with("lld")
        || name.starts_with("llvm")
        || name.starts_with("ld.")
        || name.starts_with("ld64")
        || matches!(
            name.as_str(),
            "wasm-ld.exe"
                | "dsymutil.exe"
                | "opt.exe"
                | "llc.exe"
                | "bugpoint.exe"
                | "c-index-test.exe"
                | "diagtool.exe"
                | "find-all-symbols.exe"
                | "git-clang-format"
                | "hmaptool.exe"
                | "modularize.exe"
                | "scan-build"
                | "scan-view"
                | "sancov.exe"
                | "sanitizer-symbolizer.exe"
                | "split-file.exe"
                | "verify-uselistorder.exe"
                | "yaml2obj.exe"
                | "obj2yaml.exe"
                | "pp-trace.exe"
                | "lli.exe"
                | "llubi.exe"
                | "sanstats.exe"
                | "offload-arch.exe"
                | "nvptx-arch.exe"
        )
}

fn is_llvm_library(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "libclang.dll" | "libclang-cpp.dll" | "lto.dll" | "llvm-c.dll" | "remarks.dll"
    )
}

fn remove_path(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

fn clean_downloads() {
    let Some(tools) = dir() else { return };
    retain_pinned_downloads(&tools.join("download"));
}

fn retain_pinned_downloads(downloads: &Path) {
    let Ok(entries) = fs::read_dir(downloads) else {
        return;
    };
    // Keep the current pinned archives: a damaged tool can then be repaired offline. Remove `.part` leftovers after a
    // successful fetch and archives from older releases that are no longer in the table.
    let keep: Vec<String> = PIECES.iter().map(|p| p.file.to_ascii_lowercase()).collect();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        if name.ends_with(".part") || !keep.contains(&name) {
            let _ = fs::remove_file(path);
        }
    }
}

fn download(piece: &Piece, to: &Path, progress: &dyn Fn(f32, String)) -> Result<(), String> {
    download_url(piece.url, piece.file, piece.bytes, to, progress)
}

fn curl_once(
    url: &str,
    file: &str,
    bytes: u64,
    to: &Path,
    progress: &dyn Fn(f32, String),
    resume: bool,
) -> Result<(), (Option<i32>, String)> {
    let mut cmd = Command::new(system_tool("curl.exe"));
    cmd.args([
        "-sSfL",
        "--proto-redir",
        "=https",
        "--retry",
        "2",
        "--max-time",
        "1800",
        "-A",
        concat!("EmblemWeave/", env!("CARGO_PKG_VERSION")),
    ]);
    if resume {
        cmd.args(["-C", "-"]);
    }
    cmd.arg("-o").arg(to).arg(url);
    let mut child = hidden(&mut cmd)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| (None, format!("running curl: {e}")))?;
    // curl writes the file as it arrives, so the bytes on disk are the progress: no parsing of a terminal bar, and it
    // works the same whether the server sent Content-Length or not.
    let mut last = 0u64;
    loop {
        let done = fs::metadata(to).map(|m| m.len()).unwrap_or(0);
        if done != last {
            last = done;
            let frac = if bytes > 0 {
                (done as f32 / bytes as f32).min(0.99)
            } else {
                0.0
            };
            progress(
                frac,
                format!(
                    "downloading {file} — {:.0} of {:.0} MB{}",
                    done as f64 / 1e6,
                    bytes as f64 / 1e6,
                    if resume && done > 0 { " (resumed)" } else { "" }
                ),
            );
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    return Ok(());
                }
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut err);
                }
                return Err((
                    status.code(),
                    format!("downloading {file} failed: {}", err.trim()),
                ));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(200)),
            Err(e) => return Err((None, format!("waiting for curl: {e}"))),
        }
    }
}

fn download_url(
    url: &str,
    file: &str,
    bytes: u64,
    to: &Path,
    progress: &dyn Fn(f32, String),
) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("the download address is not https".into());
    }
    let resume = fs::metadata(to).map(|m| m.len()).unwrap_or(0) > 0;
    match curl_once(url, file, bytes, to, progress, resume) {
        Ok(()) => Ok(()),
        // A server that refuses a byte range answers 33/36; an over-long or
        // stale partial can answer 22/416. Start that one over once.
        Err((Some(code), _)) if resume && matches!(code, 22 | 33 | 36 | 416) => {
            let _ = fs::remove_file(to);
            curl_once(url, file, bytes, to, progress, false).map_err(|(_, msg)| msg)
        }
        Err((_, msg)) => Err(msg),
    }
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("reading {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(ew_format::hex(hasher.finalize()))
}

fn find_file(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    for e in fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                if let Some(f) = find_file(&p, name, depth - 1) {
                    return Some(f);
                }
            }
        } else if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)) {
            return Some(p);
        }
    }
    None
}

/// Moves everything in `from` into `to`, keeping subfolders. A hard link is instant and costs no space on one volume,
/// which matters for LLVM's compiler executables; a copy is the fallback.
fn merge_into(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
    for e in fs::read_dir(from)
        .map_err(|e| format!("reading {}: {e}", from.display()))?
        .flatten()
    {
        let src = e.path();
        let dst = to.join(e.file_name());
        if src.is_dir() {
            merge_into(&src, &dst)?;
            continue;
        }
        if dst.exists() {
            let _ = fs::remove_file(&dst);
        }
        if fs::hard_link(&src, &dst).is_err() {
            fs::copy(&src, &dst).map_err(|e| format!("copying {}: {e}", src.display()))?;
        }
    }
    Ok(())
}

fn system_tool(name: &str) -> PathBuf {
    std::env::var("SystemRoot")
        .map(|r| Path::new(&r).join("System32").join(name))
        .unwrap_or_else(|_| PathBuf::from(name))
}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.stdin(Stdio::null())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_toolchain_operation_keeps_a_second_one_out() {
        let temp = tempfile::tempdir().unwrap();
        let first = ToolsLock::acquire(temp.path()).expect("the first operation takes the lock");
        let err = ToolsLock::acquire(temp.path())
            .err()
            .expect("a second operation is refused while the first runs");
        assert!(err.contains("another toolchain operation"), "{err}");
        drop(first);
        assert!(
            ToolsLock::acquire(temp.path()).is_ok(),
            "the lock is free after the first operation finishes"
        );
    }

    fn set_lock_age(path: &Path, age: std::time::Duration) {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - age)
            .unwrap();
    }

    #[test]
    fn a_long_running_operation_keeps_its_lock_however_old_the_file_is() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(LOCK_FILE);
        let first = ToolsLock::acquire(temp.path()).expect("the first operation takes the lock");
        set_lock_age(&path, std::time::Duration::from_secs(3 * 60 * 60));
        let err = ToolsLock::acquire(temp.path())
            .err()
            .expect("an old lock file is still held while the operation runs");
        assert!(err.contains("another toolchain operation"), "{err}");
        drop(first);
        assert!(ToolsLock::acquire(temp.path()).is_ok());
    }

    #[test]
    fn another_process_holding_the_os_lock_blocks_this_one() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(LOCK_FILE);
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .unwrap();
        held.try_lock().expect("the test takes the file lock");
        let err = ToolsLock::acquire(temp.path())
            .err()
            .expect("a second handle cannot take the same file lock");
        assert!(err.contains("another toolchain operation"), "{err}");
        drop(held);
        let lock = ToolsLock::acquire(temp.path()).expect("the released file lock is free");
        drop(lock);
    }

    #[test]
    fn an_old_lock_file_without_a_live_lock_does_not_block() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(LOCK_FILE);
        fs::write(&path, format!("pid {}\n", std::process::id())).unwrap();
        set_lock_age(&path, std::time::Duration::from_secs(3 * 60 * 60));
        let lock = ToolsLock::acquire(temp.path()).expect("file age alone never holds the lock");
        drop(lock);
    }

    #[test]
    fn lock_guard_note_reports_an_in_process_operation() {
        let temp = tempfile::tempdir().unwrap();
        assert!(
            lock_guard_note(temp.path()).is_none(),
            "no lock file means no operation"
        );
        let lock = ToolsLock::acquire(temp.path()).expect("the operation takes the lock");
        let note = lock_guard_note(temp.path()).expect("an in-process operation blocks the build");
        assert!(note.contains("still running"), "{note}");
        drop(lock);
        assert!(
            lock_guard_note(temp.path()).is_none(),
            "a released lock no longer blocks the build"
        );
    }

    #[test]
    fn lock_guard_note_reports_a_lock_held_outside_this_launcher() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(LOCK_FILE);
        fs::write(&path, "pid 424242\n").unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        held.try_lock().expect("the test takes the file lock");
        let note = lock_guard_note(temp.path()).expect("another owner blocks the build");
        assert!(note.contains("another EmblemWeave"), "{note}");
        drop(held);
        assert!(lock_guard_note(temp.path()).is_none());
    }

    #[test]
    fn a_wait_for_provisioning_can_be_canceled_and_resumes_when_the_fetch_finishes() {
        update_fetch(|status| {
            *status = FetchStatus {
                running: true,
                fraction: 0.25,
                line: "downloading python".into(),
                stage: "Downloading".into(),
                error: None,
                done_bytes: 25,
                total_bytes: 100,
            };
        });
        let canceled = wait_for_fetch(&|| true, &mut |_| {})
            .expect_err("a canceled build stops waiting for the download");
        assert!(canceled.contains("canceled"), "{canceled}");
        finish_fetch(None, String::new());

        update_fetch(|status| {
            *status = FetchStatus {
                running: true,
                fraction: 0.5,
                line: "unpacking zig".into(),
                stage: "Unpacking".into(),
                error: None,
                done_bytes: 50,
                total_bytes: 100,
            };
        });
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let mut told = false;
            wait_for_fetch(&|| false, &mut |status| {
                assert!(status.running);
                if !told {
                    told = true;
                    let _ = entered_tx.send(());
                }
            })
            .expect("waiting returns the final fetch status")
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the build job observes the running fetch");
        std::thread::sleep(std::time::Duration::from_millis(30));
        finish_fetch(
            Some("the download could not reach the server".into()),
            "The automatic build-tool download did not finish".into(),
        );
        let status = waiter.join().expect("waiter thread");
        assert!(!status.running);
        assert_eq!(
            status.error.as_deref(),
            Some("the download could not reach the server"),
            "the build job receives the provisioning failure to report and retry"
        );
        finish_fetch(None, String::new());
    }

    #[test]
    fn a_build_waits_for_another_tools_operation_then_continues() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path().to_path_buf();
        let held = ToolsLock::acquire(&tools).expect("test holds the tools lock");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let waiter_tools = tools.clone();
        let waiter = std::thread::spawn(move || {
            let mut told = false;
            let result = wait_for_tools_idle_in(&waiter_tools, &|| false, &mut |note| {
                assert!(note.contains("Waiting for another build-tool operation"));
                if !told {
                    told = true;
                    let _ = entered_tx.send(());
                }
            });
            let _ = done_tx.send(result);
        });
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the build job sees the active lock");
        assert!(
            done_rx.try_recv().is_err(),
            "the build must not proceed while another operation holds the tools lock"
        );
        drop(held);
        let result = done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("the build continues after the lock is released");
        waiter.join().unwrap();
        assert!(result.is_ok(), "{result:?}");
    }

    #[test]
    fn a_build_guard_message_names_the_active_fetch() {
        let note = fetch_guard_note(&FetchStatus {
            running: true,
            line: "downloading llvm.tar.zst — 10 of 264 MB".into(),
            ..Default::default()
        })
        .expect("a running fetch blocks the build");
        assert!(note.contains("downloading llvm.tar.zst"), "{note}");
        assert!(note.contains("Wait for"), "{note}");
        assert!(fetch_guard_note(&FetchStatus::default()).is_none());
    }

    #[test]
    fn a_plain_http_download_is_refused_before_curl_runs() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("file.part");
        let err = download_url(
            "http://example.invalid/file.zip",
            "file.zip",
            10,
            &target,
            &|_, _| {},
        )
        .expect_err("plain http must not be fetched");
        assert!(err.contains("not https"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn cleanup_keeps_pinned_archives_and_removes_partials_and_old_ones() {
        let temp = tempfile::tempdir().unwrap();
        let downloads = temp.path().join("download");
        fs::create_dir_all(&downloads).unwrap();
        let keep = crate::portable::PIECES[0].file;
        for name in [
            keep,
            &format!("{keep}.part"),
            "llvm-22.0.0.tar.zst",
            "old.zip",
        ] {
            fs::write(downloads.join(name), b"test").unwrap();
        }
        retain_pinned_downloads(&downloads);
        assert!(downloads.join(keep).is_file(), "the pinned archive stays");
        assert!(!downloads.join(format!("{keep}.part")).exists());
        assert!(!downloads.join("llvm-22.0.0.tar.zst").exists());
        assert!(!downloads.join("old.zip").exists());
    }

    #[test]
    fn fetch_stages_are_named_for_the_requirements_page() {
        assert_eq!(
            stage_for_line("downloading cmake.zip — 1 of 46 MB"),
            "Downloading"
        );
        assert_eq!(
            stage_for_line("unpacking cmake.zip into tools\\bin"),
            "Unpacking"
        );
        assert_eq!(
            stage_for_line("checking cmake.zip against its pinned SHA-256"),
            "Checking"
        );
        assert_eq!(stage_for_line("cmake 3.31.6 is carried"), "Done");
    }

    #[test]
    fn every_piece_pins_a_full_hash_and_an_https_address() {
        for p in PIECES {
            assert_eq!(p.sha256.len(), 64, "{}", p.key);
            assert!(p.sha256.chars().all(|c| c.is_ascii_hexdigit()), "{}", p.key);
            assert!(p.url.starts_with("https://"), "{}", p.key);
            assert!(p.bytes > 0 && p.exe.ends_with(".exe"), "{}", p.key);
        }
    }

    /// The pinned LLVM 23.1.5 archive has no `vcruntime140*.dll` in `bin` (checked against the downloaded 276 MB
    /// archive: 4,986 entries, none named vcruntime). Requiring them failed every real `--fetch-tools` after the
    /// download and unpack, which is exactly the end-to-end gap a fixture cannot show. Keep this list to files the
    /// archive actually holds.
    #[test]
    fn llvm_keep_does_not_require_runtime_dlls_the_archive_lacks() {
        assert!(
            !CLANG_KEEP
                .iter()
                .any(|p| p.to_ascii_lowercase().contains("vcruntime")),
            "the upstream Windows archive does not ship the MSVC runtime DLLs"
        );
    }

    #[test]
    fn the_llvm_archive_is_the_smaller_zstd_one() {
        let llvm = &PIECES[0];
        assert!(llvm.file.ends_with(".tar.zst"));
        assert!(
            llvm.bytes < 300_000_000,
            "the zstd release is 264 MB, not the 901 MB xz"
        );
        assert!(!llvm.keep.is_empty());
    }

    #[test]
    fn only_the_builds_llvm_files_are_taken_from_the_archive() {
        let top = Path::new("clang+llvm-23.1.5-x86_64-pc-windows-msvc");
        let rel = |path: &str| archive_relative(&top.join(path)).expect("relative path");
        let llvm = &PIECES[0];
        assert!(kept(llvm, &rel("bin/clang-cl.exe")));
        assert!(kept(llvm, &rel("bin/lld-link.exe")));
        assert!(kept(llvm, &rel("bin/llvm-lib.exe")));
        assert!(kept(llvm, &rel("bin/llvm-rc.exe")));
        assert!(kept(llvm, &rel("bin/llvm-mt.exe")));
        assert!(kept(llvm, &rel("lib/clang/23/include/stddef.h")));
        assert!(!kept(llvm, &rel("bin/llvm-cvtres.exe")));
        assert!(!kept(llvm, &rel("bin/clangd.exe")));
        assert!(!kept(llvm, &rel("include/clang/AST/AST.h")));
        assert!(!kept(llvm, &rel("lib/LLVMCodeGen.lib")));
    }

    #[test]
    fn trimming_leaves_tools_that_are_not_llvm_alone() {
        assert!(is_llvm_tool("clangd.exe"));
        assert!(is_llvm_tool("ld.lld.exe"));
        assert!(is_llvm_tool("ld64.lld.exe"));
        assert!(is_llvm_tool("wasm-ld.exe"));
        assert!(is_llvm_tool("llvm-cvtres.exe"));
        assert!(is_llvm_library("LLVM-C.dll"));
        for name in [
            "cmake.exe",
            "cmake-gui.exe",
            "ctest.exe",
            "ninja.exe",
            "python.exe",
            "python312.dll",
        ] {
            assert!(!is_llvm_tool(name), "{name} is not an LLVM tool");
            assert!(!is_llvm_library(name), "{name} is not an LLVM library");
        }
    }

    #[test]
    fn zstd_unpack_takes_the_kept_files_only() {
        let root =
            std::env::temp_dir().join(format!("emblemweave-unpack-test-{}", std::process::id()));
        let archive = root.join("fixture.tar.zst");
        let out = root.join("out");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&out).unwrap();

        let file = fs::File::create(&archive).unwrap();
        let encoder = zstd::stream::write::Encoder::new(file, 0).unwrap();
        let mut tar = tar::Builder::new(encoder);
        for (path, body) in [
            ("top/bin/clang-cl.exe", b"compiler".as_slice()),
            ("top/bin/clangd.exe", b"extra".as_slice()),
            ("top/lib/clang/23/include/stddef.h", b"header".as_slice()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, path, body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();

        unpack_zstd(&PIECES[0], &archive, &out).expect("the fixture unpacks");
        assert!(out.join("bin/clang-cl.exe").is_file());
        assert!(out.join("lib/clang/23/include/stddef.h").is_file());
        assert!(!out.join("bin/clangd.exe").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_archive_cannot_escape_the_unpack_folder() {
        assert!(archive_relative(Path::new("top/../evil")).is_none());
        assert!(archive_relative(Path::new("../evil")).is_none());
        assert_eq!(
            archive_relative(Path::new("top/bin/clang-cl.exe")),
            Some(PathBuf::from("bin/clang-cl.exe"))
        );
    }

    #[test]
    fn every_fetch_archive_pins_a_full_hash_and_an_https_address() {
        for archive in FETCH_ARCHIVES {
            assert_eq!(archive.sha256.len(), 64, "{}", archive.key);
            assert!(
                archive.sha256.chars().all(|c| c.is_ascii_hexdigit()),
                "{}",
                archive.key
            );
            assert!(archive.url.starts_with("https://"), "{}", archive.key);
            assert!(archive.bytes > 0, "{}", archive.key);
        }
    }

    #[test]
    fn the_stamp_names_the_archive_it_was_unpacked_from() {
        assert!(bin_dir().is_some() || crate::engine::root().is_none());
        for p in PIECES {
            assert!(format!("{STAMP_PREFIX}{}", p.key).starts_with(".carried-"));
        }
    }

    /// Writes the stamps and every file the four pieces install, so a test can take one away the way a quarantine does.
    fn plant_carried_toolchain(tools: &Path) {
        let bin = tools.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for piece in PIECES {
            fs::write(
                bin.join(format!("{STAMP_PREFIX}{}", piece.key)),
                format!("{}\n", piece.sha256),
            )
            .unwrap();
            fs::write(bin.join(piece.exe), b"carried").unwrap();
            for rel in piece.keep {
                let path = tools.join(rel);
                if rel.ends_with('/') {
                    fs::create_dir_all(&path).unwrap();
                } else {
                    fs::create_dir_all(path.parent().unwrap()).unwrap();
                    fs::write(&path, b"carried").unwrap();
                }
            }
            // One file inside the folder keep, so the shallow/deep split has something to differ on.
            if piece.key == "clang" {
                let header = tools.join("lib/clang/23/include/stddef.h");
                fs::create_dir_all(header.parent().unwrap()).unwrap();
                fs::write(&header, b"header").unwrap();
            }
            write_manifest(tools, piece).unwrap();
        }
    }

    /// A manifest file that exists but holds no usable entry used to read as "no manifest" for the files and as
    /// "intact" in the report: an empty or truncated write silently turned every hash check off.
    #[test]
    fn an_empty_manifest_is_damage_not_intact() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        let ninja = PIECES.iter().find(|p| p.key == "ninja").expect("ninja");

        fs::write(manifest_path(tools, ninja), b"").unwrap();
        assert!(read_manifest(tools, ninja).is_none());
        assert!(
            !carried_in(tools, ninja),
            "an empty manifest does not carry a piece"
        );
        let damage = damage_in(tools, false);
        assert!(
            damage.iter().any(|d| d.piece.key == "ninja"),
            "the empty manifest is reported: {damage:?}"
        );
    }

    /// A valid manifest that lost one required entry must not vouch for the rest and pass the piece. Only the
    /// missing entry is damage; the files it still records stay trusted.
    #[test]
    fn a_manifest_that_omits_a_required_file_is_damage() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        let cmake = PIECES.iter().find(|p| p.key == "cmake").expect("cmake");
        let text = fs::read_to_string(manifest_path(tools, cmake)).unwrap();
        assert!(text.lines().count() > 1, "CMake records its modules too");
        let kept = text
            .lines()
            .filter(|line| !line.ends_with("bin/cmake.exe"))
            .map(|line| format!("{line}\n"))
            .collect::<String>();
        fs::write(manifest_path(tools, cmake), kept).unwrap();

        let damage = damage_in(tools, false);
        assert_eq!(damage.len(), 1, "only CMake is damaged: {damage:?}");
        assert!(
            damage[0].damaged.iter().any(|p| p.ends_with("cmake.exe")),
            "the unrecorded executable is named: {}",
            damage[0].summary()
        );
        assert!(!carried_in(tools, cmake));
    }

    /// The stamp is part of the trust record. A stamp left by another archive is stale even when the files still
    /// match the current manifest; it must fail verification and make the build gate repair the piece.
    #[test]
    fn a_stamp_from_another_archive_is_damage() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        let clang = PIECES.iter().find(|p| p.key == "clang").expect("clang");
        assert!(carried_in(tools, clang));

        fs::write(stamp_path(tools, clang), format!("{}\n", "0".repeat(64))).unwrap();
        assert!(
            !carried_in(tools, clang),
            "a stale stamp does not carry the piece"
        );
        let damage = damage_in(tools, false);
        assert_eq!(damage.len(), 1, "one stale piece is reported: {damage:?}");
        assert!(
            damage[0]
                .damaged
                .iter()
                .any(|p| p.ends_with(".carried-clang")),
            "the stale stamp is named: {}",
            damage[0].summary()
        );
    }

    /// A manifest cannot point verification at a path outside the toolchain, and a line that tries makes the whole
    /// manifest unusable rather than being skipped.
    #[test]
    fn a_manifest_path_cannot_escape_the_toolchain() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        let ninja = PIECES.iter().find(|p| p.key == "ninja").expect("ninja");

        for bad in ["../escape", "..\\escape", "C:/Windows/system32/x.dll"] {
            fs::write(
                manifest_path(tools, ninja),
                format!("{} 1 {bad}\n", "0".repeat(64)),
            )
            .unwrap();
            assert!(read_manifest(tools, ninja).is_none(), "{bad} is refused");
            assert!(!damage_in(tools, false).is_empty(), "{bad} is reported");
        }
    }

    #[test]
    fn a_quarantined_file_in_a_carried_toolchain_is_named_with_the_way_back() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        let llvm = PIECES
            .iter()
            .find(|p| p.key == "clang")
            .expect("the LLVM piece");
        assert!(carried_in(tools, llvm), "the planted toolchain is complete");
        assert!(damage_note_for(&damage_in(tools, false)).is_none());

        fs::remove_file(tools.join("bin").join("lld-link.exe")).unwrap();
        assert!(
            !carried_in(tools, llvm),
            "a marker exe and a stamp are not a complete piece"
        );
        let note =
            damage_note_for(&damage_in(tools, false)).expect("the damaged piece is reported");
        assert!(note.contains("lld-link.exe"), "{note}");
        assert!(note.contains("quarantine"), "{note}");
        assert!(note.contains("Repair on Overview"), "{note}");
        assert!(
            !note.contains("CMake"),
            "an untouched piece is not reported: {note}"
        );

        fs::remove_dir_all(tools.join("lib").join("clang")).unwrap();
        let note = damage_note_for(&damage_in(tools, false))
            .expect("the resource headers are reported too");
        assert!(note.contains("include"), "{note}");
    }

    /// The Overview's Repair button must re-fetch exactly the pieces the report names, not the whole toolchain.
    #[test]
    fn a_repair_targets_only_the_damaged_pieces() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        assert!(damaged_in(tools).is_empty());
        assert!(damage_in(tools, false).is_empty());

        fs::remove_file(tools.join("bin").join("lld-link.exe")).unwrap();
        let keys = damaged_in(tools).iter().map(|p| p.key).collect::<Vec<_>>();
        assert_eq!(keys, vec!["clang"]);
        let damage = damage_in(tools, false);
        assert_eq!(damage.len(), 1);
        assert!(
            damage[0].summary().contains("lld-link.exe"),
            "the report names the missing file: {}",
            damage[0].summary()
        );

        fs::remove_file(tools.join("bin").join("cmake.exe")).unwrap();
        let keys = damaged_in(tools).iter().map(|p| p.key).collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec!["clang", "cmake"],
            "the report keeps the pieces' order"
        );
    }

    /// CMake's executables can survive a quarantine that took the modules they load. The module tree is part of the
    /// piece, not just `cmake.exe`, so a partial quarantine is named before a configure fails.
    #[test]
    fn a_quarantined_cmake_module_is_damage() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        assert!(damage_in(tools, false).is_empty());

        fs::remove_file(tools.join("share/cmake-3.31/Modules/CMakeDetermineSystem.cmake")).unwrap();
        let damage = damage_in(tools, false);
        assert_eq!(damage.len(), 1, "only CMake is damaged");
        assert!(
            damage[0].summary().contains("CMakeDetermineSystem.cmake"),
            "the module file is named: {}",
            damage[0].summary()
        );
        let keys = damaged_in(tools).iter().map(|p| p.key).collect::<Vec<_>>();
        assert_eq!(keys, vec!["cmake"]);
    }

    #[test]
    fn a_quarantined_python_stdlib_or_dll_is_damage() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        assert!(damage_in(tools, false).is_empty());

        fs::remove_file(tools.join("bin/python312.dll")).unwrap();
        fs::remove_file(tools.join("bin/Lib/venv/__init__.py")).unwrap();
        let damage = damage_in(tools, false);
        assert_eq!(damage.len(), 1, "only Python is damaged");
        let summary = damage[0].summary();
        assert!(summary.contains("python312.dll"), "{summary}");
        assert!(
            damage[0]
                .missing
                .iter()
                .any(|p| p.to_string_lossy().contains("venv")),
            "the missing venv module is named: {summary}"
        );
        let keys = damaged_in(tools).iter().map(|p| p.key).collect::<Vec<_>>();
        assert_eq!(keys, vec!["python"]);
    }

    /// The embeddable Python had no `venv` at all, and the build stopped at the first venv command. The carried piece
    /// must be the full distribution, and its completeness list must include the modules and pip that prove it.
    #[test]
    fn the_python_piece_ships_a_virtual_environment_and_pip() {
        let python = PIECES
            .iter()
            .find(|p| p.key == "python")
            .expect("the Python piece");
        assert!(
            python.file.ends_with(".nupkg"),
            "the full NuGet layout, not the embeddable zip"
        );
        for needed in [
            "bin/Lib/venv/__init__.py",
            "bin/Lib/ensurepip/__init__.py",
            "bin/Lib/site-packages/pip/__init__.py",
            "bin/DLLs/_ssl.pyd",
        ] {
            assert!(
                python.keep.contains(&needed),
                "the Python piece must require {needed}"
            );
        }
        assert!(
            !python.keep.iter().any(|p| p.ends_with("python312.zip")),
            "the embeddable stdlib zip is gone"
        );
    }

    #[test]
    fn the_nasm_piece_is_the_windows_64_bit_build() {
        let nasm = PIECES
            .iter()
            .find(|p| p.key == "nasm")
            .expect("the NASM piece");
        assert_eq!(nasm.exe, "nasm.exe");
        assert!(nasm.file.contains("win64"));
        assert_eq!(nasm.version, "3.02");
        assert!(
            nasm.bytes < 2_000_000,
            "the assembler is about 1.5 MB unpacked"
        );
    }

    /// The launcher and CMake must agree on every archive: URL, name and hash. A drift here means the launcher carries
    /// a file CMake never looks for (or, worse, a different version), and the offline build then downloads the real one.
    #[test]
    fn fetch_archive_pins_match_the_cmake_declarations() {
        let cmake =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engine/fefw-recomp/runtime/cmake");
        let text = ["sdl_deps.cmake", "zstd_deps.cmake", "gfx_deps.cmake"]
            .iter()
            .map(|name| {
                std::fs::read_to_string(cmake.join(name))
                    .unwrap_or_else(|e| panic!("{}: {e}", cmake.join(name).display()))
            })
            .collect::<Vec<_>>()
            .join("\n");
        for archive in FETCH_ARCHIVES {
            assert!(
                text.contains(archive.url),
                "{} is not declared in CMake",
                archive.url
            );
            assert!(
                text.contains(archive.sha256),
                "{} has a different hash in CMake",
                archive.file
            );
            let named = text.contains(&format!("DOWNLOAD_NAME {}", archive.file))
                || archive.url.ends_with(&format!("/{}", archive.file));
            assert!(
                named,
                "CMake would cache {} under another name",
                archive.file
            );
        }
    }

    /// A quarantine can leave a file that still exists but is truncated. Presence alone (and the stamp) called that
    /// whole, and the build then died at the first link with no clue which file was short (issue #116).
    #[test]
    fn a_truncated_carried_executable_is_damage() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        assert!(damage_in(tools, false).is_empty());

        fs::write(tools.join("bin").join("clang-cl.exe"), b"short").unwrap();
        let damage = damage_in(tools, false);
        assert_eq!(damage.len(), 1, "only LLVM is damaged");
        assert!(
            damage[0]
                .damaged
                .iter()
                .any(|p| p.ends_with("clang-cl.exe")),
            "the truncated compiler is named: {}",
            damage[0].summary()
        );
        assert!(
            damage[0].summary().contains("damaged"),
            "{}",
            damage[0].summary()
        );
    }

    /// A same-size substitution passes every size check. Only the deep check, which re-hashes against the manifest
    /// written at install time, can see it; this is what the build gate and `--verify-tools` run.
    #[test]
    fn a_same_size_substitution_is_caught_only_by_hashing() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        assert!(damage_in(tools, true).is_empty());

        fs::write(tools.join("bin").join("ninja.exe"), b"xxxxxxx").unwrap();
        assert!(
            damage_in(tools, false).is_empty(),
            "the size did not change"
        );
        let damage = damage_in(tools, true);
        assert_eq!(damage.len(), 1);
        assert!(
            damage[0].damaged.iter().any(|p| p.ends_with("ninja.exe")),
            "the substituted executable is named: {}",
            damage[0].summary()
        );
    }

    /// The Overview's shallow check must not walk clang's resource tree on every frame. A missing header is caught by
    /// the deep check the build gate and `--verify-tools` run; the folder itself is still checked cheaply.
    #[test]
    fn a_header_inside_the_resource_tree_is_checked_only_by_a_deep_pass() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        fs::remove_file(tools.join("lib/clang/23/include/stddef.h")).unwrap();
        assert!(
            damage_in(tools, false).is_empty(),
            "the shallow pass does not walk the tree"
        );
        let damage = damage_in(tools, true);
        assert_eq!(damage.len(), 1);
        assert!(
            damage[0].missing.iter().any(|p| p.ends_with("stddef.h")),
            "the missing header is named: {}",
            damage[0].summary()
        );
    }

    /// The install writes what it produced before it stamps the piece, so a later check has a hash and size to compare
    /// against rather than trusting the stamp.
    #[test]
    fn an_install_records_a_hash_and_size_for_every_required_file() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        let manifest =
            fs::read_to_string(manifest_path(tools, &PIECES[0])).expect("the LLVM manifest");
        assert!(manifest.contains("bin/lld-link.exe"), "{manifest}");
        assert!(manifest.lines().all(|line| {
            let parts = line.splitn(3, ' ').collect::<Vec<_>>();
            parts.len() == 3 && parts[0].len() == 64 && parts[1].parse::<u64>().is_ok()
        }));
    }

    #[test]
    fn a_piece_that_was_never_carried_is_left_to_the_first_run_fetch() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);
        fs::remove_file(tools.join("bin").join(format!("{STAMP_PREFIX}clang"))).unwrap();
        fs::remove_file(tools.join("bin").join("lld-link.exe")).unwrap();
        assert!(
            damage_note_for(&damage_in(tools, false)).is_none(),
            "no stamp means nothing was carried here"
        );
    }

    /// A broken carried copy shadows an installed one; a piece whose executable is gone lets the tool search fall
    /// through, so a complete installed copy makes that damage safe to build past. LLVM is the exception: its selection
    /// skips an incomplete carried folder, so an installed LLVM takes over even while `clang-cl.exe` is still present.
    #[test]
    fn damage_blocks_only_when_the_carried_copy_would_be_used() {
        let temp = tempfile::tempdir().unwrap();
        let tools = temp.path();
        plant_carried_toolchain(tools);

        fs::remove_file(tools.join("bin").join("cmake.exe")).unwrap();
        let cmake = damage_in(tools, false).pop().expect("CMake is damaged");
        assert!(cmake.executable_missing());
        assert!(
            !cmake.blocks_build_with(true),
            "an installed CMake can take over"
        );
        assert!(
            cmake.blocks_build_with(false),
            "without one there is nothing to use"
        );

        fs::remove_file(tools.join("bin").join("lld-link.exe")).unwrap();
        let clang = damage_in(tools, false)
            .into_iter()
            .find(|d| d.piece.key == "clang")
            .expect("LLVM is damaged");
        assert!(!clang.executable_missing(), "clang-cl.exe is still there");
        assert!(
            !clang.blocks_build_with(true),
            "a complete installed LLVM is selected instead of the incomplete carried folder"
        );
        assert!(
            clang.blocks_build_with(false),
            "without an installed LLVM there is no usable compiler"
        );

        fs::remove_file(tools.join("bin").join("llvm-rc.exe")).unwrap();
        let clang = damage_in(tools, false)
            .into_iter()
            .find(|d| d.piece.key == "clang")
            .expect("LLVM is damaged");
        assert!(
            !clang.blocks_build_with(true),
            "a missing resource compiler is also covered by the installed LLVM"
        );
    }
}
