// SPDX-License-Identifier: GPL-3.0-or-later
// Android GPU / Vulkan capability probe (see gpu_android.h).
#include "gpu_android.h"

#include <android/log.h>
#include <dlfcn.h>
#include <jni.h>
#include <vulkan/vulkan.h>

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <string>
#include <vector>

namespace emblemweave::android_gpu {
namespace {

constexpr const char* kLogTag = "EmblemWeaveGame";

struct Loader {
    void* handle = nullptr;
    std::string name;
    PFN_vkGetInstanceProcAddr gipa = nullptr;
};

// Keep the loader mapped for the process lifetime: the probe is called repeatedly (import screen,
// then the game host) and unloading a vendor Vulkan driver between calls is unnecessary risk.
Loader& android_vulkan_loader() {
    static Loader loader;
    static std::once_flag once;
    std::call_once(once, [] {
        const char* names[] = {"libvulkan.so", "libvulkan.so.1"};
        for (const char* name : names) {
            void* handle = dlopen(name, RTLD_NOW | RTLD_LOCAL);
            if (!handle) continue;
            auto gipa = reinterpret_cast<PFN_vkGetInstanceProcAddr>(dlsym(handle, "vkGetInstanceProcAddr"));
            if (!gipa) {
                dlclose(handle);
                continue;
            }
            loader.handle = handle;
            loader.name = name;
            loader.gipa = gipa;
            return;
        }
    });
    return loader;
}

std::string version_string(unsigned int version) {
    char buf[32];
    std::snprintf(buf, sizeof buf, "%u.%u.%u", VK_API_VERSION_MAJOR(version), VK_API_VERSION_MINOR(version), VK_API_VERSION_PATCH(version));
    return buf;
}

std::string hex_string(unsigned int value, int digits) {
    char buf[16];
    std::snprintf(buf, sizeof buf, "0x%0*x", digits, value);
    return buf;
}

std::string json_escape(const std::string& in) {
    std::string out;
    out.reserve(in.size() + 16);
    for (unsigned char c : in) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\b': out += "\\b"; break;
            case '\f': out += "\\f"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof buf, "\\u%04x", c);
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(c));
                }
        }
    }
    return out;
}

std::string join_reasons(const std::vector<std::string>& reasons) {
    std::string out;
    for (const std::string& r : reasons) {
        if (!out.empty()) out += "; ";
        out += r;
    }
    return out;
}

bool has_extension(const std::vector<VkExtensionProperties>& exts, const char* name) {
    for (const auto& e : exts)
        if (std::strcmp(e.extensionName, name) == 0) return true;
    return false;
}

std::vector<VkExtensionProperties> device_extensions(PFN_vkEnumerateDeviceExtensionProperties enumerate_ext, VkPhysicalDevice device) {
    std::vector<VkExtensionProperties> out;
    if (!enumerate_ext) return out;
    uint32_t count = 0;
    VkResult r = enumerate_ext(device, nullptr, &count, nullptr);
    if (r != VK_SUCCESS || count == 0) return out;
    out.resize(count);
    r = enumerate_ext(device, nullptr, &count, out.data());
    if (r != VK_SUCCESS && r != VK_INCOMPLETE) return {};
    out.resize(count);
    return out;
}

struct DeviceFunctions {
    PFN_vkGetPhysicalDeviceProperties props = nullptr;
    PFN_vkGetPhysicalDeviceMemoryProperties mem = nullptr;
    PFN_vkGetPhysicalDeviceQueueFamilyProperties queues = nullptr;
    PFN_vkGetPhysicalDeviceFeatures2 features2 = nullptr;
};

void fill_device(const DeviceFunctions& fn, unsigned int instance_api, PFN_vkEnumerateDeviceExtensionProperties enum_ext,
                 VkPhysicalDevice device, int index, DeviceInfo* info) {
    info->index = index;
    VkPhysicalDeviceProperties props{};
    if (!fn.props) {
        info->reason = "vkGetPhysicalDeviceProperties is not available";
        return;
    }
    fn.props(device, &props);
    info->name = props.deviceName;
    info->vendor_id = props.vendorID;
    info->device_id = props.deviceID;
    info->api_version = props.apiVersion;
    info->driver_version = props.driverVersion;
    info->api_1_3 = props.apiVersion >= VK_API_VERSION_1_3;

    VkPhysicalDeviceMemoryProperties mem{};
    if (fn.mem) fn.mem(device, &mem);
    for (uint32_t h = 0; h < mem.memoryHeapCount && h < VK_MAX_MEMORY_HEAPS; ++h)
        if (mem.memoryHeaps[h].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) info->vram_bytes = std::max<unsigned long long>(info->vram_bytes, mem.memoryHeaps[h].size);

    const auto exts = device_extensions(enum_ext, device);
    info->swapchain = has_extension(exts, VK_KHR_SWAPCHAIN_EXTENSION_NAME);
    info->ext_dynamic_rendering = has_extension(exts, VK_KHR_DYNAMIC_RENDERING_EXTENSION_NAME);
    info->ext_synchronization2 = has_extension(exts, VK_KHR_SYNCHRONIZATION_2_EXTENSION_NAME);
    const bool ext_timeline = has_extension(exts, VK_KHR_TIMELINE_SEMAPHORE_EXTENSION_NAME);

    uint32_t qcount = 0;
    if (fn.queues) fn.queues(device, &qcount, nullptr);
    std::vector<VkQueueFamilyProperties> qf(qcount);
    if (qcount && fn.queues) fn.queues(device, &qcount, qf.data());
    for (const auto& q : qf) {
        if ((q.queueFlags & VK_QUEUE_GRAPHICS_BIT) && (q.queueFlags & VK_QUEUE_COMPUTE_BIT)) {
            info->graphics_compute_queue = true;
            break;
        }
    }

    // Feature queries: Vulkan13Features is only valid on a 1.3 physical device. On 1.2 devices the
    // same features are queried through the KHR extension structs when those extensions exist.
    if (instance_api >= VK_API_VERSION_1_1 && fn.features2) {
        info->features_queried = true;
        if (props.apiVersion >= VK_API_VERSION_1_3) {
            VkPhysicalDeviceVulkan12Features f12{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES};
            VkPhysicalDeviceVulkan13Features f13{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
            VkPhysicalDeviceFeatures2 f2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
            f2.pNext = &f13;
            f13.pNext = &f12;
            fn.features2(device, &f2);
            info->dynamic_rendering = f13.dynamicRendering == VK_TRUE;
            info->synchronization2 = f13.synchronization2 == VK_TRUE;
            info->timeline_semaphore = f12.timelineSemaphore == VK_TRUE;
        } else {
            VkPhysicalDeviceDynamicRenderingFeaturesKHR dr{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DYNAMIC_RENDERING_FEATURES_KHR};
            VkPhysicalDeviceSynchronization2FeaturesKHR s2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SYNCHRONIZATION_2_FEATURES_KHR};
            VkPhysicalDeviceVulkan12Features f12{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES};
            VkPhysicalDeviceFeatures2 f2{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2};
            void* chain = nullptr;
            if (props.apiVersion >= VK_API_VERSION_1_2) {
                f12.pNext = chain;
                chain = &f12;
            }
            if (info->ext_synchronization2) {
                s2.pNext = chain;
                chain = &s2;
            }
            if (info->ext_dynamic_rendering) {
                dr.pNext = chain;
                chain = &dr;
            }
            f2.pNext = chain;
            if (chain) fn.features2(device, &f2);
            info->dynamic_rendering = info->ext_dynamic_rendering && dr.dynamicRendering == VK_TRUE;
            info->synchronization2 = info->ext_synchronization2 && s2.synchronization2 == VK_TRUE;
            info->timeline_semaphore = props.apiVersion >= VK_API_VERSION_1_2 ? f12.timelineSemaphore == VK_TRUE
                                                                              : ext_timeline;
        }
    }

    std::vector<std::string> reasons;
    if (!info->api_1_3) reasons.push_back("Vulkan 1.3 is not supported (device reports " + version_string(props.apiVersion) + ")");
    if (!info->features_queried) {
        reasons.push_back("Vulkan 1.3 feature query unavailable (probe instance below 1.1 or missing vkGetPhysicalDeviceFeatures2)");
    } else {
        if (!info->dynamic_rendering) reasons.push_back("dynamic rendering is missing");
        if (!info->synchronization2) reasons.push_back("synchronization2 is missing");
    }
    if (!info->swapchain) reasons.push_back("VK_KHR_swapchain is missing");
    if (!info->graphics_compute_queue) reasons.push_back("no graphics+compute queue family");
    info->eligible = reasons.empty();
    info->reason = join_reasons(reasons);

    // The current host does not use this path. It records whether a future Vulkan 1.2 path
    // (KHR dynamic rendering + KHR synchronization2 on a 1.2 core device) could even apply.
    info->fallback_1_2_candidate = VK_API_VERSION_MAJOR(props.apiVersion) == 1 && VK_API_VERSION_MINOR(props.apiVersion) == 2 &&
                                   info->ext_dynamic_rendering && info->ext_synchronization2 && info->dynamic_rendering &&
                                   info->synchronization2 && info->timeline_semaphore && info->swapchain && info->graphics_compute_queue;
}

std::string device_line(const DeviceInfo& d) {
    std::string line = "GPU " + std::to_string(d.index) + ": " + d.name + " - Vulkan " + version_string(d.api_version) + " - ";
    if (d.eligible) return line + "usable for Vulkan 1.3";
    line += "not usable: " + d.reason;
    if (d.fallback_1_2_candidate) line += " [Vulkan 1.2 KHR dynamic rendering + synchronization2 candidate]";
    return line;
}

std::string build_diagnostic(const ProbeResult& p) {
    std::string out;
    if (p.ok) {
        out += "Vulkan 1.3 GPU available.\n";
    } else {
        out += "Vulkan 1.3 is not available on this device, so the game cannot start.\n";
        out += "Reason: " + p.error + "\n";
    }
    if (p.loader_found) {
        out += "Loader: " + p.loader_name + ", Vulkan " + version_string(p.loader_version);
        if (!p.loader_1_3) out += " (needs Vulkan 1.3)";
        out += "\n";
    } else {
        out += "Loader: not found (tried libvulkan.so and libvulkan.so.1)\n";
    }
    if (!p.instance_error.empty()) out += "Vulkan instance: " + p.instance_error + "\n";
    if (p.devices.empty()) {
        out += "GPU: none reported\n";
    } else {
        for (const DeviceInfo& d : p.devices) out += device_line(d) + "\n";
    }
    if (!p.ok) {
        bool candidate = false, any_features = false;
        for (const DeviceInfo& d : p.devices) {
            candidate = candidate || d.fallback_1_2_candidate;
            any_features = any_features || d.features_queried;
        }
        if (candidate) {
            out += "Vulkan 1.2 fallback: a GPU above is a candidate for a future Vulkan 1.2 KHR dynamic rendering + "
                   "synchronization2 compatibility path. This build does not include that path and still requires Vulkan 1.3.\n";
        } else if (any_features) {
            out += "Vulkan 1.2 fallback: no GPU offers the Vulkan 1.2 KHR dynamic rendering + synchronization2 extension pair "
                   "with timeline semaphores and a graphics+compute queue. A Vulkan 1.2 compatibility path would not cover this device.\n";
        } else if (!p.devices.empty()) {
            out += "Vulkan 1.2 fallback: GPU features could not be queried with this probe instance, so a 1.2 candidate could not be evaluated.\n";
        }
    }
    while (!out.empty() && out.back() == '\n') out.pop_back();
    return out;
}

}  // namespace

ProbeResult probe_android_gpu() {
    ProbeResult result;
    const Loader& loader = android_vulkan_loader();
    if (!loader.handle || !loader.gipa) {
        result.error = "the Vulkan loader was not found (tried libvulkan.so and libvulkan.so.1)";
        result.diagnostic = build_diagnostic(result);
        __android_log_print(ANDROID_LOG_ERROR, kLogTag, "GPU capability: %s", result.error.c_str());
        return result;
    }
    result.loader_found = true;
    result.loader_name = loader.name;

    auto enum_version = reinterpret_cast<PFN_vkEnumerateInstanceVersion>(loader.gipa(nullptr, "vkEnumerateInstanceVersion"));
    if (enum_version) {
        uint32_t v = VK_API_VERSION_1_0;
        if (enum_version(&v) == VK_SUCCESS) result.loader_version = v;
        else result.loader_version = VK_API_VERSION_1_0;
    } else {
        // vkEnumerateInstanceVersion was added in Vulkan 1.1; its absence means loader 1.0.
        result.loader_version = VK_API_VERSION_1_0;
    }
    result.loader_1_3 = result.loader_version >= VK_API_VERSION_1_3;

    auto create_instance = reinterpret_cast<PFN_vkCreateInstance>(loader.gipa(nullptr, "vkCreateInstance"));
    if (!create_instance) {
        result.error = "the Vulkan loader has no vkCreateInstance entry point";
        result.diagnostic = build_diagnostic(result);
        __android_log_print(ANDROID_LOG_ERROR, kLogTag, "GPU capability: %s", result.error.c_str());
        return result;
    }

    const uint32_t wanted = result.loader_1_3 ? VK_API_VERSION_1_3 : std::min<unsigned int>(result.loader_version, VK_API_VERSION_1_2);
    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.pApplicationName = "EmblemWeave capability";
    app.applicationVersion = 1;
    app.pEngineName = "nxrt";
    app.engineVersion = 1;
    app.apiVersion = wanted;

    auto try_instance = [&](uint32_t api, VkInstance* out) {
        app.apiVersion = api;
        VkInstanceCreateInfo ci{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
        ci.pApplicationInfo = &app;
        return create_instance(&ci, nullptr, out);
    };

    VkInstance instance = VK_NULL_HANDLE;
    VkResult ir = try_instance(wanted, &instance);
    const VkResult first_ir = ir;
    if (ir != VK_SUCCESS && wanted > VK_API_VERSION_1_0) {
        // Still enumerate devices for a useful diagnostic if the loader refuses a 1.3 instance.
        const uint32_t fallbacks[] = {VK_API_VERSION_1_2, VK_API_VERSION_1_1, VK_API_VERSION_1_0};
        for (uint32_t api : fallbacks) {
            if (api >= wanted) continue;
            ir = try_instance(api, &instance);
            if (ir == VK_SUCCESS) {
                result.instance_error = "vkCreateInstance for Vulkan " + version_string(wanted) + " failed (VkResult " +
                                        std::to_string(first_ir) + "); enumerated devices with Vulkan " + version_string(api) +
                                        " instead";
                result.instance_api_version = api;
                break;
            }
        }
    } else if (ir == VK_SUCCESS) {
        result.instance_api_version = wanted;
    }
    if (ir != VK_SUCCESS || instance == VK_NULL_HANDLE) {
        result.error = "the Vulkan loader could not create a Vulkan instance (VkResult " + std::to_string(first_ir) + ")";
        result.diagnostic = build_diagnostic(result);
        __android_log_print(ANDROID_LOG_ERROR, kLogTag, "GPU capability: %s", result.error.c_str());
        return result;
    }
    result.instance_created = true;

    auto enum_devices = reinterpret_cast<PFN_vkEnumeratePhysicalDevices>(loader.gipa(instance, "vkEnumeratePhysicalDevices"));
    auto enum_ext = reinterpret_cast<PFN_vkEnumerateDeviceExtensionProperties>(loader.gipa(instance, "vkEnumerateDeviceExtensionProperties"));
    DeviceFunctions fn;
    fn.props = reinterpret_cast<PFN_vkGetPhysicalDeviceProperties>(loader.gipa(instance, "vkGetPhysicalDeviceProperties"));
    fn.mem = reinterpret_cast<PFN_vkGetPhysicalDeviceMemoryProperties>(loader.gipa(instance, "vkGetPhysicalDeviceMemoryProperties"));
    fn.queues = reinterpret_cast<PFN_vkGetPhysicalDeviceQueueFamilyProperties>(loader.gipa(instance, "vkGetPhysicalDeviceQueueFamilyProperties"));
    fn.features2 = reinterpret_cast<PFN_vkGetPhysicalDeviceFeatures2>(loader.gipa(instance, "vkGetPhysicalDeviceFeatures2"));
    uint32_t count = 0;
    VkResult er = enum_devices ? enum_devices(instance, &count, nullptr) : VK_ERROR_INITIALIZATION_FAILED;
    if (er == VK_SUCCESS && count > 0) {
        std::vector<VkPhysicalDevice> devices(count);
        er = enum_devices(instance, &count, devices.data());
        if (er == VK_SUCCESS || er == VK_INCOMPLETE) {
            if (er == VK_INCOMPLETE) er = VK_SUCCESS;   // keep the devices that were returned
            devices.resize(count);
            result.devices.reserve(count);
            for (uint32_t i = 0; i < count; ++i) {
                DeviceInfo info;
                fill_device(fn, result.instance_api_version, enum_ext, devices[i], static_cast<int>(i), &info);
                result.devices.push_back(std::move(info));
            }
        }
    }
    if (instance) {
        auto destroy_instance = reinterpret_cast<PFN_vkDestroyInstance>(loader.gipa(instance, "vkDestroyInstance"));
        if (destroy_instance) destroy_instance(instance, nullptr);
    }

    bool any_eligible = false;
    std::string first_device_reason;
    for (const DeviceInfo& d : result.devices) {
        if (d.eligible) {
            any_eligible = true;
            if (result.summary.empty()) result.summary = d.name + ", Vulkan " + version_string(d.api_version);
        } else if (first_device_reason.empty()) {
            first_device_reason = d.reason;
        }
    }

    if (!result.loader_1_3) {
        result.ok = false;
        result.error = "the Vulkan loader offers Vulkan " + version_string(result.loader_version) + ", but this build requires Vulkan 1.3";
    } else if (!result.instance_error.empty() || result.instance_api_version < VK_API_VERSION_1_3) {
        result.ok = false;
        result.error = result.instance_error.empty() ? "the Vulkan loader did not create a Vulkan 1.3 instance" : result.instance_error;
    } else if (er != VK_SUCCESS) {
        result.ok = false;
        result.error = "the Vulkan device list could not be read (VkResult " + std::to_string(er) + ")";
    } else if (result.devices.empty()) {
        result.ok = false;
        result.error = "no Vulkan GPU was reported by the loader";
    } else if (!any_eligible) {
        result.ok = false;
        result.error = "no usable Vulkan 1.3 GPU was found; first GPU: " + first_device_reason;
    } else {
        result.ok = true;
        if (result.summary.empty()) result.summary = "Vulkan 1.3 GPU";
        else result.summary += " (Vulkan 1.3 ready)";
    }

    result.diagnostic = build_diagnostic(result);
    if (result.ok) {
        __android_log_print(ANDROID_LOG_INFO, kLogTag, "GPU capability: %s", result.summary.c_str());
    } else {
        __android_log_print(ANDROID_LOG_ERROR, kLogTag, "GPU capability: %s", result.error.c_str());
    }
    for (const DeviceInfo& d : result.devices) {
        __android_log_print(d.eligible ? ANDROID_LOG_INFO : ANDROID_LOG_WARN, kLogTag, "GPU capability: %s", device_line(d).c_str());
    }
    return result;
}

std::string probe_android_gpu_json() {
    const ProbeResult p = probe_android_gpu();
    std::string j = "{";
    j += "\"ok\":" + std::string(p.ok ? "true" : "false");
    j += ",\"loaderFound\":" + std::string(p.loader_found ? "true" : "false");
    j += ",\"loaderName\":\"" + json_escape(p.loader_name) + "\"";
    j += ",\"loaderVersion\":\"" + version_string(p.loader_version) + "\"";
    j += ",\"loaderVersionCode\":" + std::to_string(p.loader_version);
    j += ",\"loaderSupports13\":" + std::string(p.loader_1_3 ? "true" : "false");
    j += ",\"instanceCreated\":" + std::string(p.instance_created ? "true" : "false");
    j += ",\"error\":\"" + json_escape(p.error) + "\"";
    j += ",\"summary\":\"" + json_escape(p.summary) + "\"";
    j += ",\"diagnostic\":\"" + json_escape(p.diagnostic) + "\"";
    j += ",\"devices\":[";
    for (size_t i = 0; i < p.devices.size(); ++i) {
        const DeviceInfo& d = p.devices[i];
        if (i) j += ",";
        j += "{";
        j += "\"index\":" + std::to_string(d.index);
        j += ",\"name\":\"" + json_escape(d.name) + "\"";
        j += ",\"vendorId\":\"" + hex_string(d.vendor_id, 4) + "\"";
        j += ",\"deviceId\":\"" + hex_string(d.device_id, 4) + "\"";
        j += ",\"apiVersion\":\"" + version_string(d.api_version) + "\"";
        j += ",\"apiVersionCode\":" + std::to_string(d.api_version);
        j += ",\"driverVersion\":\"" + hex_string(d.driver_version, 8) + "\"";
        j += ",\"vramBytes\":" + std::to_string(d.vram_bytes);
        j += ",\"api13\":" + std::string(d.api_1_3 ? "true" : "false");
        j += ",\"dynamicRendering\":" + std::string(d.dynamic_rendering ? "true" : "false");
        j += ",\"synchronization2\":" + std::string(d.synchronization2 ? "true" : "false");
        j += ",\"swapchain\":" + std::string(d.swapchain ? "true" : "false");
        j += ",\"graphicsComputeQueue\":" + std::string(d.graphics_compute_queue ? "true" : "false");
        j += ",\"featuresQueried\":" + std::string(d.features_queried ? "true" : "false");
        j += ",\"extDynamicRendering\":" + std::string(d.ext_dynamic_rendering ? "true" : "false");
        j += ",\"extSynchronization2\":" + std::string(d.ext_synchronization2 ? "true" : "false");
        j += ",\"timelineSemaphore\":" + std::string(d.timeline_semaphore ? "true" : "false");
        j += ",\"eligible\":" + std::string(d.eligible ? "true" : "false");
        j += ",\"fallback12Candidate\":" + std::string(d.fallback_1_2_candidate ? "true" : "false");
        j += ",\"reason\":\"" + json_escape(d.reason) + "\"";
        j += "}";
    }
    j += "]";
    j += ",\"probeVersion\":1";
    j += "}";
    return j;
}

bool android_gpu_ready(std::string* diagnostic) {
    const ProbeResult p = probe_android_gpu();
    if (p.ok) return true;
    if (diagnostic) *diagnostic = p.diagnostic;
    return false;
}

}  // namespace emblemweave::android_gpu

extern "C" JNIEXPORT jstring JNICALL Java_com_emblemweave_game_GpuCapabilityNative_nativeProbe(JNIEnv* env, jclass) {
    const std::string json = emblemweave::android_gpu::probe_android_gpu_json();
    return env->NewStringUTF(json.c_str());
}
