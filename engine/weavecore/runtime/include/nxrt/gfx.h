// SPDX-License-Identifier: GPL-3.0-or-later
// Vulkan 1.3 device layer of the graphics shell (S4b). Game independent: the NVN back end (later work) builds on it.
//   Device    instance (+ validation in debug), GPU choice (discrete first, override), logical device, one graphics+present
//             queue, VMA allocator, image-format checks before every image is created, buffers, one-shot submits.
//   Renderer  swapchain (or an offscreen image ring in headless mode), present-mode choice, frames in flight, GPU timestamps,
//             resize / minimise handling, screenshots, an overlay hook. Frame limiting is separate (frame_limiter.h): call
//             FrameLimiter::begin_frame() first, then platform::pump_events(), then Renderer::begin_frame().
// Configuration (config.h; env wins): [gfx] gpu (NXRT_GFX_GPU), validation (NXRT_GFX_VALIDATION), headless (NXRT_GFX_HEADLESS),
// present_mode (NXRT_GFX_PRESENT_MODE), present_guard (NXRT_GFX_PRESENT_GUARD), frames_in_flight (NXRT_GFX_FRAMES_IN_FLIGHT);
// see docs/S4b.md.
#pragma once
#include <volk.h>

#include <cstdint>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

#include "nxrt/aether_bar.h"
#include "nxrt/extras.h"

// VMA handles (the allocator header is only included by the .cpp files).
struct VmaAllocator_T;
struct VmaAllocation_T;
typedef struct VmaAllocator_T* VmaAllocator;
typedef struct VmaAllocation_T* VmaAllocation;

namespace nxrt::extras { class LowLatency; }

namespace nxrt::gfx {

// ---- GPU choice -------------------------------------------------------------------------------------------------------
// The rule alone (testable without a GPU). type = VkPhysicalDeviceType (0 other, 1 integrated, 2 discrete, 3 virtual, 4 cpu).
struct GpuCandidate {
    std::string name;
    int type = 0;
    uint64_t vram_bytes = 0;     // device-local memory, breaks ties between devices of the same type
};
// want: "" = default (discrete GPU with the most video memory, else integrated, virtual, other, cpu), "discrete",
// "integrated", an index (1-2 digits), or a case-insensitive part of the device name; an exact full name wins over a
// substring match. An override that matches nothing falls back to the default and sets *matched = false. Returns an index
// into gpus (0 for an empty list).
size_t pick_gpu(const std::vector<GpuCandidate>& gpus, const char* want, bool* matched = nullptr);

struct GpuInfo {
    uint32_t index = 0;
    std::string name;
    uint32_t vendor_id = 0, device_id = 0;
    int type = 0;
    uint32_t api_version = 0, driver_version = 0;
    uint64_t vram_bytes = 0;
    bool can_present = false;    // has a queue family that can draw and present to the window surface (true when headless)
};

// ---- device -----------------------------------------------------------------------------------------------------------
struct DeviceDesc {
    std::string app_name = "nxrt";
    // Unset values are read from the configuration (see the top of this file).
    int validation = -1;                  // 1 on, 0 off, -1: [gfx] validation, default on in debug builds only
    std::string gpu;                      // override (see pick_gpu); empty: [gfx] gpu
    int headless = -1;                    // 1 no window/surface, 0 use the platform window, -1: [gfx] headless (env NXRT_GFX_HEADLESS)
};

struct ValidationStats {
    uint64_t errors = 0, warnings = 0, infos = 0, verbose = 0;
    std::string first_error;              // text of the first error since the last reset
};

// Upload: written by the CPU, read by the GPU in place (where the allocator likes: device-local when the usage is more than a copy source).
// Staging: the same, always in system memory (short-lived copies of data on its way into an image or a device-local buffer).
enum class MemoryUse { GpuOnly, Upload, UploadStatic, Readback, Staging };   // host-visible memory is mapped persistently; Upload is for dynamic host writes, UploadStatic is written once/frequently

struct ImageDesc {
    VkImageType type = VK_IMAGE_TYPE_2D;
    VkFormat format = VK_FORMAT_R8G8B8A8_UNORM;
    uint32_t width = 1, height = 1, depth = 1;
    uint32_t mip_levels = 1, array_layers = 1;
    VkSampleCountFlagBits samples = VK_SAMPLE_COUNT_1_BIT;
    VkImageUsageFlags usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    VkImageCreateFlags flags = 0;
    VkImageTiling tiling = VK_IMAGE_TILING_OPTIMAL;
    bool create_view = true;              // a view of the whole image (2D / 2D array / 3D / cube by flags and layer count)
    const char* name = nullptr;           // debug name
    // [gfx] residency's demoted textures: placed in a pool of small blocks of their own, so they do not fill the room their whole images
    // left in the shared blocks (which then empty and go back to the OS)
    bool small_pool = false;
};

struct Image {
    VkImage image = VK_NULL_HANDLE;
    VkImageView view = VK_NULL_HANDLE;
    VmaAllocation allocation = nullptr;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkExtent3D extent = {};
    uint32_t mip_levels = 1, array_layers = 1;
    explicit operator bool() const { return image != VK_NULL_HANDLE; }
};

struct Buffer {
    VkBuffer buffer = VK_NULL_HANDLE;
    VmaAllocation allocation = nullptr;
    VkDeviceSize size = 0;
    void* mapped = nullptr;               // set for Upload and Readback buffers
    // AETHER BAR Intelligence placement and coherence facts for this allocation.
    aether::MemoryStrategy aether_strategy = aether::MemoryStrategy::Fallback;
    bool host_coherent = false;
    bool needs_flush = false;
    explicit operator bool() const { return buffer != VK_NULL_HANDLE; }
};

struct FormatCheckStats {
    uint64_t checks = 0;                  // vkGetPhysicalDeviceImageFormatProperties2 calls made
    uint64_t cache_hits = 0;
    uint64_t rejected = 0;                // image creations refused before vkCreateImage
};

struct DeviceFeatures {
    bool subgroup_size_control = false, compute_full_subgroups = false;
    bool bc = false, astc_ldr = false, etc2 = false;          // textureCompression*: enabled on the device
    bool sampler_anisotropy = false, independent_blend = false, depth_clamp = false, fill_mode_non_solid = false;
    bool timeline_semaphore = false, dynamic_rendering = false, synchronization2 = false;
    // Enabled for the NVN back end (everything the GPU offers is enabled; these flags say what is there).
    bool geometry_shader = false, shader_float64 = false, shader_int64 = false, dual_src_blend = false, logic_op = false;
    bool multi_viewport = false, depth_bounds = false, depth_bias_clamp = false, wide_lines = false, large_points = false;
    bool image_cube_array = false, shader_draw_parameters = false, sampler_mirror_clamp_to_edge = false;
    bool descriptor_indexing = false, host_query_reset = false;
    bool fragment_shader_interlock = false, depth_clip_control = false, depth_clip_enable = false, custom_border_color = false;
    bool extended_dynamic_state3 = false, vertex_input_dynamic_state = false;
    bool graphics_pipeline_library = false;   // VK_EXT_graphics_pipeline_library (pipelines linked from separately compiled parts, S24)
    bool external_memory_host = false, push_descriptor = false;
    // Whether a host pointer from this process actually imports, not only whether the extension is there: AMD's RADV
    // refuses a memfd or MAP_SHARED mapping (VK_ERROR_INVALID_EXTERNAL_HANDLE). Set by Device::probe_host_import.
    bool host_import_ok = false;
    bool full_screen_exclusive = false;       // VK_EXT_full_screen_exclusive (Windows): swapchains say exclusive mode is not allowed
    bool dynamic_rendering_unused_attachments = false;
    bool transform_feedback = false, transform_feedback_queries = false;   // VK_EXT_transform_feedback (the feedback queries: transformFeedbackQueries)
    bool index_type_uint8 = false;        // VK_EXT/KHR_index_type_uint8 (8-bit index buffers, indexTypeUint8)
    bool buffer_float32_atomic_add = false;   // VK_EXT_shader_atomic_float: shaderBufferFloat32AtomicAdd (OpAtomicFAddEXT on storage buffers)
    bool debug_labels = false;            // VK_EXT_debug_utils is enabled on the instance (command buffer labels)
    bool occlusion_query = false, occlusion_query_precise = false, pipeline_statistics_query = false;
    bool sparse_binding = false, sparse_residency_image2d = false, sparse_residency_image3d = false, sparse_residency_aliased = false;
    // VK_EXT_pipeline_robustness for uniform buffers only: 0 none, 1 robustBufferAccess, 2 robustBufferAccess2 (reads past the bound
    // range give zero, as the console's constant buffers do)
    int ubo_robustness = 0;
    // Display extras (S14): HDR swapchains and low-latency markers. Enabled whenever the GPU / driver offers them; used only when the settings ask.
    bool swapchain_colorspace = false;    // VK_EXT_swapchain_colorspace (instance): HDR10 and scRGB colour spaces in the surface format list
    bool hdr_metadata = false;            // VK_EXT_hdr_metadata
    bool present_id = false;              // VK_KHR_present_id (feature presentId)
    bool low_latency2 = false;            // VK_NV_low_latency2 (NVIDIA Reflex)
    bool anti_lag = false;                // VK_AMD_anti_lag (AMD Anti-Lag 2)
};

// GPU workarounds, decided once at device creation (vk_device.cpp; the "gfx: GPU quirks" log line names those in effect).
// Each key takes auto (the default: on for Intel GPUs, vendor 0x8086), 1 (on for any GPU) or 0 (off).
struct GpuQuirks {
    bool intel = false, intel_integrated = false;   // vendor 0x8086; integrated (UHD, Iris Xe, Core Ultra graphics) or discrete (Arc)
    // [gfx] budget_detail: texture_detail = auto also picks half when the OS video memory budget is under 10 GiB (Intel's Windows driver
    // gives a process about 80% of the heap: 9.4 GiB of 11.8 on an Arc B580, where texture_detail = auto went by the heap and chose full).
    bool budget_detail = false;
    // [gfx] pressure_detail: transcoded textures made while this process uses over 90% of that budget leave out their largest level (as
    // texture_detail = half does), so scene loads stop pushing video memory past the budget, where Windows moves it to system memory
    // and the frame rate halves (#49).
    bool pressure_detail = false;
    // [gfx] igpu_compat (auto: on for every Intel GPU): [nvn] lean_draws and [gfx] residency default to off. On an Arc B390
    // (#18) and an Arc 140V (#5) the device was lost on the title screen from 0.2.0 on: with the other paths added after 0.1.7 off,
    // either of these two on alone was enough (#18), so turning off only one never helped (#5). The discrete Arc A770 and B580 lost
    // the device in the first scene the same way and ran with it on (#45). A key set in the ini or the environment still wins.
    bool igpu_compat = false;
    // [gfx] borderless_only (auto: on for the AMD Radeon 8050S / 8060S, vendor 0x1002 device 0x1586, on Windows, not under Wine): windowed
    // mode becomes borderless. On a Radeon 8060S the first frames of a windowed run never finished on the GPU (an amdkmdag.sys timeout),
    // and so did a switch from borderless to windowed, with every GPU path switch tried (#81); borderless and fullscreen ran.
    bool borderless_only = false;
};
const GpuQuirks& gpu_quirks();
uint64_t video_budget_bytes();      // the OS's video memory budget for this process on the largest device-local heap (0: no device yet)
bool video_memory_pressure();       // [gfx] pressure_detail is on and the usage is over 90% of that budget (sampled at most every 250 ms)
// One throttled VMA heap-budget sample (at most every 250 ms while presenting). All fields describe the same
// sample, so a percent and the byte figures it is shown beside always agree.
struct VideoMemorySnapshot {
    uint64_t usage_bytes = 0;   // VMA heap usage
    uint64_t budget_bytes = 0;  // OS budget for the heap
    int percent = -1;           // usage_bytes / budget_bytes * 100 (-1: not known)
    int live_percent = -1;      // usage less the room free inside VMA's blocks, in percent (-1: not known)
};
VideoMemorySnapshot video_memory_snapshot();   // the presenting thread's single VRAM sample per 250 ms
int video_usage_percent();          // this process' use of that budget in percent, on every GPU (sampled at most every 250 ms; -1: not known)
uint64_t video_usage_bytes();       // this process' use of that budget in bytes, on every GPU (sampled at most every 250 ms; 0: not known)
int video_live_percent();           // the same less the room free inside VMA's blocks (reused by the next allocations): [gfx] residency
// On a unified-memory GPU (an integrated GPU, or no dedicated video memory heap), host physical RAM usage in percent
// (sampled at most every 250 ms); -1 on discrete GPUs or if unknown.
int video_sysram_usage_percent();

struct DeviceLimitsExt {
    uint64_t min_imported_host_alignment = 0;   // VK_EXT_external_memory_host (0: not available)
    uint64_t max_buffer_size = 0;
    uint32_t subgroup_size = 0, subgroup_ops = 0;
    uint32_t min_subgroup_size = 0, max_subgroup_size = 0;
    uint32_t max_compute_workgroup_subgroups = 0;
    VkShaderStageFlags required_subgroup_size_stages = 0;
    uint32_t max_memory_allocation_count = 0;
};

class Device {
public:
    // Creates instance, device and allocator. Returns null and fills *error on failure. Needs platform::init() and a window
    // (platform::create_window) unless headless.
    static std::unique_ptr<Device> create(const DeviceDesc& desc, std::string* error = nullptr);
    ~Device();
    Device(const Device&) = delete;
    Device& operator=(const Device&) = delete;

    VkInstance instance() const { return instance_; }
    VkPhysicalDevice physical() const { return physical_; }
    VkDevice device() const { return device_; }
    VkQueue queue() const { return queue_; }
    uint32_t queue_family() const { return queue_family_; }
    std::mutex& queue_mutex() { return queue_mutex_; }              // hold while calling vkQueueSubmit / vkQueuePresentKHR
    VmaAllocator allocator() const { return vma_; }
    VkSurfaceKHR surface() const { return surface_; }              // null when headless, or on Android between release_surface() and recreate_surface()
    bool headless() const { return headless_; }
    // Android background: releases the VkSurfaceKHR after the caller destroyed every swapchain that used it, while the
    // ANativeWindow is still valid. The device stays non-headless. Desktop: no-op.
    void release_surface();
    // Creates the VkSurfaceKHR from the current platform window (Android: the ANativeWindow SDL attached for surfaceCreated/
    // resume), verifies present support and makes it the device surface. The caller must have destroyed the old swapchain.
    // Headless: true. Desktop: no-op true.
    bool recreate_surface(std::string* error = nullptr);
    const VkPhysicalDeviceProperties& properties() const { return props_; }
    const DeviceFeatures& features() const { return features_; }
    // Imports one host pointer of `size` bytes as Vulkan memory and frees it again: the answer to whether this driver takes
    // host memory at all, for the memory the caller will import (the extension being present is not the answer). Sets
    // features().host_import_ok; *result gets the VkResult. Call it once, before the first import.
    bool probe_host_import(const void* host, std::size_t size, int* result = nullptr);
    const DeviceLimitsExt& limits_ext() const { return limits_; }
    const std::vector<GpuInfo>& gpus() const { return gpus_; }
    const GpuInfo& gpu() const { return gpus_[gpu_index_]; }       // the one in use
    bool gpu_override_matched() const { return gpu_override_matched_; }
    float timestamp_period_ns() const { return props_.limits.timestampPeriod; }
    bool timestamps_supported() const { return timestamp_valid_bits_ > 0; }

    // Validation (debug builds, or [gfx] validation). The counters cover everything the layer reported since create/reset.
    bool validation_enabled() const { return validation_; }
    ValidationStats validation_stats() const;
    void validation_reset();

    // Image formats: every image is checked with vkGetPhysicalDeviceImageFormatProperties2 (format, type, tiling, usage,
    // flags) and against the enabled compression features BEFORE vkCreateImage. Desktop NVIDIA GPUs have no ASTC and a
    // blind vkCreateImage with an ASTC format took the driver down in Wonder's Windows port. Results are cached.
    bool image_supported(const ImageDesc& d, std::string* why = nullptr);
    VkResult create_image(const ImageDesc& d, Image* out, std::string* why = nullptr);   // VK_ERROR_FORMAT_NOT_SUPPORTED when refused
    void destroy_image(Image& img);
    FormatCheckStats format_check_stats() const;

    VkResult create_buffer(VkDeviceSize size, VkBufferUsageFlags usage, MemoryUse use, Buffer* out, const char* name = nullptr);
    void destroy_buffer(Buffer& b);
    // Optional GPU breadcrumbs: VK_AMD_buffer_marker writes a stage word from the GPU command stream
    // into a small host-visible buffer when the extension is available and [gfx] breadcrumbs is on.
    bool gpu_breadcrumbs() const { return gpu_breadcrumbs_; }
    void gpu_breadcrumb(VkCommandBuffer cb, uint32_t marker);
    uint32_t last_gpu_breadcrumb();
    void flush_buffer(const Buffer& b);         // after the CPU wrote an Upload buffer (non-coherent memory)
    void invalidate_buffer(const Buffer& b);    // before the CPU reads a Readback buffer the GPU wrote

    // Runs fn on a command buffer of a transient pool, submits it and waits for it (uploads, tests).
    bool submit_once(const std::function<void(VkCommandBuffer)>& fn);
    VkResult wait_idle();   // vkDeviceWaitIdle's result (VK_ERROR_DEVICE_LOST after a driver reset)

    void set_name(VkObjectType type, uint64_t handle, const char* name);     // VK_EXT_debug_utils, no-op without it

    // Live allocation counters of the allocator (for leak checks).
    struct MemoryStats { uint64_t allocations = 0, blocks = 0, bytes = 0; };
    MemoryStats memory_stats();

    struct Impl;                          // implementation detail (vk_device.cpp)

private:
    Device() = default;
    bool init(const DeviceDesc& desc, std::string* error);

    VkInstance instance_ = VK_NULL_HANDLE;
    VkDebugUtilsMessengerEXT messenger_ = VK_NULL_HANDLE;
    bool gpu_breadcrumbs_ = false;
    Buffer breadcrumb_buf_;
    VkSurfaceKHR surface_ = VK_NULL_HANDLE;
    VkPhysicalDevice physical_ = VK_NULL_HANDLE;
    VkDevice device_ = VK_NULL_HANDLE;
    VkQueue queue_ = VK_NULL_HANDLE;
    uint32_t queue_family_ = 0;
    uint32_t timestamp_valid_bits_ = 0;
    std::mutex queue_mutex_;
    VmaAllocator vma_ = nullptr;
    VkPhysicalDeviceProperties props_ = {};
    DeviceFeatures features_;
    DeviceLimitsExt limits_;
    std::vector<GpuInfo> gpus_;
    size_t gpu_index_ = 0;
    bool gpu_override_matched_ = true;
    bool validation_ = false;
    bool debug_utils_ = false;
    bool headless_ = false;
    bool owns_platform_surface_ = false;
    Impl* impl_ = nullptr;
};

// ---- presentation -----------------------------------------------------------------------------------------------------
enum class PresentMode : uint8_t { Fifo, FifoRelaxed, Mailbox, Immediate };
const char* present_mode_name(PresentMode m);
bool parse_present_mode(const char* s, PresentMode* out);          // "fifo", "fifo_relaxed", "mailbox", "immediate"
VkPresentModeKHR to_vk(PresentMode m);
// The guard against the immediate present path ([gfx] present_guard, issue #72). Intel's Windows driver can reset the device
// there on a GPU that is not discrete, so an immediate request becomes mailbox, else FIFO. Auto (the default) guards Intel
// GPUs that are not discrete; On guards every GPU (an Arc, or a driver that reports the wrong type); Off guards none.
enum class PresentGuard : uint8_t { Auto, On, Off };
PresentGuard parse_present_guard(const char* s);                    // "auto", "on"/"1", "off"/"0"; anything else: auto
bool present_guard_applies(PresentGuard guard, uint32_t vendor_id, int device_type);   // should immediate be replaced?
// The presentation rule alone (no GPU or window), tested without hardware: the mode to use given what the surface offers.
// from_ini: a hand-written [gfx] present_mode named exactly this mode, a deliberate override the guard does not touch.
// guard: present_guard_applies() for this device; true replaces an immediate request as described above.
PresentMode choose_present_mode(PresentMode want, bool from_ini, bool guard,
                                const std::vector<VkPresentModeKHR>& supported);

// ---- device loss (issue #37) -------------------------------------------------------------------------------------------
// The engine does not recover from a lost Vulkan device: every wait, submit and present on it fails or hangs, so the process
// writes one report and ends with exit code 5 instead of showing a frozen window. `device_lost_report` is the report text alone
// (no termination), for tests; `device_lost_stop` runs the whole path and is how the forced-loss child test checks the stop.
// A scene run can force the real detection path with NXRT_GFX_FORCE_DEVICE_LOST=<presented frames>.
std::string device_lost_report(const char* where, int result, uint64_t frames);
[[noreturn]] void device_lost_stop(const char* where, int result, uint64_t frames);

struct RendererDesc {
    PresentMode present_mode = PresentMode::Fifo;   // [gfx] present_mode overrides
    uint32_t frames_in_flight = 3;                  // 1..3, [gfx] frames_in_flight overrides (3: the CPU can record two frames while the GPU draws one)
    uint32_t headless_width = 1280, headless_height = 720;
};

// One frame as the caller records it. The colour image is in COLOR_ATTACHMENT_OPTIMAL: draw with dynamic rendering.
struct FrameInfo {
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    VkImage image = VK_NULL_HANDLE;
    VkImageView view = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkExtent2D extent = {};
    uint32_t slot = 0;                    // frame-in-flight index
    uint32_t image_index = 0;
    uint64_t frame_number = 0;            // counts successful begin_frame calls from 0
    bool hdr_output = false;              // the target is an HDR swapchain image (HDR10 / scRGB): colours are encoded, not sRGB
};

// What a frame-end callback can see in this renderer. Colour is the presented image; depth is the last NVN depth
// target of the frame, which the renderer itself never attaches to its present pass.
struct FrameEndProbe {
    uint64_t frame_number = 0;
    uint32_t width = 0, height = 0;
    uint32_t color_format = 0;              // VkFormat of the presented image
    bool hdr_output = false;
    bool depth_present = false;             // the frame had a depth target
    uint32_t depth_format = 0;              // VkFormat, 0 when absent
    uint32_t depth_samples = 0;
    uint32_t depth_width = 0, depth_height = 0;
    uint32_t depth_layout = 0;              // VkImageLayout at frame end
    bool depth_attachment_layout = false;   // still in an attachment layout at frame end
    bool depth_bound = false;               // a pass with that depth target is still open at frame end
};

struct RendererStats {
    uint64_t frames = 0;                  // frames submitted
    uint64_t presents = 0;                // vkQueuePresentKHR calls that succeeded or returned SUBOPTIMAL (0 when headless)
    uint64_t presents_failed = 0;         // vkQueuePresentKHR calls that returned another error (device loss ends the process instead)
    uint64_t skipped = 0;                 // begin_frame returned false
    uint64_t swapchain_creates = 0;       // swapchains created (first one included)
    uint64_t out_of_date = 0;             // OUT_OF_DATE / SUBOPTIMAL results seen
    uint64_t screenshots = 0;
    double gpu_ms_last = 0, gpu_ms_avg = 0;
};

class Renderer {
public:
    static std::unique_ptr<Renderer> create(Device& dev, const RendererDesc& desc, std::string* error = nullptr);
    ~Renderer();
    Renderer(const Renderer&) = delete;
    Renderer& operator=(const Renderer&) = delete;

    // Starts a frame: waits for the frame slot, picks up a window resize (recreates the swapchain), acquires an image, starts
    // the command buffer (GPU timestamp 0) and puts the image in COLOR_ATTACHMENT_OPTIMAL. Returns false when there is nothing
    // to draw (window minimised / zero extent, swapchain being recreated): the caller waits for events and tries again.
    bool begin_frame(FrameInfo* out);
    // Command buffers that go to the GPU in end_frame's own vkQueueSubmit2, before the frame's command buffer, and a timeline value
    // that submission signals: one kernel submission for a frame's work and its present. They wait for the swapchain image with the rest.
    struct SubmitPrefix {
        const VkCommandBuffer* cmds = nullptr;
        uint32_t count = 0;
        VkSemaphore timeline = VK_NULL_HANDLE;
        uint64_t value = 0;
        bool submitted = false;           // out: vkQueueSubmit2 succeeded
    };
    // Runs the overlay hook, finishes and submits the command buffer (GPU timestamp 1), saves a requested screenshot and
    // presents.
    void end_frame(SubmitPrefix* prefix = nullptr);

    // Called from end_frame, after the caller's drawing, with the image still in COLOR_ATTACHMENT_OPTIMAL: record draws that
    // go on top (the ImGui overlay) with a dynamic-rendering pass that loads the image.
    void set_overlay_hook(std::function<void(const FrameInfo&)> hook);

    // Present mode. The request is remembered; the mode in use is the closest the surface supports (Mailbox -> Immediate ->
    // Fifo, Immediate -> Mailbox -> Fifo, FifoRelaxed -> Fifo). Recreates the swapchain; false if recreation failed.
    bool set_present_mode(PresentMode m);
    PresentMode requested_present_mode() const;
    PresentMode present_mode() const;                 // in use
    bool present_mode_supported(PresentMode m) const;
    // Headless mode only: change the size of the offscreen images (the resize path without a window).
    bool resize_headless(uint32_t w, uint32_t h);

    // Surface lifecycle (Android background/resume, surface loss). suspend_surface() waits for the GPU, destroys the
    // swapchain and its images and releases the VkSurfaceKHR (Device::release_surface), keeping the device, frame slots and
    // scene resources. Call it between frames when the app enters the background (the scene loop does this when app_active()
    // turns false). While the app is inactive or the Android ANativeWindow is detached, begin_frame() skips; after resume it
    // creates a new VkSurfaceKHR from the current native window and builds a new swapchain at the current pixel size.
    void suspend_surface();
    bool surface_suspended() const;

    // Display extras (S14). The swapchain flavour in use: SDR 8 bit, HDR10 (ST 2084 on A2B10G10R10) or scRGB (linear float16). It is decided when the
    // renderer is created from [hdr] and what the surface offers; it can fall back to Sdr8 when the display leaves HDR mode. format_serial() changes
    // whenever the swapchain format changed, so passes that built pipelines for the format know to rebuild them.
    extras::OutputKind output_kind() const;
    VkColorSpaceKHR color_space() const;
    uint32_t format_serial() const;
    VkSwapchainKHR swapchain() const;
    extras::LowLatency* low_latency();                 // never null; check enabled()

    VkExtent2D extent() const;
    VkFormat format() const;
    uint32_t image_count() const;
    uint32_t frames_in_flight() const;
    bool headless() const;
    Device& device();

    // Screenshot: the image of the next frame that ends after this call is read back and written as a PNG (RGBA8, opaque).
    // The frame waits for the copy, so the file exists when end_frame returns. capture_next_frame returns the pixels instead
    // (tightly packed RGBA8 rows) into *out, filled when end_frame of that frame returns. include_overlay=false skips the
    // overlay hook for the capture frame (save-state thumbnails); a clean request raised from inside the overlay hook is
    // served by the next frame so the overlay is never baked into the captured image.
    void request_screenshot(const std::string& png_path, bool include_overlay = true);

    // nxp.render's grade, for the SDR path: from the next end_frame the frame-end grade runs with these controls before the
    // capture copy, so an accepted plugin grade changes the captured pixels. Safe from any thread; false restores the frame.
    void set_frame_grade(bool active, float contrast, float saturation, float black, float gamma);
    void capture_next_frame(std::vector<uint8_t>* rgba, uint32_t* width, uint32_t* height, bool include_overlay = true);
    // True while a screenshot or a frame capture is requested and has not been taken yet (safe from any thread).
    bool capture_pending() const;
    // Called once, on the PNG writer thread, after a request_screenshot() write finished (ok) or failed. The PNG
    // exists on disk when this runs, which is the completion signal nxp.capture needs.
    void set_capture_done_hook(std::function<void(bool ok, const std::string& path)> hook);

    // Test-only frame-end probe (Trinity issue #2 rendering research, docs/RENDERING.md). Not an NXP interface:
    // NXRT_FRAME_END_PROBE=1 turns it on and a harness registers a callback, so a frame-end hook is designed from
    // what this renderer really holds at frame end. Never called unless that switch is set.
    void set_frame_end_probe(std::function<void(const FrameEndProbe&)> probe);

    RendererStats stats() const;
    void wait_idle();

private:
    Renderer() = default;
    struct Impl;
    Impl* impl_ = nullptr;
};

// nxp.capture (Trinity issue #2): binds the runtime's NXP capture service to this renderer, so a code mod can
// request the presented frame as PNG with a request id and a status. One renderer per process; while unbound the
// service advertises no capture interface.
void nxp_capture_bind_renderer(Renderer* renderer);
// nxp.render: hands an accepted grade to the renderer's SDR frame-end grade. Called once, where nxp.capture binds.
void nxp_render_bind_renderer(Renderer* renderer);
void nxp_capture_unbind_renderer(Renderer* renderer);

// ---- image helpers (PNG through SDL3, no extra dependency) --------------------------------------------------------------
bool save_png_rgba(const std::string& path, const uint8_t* rgba, uint32_t w, uint32_t h);
bool load_png_rgba(const std::string& path, std::vector<uint8_t>* rgba, uint32_t* w, uint32_t* h);
struct ImageDiff {
    uint32_t width = 0, height = 0;
    bool same_size = false;
    double mean_abs = 0;                  // mean absolute difference per channel (0..255), alpha ignored
    int max_abs = 0;                      // largest per-channel difference
    double fraction_over_8 = 0;           // fraction of pixels with any channel differing by more than 8
};
ImageDiff compare_rgba(const uint8_t* a, uint32_t aw, uint32_t ah, const uint8_t* b, uint32_t bw, uint32_t bh);

uint32_t gpu_breadcrumb_marker_value();

}  // namespace nxrt::gfx
