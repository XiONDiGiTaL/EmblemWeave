//! Asking a Trinity runtime for the compatibility report.
//!
//! Trinity publishes `trinity.compat` version 1 through its registry. When the
//! launcher can load a native Trinity module, it asks that service and gets the
//! same JSON the `trinity-compat` tool prints, so the launcher and a plugin read
//! one report. When it cannot, [`crate::compat::analyze`] runs the tool instead.
//!
//! The module is loaded once and kept for the life of the process: the registry
//! hands out pointers into it, so unloading it would leave dangling tables. On
//! Windows the installed payload is loaded from a private copy, because a mapped
//! DLL cannot be replaced and the updater must stay able to swap it.

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};

use crate::compat::{parse_report, Report};

/// The interface a plugin asks for, and the registry that publishes it.
pub const INTERFACE: &str = "trinity.compat";
pub const REGISTRY_INTERFACE: &str = "trinity.registry";
pub const VERSION: u32 = 1;

/// `TRINITY_COMPAT_API_V1_SIZE` and `sizeof(TrinityCompatRequest)`.
const COMPAT_API_V1_SIZE: u32 = 40;
const REQUEST_V1_SIZE: u32 = 40;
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

/// The module name for this platform. The installed Trinity payload is a
/// Windows DLL on every platform, so on Linux only a native build is a
/// candidate.
fn module_name() -> &'static str {
    if cfg!(windows) {
        "Trinity.dll"
    } else {
        "libTrinity.so"
    }
}

/// Where a native Trinity module is looked for, in order: the environment (a
/// developer or packager can point at a build), beside the launcher, the
/// launcher's `tools/trinity` folder, and on Windows the installed payload.
pub fn module() -> Option<PathBuf> {
    if let Some(set) = std::env::var_os("EMBLEMWEAVE_TRINITY").map(PathBuf::from) {
        if set.is_file() {
            return Some(set);
        }
    }
    let name = module_name();
    let mut candidates = Vec::new();
    if let Some(dir) = crate::platform::exe_dir() {
        candidates.push(dir.join(name));
        candidates.push(dir.join("tools").join("trinity").join(name));
    }
    if let Some(dir) = crate::config::Config::dir() {
        candidates.push(dir.join("tools").join("trinity").join(name));
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .or_else(installed_copy)
}

/// The Trinity the game loads, copied out of the mods folder so the launcher
/// never holds the installed file open. Only a Windows build can load it.
#[cfg(windows)]
fn installed_copy() -> Option<PathBuf> {
    let installed = crate::engine::run_dir()?
        .join("mods")
        .join(crate::trinity_bundle::MOD_FOLDER)
        .join("exefs")
        .join(crate::trinity_bundle::DLL_NAME);
    if !installed.is_file() {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("emblemweave-trinity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let copy = dir.join(crate::trinity_bundle::DLL_NAME);
    std::fs::copy(&installed, &copy).ok()?;
    Some(copy)
}

#[cfg(not(windows))]
fn installed_copy() -> Option<PathBuf> {
    None
}

/// Ask the module at `module` about `folder`. `None` means the module is not
/// there, does not publish the interface, or could not answer; the caller then
/// runs the tool.
pub fn report(module: &Path, folder: &Path, host_build: Option<&str>) -> Option<Report> {
    let handle = load(module)?;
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
    let host_game = CString::new("fefw").ok()?;
    let request = CompatRequest {
        size: REQUEST_V1_SIZE,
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
    parse_report(&json).ok()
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
    let found = unsafe { GetProcAddress(handle as _, name.as_ptr() as *const u8) };
    if found.is_null() {
        None
    } else {
        Some(found as *mut c_void)
    }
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

    /// The Trinity build in this tree, when it is there.
    fn trinity_build() -> Option<PathBuf> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../Trinity/build-compat")
            .join(module_name());
        path.is_file().then_some(path)
    }

    #[test]
    fn a_missing_module_gives_no_report() {
        let missing = std::env::temp_dir().join("emblemweave-no-such-module");
        assert!(report(&missing, Path::new("/tmp"), None).is_none());
    }

    #[test]
    fn the_runtime_answers_the_same_report_as_the_tool() {
        let Some(module) = trinity_build() else {
            println!("SKIP no Trinity build in this tree");
            return;
        };
        let dir = package("same-report");
        let from_runtime = report(&module, &dir, None).expect("the runtime answers");
        assert_eq!(from_runtime.status, "direct");
        assert!(from_runtime.installable);
        if crate::compat::tool().is_some() {
            let from_tool = crate::compat::analyze(&dir, None).expect("the tool answers");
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
        let Some(module) = trinity_build() else {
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
