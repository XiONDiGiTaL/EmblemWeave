//! The Vulkan devices the engine can choose between.
//!
//! The engine logs its physical devices in Vulkan's enumeration order and accepts
//! either a category (`discrete`, `integrated`) or part of a device name in
//! `[gfx] gpu` (see `runtime/docs/CONFIG.md`). The launcher writes the full name,
//! which avoids depending on the loader's order and makes a hybrid laptop's two
//! adapters distinguishable in the dropdown.
//!
//! The Performance Lab needs more than the picker: driver and API versions,
//! supported extensions, and the driver's heap budget when
//! `VK_EXT_memory_budget` is present. Those are read in the same enumeration so
//! the Lab never mixes a different loader instance's answer with the picker's.

/// One Vulkan physical device that the engine can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub name: String,
    /// `Discrete`, `Integrated`, `Virtual`, etc.
    pub kind: &'static str,
    pub vram_mb: u64,
    /// The driver advertises `VK_KHR_video_decode_av1`. This is the hardware
    /// AV1 decoder D3D11VA uses too; it is a capability report, not a promise
    /// that every driver build will decode every movie.
    pub av1_decode: bool,
}

/// One Vulkan memory heap and, when the driver exposes
/// `VK_EXT_memory_budget`, its current budget and process usage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heap {
    pub size_mb: u64,
    pub device_local: bool,
    /// The OS/driver budget for this process on this heap. `None` means the
    /// extension is absent or the driver returned no figure; it is not zero.
    pub budget_mb: Option<u64>,
    /// This process's usage as reported by the extension.
    pub usage_mb: Option<u64>,
}

/// Everything the Lab reports about one physical device. `Device` stays the
/// small picker type so existing pages and capture fixtures do not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub device: Device,
    pub vendor: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub api_version: String,
    pub driver: String,
    pub extensions: Vec<String>,
    pub heaps: Vec<Heap>,
}

impl Profile {
    /// The largest device-local heap, or the largest heap when the driver
    /// marks none as device-local.
    pub fn largest_device_local_heap(&self) -> Option<&Heap> {
        self.heaps
            .iter()
            .filter(|h| h.device_local)
            .max_by_key(|h| h.size_mb)
            .or_else(|| self.heaps.iter().max_by_key(|h| h.size_mb))
    }

    pub fn has_extension(&self, name: &str) -> bool {
        self.extensions.iter().any(|e| e.eq_ignore_ascii_case(name))
    }
}

/// Enumerate the Vulkan devices now. The loader is loaded dynamically so a
/// machine without Vulkan can still open the launcher and read the error page.
pub fn devices() -> Vec<Device> {
    profiles().into_iter().map(|p| p.device).collect()
}

/// Enumerate devices with the Lab's additional detail. This is a synchronous
/// scan and should be called from a cached/background path, not every frame.
pub fn profiles() -> Vec<Profile> {
    platform::profiles()
}

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Cached GPU device list with background scanning, similar to the Mods page pattern.
/// The first scan runs synchronously (like the Mods page), subsequent rescans
/// run on a background thread after GPU_SCAN_TTL to avoid blocking the UI thread
/// (loading NVIDIA's ICD on the UI thread crashed AMD's OpenGL driver on hybrid laptops).
struct GpuCache {
    /// An owned snapshot, not a plain `Vec`: a caller keeps its list alive
    /// when a background rescan replaces the cache entry.
    devices: Option<Arc<[Device]>>,
    scan_started: bool,
    last_scan: Option<Instant>,
}

static GPU_CACHE: Mutex<GpuCache> = Mutex::new(GpuCache {
    devices: None,
    scan_started: false,
    last_scan: None,
});

/// Cached GPU profiles (detailed info for the Lab) with background scanning.
struct GpuProfileCache {
    profiles: Option<Arc<[Profile]>>,
    scan_started: bool,
    last_scan: Option<Instant>,
}

static GPU_PROFILE_CACHE: Mutex<GpuProfileCache> = Mutex::new(GpuProfileCache {
    profiles: None,
    scan_started: false,
    last_scan: None,
});

const GPU_SCAN_TTL: Duration = Duration::from_secs(30);
const GPU_EMPTY_SCAN_RETRY: Duration = Duration::from_secs(3);

#[allow(dead_code)]
const VK_SUCCESS: i32 = 0;
#[allow(dead_code)]
const VK_INCOMPLETE: i32 = 5;
#[allow(dead_code)]
const MAX_ENUMERATED_ITEMS: u32 = 4096;
#[allow(dead_code)]
const ENUMERATION_RETRIES: usize = 3;

/// Run a Vulkan count/fill enumeration with bounded retries for `VK_INCOMPLETE`
/// and reject unreasonable driver counts. The caller must use a `T` for which
/// an all-zero bit pattern is valid.
#[allow(dead_code)]
unsafe fn enumerate_retry<T: Copy>(mut query: impl FnMut(&mut u32, *mut T) -> i32) -> Vec<T> {
    for _ in 0..ENUMERATION_RETRIES {
        let mut count = 0u32;
        let status = query(&mut count, std::ptr::null_mut());
        if status == VK_INCOMPLETE {
            continue;
        }
        if status != VK_SUCCESS || count == 0 || count > MAX_ENUMERATED_ITEMS {
            return Vec::new();
        }
        let mut values: Vec<T> = (0..count).map(|_| unsafe { std::mem::zeroed() }).collect();
        let status = query(&mut count, values.as_mut_ptr());
        if status == VK_SUCCESS {
            if count as usize > values.len() {
                return Vec::new();
            }
            values.truncate(count as usize);
            return values;
        }
        if status != VK_INCOMPLETE {
            return Vec::new();
        }
    }
    Vec::new()
}

fn scan_due(last_scan: Option<Instant>, empty: bool, now: Instant) -> bool {
    let ttl = if empty {
        GPU_EMPTY_SCAN_RETRY
    } else {
        GPU_SCAN_TTL
    };
    last_scan.is_some_and(|last| now.saturating_duration_since(last) >= ttl)
}

/// The list for this launcher run, or `None` while the scan has not completed yet.
/// First call does a synchronous scan (like the Mods page). Subsequent calls return
/// cached result immediately; background rescan triggered after GPU_SCAN_TTL.
///
/// The returned `Arc` keeps the list alive when a rescan replaces the cache
/// entry, so a snapshot held across frames stays valid.
pub fn cached() -> Option<Arc<[Device]>> {
    let mut cache = GPU_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    // Check TTL and trigger background rescan BEFORE cloning the snapshot
    let should_rescan = cache
        .devices
        .as_ref()
        .is_some_and(|devices| scan_due(cache.last_scan, devices.is_empty(), Instant::now()))
        && !cache.scan_started;
    if should_rescan {
        start_background_scan(&mut cache);
    }
    if let Some(devices) = cache.devices.as_ref() {
        return Some(Arc::clone(devices));
    }
    // First call: do synchronous scan (like Mods page), then return result
    let devices: Arc<[Device]> = devices().into();
    cache.devices = Some(Arc::clone(&devices));
    cache.last_scan = Some(Instant::now());
    Some(devices)
}

/// The detailed list for the Lab, or `None` while the first scan is still
/// running. The first call starts the scan on a worker thread and returns
/// immediately; it never loads the Vulkan loader or an ICD on the calling
/// thread. On the UI thread that load has crashed AMD's OpenGL driver at the
/// next `wglMakeCurrent` on a hybrid laptop when NVIDIA's ICD was present.
/// Later calls return an owned snapshot of the cached result; a refresh runs on
/// a worker after `GPU_SCAN_TTL`. The snapshot keeps its profiles alive even if
/// a rescan replaces the cache.
pub fn cached_profiles() -> Option<Arc<[Profile]>> {
    let mut cache = GPU_PROFILE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    // Check TTL and trigger background rescan BEFORE cloning the snapshot.
    let should_rescan = cache
        .profiles
        .as_ref()
        .is_some_and(|profiles| scan_due(cache.last_scan, profiles.is_empty(), Instant::now()))
        && !cache.scan_started;
    if should_rescan {
        start_background_profile_scan(&mut cache);
    }
    if let Some(profiles) = cache.profiles.as_ref() {
        return Some(Arc::clone(profiles));
    }
    if !cache.scan_started {
        start_background_profile_scan(&mut cache);
    }
    None
}

fn start_background_scan(cache: &mut GpuCache) {
    cache.scan_started = true;
    std::thread::spawn(|| {
        let devices: Arc<[Device]> = devices().into();
        let mut guard = GPU_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.devices = Some(devices);
        guard.scan_started = false;
        guard.last_scan = Some(Instant::now());
    });
}

fn start_background_profile_scan(cache: &mut GpuProfileCache) {
    cache.scan_started = true;
    std::thread::spawn(|| {
        let profiles: Arc<[Profile]> = profiles().into();
        let mut guard = GPU_PROFILE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.profiles = Some(profiles);
        guard.scan_started = false;
        guard.last_scan = Some(Instant::now());
    });
}

/// For `--gpu-list`: render this list instead of scanning, so the Graphics page can be checked with a hybrid machine's two
/// adapters on a PC that has one, or with no Vulkan device at all. Must run before the first `cached()`; `false` means the
/// scan already owns the answer.
pub fn set_for_capture(devices: Vec<Device>) -> bool {
    let mut cache = GPU_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.devices = Some(devices.into());
    cache.last_scan = Some(Instant::now());
    true
}

mod platform {
    use super::{enumerate_retry, Device, Heap, Profile, VK_SUCCESS};
    use std::ffi::c_void;
    use std::ptr;
    #[cfg(windows)]
    use windows_sys::Win32::Foundation::FreeLibrary;
    #[cfg(windows)]
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    type VkInstance = *mut c_void;
    type VkPhysicalDevice = *mut c_void;

    const VK_STRUCTURE_TYPE_APPLICATION_INFO: u32 = 0;
    const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: u32 = 1;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2: u32 = 1000059006;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2: u32 = 1000059006;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES: u32 = 1000196000;
    const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT: u32 = 1000237000;
    const VK_API_VERSION_1_0: u32 = 1 << 22;
    const VK_API_VERSION_1_3: u32 = (1 << 22) | (3 << 12);
    const VK_MEMORY_HEAP_DEVICE_LOCAL_BIT: u32 = 1;
    const VK_MAX_MEMORY_HEAPS: usize = 16;

    #[repr(C)]
    struct VkApplicationInfo {
        s_type: u32,
        p_next: *const c_void,
        p_application_name: *const u8,
        application_version: u32,
        p_engine_name: *const u8,
        engine_version: u32,
        api_version: u32,
    }

    #[repr(C)]
    struct VkInstanceCreateInfo {
        s_type: u32,
        p_next: *const c_void,
        flags: u32,
        p_application_info: *const VkApplicationInfo,
        enabled_layer_count: u32,
        pp_enabled_layer_names: *const *const u8,
        enabled_extension_count: u32,
        pp_enabled_extension_names: *const *const u8,
    }

    /// Only the fields before `limits` are read. `rest` keeps the C buffer at
    /// least as large as the driver's full `VkPhysicalDeviceProperties`.
    #[repr(C)]
    struct VkPhysicalDeviceProperties {
        api_version: u32,
        driver_version: u32,
        vendor_id: u32,
        device_id: u32,
        device_type: u32,
        device_name: [u8; 256],
        pipeline_cache_uuid: [u8; 16],
        rest: [u8; 1024],
    }

    #[derive(Clone, Copy)]
    #[repr(C)]
    struct VkExtensionProperties {
        extension_name: [u8; 256],
        spec_version: u32,
    }

    #[repr(C)]
    struct VkMemoryType {
        property_flags: u32,
        heap_index: u32,
    }

    #[repr(C)]
    struct VkMemoryHeap {
        size: u64,
        flags: u32,
    }

    #[repr(C)]
    struct VkPhysicalDeviceMemoryProperties {
        memory_type_count: u32,
        memory_types: [VkMemoryType; 32],
        memory_heap_count: u32,
        memory_heaps: [VkMemoryHeap; VK_MAX_MEMORY_HEAPS],
    }

    #[repr(C)]
    struct VkPhysicalDeviceMemoryBudgetProperties {
        s_type: u32,
        p_next: *mut c_void,
        heap_budget: [u64; VK_MAX_MEMORY_HEAPS],
        heap_usage: [u64; VK_MAX_MEMORY_HEAPS],
    }

    #[repr(C)]
    struct VkPhysicalDeviceMemoryProperties2 {
        s_type: u32,
        p_next: *mut c_void,
        memory_properties: VkPhysicalDeviceMemoryProperties,
    }

    #[repr(C)]
    struct VkPhysicalDeviceDriverProperties {
        s_type: u32,
        p_next: *mut c_void,
        driver_id: u32,
        driver_name: [u8; 256],
        driver_info: [u8; 256],
        conformance_version: [u8; 4],
    }

    #[repr(C)]
    struct VkPhysicalDeviceProperties2 {
        s_type: u32,
        p_next: *mut c_void,
        properties: VkPhysicalDeviceProperties,
    }

    type CreateInstance = unsafe extern "system" fn(
        *const VkInstanceCreateInfo,
        *const c_void,
        *mut VkInstance,
    ) -> i32;
    type DestroyInstance = unsafe extern "system" fn(VkInstance, *const c_void);
    type EnumeratePhysicalDevices =
        unsafe extern "system" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> i32;
    type GetPhysicalDeviceProperties =
        unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceProperties);
    type GetPhysicalDeviceMemoryProperties =
        unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceMemoryProperties);
    type GetPhysicalDeviceMemoryProperties2 =
        unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceMemoryProperties2);
    type GetPhysicalDeviceProperties2 =
        unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceProperties2);
    type EnumerateDeviceExtensionProperties = unsafe extern "system" fn(
        VkPhysicalDevice,
        *const u8,
        *mut u32,
        *mut VkExtensionProperties,
    ) -> i32;

    fn c_name(bytes: &[u8]) -> String {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).trim().to_string()
    }

    unsafe fn extensions(
        device: VkPhysicalDevice,
        enumerate: Option<EnumerateDeviceExtensionProperties>,
    ) -> Vec<String> {
        let Some(enumerate) = enumerate else {
            return Vec::new();
        };
        let props = enumerate_retry(|count, values| unsafe {
            enumerate(device, ptr::null(), count, values)
        });
        if props.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<String> = props
            .iter()
            .map(|p| c_name(&p.extension_name))
            .filter(|n| !n.is_empty())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn kind(device_type: u32) -> &'static str {
        match device_type {
            1 => "Integrated",
            2 => "Discrete",
            3 => "Virtual",
            4 => "CPU",
            _ => "Other",
        }
    }

    fn vendor_name(id: u32) -> String {
        match id {
            0x1002 => "AMD",
            0x1010 => "Imagination",
            0x10DE => "NVIDIA",
            0x13B5 => "ARM",
            0x5143 => "Qualcomm",
            0x8086 => "Intel",
            _ => "Vendor",
        }
        .to_string()
    }

    fn api_version(v: u32) -> String {
        format!("Vulkan {}.{}.{}", v >> 22, (v >> 12) & 0x3ff, v & 0xfff)
    }

    /// Vulkan's driver-version packing differs by vendor; the raw number is
    /// kept when the packing is not known so the Lab never invents a version.
    fn driver_version(vendor_id: u32, v: u32) -> String {
        match vendor_id {
            0x10DE => format!(
                "{}.{}.{}.{}",
                (v >> 22) & 0x3ff,
                (v >> 14) & 0xff,
                (v >> 6) & 0xff,
                v & 0x3f
            ),
            0x8086 => format!("{}.{}.{}", (v >> 14) & 0x3ffff, (v >> 6) & 0xff, v & 0x3f),
            0x1002 => {
                // AMD drivers use the Windows display-driver version in the
                // advertised field, packed as 15/12/12 bits.
                format!("{}.{}.{}", v >> 17, (v >> 5) & 0xfff, (v & 0x1f) << 1)
            }
            _ => format!("0x{v:08X}"),
        }
    }

    fn mib(bytes: u64) -> u64 {
        bytes / (1024 * 1024)
    }

    pub fn profiles() -> Vec<Profile> {
        #[cfg(windows)]
        unsafe {
            let dll: Vec<u16> = "vulkan-1.dll\0".encode_utf16().collect();
            let lib = LoadLibraryW(dll.as_ptr());
            if lib.is_null() {
                return Vec::new();
            }
            let out = read_profiles(|name| {
                let ptr = GetProcAddress(lib, name.as_ptr());
                (!ptr.is_null()).then_some(ptr as *const c_void)
            });
            FreeLibrary(lib);
            out
        }
        #[cfg(target_os = "linux")]
        unsafe {
            let open =
                |name: &[u8]| libc::dlopen(name.as_ptr().cast(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            let mut lib = open(b"libvulkan.so.1\0");
            if lib.is_null() {
                lib = open(b"libvulkan.so\0");
            }
            if lib.is_null() {
                return Vec::new();
            }
            let out = read_profiles(|name| {
                let ptr = libc::dlsym(lib, name.as_ptr().cast());
                (!ptr.is_null()).then_some(ptr as *const c_void)
            });
            libc::dlclose(lib);
            out
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            Vec::new()
        }
    }

    unsafe fn read_profiles(sym: impl Fn(&[u8]) -> Option<*const c_void>) -> Vec<Profile> {
        let Some(create) = sym(b"vkCreateInstance\0") else {
            return Vec::new();
        };
        let Some(destroy) = sym(b"vkDestroyInstance\0") else {
            return Vec::new();
        };
        let Some(enumerate) = sym(b"vkEnumeratePhysicalDevices\0") else {
            return Vec::new();
        };
        let Some(properties) = sym(b"vkGetPhysicalDeviceProperties\0") else {
            return Vec::new();
        };
        let Some(memory) = sym(b"vkGetPhysicalDeviceMemoryProperties\0") else {
            return Vec::new();
        };
        let extension_fn = sym(b"vkEnumerateDeviceExtensionProperties\0")
            .map(|f| std::mem::transmute::<*const c_void, EnumerateDeviceExtensionProperties>(f));
        let query_memory = sym(b"vkGetPhysicalDeviceMemoryProperties2\0")
            .or_else(|| sym(b"vkGetPhysicalDeviceMemoryProperties2KHR\0"))
            .map(|f| std::mem::transmute::<*const c_void, GetPhysicalDeviceMemoryProperties2>(f));
        let query_properties = sym(b"vkGetPhysicalDeviceProperties2\0")
            .or_else(|| sym(b"vkGetPhysicalDeviceProperties2KHR\0"))
            .map(|f| std::mem::transmute::<*const c_void, GetPhysicalDeviceProperties2>(f));
        let create: CreateInstance = std::mem::transmute(create);
        let destroy: DestroyInstance = std::mem::transmute(destroy);
        let enumerate: EnumeratePhysicalDevices = std::mem::transmute(enumerate);
        let properties: GetPhysicalDeviceProperties = std::mem::transmute(properties);
        let memory: GetPhysicalDeviceMemoryProperties = std::mem::transmute(memory);

        let app = VkApplicationInfo {
            s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
            p_next: ptr::null(),
            p_application_name: b"EmblemWeave\0".as_ptr(),
            application_version: 0,
            p_engine_name: b"EmblemWeave\0".as_ptr(),
            engine_version: 0,
            api_version: VK_API_VERSION_1_3,
        };
        let info = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &app,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: 0,
            pp_enabled_extension_names: ptr::null(),
        };
        let mut instance: VkInstance = ptr::null_mut();
        if create(&info, ptr::null(), &mut instance) != VK_SUCCESS || instance.is_null() {
            return Vec::new();
        }

        let mut out = Vec::new();
        let physical =
            enumerate_retry(|count, devices| unsafe { enumerate(instance, count, devices) });
        for dev in physical {
            let mut props: VkPhysicalDeviceProperties = std::mem::zeroed();
            properties(dev, &mut props);
            if props.api_version < VK_API_VERSION_1_3 || props.device_type == 4 {
                continue;
            }
            let name = c_name(&props.device_name);
            if name.is_empty() {
                continue;
            }
            let mut mem: VkPhysicalDeviceMemoryProperties = std::mem::zeroed();
            memory(dev, &mut mem);
            let ext = extensions(dev, extension_fn);
            let budget_capable = ext
                .iter()
                .any(|e| e.eq_ignore_ascii_case("VK_EXT_memory_budget"));
            let mut budget: VkPhysicalDeviceMemoryBudgetProperties = std::mem::zeroed();
            let mut budget_ok = false;
            if budget_capable {
                if let Some(query) = query_memory {
                    budget.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT;
                    let mut mp: VkPhysicalDeviceMemoryProperties2 = std::mem::zeroed();
                    mp.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2;
                    mp.p_next = &mut budget as *mut _ as *mut c_void;
                    query(dev, &mut mp);
                    budget_ok = true;
                }
            }
            let heap_count = mem.memory_heap_count.min(VK_MAX_MEMORY_HEAPS as u32) as usize;
            let mut heaps = Vec::with_capacity(heap_count);
            for (i, heap) in mem.memory_heaps[..heap_count].iter().enumerate() {
                heaps.push(Heap {
                    size_mb: mib(heap.size),
                    device_local: heap.flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT != 0,
                    budget_mb: budget_ok.then(|| mib(budget.heap_budget[i])),
                    usage_mb: budget_ok.then(|| mib(budget.heap_usage[i])),
                });
            }
            let vram = heaps
                .iter()
                .filter(|h| h.device_local)
                .map(|h| h.size_mb)
                .max()
                .unwrap_or(0);
            let av1_decode = ext
                .iter()
                .any(|e| e.eq_ignore_ascii_case("VK_KHR_video_decode_av1"));
            let vendor_id = props.vendor_id;
            let mut driver_name = String::new();
            let mut driver_info = String::new();
            if let Some(query) = query_properties {
                let mut dp: VkPhysicalDeviceDriverProperties = std::mem::zeroed();
                dp.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES;
                let mut p2: VkPhysicalDeviceProperties2 = std::mem::zeroed();
                p2.s_type = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2;
                p2.p_next = &mut dp as *mut _ as *mut c_void;
                query(dev, &mut p2);
                driver_name = c_name(&dp.driver_name);
                driver_info = c_name(&dp.driver_info);
            }
            let driver = if cfg!(target_os = "linux") && !driver_info.is_empty() {
                if driver_name.is_empty() {
                    driver_info.clone()
                } else {
                    format!("{driver_name} · {driver_info}")
                }
            } else if cfg!(target_os = "linux") && !driver_name.is_empty() {
                driver_name.clone()
            } else {
                driver_version(vendor_id, props.driver_version)
            };
            out.push(Profile {
                device: Device {
                    name,
                    kind: kind(props.device_type),
                    vram_mb: vram,
                    av1_decode,
                },
                vendor: vendor_name(vendor_id),
                vendor_id,
                device_id: props.device_id,
                api_version: api_version(props.api_version),
                driver,
                extensions: ext,
                heaps,
            });
        }
        destroy(instance, ptr::null());
        out
    }
}

#[cfg(test)]
mod enumeration_tests {
    use super::{
        enumerate_retry, ENUMERATION_RETRIES, MAX_ENUMERATED_ITEMS, VK_INCOMPLETE, VK_SUCCESS,
    };

    #[test]
    fn retries_when_the_list_changes_between_count_and_fill() {
        let mut calls = 0usize;
        let values = unsafe {
            enumerate_retry::<u32>(|count, output| {
                calls += 1;
                match calls {
                    1 => {
                        *count = 1;
                        VK_SUCCESS
                    }
                    2 => {
                        *count = 2;
                        VK_INCOMPLETE
                    }
                    3 => {
                        *count = 2;
                        VK_SUCCESS
                    }
                    4 => {
                        *count = 2;
                        unsafe {
                            output.write(11);
                            output.add(1).write(22);
                        }
                        VK_SUCCESS
                    }
                    _ => unreachable!(),
                }
            })
        };
        assert_eq!(values, [11, 22]);
        assert_eq!(calls, 4);
    }

    #[test]
    fn retries_when_the_initial_count_query_is_incomplete() {
        let mut calls = 0usize;
        let values = unsafe {
            enumerate_retry::<u32>(|count, output| {
                calls += 1;
                match calls {
                    1 => {
                        *count = 2;
                        VK_INCOMPLETE
                    }
                    2 => {
                        *count = 1;
                        VK_SUCCESS
                    }
                    3 => {
                        *count = 1;
                        unsafe { output.write(42) };
                        VK_SUCCESS
                    }
                    _ => unreachable!(),
                }
            })
        };
        assert_eq!(values, [42]);
        assert_eq!(calls, 3);
    }

    #[test]
    fn stops_after_a_bounded_number_of_incomplete_results() {
        let mut calls = 0usize;
        let values = unsafe {
            enumerate_retry::<u32>(|count, _| {
                calls += 1;
                if calls % 2 == 1 {
                    *count = 1;
                    VK_SUCCESS
                } else {
                    VK_INCOMPLETE
                }
            })
        };
        assert!(values.is_empty());
        assert_eq!(calls, ENUMERATION_RETRIES * 2);
    }

    #[test]
    fn refuses_unreasonable_driver_reported_counts() {
        let mut calls = 0usize;
        let values = unsafe {
            enumerate_retry::<u32>(|count, _| {
                calls += 1;
                *count = MAX_ENUMERATED_ITEMS + 1;
                VK_SUCCESS
            })
        };
        assert!(values.is_empty());
        assert_eq!(calls, 1);
    }

    #[test]
    fn rejects_an_error_status_from_the_count_query() {
        let mut calls = 0usize;
        let values = unsafe {
            enumerate_retry::<u32>(|count, _| {
                calls += 1;
                *count = 1;
                -3
            })
        };
        assert!(values.is_empty());
        assert_eq!(calls, 1);
    }

    #[test]
    fn rejects_a_zero_count() {
        let mut calls = 0usize;
        let values = unsafe {
            enumerate_retry::<u32>(|count, _| {
                calls += 1;
                *count = 0;
                VK_SUCCESS
            })
        };
        assert!(values.is_empty());
        assert_eq!(calls, 1);
    }

    #[test]
    fn truncates_a_shrunk_written_count() {
        let values = unsafe {
            enumerate_retry::<u32>(|count, output| {
                if output.is_null() {
                    *count = 2;
                } else {
                    unsafe {
                        output.write(11);
                        output.add(1).write(22);
                    }
                    *count = 1;
                }
                VK_SUCCESS
            })
        };
        assert_eq!(values, [11]);
    }

    #[test]
    fn rejects_a_written_count_larger_than_the_allocation() {
        let values = unsafe {
            enumerate_retry::<u32>(|count, output| {
                if output.is_null() {
                    *count = 1;
                } else {
                    unsafe { output.write(11) };
                    *count = 2;
                }
                VK_SUCCESS
            })
        };
        assert!(values.is_empty());
    }

    #[test]
    fn rejects_an_error_status_from_the_fill_query() {
        let values = unsafe {
            enumerate_retry::<u32>(|count, output| {
                if output.is_null() {
                    *count = 1;
                    VK_SUCCESS
                } else {
                    -3
                }
            })
        };
        assert!(values.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lists the Vulkan devices on this machine. Ignored by default so the unit
    /// suite does not depend on a GPU; run with `--ignored --nocapture` on a
    /// hybrid machine to see the same list the Graphics page shows.
    #[test]
    #[ignore]
    fn lists_vulkan_devices() {
        let devices = devices();
        for d in &devices {
            println!("{} ({}, {} MiB)", d.name, d.kind, d.vram_mb);
        }
        assert!(!devices.is_empty(), "no Vulkan 1.3 device found");
    }

    #[test]
    #[ignore]
    fn lists_vulkan_profile_detail() {
        for p in profiles() {
            println!(
                "{} / {} / {} / driver {}",
                p.device.name, p.vendor, p.api_version, p.driver
            );
            println!("  {} extensions", p.extensions.len());
            for h in &p.heaps {
                println!(
                    "  {} MiB{} budget {:?} use {:?}",
                    h.size_mb,
                    if h.device_local { " device-local" } else { "" },
                    h.budget_mb,
                    h.usage_mb
                );
            }
        }
    }
}

#[cfg(test)]
mod scan_retry_tests {
    use super::scan_due;
    use std::time::{Duration, Instant};

    #[test]
    fn empty_gpu_scans_retry_before_the_normal_cache_expires() {
        let scanned = Instant::now();
        assert!(!scan_due(
            Some(scanned),
            true,
            scanned + Duration::from_secs(2)
        ));
        assert!(scan_due(
            Some(scanned),
            true,
            scanned + Duration::from_secs(3)
        ));
    }

    #[test]
    fn successful_gpu_scans_keep_the_normal_cache_lifetime() {
        let scanned = Instant::now();
        assert!(!scan_due(
            Some(scanned),
            false,
            scanned + Duration::from_secs(29)
        ));
        assert!(scan_due(
            Some(scanned),
            false,
            scanned + Duration::from_secs(30)
        ));
    }

    #[test]
    fn a_scan_without_a_timestamp_is_not_due() {
        assert!(!scan_due(None, true, Instant::now()));
    }
}

#[cfg(test)]
mod profile_cache_tests {
    use super::{cached_profiles, Device, Profile, GPU_PROFILE_CACHE};
    use std::sync::Arc;
    use std::time::Instant;

    fn profile(name: &str) -> Profile {
        Profile {
            device: Device {
                name: name.into(),
                kind: "Discrete",
                vram_mb: 8192,
                av1_decode: true,
            },
            vendor: "Test".into(),
            vendor_id: 0x1234,
            device_id: 0x5678,
            api_version: "Vulkan 1.3.0".into(),
            driver: "test-driver".into(),
            extensions: Vec::new(),
            heaps: Vec::new(),
        }
    }

    fn store(profiles: Vec<Profile>) {
        let mut cache = GPU_PROFILE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.profiles = Some(Arc::from(profiles));
        cache.scan_started = false;
        cache.last_scan = Some(Instant::now());
    }

    #[test]
    fn a_cached_profile_snapshot_survives_a_rescan() {
        store(vec![profile("Old Adapter")]);
        let snapshot = cached_profiles().expect("profiles were just cached");

        // A background scan replaces the cache entry. The caller's snapshot
        // must keep the old profiles alive instead of borrowing the cache.
        store(vec![profile("New Adapter")]);

        assert_eq!(snapshot[0].device.name, "Old Adapter");
        assert_eq!(
            cached_profiles().expect("the replacement was cached")[0]
                .device
                .name,
            "New Adapter"
        );
    }
}

/// The device cache's snapshot contract: a list handed to a caller stays valid
/// when the cache entry is replaced, and a caller that asks after the
/// replacement sees the new list. The tests replace the cache entry directly,
/// so they depend on neither a Vulkan scan nor the 30-second rescan timer.
#[cfg(test)]
mod device_cache_tests {
    use super::{cached, set_for_capture, Device, GPU_CACHE};
    use std::sync::{Arc, Barrier, Mutex, MutexGuard};
    use std::time::Instant;

    /// There is one static cache, so these tests take turns.
    static SERIAL: Mutex<()> = Mutex::new(());

    /// Puts the cache entry and the test turn back when the test ends, so a
    /// snapshot taken by another test is never left pointing at test data.
    struct CacheGuard {
        devices: Option<Arc<[Device]>>,
        scan_started: bool,
        last_scan: Option<Instant>,
        _serial: MutexGuard<'static, ()>,
    }

    impl Drop for CacheGuard {
        fn drop(&mut self) {
            let mut cache = GPU_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            cache.devices = self.devices.take();
            cache.scan_started = self.scan_started;
            cache.last_scan = self.last_scan;
        }
    }

    fn guarded() -> CacheGuard {
        let serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut cache = GPU_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        CacheGuard {
            devices: cache.devices.take(),
            scan_started: cache.scan_started,
            last_scan: cache.last_scan,
            _serial: serial,
        }
    }

    fn device(name: &str) -> Device {
        Device {
            name: name.into(),
            kind: "Discrete",
            vram_mb: 8192,
            av1_decode: true,
        }
    }

    /// Replace the cache entry the way a rescan or `set_for_capture` does.
    fn store(names: &[&str]) {
        let mut cache = GPU_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.devices = Some(names.iter().map(|n| device(n)).collect::<Vec<_>>().into());
        cache.scan_started = false;
        cache.last_scan = Some(Instant::now());
    }

    fn names(snapshot: &[Device]) -> Vec<String> {
        snapshot.iter().map(|d| d.name.clone()).collect()
    }

    #[test]
    fn a_cached_device_snapshot_survives_a_rescan() {
        let _guard = guarded();
        store(&["Old Adapter"]);
        let snapshot = cached().expect("devices were just cached");

        store(&["New Adapter"]);

        assert_eq!(names(snapshot.as_ref()), ["Old Adapter"]);
        assert_eq!(
            names(cached().expect("the replacement was cached").as_ref()),
            ["New Adapter"]
        );
    }

    #[test]
    fn a_cached_device_snapshot_survives_set_for_capture() {
        let _guard = guarded();
        store(&["Installed Adapter"]);
        let snapshot = cached().expect("devices were just cached");

        assert!(set_for_capture(vec![device("Capture Adapter")]));

        assert_eq!(names(snapshot.as_ref()), ["Installed Adapter"]);
        assert_eq!(
            names(cached().expect("the capture list was cached").as_ref()),
            ["Capture Adapter"]
        );
    }

    #[test]
    fn new_callers_see_the_replaced_device_list() {
        let _guard = guarded();
        store(&["First Adapter"]);
        let first = cached().expect("devices were just cached");

        store(&["Second Adapter", "Third Adapter"]);
        let second = cached().expect("the replacement was cached");

        assert_eq!(names(first.as_ref()), ["First Adapter"]);
        assert_eq!(names(second.as_ref()), ["Second Adapter", "Third Adapter"]);
        assert!(
            !Arc::ptr_eq(&first, &second),
            "the caller kept the stale list"
        );
    }

    #[test]
    fn concurrent_snapshots_keep_their_own_list() {
        let _guard = guarded();
        store(&["First"]);

        // Two barriers order the test without sleeps: the threads take their
        // snapshot, the test replaces the cache entry, then the threads check
        // both the list they hold and the list a new caller gets.
        let threads = 8;
        let snapshotted = Arc::new(Barrier::new(threads + 1));
        let replaced = Arc::new(Barrier::new(threads + 1));
        let mut handles = Vec::new();
        for _ in 0..threads {
            let snapshotted = Arc::clone(&snapshotted);
            let replaced = Arc::clone(&replaced);
            handles.push(std::thread::spawn(move || {
                let held = cached().expect("devices were cached");
                snapshotted.wait();
                replaced.wait();
                assert_eq!(names(held.as_ref()), ["First"]);
                assert_eq!(
                    names(cached().expect("the replacement was cached").as_ref()),
                    ["Second"]
                );
            }));
        }
        snapshotted.wait();
        store(&["Second"]);
        replaced.wait();
        for handle in handles {
            handle.join().expect("a snapshot thread panicked");
        }
    }
}
