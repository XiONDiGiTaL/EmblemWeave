//! Asking a Trinity runtime for the compatibility report.
//!
//! Trinity publishes `trinity.compat` version 1 through its registry. When the
//! launcher can load a native Trinity module, it asks that service and gets the
//! same JSON the `trinity-compat` tool prints, so the launcher and a plugin read
//! one report. When it cannot, [`crate::compat::analyze`] runs the tool instead.
//!
//! The module is loaded once and kept for the life of the process: the registry
//! hands out pointers into it, so unloading it would leave dangling tables. On
//! Both platforms load the installed payload from a private copy, because a
//! mapped library cannot be replaced and the updater must stay able to swap it.

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static LOADED: AtomicBool = AtomicBool::new(false);

/// Whether this launcher process already loaded a Trinity module. Updates must
/// stage for the next launcher start while this is true.
pub fn loaded() -> bool {
    LOADED.load(Ordering::Relaxed)
}

use crate::compat::{parse_report, Report};

/// The interface a plugin asks for, and the registry that publishes it.
pub const INTERFACE: &str = "trinity.compat";
pub const REGISTRY_INTERFACE: &str = "trinity.registry";
pub const VERSION: u32 = 1;

/// `TRINITY_COMPAT_API_V1_SIZE` and `sizeof(TrinityCompatRequest)`. The header's
/// `TRINITY_COMPAT_REQUEST_V1_SIZE` is 36, the fields without trailing padding;
/// the provider accepts any size at or above it, and a full struct is the
/// safest thing to send.
const COMPAT_API_V1_SIZE: u32 = 40;
const REQUEST_SIZE: u32 = 40;
/// `offsetof(TrinityRegistryApi, lookup) + sizeof(lookup)`.
const REGISTRY_LOOKUP_END: u32 = 24;

#[repr(C)]
struct RegistryApi {
    size: u32,
    version: u32,
    provide: *const c_void,
    lookup: Option<unsafe extern "C" fn(*const c_char, u32) -> *const c_void>,
    withdraw: *const c_void,
    list: *const c_void,
    generation: *const c_void,
    result_text: *const c_void,
    check_name: *const c_void,
    withdraw_provider: *const c_void,
}

#[repr(C)]
struct CompatApi {
    size: u32,
    version: u32,
    analyze: Option<unsafe extern "C" fn(*const CompatRequest, *const c_char) -> *const c_char>,
    free_report: Option<unsafe extern "C" fn(*const c_char)>,
    status_of: *const c_void,
    installable: *const c_void,
}

#[repr(C)]
struct CompatRequest {
    size: u32,
    version: u32,
    host_build: *const c_char,
    host_id: *const c_char,
    host_game: *const c_char,
    source: u32,
}

type GetInterfaceFn = unsafe extern "C" fn(*const c_char, u32) -> *const c_void;

// The C tables are mirrored by hand, so a layout drift would be a silent memory
// bug. These fail the build when the Rust side changes. The test
// `the_rust_tables_match_trinity_headers` compares the same numbers with
// Trinity's own headers, so a change there fails a test instead of a user.
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<RegistryApi>() == 72);
    assert!(offset_of!(RegistryApi, lookup) == 16);
    assert!(offset_of!(RegistryApi, withdraw_provider) == 64);
    assert!(size_of::<CompatApi>() == 40);
    assert!(offset_of!(CompatApi, analyze) == 8);
    assert!(offset_of!(CompatApi, free_report) == 16);
    assert!(offset_of!(CompatApi, status_of) == 24);
    assert!(offset_of!(CompatApi, installable) == 32);
    assert!(size_of::<CompatRequest>() == 40);
    assert!(offset_of!(CompatRequest, host_build) == 8);
    assert!(offset_of!(CompatRequest, host_id) == 16);
    assert!(offset_of!(CompatRequest, host_game) == 24);
    assert!(offset_of!(CompatRequest, source) == 32);
    assert!(COMPAT_API_V1_SIZE as usize == size_of::<CompatApi>());
    assert!(REQUEST_SIZE as usize == size_of::<CompatRequest>());
    assert!(REGISTRY_LOOKUP_END as usize == offset_of!(RegistryApi, lookup) + size_of::<usize>());
};

/// The module name for this platform: Windows loads `Trinity.dll`; Linux
/// loads the native `libTrinity.so` payload.
fn module_name() -> &'static str {
    crate::trinity_bundle::BUNDLED_NAME
}

/// Where a native Trinity module is looked for, in order: the environment (a
/// developer or packager can point at a build), the authoritative installed
/// `mods/TrinityCore` payload (copied before loading), then legacy beside-the-
/// launcher and `tools/trinity` locations.
pub fn module() -> Option<PathBuf> {
    if let Some(set) = std::env::var_os("EMBLEMWEAVE_TRINITY").map(PathBuf::from) {
        if set.is_file() {
            return Some(set);
        }
    }
    if let Some(copy) = installed_copy() {
        return Some(copy);
    }
    let name = module_name();
    if name.is_empty() {
        return None;
    }
    let mut candidates = Vec::new();
    if let Some(dir) = crate::platform::exe_dir() {
        candidates.push(dir.join(name));
        candidates.push(dir.join("tools").join("trinity").join(name));
    }
    if let Some(dir) = crate::config::Config::dir() {
        candidates.push(dir.join("tools").join("trinity").join(name));
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// The Trinity the game loads, copied out of the authoritative mods folder so
/// the launcher never holds the installed file open while it updates.
fn installed_copy() -> Option<PathBuf> {
    let name = module_name();
    if name.is_empty() {
        return None;
    }
    let installed = crate::engine::run_dir()?
        .join("mods")
        .join(crate::trinity_bundle::MOD_FOLDER)
        .join(crate::trinity_bundle::BUNDLED_REL_PATH);
    if !installed.is_file() {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("emblemweave-trinity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let copy = dir.join(name);
    // The copy may already be mapped by this process. Reuse it instead of
    // overwriting a loaded DLL; updates replace the installed file, not this copy.
    if copy.is_file() {
        return Some(copy);
    }
    std::fs::copy(&installed, &copy).ok()?;
    Some(copy)
}

/// Ask the module at `module` about `folder`. `None` means the module is not
/// there, does not publish the interface, or could not answer; the caller then
/// runs the tool.
pub fn report(module: &Path, folder: &Path, host_build: Option<&str>) -> Option<Report> {
    let handle = load(module)?;
    // A mapped module stays in this process for its lifetime. Record it so an
    // update never tries to replace the file under the loaded library.
    LOADED.store(true, Ordering::Relaxed);
    let get_interface: GetInterfaceFn =
        unsafe { std::mem::transmute(symbol(handle, "trinity_get_interface")?) };
    let registry_name = CString::new(REGISTRY_INTERFACE).ok()?;
    let registry = unsafe { get_interface(registry_name.as_ptr(), VERSION) };
    if registry.is_null() {
        return None;
    }
    let registry = registry as *const RegistryApi;
    let (size, version) = unsafe { ((*registry).size, (*registry).version) };
    if size < REGISTRY_LOOKUP_END || version < 1 {
        return None;
    }
    let lookup = unsafe { (*registry).lookup }?;

    let compat_name = CString::new(INTERFACE).ok()?;
    let compat = unsafe { lookup(compat_name.as_ptr(), VERSION) };
    if compat.is_null() {
        return None;
    }
    let compat = compat as *const CompatApi;
    if unsafe { (*compat).size } < COMPAT_API_V1_SIZE {
        return None;
    }
    let analyze = unsafe { (*compat).analyze }?;
    let free_report = unsafe { (*compat).free_report }?;

    let folder_c = CString::new(folder.as_os_str().as_encoded_bytes()).ok()?;
    let build_c = host_build
        .filter(|build| !build.is_empty())
        .and_then(|build| CString::new(build).ok());
    let host_id = CString::new("emblemweave").ok()?;
    let host_game = CString::new("fortunesweave").ok()?;
    let request = CompatRequest {
        size: REQUEST_SIZE,
        version: VERSION,
        host_build: build_c.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
        host_id: host_id.as_ptr(),
        host_game: host_game.as_ptr(),
        source: 0,
    };
    let text = unsafe { analyze(&request, folder_c.as_ptr()) };
    if text.is_null() {
        return None;
    }
    let json = unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned();
    unsafe { free_report(text) };
    let mut report = parse_report(&json).ok()?;
    report.source = crate::compat::Source::Runtime;
    Some(report)
}

#[cfg(unix)]
fn load(path: &Path) -> Option<*mut c_void> {
    let path = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if handle.is_null() {
        None
    } else {
        Some(handle)
    }
}

#[cfg(windows)]
fn load(path: &Path) -> Option<*mut c_void> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        None
    } else {
        Some(handle as *mut c_void)
    }
}

#[cfg(unix)]
fn symbol(handle: *mut c_void, name: &str) -> Option<*mut c_void> {
    let name = CString::new(name).ok()?;
    let found = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if found.is_null() {
        None
    } else {
        Some(found)
    }
}

#[cfg(windows)]
fn symbol(handle: *mut c_void, name: &str) -> Option<*mut c_void> {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    let name = CString::new(name).ok()?;
    // `windows-sys` hands back an `Option<fn>`: `None` when the module has no
    // such export.
    let found = unsafe { GetProcAddress(handle as _, name.as_ptr() as *const u8) }?;
    Some(found as *const () as *mut c_void)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("emblemweave-runtime-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("romfs").join("GameData")).unwrap();
        std::fs::write(dir.join("romfs").join("GameData").join("Item.bin"), b"abcd").unwrap();
        dir
    }

    /// The module the runtime tests use: the one the launcher is told to load,
    /// else the build in this tree.
    fn trinity_module() -> Option<PathBuf> {
        if let Some(set) = std::env::var_os("EMBLEMWEAVE_TRINITY").map(PathBuf::from) {
            if set.is_file() {
                return Some(set);
            }
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../Trinity/build-compat")
            .join(module_name());
        path.is_file().then_some(path)
    }

    /// The probe that asks Trinity's own headers for the same numbers.
    const PROBE: &str = r#"
#include <cstddef>
#include <cstdio>
#include "trinity/registry.h"
#include "trinity/compat_interface.h"
int main() {
    std::printf("registry.size=%zu\n", sizeof(TrinityRegistryApi));
    std::printf("registry.lookup=%zu\n", offsetof(TrinityRegistryApi, lookup));
    std::printf("registry.withdraw_provider=%zu\n", offsetof(TrinityRegistryApi, withdraw_provider));
    std::printf("registry.api_v1=%zu\n", (size_t)TRINITY_REGISTRY_API_V1_SIZE);
    std::printf("compat.size=%zu\n", sizeof(TrinityCompatApi));
    std::printf("compat.analyze=%zu\n", offsetof(TrinityCompatApi, analyze));
    std::printf("compat.free_report=%zu\n", offsetof(TrinityCompatApi, free_report));
    std::printf("compat.status_of=%zu\n", offsetof(TrinityCompatApi, status_of));
    std::printf("compat.installable=%zu\n", offsetof(TrinityCompatApi, installable));
    std::printf("compat.api_v1=%zu\n", (size_t)TRINITY_COMPAT_API_V1_SIZE);
    std::printf("request.size=%zu\n", sizeof(TrinityCompatRequest));
    std::printf("request.host_build=%zu\n", offsetof(TrinityCompatRequest, host_build));
    std::printf("request.host_id=%zu\n", offsetof(TrinityCompatRequest, host_id));
    std::printf("request.host_game=%zu\n", offsetof(TrinityCompatRequest, host_game));
    std::printf("request.source=%zu\n", offsetof(TrinityCompatRequest, source));
    std::printf("request.v1=%zu\n", (size_t)TRINITY_COMPAT_REQUEST_V1_SIZE);
    return 0;
}
"#;

    /// Trinity's headers, when this tree has them: an explicit
    /// `TRINITY_HEADERS`, then a Trinity checkout beside this repository (what
    /// CI does), then `TRINITY_ROOT` (the pinned checkout the manifest tests
    /// use).
    fn trinity_include() -> Option<PathBuf> {
        let has_header = |dir: &Path| {
            dir.join("trinity")
                .join("compat_interface.h")
                .is_file()
                .then(|| dir.to_path_buf())
        };
        if let Some(dir) = std::env::var_os("TRINITY_HEADERS").map(PathBuf::from) {
            if let Some(found) = has_header(&dir) {
                return Some(found);
            }
        }
        let beside = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Trinity/include");
        if let Some(found) = has_header(&beside) {
            return Some(found);
        }
        std::env::var_os("TRINITY_ROOT")
            .map(PathBuf::from)
            .and_then(|root| has_header(&root.join("include")))
    }

    /// CI sets this so a missing checkout fails the job instead of skipping.
    fn layout_required() -> bool {
        std::env::var_os("TRINITY_LAYOUT_REQUIRED").is_some()
    }

    /// The command that builds the probe with `name`, and the binary it writes.
    /// `cl` takes MSVC flags; every other compiler takes the GCC ones.
    fn build_command(
        name: &str,
        include: &Path,
        source: &Path,
        dir: &Path,
    ) -> (Vec<std::ffi::OsString>, PathBuf) {
        if name == "cl" {
            let exe = dir.join("probe.exe");
            let args = vec![
                "/nologo".into(),
                "/std:c++17".into(),
                "/EHsc".into(),
                format!("/I{}", include.display()).into(),
                source.as_os_str().to_owned(),
                format!("/Fe:{}", exe.display()).into(),
                format!("/Fo{}\\", dir.display()).into(),
            ];
            (args, exe)
        } else {
            let exe = dir.join("probe");
            let args = vec![
                "-std=c++17".into(),
                "-I".into(),
                include.as_os_str().to_owned(),
                source.as_os_str().to_owned(),
                "-o".into(),
                exe.as_os_str().to_owned(),
            ];
            (args, exe)
        }
    }

    #[test]
    fn the_rust_tables_match_trinity_headers() {
        let Some(include) = trinity_include() else {
            assert!(
                !layout_required(),
                "TRINITY_LAYOUT_REQUIRED is set but no Trinity headers were found"
            );
            println!("SKIP no Trinity headers in this tree");
            return;
        };
        let dir = std::env::temp_dir().join("emblemweave-compat-layout");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("probe.cpp");
        std::fs::write(&source, PROBE).unwrap();

        // The first compiler that builds the probe wins. `cl` is what a Windows
        // runner has once its developer environment is on PATH.
        let mut failures = Vec::new();
        let mut binary = None;
        for name in ["c++", "g++", "clang++", "cl"] {
            let (args, out) = build_command(name, &include, &source, &dir);
            match std::process::Command::new(name).args(&args).output() {
                Ok(output) if output.status.success() && out.is_file() => {
                    binary = Some(out);
                    break;
                }
                Ok(output) => failures.push(format!(
                    "{name}: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                )),
                Err(error) => failures.push(format!("{name}: {error}")),
            }
        }
        let Some(binary) = binary else {
            assert!(
                !layout_required(),
                "TRINITY_LAYOUT_REQUIRED is set but no C++ compiler built the probe:\n{}",
                failures.join("\n")
            );
            println!("SKIP no C++ compiler to read the headers with");
            return;
        };
        let run = std::process::Command::new(&binary)
            .output()
            .expect("the probe runs");
        assert!(run.status.success(), "the layout probe failed");
        let text = String::from_utf8_lossy(&run.stdout).into_owned();
        let mut header = std::collections::BTreeMap::new();
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('=') {
                header.insert(key.to_string(), value.trim().parse::<usize>().unwrap());
            }
        }

        use std::mem::{offset_of, size_of};
        let checks: [(&str, usize); 16] = [
            ("registry.size", size_of::<RegistryApi>()),
            ("registry.lookup", offset_of!(RegistryApi, lookup)),
            (
                "registry.withdraw_provider",
                offset_of!(RegistryApi, withdraw_provider),
            ),
            ("registry.api_v1", size_of::<RegistryApi>()),
            ("compat.size", size_of::<CompatApi>()),
            ("compat.analyze", offset_of!(CompatApi, analyze)),
            ("compat.free_report", offset_of!(CompatApi, free_report)),
            ("compat.status_of", offset_of!(CompatApi, status_of)),
            ("compat.installable", offset_of!(CompatApi, installable)),
            ("compat.api_v1", COMPAT_API_V1_SIZE as usize),
            ("request.size", size_of::<CompatRequest>()),
            ("request.host_build", offset_of!(CompatRequest, host_build)),
            ("request.host_id", offset_of!(CompatRequest, host_id)),
            ("request.host_game", offset_of!(CompatRequest, host_game)),
            ("request.source", offset_of!(CompatRequest, source)),
            (
                "request.v1",
                offset_of!(CompatRequest, source) + size_of::<u32>(),
            ),
        ];
        for (key, rust) in checks {
            let from_header = *header
                .get(key)
                .unwrap_or_else(|| panic!("the probe did not report {key}"));
            assert_eq!(
                from_header, rust,
                "{key}: Trinity's header says {from_header}, the Rust table says {rust}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A module that loads but does not publish the service, like the bundled
    /// 0.3.0 payload: the launcher must treat it as absent and run the tool.
    #[cfg(unix)]
    #[test]
    fn a_module_without_the_service_is_treated_as_absent() {
        let dir = std::env::temp_dir().join("emblemweave-compat-stub");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("stub.c");
        std::fs::write(
            &source,
            "#include <stddef.h>\n\
             __attribute__((visibility(\"default\")))\n\
             const void* trinity_get_interface(const char* name, unsigned version) {\n\
                 (void)name;\n\
                 (void)version;\n\
                 return NULL;\n\
             }\n",
        )
        .unwrap();
        let library = dir.join("libStubTrinity.so");
        let Ok(built) = std::process::Command::new("cc")
            .args(["-shared", "-fPIC"])
            .arg(&source)
            .arg("-o")
            .arg(&library)
            .output()
        else {
            println!("SKIP no cc to build the stub module");
            return;
        };
        assert!(
            built.status.success(),
            "the stub module does not build: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        let package = package("stub-module");
        assert!(
            report(&library, &package, None).is_none(),
            "a module without trinity.compat must be treated as absent"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&package);
    }

    #[test]
    fn the_probe_command_matches_the_compiler() {
        let (args, exe) = build_command(
            "cl",
            Path::new("inc"),
            Path::new("src.cpp"),
            Path::new("dir"),
        );
        assert!(exe.ends_with("probe.exe"), "{exe:?}");
        let text: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(text.iter().any(|arg| arg == "/std:c++17"), "{text:?}");
        assert!(text.iter().any(|arg| arg.starts_with("/I")), "{text:?}");
        assert!(text.iter().any(|arg| arg.starts_with("/Fe:")), "{text:?}");
        assert!(text.iter().any(|arg| arg.starts_with("/Fo")), "{text:?}");

        let (args, exe) = build_command(
            "c++",
            Path::new("inc"),
            Path::new("src.cpp"),
            Path::new("dir"),
        );
        assert!(exe.ends_with("probe"), "{exe:?}");
        let text: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(text.iter().any(|arg| arg == "-std=c++17"), "{text:?}");
        assert!(text.iter().any(|arg| arg == "-o"), "{text:?}");
    }

    #[test]
    fn a_missing_module_gives_no_report() {
        let missing = std::env::temp_dir().join("emblemweave-no-such-module");
        assert!(report(&missing, Path::new("/tmp"), None).is_none());
    }

    #[test]
    fn the_runtime_answers_the_same_report_as_the_tool() {
        let Some(module) = trinity_module() else {
            println!("SKIP no Trinity build in this tree");
            return;
        };
        let dir = package("same-report");
        let from_runtime = report(&module, &dir, None).expect("the runtime answers");
        assert_eq!(from_runtime.status, "direct");
        assert!(from_runtime.installable);
        assert_eq!(from_runtime.source, crate::compat::Source::Runtime);
        if crate::compat::tool().is_some() {
            // The tool directly, not through `analyze`, which would ask the
            // runtime this test is checking.
            let from_tool = crate::compat::tool_analyze(&dir, None).expect("the tool answers");
            assert_eq!(from_runtime.name, from_tool.name);
            assert_eq!(from_runtime.status, from_tool.status);
            assert_eq!(from_runtime.summary, from_tool.summary);
            assert_eq!(from_runtime.components.len(), from_tool.components.len());
        } else {
            println!("SKIP trinity-compat is not installed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_host_build_reaches_the_runtime() {
        let Some(module) = trinity_module() else {
            println!("SKIP no Trinity build in this tree");
            return;
        };
        let dir = std::env::temp_dir().join("emblemweave-runtime-build");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("exefs")).unwrap();
        let mut ips = b"PATCH".to_vec();
        ips.extend_from_slice(&[0x00, 0x00, 0x10, 0x00]); // offset 0x1000
        ips.extend_from_slice(&[0x00, 0x01]); // one byte
        ips.push(b'Z');
        ips.extend_from_slice(b"EEOF");
        std::fs::write(
            dir.join("exefs")
                .join("DB93B0125F4850601D61C3EDDE012F8EB2ECFE77.ips"),
            ips,
        )
        .unwrap();
        let report = report(
            &module,
            &dir,
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
        )
        .expect("the runtime answers");
        assert_eq!(report.status, "unsupported");
        assert!(!report.installable);
        assert!(
            report
                .components
                .iter()
                .any(|c| c.reason.contains("AAAAAAAA")),
            "{:?}",
            report
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
