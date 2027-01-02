// SPDX-License-Identifier: GPL-3.0-or-later
// Android-only runtime GPU / Vulkan capability probe for libmain.so.
//
// The probe loads Android's Vulkan loader directly, checks the loader version, enumerates every
// physical device and applies the same Vulkan 1.3 rules as runtime/src/gfx/vk_device.cpp before a
// window or surface exists. It does not touch volk's global function table. The JSON report is
// returned to Java (GpuCapabilityNative); the game host uses probe_android_gpu() directly.
#pragma once

#include <string>
#include <vector>

namespace emblemweave::android_gpu {

struct DeviceInfo {
    int index = 0;
    std::string name;
    unsigned int vendor_id = 0;
    unsigned int device_id = 0;
    unsigned int api_version = 0;
    unsigned int driver_version = 0;
    unsigned long long vram_bytes = 0;
    bool api_1_3 = false;
    bool dynamic_rendering = false;
    bool synchronization2 = false;
    bool swapchain = false;
    bool graphics_compute_queue = false;
    bool features_queried = false;
    bool ext_dynamic_rendering = false;
    bool ext_synchronization2 = false;
    bool timeline_semaphore = false;
    bool eligible = false;
    bool fallback_1_2_candidate = false;
    std::string reason;
};

struct ProbeResult {
    bool ok = false;
    bool loader_found = false;
    std::string loader_name;
    unsigned int loader_version = 0;
    bool loader_1_3 = false;
    bool instance_created = false;
    unsigned int instance_api_version = 0;
    std::string instance_error;
    std::string error;
    std::string summary;
    std::string diagnostic;
    std::vector<DeviceInfo> devices;
};

// Runs the probe. Safe to call from the Java UI thread and the SDL main thread; it keeps no
// probes-specific global state and only dlopens the platform Vulkan loader.
ProbeResult probe_android_gpu();

// Full JSON report for the Java capability screen (see GpuCapabilityNative.java).
std::string probe_android_gpu_json();

// Convenience check for SDL_main: true when a usable Vulkan 1.3 GPU was found; otherwise
// diagnostic receives the full user-facing error text.
bool android_gpu_ready(std::string* diagnostic);

}  // namespace emblemweave::android_gpu
