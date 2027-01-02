// SPDX-License-Identifier: GPL-3.0-or-later
// Renderer (declarations in include/nxrt/gfx.h): swapchain or offscreen image ring, present modes, frames in flight, GPU
// timestamps, resize and minimise handling, screenshots, overlay hook.
#include <SDL3/SDL_iostream.h>
#include <SDL3/SDL_surface.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <thread>

#ifdef _WIN32
#include <windows.h>
#endif

#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "nxrt/ftrace.h"
#include "nxrt/game.h"
#include "nxrt/gauge.h"
#include "nxrt/hardening.h"
#include "nxrt/gfx.h"
#include "nxrt/log.h"
#include "nxrt/lowlat.h"
#include "nxrt/platform.h"
#include "extras/framegen.h"
#include "extras/framegen_ffx.h"
#include "extras/hdr_capture.h"
#include "extras/hdr_math.h"
#include "extras/output_pass.h"
#include "extras/win_display.h"
#include "nvn/nvn_depth_probe.h"
#include "vk_gauges.h"

namespace nxrt::gfx {
namespace {
constexpr const char* kTag = "gfx";

// begin_frame's waits for the slot's fence and for a swapchain image: bounded, so a GPU or compositor that stops answering costs skipped
// frames (and, after kStallRecreate in a row, a new swapchain) instead of a frozen window.
// [gfx] frame_wait_ms (default 1000): timeout in milliseconds for vkWaitForFences and vkAcquireNextImageKHR.
// Increase if the GPU occasionally takes longer under load (e.g., during scene transitions with heavy resource loading).
uint64_t frame_wait_ns() {
    static const uint64_t ns = [] {
        const int64_t ms = nxrt::config_get_int("gfx", "frame_wait_ms", 1000);
        return static_cast<uint64_t>(std::max<int64_t>(100, ms)) * 1'000'000ull;
    }();
    return ns;
}

// Test hook (#37): NXRT_GFX_FORCE_DEVICE_LOST=<presented frames> makes the frame-slot fence wait report VK_ERROR_DEVICE_LOST
// once that many frames have been submitted, so the real detection path (report, flush, stop) can be tested on a real device.
// 0 or unset: off. Read once, like the other environment switches of a run.
uint64_t forced_device_lost_frame() {
    static const uint64_t n = [] {
        const char* e = std::getenv("NXRT_GFX_FORCE_DEVICE_LOST");
        return e && *e ? std::strtoull(e, nullptr, 10) : 0ull;
    }();
    return n;
}
constexpr uint32_t kStallRecreate = 3;

// What the device-lost report says about the GPU and the presentation (set with each new swapchain): reports from players of GPUs we
// cannot test (#100 windowed only on a Radeon 8060S, #92 / #65 on the Steam Deck) then say which GPU, driver, window mode and size.
std::mutex g_lost_ctx_mu;
std::string g_lost_ctx;

const char* window_mode_name() {
    switch (platform::fullscreen_mode()) {
        case platform::FullscreenMode::Windowed: return "windowed";
        case platform::FullscreenMode::Borderless: return "borderless";
        default: return "exclusive fullscreen";
    }
}

// The text of the device-lost report (issue #37): the call site, the presented frame count, video memory, the GPU/Vulkan object
// gauges, the process and system memory snapshot and every thread. Pure reporting, so a test can read it without losing a device.
std::string device_lost_text(const char* where, VkResult r, uint64_t frames) {
    std::string text;
    {
        char b[512];
        std::snprintf(b, sizeof b,
                      "GPU DEVICE LOST (reason: VK_ERROR_DEVICE_LOST)\n  %s returned %d after %llu presented frames: the graphics driver reset or removed the device\n"
                      "  (a driver crash or timeout, an out-of-video-memory condition, or a GPU hang). The game was stopped.\n",
                      where, static_cast<int>(r), static_cast<unsigned long long>(frames));
        text = b;
    }

    // Video memory pressure diagnostics
    {
        uint64_t budget = video_budget_bytes();
        int usage_pct = video_usage_percent();
        int live_pct = video_live_percent();
        char buf[256];
        if (budget > 0) {
            std::snprintf(buf, sizeof buf,
                          "  Video memory: %.2f / %.2f GiB (%.0f%% of OS budget, %.0f%% live)\n",
                          static_cast<double>(budget * usage_pct / 100) / (1024.0 * 1024.0 * 1024.0),
                          static_cast<double>(budget) / (1024.0 * 1024.0 * 1024.0),
                          static_cast<double>(usage_pct),
                          static_cast<double>(live_pct >= 0 ? live_pct : 0));
        } else {
            std::snprintf(buf, sizeof buf,
                          "  Video memory: budget unknown (no device or VK_EXT_memory_budget not available)\n");
        }
        text += buf;
    }

    // NVN deferred destruction queue depth, Vulkan object counts, and video memory pressure
    {
        auto gauges = gauge_read_all();
        for (const auto& [name, value] : gauges) {
            if (name == "nvn.deferred_destroy" || name == "vk.memory_allocs" || name == "vk.memory_bytes" ||
                name == "vk.images" || name == "vk.buffers" || name == "vk.pipelines" ||
                name == "vk.descriptor_sets" || name == "vk.command_pools" || name == "vk.fences" ||
                name == "vk.semaphores" || name == "vma.pressure_percent" || name == "vma.live_pressure_percent") {
                char buf[128];
                std::snprintf(buf, sizeof buf, "  %s: %lld\n", name.c_str(), static_cast<long long>(value));
                text += buf;
            }
        }
    }

    // Context from the back end (GPU info, window mode, etc.)
    {
        std::lock_guard<std::mutex> lk(g_lost_ctx_mu);
        if (!g_lost_ctx.empty()) text += g_lost_ctx;
    }
    {
        const std::string scene = nxrt::hardening::scene_label();
        text += "  scene: " + (scene.empty() ? std::string("(unknown)") : scene) + "\n";
        text += "  breadcrumbs: " + nxrt::hardening::breadcrumb_text() + "\n";
        {
            char bcm[160];
            std::snprintf(bcm, sizeof bcm, "  last GPU breadcrumb marker: %u (1=present start, 2=picture recorded, 3=framegen recorded)\n",
                          gpu_breadcrumb_marker_value());
            text += bcm;
        }
        const std::vector<nxrt::hardening::SubmissionRecord> recent = nxrt::hardening::recent_submissions();
        char hdr[96];
        std::snprintf(hdr, sizeof hdr, "  last submissions (%zu):\n", recent.size());
        text += hdr;
        for (const auto& sub : recent) {
            char line[512];
            std::snprintf(line, sizeof line, "    frame %llu %s %s\n", static_cast<unsigned long long>(sub.frame), sub.where.c_str(),
                          sub.detail.c_str());
            text += line;
        }
    }

    text += frames == 0
            ? "  What to try: the first frame never finished on the GPU. Update the graphics driver; if it happens in one window mode only "
              "(windowed, say), use another (F1 > Display) and tell us which works; [gfx] gpu in emblemweave.ini picks another GPU.\n"
            : "  What to try: update the graphics driver; on a GPU that shares system memory (laptop, handheld) lower the render scale "
              "or the texture quality. Please attach this file and weavecore.log to an issue.\n";
    text += "\n";
    text += diag_memory_snapshot_text();   // process/VMA memory, gauges, threads, recent files (Issue #37/#41 evidence)
    text += "\n";
    text += diag_thread_dump();
    return text;
}

// VK_ERROR_DEVICE_LOST: nothing on the device works any more (every wait on it would hang or fail). Logged once, a report goes to the
// crash report file, and the process ends instead of sitting frozen on a black window. There is no recovery or restart: see
// docs/ISSUE_37_DEVICE_LOST.md. The exit code is 5 on every platform.
[[noreturn]] void device_lost(const char* where, VkResult r, uint64_t frames) {
    static std::atomic<bool> once{false};
    if (once.exchange(true)) {
        for (;;) std::this_thread::sleep_for(std::chrono::seconds(1));   // another thread is writing the report and ending the process
    }
    const std::string text = device_lost_text(where, r, frames);

    for (size_t pos = 0; pos < text.size();) {
        size_t eol = text.find('\n', pos);
        if (eol == std::string::npos) eol = text.size();
        NXLOG_E(kTag, "%.*s", static_cast<int>(eol - pos), text.data() + pos);
        pos = eol + 1;
    }
    const std::string path = crash_report_path();
    if (!path.empty()) {
        std::FILE* f = std::fopen(path.c_str(), "wb");
        const char* written = path.c_str();
        if (f == nullptr && path != "weavecore_crash.txt") {
            // The executable may sit on a read-only AppImage/AppDir mount; the launcher
            // starts the engine in its run folder and reads weavecore_crash.txt there.
            f = std::fopen("weavecore_crash.txt", "wb");
            written = "weavecore_crash.txt";
        }
        if (f != nullptr) {
            std::fwrite(text.data(), 1, text.size(), f);
            std::fclose(f);
            NXLOG_E(kTag, "device lost report written to %s", written);
        }
    }
    log_flush();
    std::fflush(nullptr);
#ifdef _WIN32
    TerminateProcess(GetCurrentProcess(), 5);   // no DLL detach: driver threads on a lost device can hang it
#endif
    std::_Exit(5);
}

struct ImageState {   // a barrier helper description
    VkImageLayout layout;
    VkPipelineStageFlags2 stage;
    VkAccessFlags2 access;
};

void barrier(VkCommandBuffer cmd, VkImage img, const ImageState& from, const ImageState& to) {
    VkImageMemoryBarrier2 b = {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
    b.srcStageMask = from.stage;
    b.srcAccessMask = from.access;
    b.dstStageMask = to.stage;
    b.dstAccessMask = to.access;
    b.oldLayout = from.layout;
    b.newLayout = to.layout;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = img;
    b.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    VkDependencyInfo di = {VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
    di.imageMemoryBarrierCount = 1;
    di.pImageMemoryBarriers = &b;
    vkCmdPipelineBarrier2(cmd, &di);
}

const ImageState kUndefined = {VK_IMAGE_LAYOUT_UNDEFINED, VK_PIPELINE_STAGE_2_TOP_OF_PIPE_BIT, 0};
const ImageState kColorAtt = {VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
                              VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT | VK_ACCESS_2_COLOR_ATTACHMENT_READ_BIT};
const ImageState kTransferSrc = {VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_READ_BIT};
const ImageState kTransferDst = {VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_PIPELINE_STAGE_2_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT};
const ImageState kShaderRead = {VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT, VK_ACCESS_2_SHADER_SAMPLED_READ_BIT};
const ImageState kPresent = {VK_IMAGE_LAYOUT_PRESENT_SRC_KHR, VK_PIPELINE_STAGE_2_NONE, 0};
// FSR 3 frame generation's swapchain (framegen_ffx.h): its images are plain images that FFX itself reads as SHADER_READ_ONLY_OPTIMAL (its
// composition, interpolation and queue transfers all assume that layout, and it never moves them out of PRESENT_SRC_KHR)
const ImageState kFfxPresent = {VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_PIPELINE_STAGE_2_NONE, 0};

}  // namespace

// ---- device loss (issue #37) -------------------------------------------------------------------------------------------
std::string device_lost_report(const char* where, int result, uint64_t frames) {
    return device_lost_text(where, static_cast<VkResult>(result), frames);
}

[[noreturn]] void device_lost_stop(const char* where, int result, uint64_t frames) {
    device_lost(where, static_cast<VkResult>(result), frames);
}

// ---- names ------------------------------------------------------------------------------------------------------------
const char* present_mode_name(PresentMode m) {
    switch (m) {
        case PresentMode::Fifo: return "fifo";
        case PresentMode::FifoRelaxed: return "fifo_relaxed";
        case PresentMode::Mailbox: return "mailbox";
        case PresentMode::Immediate: return "immediate";
    }
    return "?";
}

bool parse_present_mode(const char* s, PresentMode* out) {
    if (!s) return false;
    std::string v;
    for (const char* p = s; *p; ++p) v += static_cast<char>(std::tolower(static_cast<unsigned char>(*p)));
    for (PresentMode m : {PresentMode::Fifo, PresentMode::FifoRelaxed, PresentMode::Mailbox, PresentMode::Immediate})
        if (v == present_mode_name(m)) { *out = m; return true; }
    return false;
}

VkPresentModeKHR to_vk(PresentMode m) {
    switch (m) {
        case PresentMode::Fifo: return VK_PRESENT_MODE_FIFO_KHR;
        case PresentMode::FifoRelaxed: return VK_PRESENT_MODE_FIFO_RELAXED_KHR;
        case PresentMode::Mailbox: return VK_PRESENT_MODE_MAILBOX_KHR;
        case PresentMode::Immediate: return VK_PRESENT_MODE_IMMEDIATE_KHR;
    }
    return VK_PRESENT_MODE_FIFO_KHR;
}

// The present-mode guard ([gfx] present_guard): whether an immediate request is replaced because the immediate path can reset the
// driver (issue #72). Auto guards Intel GPUs that are not discrete (integrated Iris Xe / UHD, Core Ultra, and a type the driver
// does not name); On guards every GPU (an Arc, or a driver that reports the wrong type); Off guards none.
PresentGuard parse_present_guard(const char* s) {
    std::string v;
    if (s)
        for (const char* p = s; *p; ++p) v += static_cast<char>(std::tolower(static_cast<unsigned char>(*p)));
    if (v == "on" || v == "1" || v == "true" || v == "yes" || v == "force") return PresentGuard::On;
    if (v == "off" || v == "0" || v == "false" || v == "no") return PresentGuard::Off;
    return PresentGuard::Auto;
}

bool present_guard_applies(PresentGuard guard, uint32_t vendor_id, int device_type) {
    switch (guard) {
        case PresentGuard::On: return true;
        case PresentGuard::Off: return false;
        case PresentGuard::Auto: break;
    }
    return vendor_id == 0x8086 && device_type != VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU;
}

// The presentation rule alone (no GPU or window): the mode to use given what the surface offers. from_ini means a hand-written
// [gfx] present_mode named exactly this mode, a deliberate override. guard: present_guard_applies() for this device; true turns an
// immediate request into mailbox, else FIFO, and keeps an implicit mailbox request whose mode is unavailable off the immediate
// fallback (FIFO instead). Other requests take the closest supported mode.
PresentMode choose_present_mode(PresentMode want, bool from_ini, bool guard,
                                const std::vector<VkPresentModeKHR>& supported) {
    auto has = [&](PresentMode m) { return std::find(supported.begin(), supported.end(), to_vk(m)) != supported.end(); };
    if (want == PresentMode::Immediate && !from_ini && guard)
        want = has(PresentMode::Mailbox) ? PresentMode::Mailbox : PresentMode::Fifo;
    if (has(want)) return want;
    switch (want) {
        case PresentMode::Mailbox: if ((!guard || from_ini) && has(PresentMode::Immediate)) return PresentMode::Immediate; break;
        case PresentMode::Immediate: if (has(PresentMode::Mailbox)) return PresentMode::Mailbox; break;
        default: break;
    }
    return PresentMode::Fifo;
}

// ---- PNG helpers ------------------------------------------------------------------------------------------------------
std::atomic<int> g_png_writes{0};   // screenshots requested and not yet written to disk

// Waits (at most 15 s) for screenshot files still being written; called before the test runner exits.
void wait_screenshot_writes() {
    for (int i = 0; i < 1500 && g_png_writes.load() > 0; i++) std::this_thread::sleep_for(std::chrono::milliseconds(10));
}

bool save_png_rgba(const std::string& path, const uint8_t* rgba, uint32_t w, uint32_t h) {
    SDL_Surface* s = SDL_CreateSurfaceFrom(static_cast<int>(w), static_cast<int>(h), SDL_PIXELFORMAT_RGBA32, const_cast<uint8_t*>(rgba),
                                           static_cast<int>(w * 4));
    if (!s) return false;
    const bool ok = SDL_SavePNG(s, path.c_str());
    SDL_DestroySurface(s);
    if (!ok) NXLOG_E(kTag, "could not write %s: %s", path.c_str(), SDL_GetError());
    return ok;
}

bool load_png_rgba(const std::string& path, std::vector<uint8_t>* rgba, uint32_t* w, uint32_t* h) {
    SDL_Surface* s = SDL_LoadPNG(path.c_str());
    if (!s) return false;
    SDL_Surface* c = SDL_ConvertSurface(s, SDL_PIXELFORMAT_RGBA32);
    SDL_DestroySurface(s);
    if (!c) return false;
    *w = static_cast<uint32_t>(c->w);
    *h = static_cast<uint32_t>(c->h);
    rgba->resize(static_cast<size_t>(c->w) * c->h * 4);
    for (int y = 0; y < c->h; ++y) std::memcpy(rgba->data() + static_cast<size_t>(y) * c->w * 4, static_cast<uint8_t*>(c->pixels) + static_cast<size_t>(y) * c->pitch, static_cast<size_t>(c->w) * 4);
    SDL_DestroySurface(c);
    return true;
}

ImageDiff compare_rgba(const uint8_t* a, uint32_t aw, uint32_t ah, const uint8_t* b, uint32_t bw, uint32_t bh) {
    ImageDiff d;
    d.width = aw;
    d.height = ah;
    d.same_size = aw == bw && ah == bh;
    if (!d.same_size) return d;
    const size_t px = static_cast<size_t>(aw) * ah;
    double sum = 0;
    size_t over = 0;
    for (size_t i = 0; i < px; ++i) {
        int worst = 0;
        for (int c = 0; c < 3; ++c) {
            const int df = std::abs(static_cast<int>(a[i * 4 + c]) - static_cast<int>(b[i * 4 + c]));
            sum += df;
            worst = std::max(worst, df);
        }
        d.max_abs = std::max(d.max_abs, worst);
        if (worst > 8) ++over;
    }
    d.mean_abs = px ? sum / (3.0 * static_cast<double>(px)) : 0;
    d.fraction_over_8 = px ? static_cast<double>(over) / static_cast<double>(px) : 0;
    return d;
}

// ---- renderer ---------------------------------------------------------------------------------------------------------
struct Renderer::Impl {
    Device* dev = nullptr;
    RendererDesc desc;
    bool headless = false;

    PresentMode requested = PresentMode::Fifo, active = PresentMode::Fifo;
    bool present_mode_ini = false;        // [gfx] present_mode (or NXRT_GFX_PRESENT_MODE) named a mode: that mode is a deliberate override
    PresentMode ini_present_mode = PresentMode::Fifo;
    PresentGuard guard = PresentGuard::Auto;   // [gfx] present_guard: replace the immediate path (issue #72)?
    mutable bool warned_guard = false;
    std::vector<VkPresentModeKHR> supported_modes;
    bool capture_supported = true;

    VkSwapchainKHR swapchain = VK_NULL_HANDLE;
    VkFormat format = VK_FORMAT_B8G8R8A8_UNORM;
    // display extras (S14)
    extras::OutputKind wanted = extras::OutputKind::Sdr8;     // what the settings and the surface asked for at creation
    extras::OutputKind kind = extras::OutputKind::Sdr8;       // what the swapchain in use carries
    VkColorSpaceKHR color_space = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    uint32_t format_serial = 0;
    std::unique_ptr<extras::LowLatency> latency;
    VkExtent2D extent = {0, 0};
    uint32_t headless_w = 0, headless_h = 0;
    struct Target {
        VkImage image = VK_NULL_HANDLE;
        VkImageView view = VK_NULL_HANDLE;
        VkSemaphore render_done = VK_NULL_HANDLE;
        Image owned;    // headless images
    };
    std::vector<Target> targets;
    bool dirty = true;
    bool surface_suspended = false;   // swapchain released (app background / Android native window gone)
    bool surface_lost = false;        // VK_ERROR_SURFACE_LOST_KHR seen: rebuild the VkSurfaceKHR on the next frame
    uint64_t resume_fail_logs = 0;
    int last_px_w = -1, last_px_h = -1;
    uint32_t stalls = 0;    // begin_frame waits in a row that timed out (frame_wait_ns())

    struct Slot {
        VkCommandPool pool = VK_NULL_HANDLE;
        VkCommandBuffer cmd = VK_NULL_HANDLE;
        VkFence fence = VK_NULL_HANDLE;
        VkSemaphore acquire = VK_NULL_HANDLE;
        VkQueryPool queries = VK_NULL_HANDLE;
        bool ts_pending = false;
    };
    std::vector<Slot> slots;
    uint32_t cur_slot = 0, cur_image = 0;
    uint64_t frame_number = 0;
    bool in_frame = false;
    bool first_frame = false;      // a vkQueuePresentKHR has succeeded at least once (the log line is written then)
    FrameInfo info;

    std::function<void(const FrameInfo&)> overlay;

    // Test-only frame-end probe (NXRT_FRAME_END_PROBE): reports the presented colour image and the NVN depth
    // state at frame end to the harness, so the render-hook design is based on measurements (docs/RENDERING.md).
    std::function<void(const FrameEndProbe&)> probe;
    bool probe_on = false, probe_parsed = false;

    // ---- frame-end colour grade (prototype, host-side, no ABI) -------------------------------------------------------
    // NXRT_GFX_GRADE="contrast,saturation,black,gamma" grades the frame after everything else drew it and before the capture copy and
    // the present. It reuses the output pass's encode shader (mode 0 copy with the picture controls) on a scratch copy, so the
    // frame image is the only presentation target: no second swapchain, nothing a host would have to know about.
    bool grade_enabled = false, grade_parsed = false;
    float grade_pic[4] = {1, 1, 0, 1};
    // nxp.render's grade (set from a plugin thread, read here): same pass, and it wins over the env prototype while active.
    std::mutex mod_grade_mu;
    bool mod_grade_active = false;
    float mod_grade_pic[4] = {1, 1, 0, 1};
    std::unique_ptr<extras::OutputPass> grade_pass;
    Image grade_tmp;

    void grade_parse() {
        grade_parsed = true;
        const char* e = std::getenv("NXRT_GFX_GRADE");
        if (!e || !*e) return;
        float v[4] = {1, 1, 0, 1};
        int n = 0;
        for (const char* p = e; n < 4;) {
            char* end = nullptr;
            const float f = std::strtof(p, &end);
            if (end == p) break;
            v[n++] = f;
            p = end;
            while (*p == ',' || *p == ' ' || *p == '\t') ++p;
            if (!*p) break;
        }
        if (n != 4) {
            NXLOG_W(kTag, "NXRT_GFX_GRADE needs contrast,saturation,black,gamma (got \"%s\"): the grade stays off", e);
            return;
        }
        v[0] = std::clamp(v[0], 0.0f, 4.0f);
        v[1] = std::clamp(v[1], 0.0f, 4.0f);
        v[2] = std::clamp(v[2], -0.5f, 0.5f);
        v[3] = std::clamp(v[3], 0.2f, 5.0f);
        for (int i = 0; i < 4; ++i) grade_pic[i] = v[i];
        grade_enabled = true;
        NXLOG_I(kTag, "frame-end colour grade: contrast %.2f, saturation %.2f, black %.2f, gamma %.2f", grade_pic[0], grade_pic[1], grade_pic[2], grade_pic[3]);
    }

    void grade_destroy() {
        if (grade_tmp) dev->destroy_image(grade_tmp);
        grade_pass.reset();
    }

    bool grade_ensure() {
        if (grade_pass && grade_tmp && grade_tmp.extent.width == extent.width && grade_tmp.extent.height == extent.height &&
            grade_tmp.format == format)
            return true;
        dev->wait_idle();
        grade_destroy();
        grade_pass = std::make_unique<extras::OutputPass>();
        if (!grade_pass->init(*dev)) {
            NXLOG_W(kTag, "the colour grade's output pass did not initialise: the grade is off");
            grade_pass.reset();
            grade_enabled = false;
            return false;
        }
        ImageDesc id;
        id.format = format;
        id.width = extent.width;
        id.height = extent.height;
        id.usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT;
        id.name = "colour grade scratch";
        std::string why;
        if (dev->create_image(id, &grade_tmp, &why) != VK_SUCCESS) {
            NXLOG_W(kTag, "colour grade scratch image: %s: the grade is off", why.c_str());
            grade_pass.reset();
            grade_enabled = false;
            return false;
        }
        return true;
    }

    void grade_apply(VkCommandBuffer cmd, Target& t, const float pic[4]) {
        if (!grade_ensure()) return;
        // The frame image is the destination, so it has to be copied out first: one transfer and one full-screen triangle.
        barrier(cmd, t.image, kColorAtt, kTransferSrc);
        barrier(cmd, grade_tmp.image, kUndefined, kTransferDst);
        VkImageCopy2 copy = {VK_STRUCTURE_TYPE_IMAGE_COPY_2};
        copy.srcSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        copy.dstSubresource = copy.srcSubresource;
        copy.extent = {extent.width, extent.height, 1};
        VkCopyImageInfo2 ci = {VK_STRUCTURE_TYPE_COPY_IMAGE_INFO_2};
        ci.srcImage = t.image;
        ci.srcImageLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
        ci.dstImage = grade_tmp.image;
        ci.dstImageLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        ci.regionCount = 1;
        ci.pRegions = &copy;
        vkCmdCopyImage2(cmd, &ci);
        barrier(cmd, grade_tmp.image, kTransferDst, kShaderRead);
        barrier(cmd, t.image, kTransferSrc, kColorAtt);

        extras::OutputParams p;
        p.src = grade_tmp.view;
        p.src_extent = extent;
        p.out = extras::OutputKind::Sdr8;     // mode 0: the display-encoded picture, with the controls applied to it
        p.picture = true;
        p.keep_aspect = false;                // same rectangle, so no letterbox and no clear
        for (int i = 0; i < 4; ++i) p.pic[i] = pic[i];
        grade_pass->record(cmd, t.view, format, extent, p);
    }

    // pending capture
    // set by the thread that asks for a screenshot, read by end_frame and by capture_pending() (overlay, presenting thread)
    std::atomic<bool> cap_pending{false};
    std::atomic<bool> cap_include_overlay{true};
    std::string cap_path;
    std::function<void(bool, const std::string&)> cap_done;   // nxp.capture completion, called on the writer thread
    std::vector<uint8_t>* cap_out = nullptr;
    uint32_t* cap_w = nullptr;
    uint32_t* cap_h = nullptr;

    RendererStats st;

    // latency probe (S18): with the frame trace on, the present submission also signals a timeline semaphore and a watcher thread
    // marks "lat.gpudone" (arg = frame id) when the GPU has finished that frame's present command buffer (and so, in queue order, the frame).
    VkSemaphore probe_sem = VK_NULL_HANDLE;
    uint64_t probe_next = 0;
    uint64_t probe_ids[256] = {};
    std::thread probe_th;
    std::atomic<bool> probe_stop{false};
    std::atomic<uint64_t> probe_published{0};

    void probe_init() {
        if (probe_sem || headless || !ft::on()) return;
        VkSemaphoreTypeCreateInfo tci = {VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO};
        tci.semaphoreType = VK_SEMAPHORE_TYPE_TIMELINE;
        VkSemaphoreCreateInfo ci = {VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, &tci};
        if (vkCreateSemaphore(vk(), &ci, nullptr, &probe_sem) != VK_SUCCESS) { probe_sem = VK_NULL_HANDLE; return; }
        vk_gauge_semaphores().add(1);
        probe_th = std::thread([this] {
            log_set_thread_name("lat-watch");
            static const uint16_t z = ft::zone_id("lat.gpudone");
            uint64_t v = 1;
            while (!probe_stop.load()) {
                if (probe_published.load() < v) { std::this_thread::sleep_for(std::chrono::microseconds(200)); continue; }
                VkSemaphoreWaitInfo wi = {VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO};
                wi.semaphoreCount = 1;
                wi.pSemaphores = &probe_sem;
                wi.pValues = &v;
                if (vkWaitSemaphores(vk(), &wi, 50ull * 1000 * 1000) != VK_SUCCESS) continue;
                const uint64_t t = ft::now_ns();
                ft::event(z, t, t, static_cast<uint32_t>(probe_ids[v % 256]));
                ++v;
            }
        });
    }
    void probe_stop_join() {
        if (probe_th.joinable()) { probe_stop.store(true); probe_th.join(); }
        if (probe_sem) { vkDestroySemaphore(vk(), probe_sem, nullptr); vk_gauge_semaphores().sub(1); probe_sem = VK_NULL_HANDLE; }
    }

    VkDevice vk() const { return dev->device(); }

    // -- present mode resolution
    PresentMode resolve(PresentMode want) const {
        if (headless) return want;
        const VkPhysicalDeviceProperties& props = dev->properties();
        const bool from_ini = present_mode_ini && want == ini_present_mode;
        const bool guarded = present_guard_applies(guard, props.vendorID, static_cast<int>(props.deviceType));
        const bool guarded_request = guarded && !from_ini && (want == PresentMode::Immediate || want == PresentMode::Mailbox);
        const PresentMode got = choose_present_mode(want, from_ini, guarded, supported_modes);
        if (guarded_request && got != want && !warned_guard) {
            warned_guard = true;
            if (want == PresentMode::Immediate)
                NXLOG_W(kTag,
                        "the present-mode guard replaced immediate with %s: the immediate path can reset the driver (issue #72). "
                        "[gfx] present_mode = immediate or present_guard = off keeps it.",
                        present_mode_name(got));
            else
                NXLOG_W(kTag,
                        "the present-mode guard replaced mailbox with %s: mailbox is not offered and the immediate fallback can reset "
                        "the driver (issue #72). [gfx] present_mode = mailbox or present_guard = off keeps the unguarded fallback.",
                        present_mode_name(got));
        }
        return got;
    }

    // Records the swapchain flavour in use; publishes the change.
    void set_kind(extras::OutputKind k, VkColorSpaceKHR cs, VkFormat f) {
        const bool changed = k != kind || f != format || cs != color_space;
        kind = k;
        color_space = cs;
        format = f;
        if (changed) {
            ++format_serial;
            extras::HdrState hs = extras::hdr_state();
            hs.output = k;
            if (k == extras::OutputKind::Sdr8) hs.peak_ratio = 1.0f;
            extras::hdr_set_state(hs);
        }
    }

    // The swapchain's HDR metadata (VK_EXT_hdr_metadata): the display's peak; in [hdr] mode = native the content levels are the game's own
    // declarations (NVN window content metadata, else the nn::vi extended content range). Sent again when HdrState::metadata_serial moves.
    uint32_t md_serial = 0;
    void apply_hdr_metadata() {
        const extras::HdrState hs = extras::hdr_state();
        md_serial = hs.metadata_serial;
        if (headless || !swapchain || kind == extras::OutputKind::Sdr8 || !dev->features().hdr_metadata) return;
        const bool native = extras::settings().hdr.mode == extras::HdrMode::Native;
        VkHdrMetadataEXT md = {VK_STRUCTURE_TYPE_HDR_METADATA_EXT};
        md.displayPrimaryRed = {0.708f, 0.292f};       // BT.2020
        md.displayPrimaryGreen = {0.170f, 0.797f};
        md.displayPrimaryBlue = {0.131f, 0.046f};
        md.whitePoint = {0.3127f, 0.3290f};
        md.maxLuminance = hs.peak_nits;
        md.minLuminance = 0.0f;
        md.maxContentLightLevel = hs.peak_nits;
        md.maxFrameAverageLightLevel = std::max(hs.paper_white_nits, hs.peak_nits * 0.25f);
        if (native) {
            const float cll = hs.game_max_cll > 0 ? hs.game_max_cll : hs.game_extended_nits;
            if (cll > 0) md.maxContentLightLevel = std::min(std::max(cll, hs.paper_white_nits), hs.peak_nits);
            if (hs.game_max_fall > 0) md.maxFrameAverageLightLevel = std::min(hs.game_max_fall, md.maxContentLightLevel);
            else md.maxFrameAverageLightLevel = std::min(md.maxFrameAverageLightLevel, md.maxContentLightLevel);
        }
        vkSetHdrMetadataEXT(vk(), 1, &swapchain, &md);
    }

    // HDR decision (S14): from [hdr] and what the surface offers. Publishes the HdrState (scene_hdr, levels, peak ratio).
    void decide_output() {
        const extras::Settings es = extras::settings();
        const extras::HdrState prev = extras::hdr_state();
        extras::HdrState hs;
        // what the game declared so far (nn::vi layer ranges, NVN window HDR) survives a new decision
        hs.game_standard_nits = prev.game_standard_nits;
        hs.game_extended_nits = prev.game_extended_nits;
        hs.game_color_space = prev.game_color_space;
        hs.game_max_cll = prev.game_max_cll;
        hs.game_max_fall = prev.game_max_fall;
        hs.game_display_max_nits = prev.game_display_max_nits;
        hs.metadata_serial = prev.metadata_serial + 1;
        const bool forced = es.hdr.mode == extras::HdrMode::On || es.hdr.mode == extras::HdrMode::Native;   // Native: the game's HDR TV path, forced like On
        wanted = extras::OutputKind::Sdr8;
        if (es.hdr.mode != extras::HdrMode::Off) {
            bool o10 = false, osc = false;
            extras::DisplayHdrInfo di;
            if (headless) {
                o10 = osc = forced;         // an offscreen image can be anything; only a forced mode asks for HDR
            } else {
                uint32_t n = 0;
                vkGetPhysicalDeviceSurfaceFormatsKHR(dev->physical(), dev->surface(), &n, nullptr);
                std::vector<VkSurfaceFormatKHR> fmts(n);
                vkGetPhysicalDeviceSurfaceFormatsKHR(dev->physical(), dev->surface(), &n, fmts.data());
                for (auto& f : fmts) {
                    if (f.colorSpace == VK_COLOR_SPACE_HDR10_ST2084_EXT && (f.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 || f.format == VK_FORMAT_A2R10G10B10_UNORM_PACK32)) o10 = true;
                    if (f.colorSpace == VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT && f.format == VK_FORMAT_R16G16B16A16_SFLOAT) osc = true;
                }
#ifdef _WIN32
                extras::query_display_hdr(platform::native_hwnd(), &di);
#else
                // Windows reports the monitor's advanced-colour state separately from the Vulkan surface formats. Linux
                // compositors do not expose an equivalent query here, so Auto stays on the surface-format evidence above.
                std::snprintf(di.how, sizeof di.how, "no native HDR display query on this host");
#endif
                NXLOG_I(kTag, "HDR: surface offers HDR10 %s, scRGB %s; display %s: hdr %s, peak %.0f nits, SDR white %.0f nits (%s)", o10 ? "yes" : "no", osc ? "yes" : "no",
                        di.monitor, di.hdr_enabled ? "on" : "off", di.max_nits, di.sdr_white_nits, di.how);
            }
            if (!headless && es.hdr.mode == extras::HdrMode::Auto && !(di.valid && di.hdr_enabled)) {
                // the NVIDIA driver lists HDR10 and scRGB surface formats whether or not Windows HDR is on for the monitor, so "auto" needs Windows' own answer
                if (o10 || osc) NXLOG_I(kTag, "HDR: the surface lists HDR formats but Windows does not report HDR on for this monitor (%s): SDR output (set [hdr] mode = on to force HDR)", di.how);
                o10 = osc = false;
            }
            const bool pick10 = es.hdr.format == extras::HdrFormat::Hdr10 ? o10 : es.hdr.format == extras::HdrFormat::ScRgb ? false : o10;
            const bool pickSc = es.hdr.format == extras::HdrFormat::ScRgb ? osc : es.hdr.format == extras::HdrFormat::Hdr10 ? false : (!o10 && osc);
            if (pick10) wanted = extras::OutputKind::Hdr10;
            else if (pickSc) wanted = extras::OutputKind::ScRgb;
            hs.scene_hdr = wanted != extras::OutputKind::Sdr8 || forced;
            hs.display_hdr = di.hdr_enabled;
            hs.display_peak_nits = di.valid ? di.max_nits : 0.0f;
            hs.display_sdr_white_nits = di.valid ? di.sdr_white_nits : 80.0f;
            extras::hdr_resolve_levels(es.hdr, di.valid && di.hdr_enabled, di.valid ? di.max_nits : 0.0f, di.sdr_white_nits, &hs.paper_white_nits, &hs.peak_nits);
            if (es.hdr.mode == extras::HdrMode::Native && es.hdr.paper_white_nits <= 0 && hs.game_standard_nits >= 80.0f) {
                hs.paper_white_nits = std::clamp(hs.game_standard_nits, 80.0f, 500.0f);
                hs.peak_nits = std::max(hs.peak_nits, hs.paper_white_nits);
            }
            hs.peak_ratio = wanted == extras::OutputKind::Sdr8 ? 1.0f : extras::peak_ratio(hs.peak_nits, hs.paper_white_nits, static_cast<float>(es.hdr.highlight_boost));
            hs.ui_nits = static_cast<float>(es.hdr.ui_nits);
        }
        hs.output = extras::OutputKind::Sdr8;     // the swapchain sets the real one
        extras::hdr_set_state(hs);
        NXLOG_I(kTag, "HDR: mode %d, scene %s, wanted output %s, paper white %.0f nits, peak %.0f nits, peak ratio %.2f", static_cast<int>(es.hdr.mode), hs.scene_hdr ? "HDR" : "SDR",
                extras::output_kind_name(wanted), hs.paper_white_nits, hs.peak_nits, hs.peak_ratio);
    }

    void destroy_targets() {
        for (auto& t : targets) {
            if (t.render_done) { vkDestroySemaphore(vk(), t.render_done, nullptr); vk_gauge_semaphores().sub(1); }
            if (headless) {
                dev->destroy_image(t.owned);
            } else if (t.view) {
                vkDestroyImageView(vk(), t.view, nullptr);
                vk_gauge_image_views().sub(1);
            }
        }
        targets.clear();
    }

    bool create_semaphore(VkSemaphore* s) {
        VkSemaphoreCreateInfo si = {VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        const bool ok = vkCreateSemaphore(vk(), &si, nullptr, s) == VK_SUCCESS;
        if (ok) vk_gauge_semaphores().add(1);
        return ok;
    }

    bool recreate(uint32_t want_w, uint32_t want_h) {
        // A device lost here must be reported: a failed rebuild leaves `dirty` set and begin_frame returns before the fence wait, acquire,
        // and submit that report it, so the window stayed black with no report.
        if (const VkResult wr = dev->wait_idle(); wr == VK_ERROR_DEVICE_LOST)
            device_lost("vkDeviceWaitIdle (swapchain rebuild)", wr, st.frames);
        if (headless) {
            destroy_targets();
            extent = {want_w, want_h};
            VkFormat want_fmt = VK_FORMAT_B8G8R8A8_UNORM;
            extras::OutputKind got = extras::OutputKind::Sdr8;
            if (wanted != extras::OutputKind::Sdr8) {       // HDR output into an offscreen image (tests, scripted runs, screenshots of the HDR path)
                ImageDesc probe;
                probe.format = wanted == extras::OutputKind::Hdr10 ? VK_FORMAT_A2B10G10R10_UNORM_PACK32 : VK_FORMAT_R16G16B16A16_SFLOAT;
                probe.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
                if (dev->image_supported(probe)) { want_fmt = probe.format; got = wanted; }
            }
            set_kind(got, got == extras::OutputKind::Hdr10 ? VK_COLOR_SPACE_HDR10_ST2084_EXT : got == extras::OutputKind::ScRgb ? VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT : VK_COLOR_SPACE_SRGB_NONLINEAR_KHR, want_fmt);
            const uint32_t count = desc.frames_in_flight + 1;
            for (uint32_t i = 0; i < count; ++i) {
                ImageDesc id;
                id.format = format;
                id.width = want_w;
                id.height = want_h;
                id.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
                id.name = "headless color";
                Target t;
                std::string why;
                if (dev->create_image(id, &t.owned, &why) != VK_SUCCESS) {
                    NXLOG_E(kTag, "offscreen image: %s", why.c_str());
                    return false;
                }
                t.image = t.owned.image;
                t.view = t.owned.view;
                targets.push_back(t);
            }
            active = requested;
            dirty = false;
            st.swapchain_creates++;
            NXLOG_I(kTag, "offscreen targets: %u x %ux%u", count, want_w, want_h);
            return true;
        }

        VkPhysicalDevice pd = dev->physical();
        VkSurfaceKHR surf = dev->surface();
        VkSurfaceCapabilitiesKHR caps;
        const VkResult caps_r = vkGetPhysicalDeviceSurfaceCapabilitiesKHR(pd, surf, &caps);
        if (caps_r != VK_SUCCESS) {
            if (caps_r == VK_ERROR_SURFACE_LOST_KHR) surface_lost = true;
            if (caps_r == VK_ERROR_DEVICE_LOST) device_lost("vkGetPhysicalDeviceSurfaceCapabilitiesKHR (swapchain rebuild)", caps_r, st.frames);
            return false;
        }
        uint32_t n = 0;
        vkGetPhysicalDeviceSurfacePresentModesKHR(pd, surf, &n, nullptr);
        supported_modes.assign(n, VK_PRESENT_MODE_FIFO_KHR);
        vkGetPhysicalDeviceSurfacePresentModesKHR(pd, surf, &n, supported_modes.data());
        active = resolve(requested);

        vkGetPhysicalDeviceSurfaceFormatsKHR(pd, surf, &n, nullptr);
        std::vector<VkSurfaceFormatKHR> fmts(n);
        vkGetPhysicalDeviceSurfaceFormatsKHR(pd, surf, &n, fmts.data());
        VkSurfaceFormatKHR chosen = fmts.empty() ? VkSurfaceFormatKHR{VK_FORMAT_B8G8R8A8_UNORM, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR} : fmts[0];
        extras::OutputKind got = extras::OutputKind::Sdr8;
        if (wanted != extras::OutputKind::Sdr8) {     // HDR: the first of the wanted flavour, then the other one, then SDR
            auto find = [&](VkFormat f, VkColorSpaceKHR cs) {
                for (auto& x : fmts) if (x.format == f && x.colorSpace == cs) { chosen = x; return true; }
                return false;
            };
            const auto hdr10 = [&] { return find(VK_FORMAT_A2B10G10R10_UNORM_PACK32, VK_COLOR_SPACE_HDR10_ST2084_EXT) || find(VK_FORMAT_A2R10G10B10_UNORM_PACK32, VK_COLOR_SPACE_HDR10_ST2084_EXT); };
            const auto scrgb = [&] { return find(VK_FORMAT_R16G16B16A16_SFLOAT, VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT); };
            if (wanted == extras::OutputKind::Hdr10) got = hdr10() ? extras::OutputKind::Hdr10 : scrgb() ? extras::OutputKind::ScRgb : extras::OutputKind::Sdr8;
            else got = scrgb() ? extras::OutputKind::ScRgb : hdr10() ? extras::OutputKind::Hdr10 : extras::OutputKind::Sdr8;
            if (got == extras::OutputKind::Sdr8)
                NXLOG_W(kTag, "HDR output was chosen but the surface does not offer it any more (Windows HDR off?): the picture is shown as SDR");
        }
        if (got == extras::OutputKind::Sdr8) {
            for (VkFormat want : {VK_FORMAT_B8G8R8A8_UNORM, VK_FORMAT_R8G8B8A8_UNORM}) {
                bool found = false;
                for (auto& f : fmts) if (f.format == want && f.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR) { chosen = f; found = true; break; }
                if (found) break;
            }
        }
        VkImageUsageFlags usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
        capture_supported = (caps.supportedUsageFlags & VK_IMAGE_USAGE_TRANSFER_SRC_BIT) != 0;
        if (capture_supported) usage |= VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
        {   // the swapchain format goes through the same check as every image
            ImageDesc id;
            id.format = chosen.format;
            id.usage = usage;
            std::string why;
            if (!dev->image_supported(id, &why)) {
                NXLOG_E(kTag, "swapchain format refused: %s", why.c_str());
                return false;
            }
        }

        VkExtent2D ext = caps.currentExtent;
        if (ext.width == 0xFFFFFFFFu) {
            ext.width = std::clamp(want_w, caps.minImageExtent.width, caps.maxImageExtent.width);
            ext.height = std::clamp(want_h, caps.minImageExtent.height, caps.maxImageExtent.height);
        }
        if (ext.width == 0 || ext.height == 0) { extent = {0, 0}; return false; }

        uint32_t images = std::max(caps.minImageCount + (active == PresentMode::Mailbox ? 1u : 0u), desc.frames_in_flight + 1);
        if (caps.maxImageCount) images = std::min(images, caps.maxImageCount);

        VkSwapchainKHR old = swapchain;
        VkSwapchainCreateInfoKHR ci = {VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR};
        ci.surface = surf;
        ci.minImageCount = images;
        ci.imageFormat = chosen.format;
        ci.imageColorSpace = chosen.colorSpace;
        ci.imageExtent = ext;
        ci.imageArrayLayers = 1;
        ci.imageUsage = usage;
        ci.imageSharingMode = VK_SHARING_MODE_EXCLUSIVE;
        ci.preTransform = caps.currentTransform;
        ci.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
        ci.presentMode = to_vk(active);
        ci.clipped = VK_TRUE;
        ci.oldSwapchain = old;
        if (latency) latency->prepare_swapchain(&ci);
#ifdef _WIN32
        // borderless fullscreen stays a window: no exclusive mode behind our back, so switching away does not black the screen out
        VkSurfaceFullScreenExclusiveInfoEXT fse = {VK_STRUCTURE_TYPE_SURFACE_FULL_SCREEN_EXCLUSIVE_INFO_EXT};
        if (dev->features().full_screen_exclusive && platform::fullscreen_mode() != platform::FullscreenMode::Exclusive) {
            fse.fullScreenExclusive = VK_FULL_SCREEN_EXCLUSIVE_DISALLOWED_EXT;
            fse.pNext = const_cast<void*>(ci.pNext);
            ci.pNext = &fse;
        }
#endif
        extras::framegen_swapchain_reset();
        VkSwapchainKHR fresh = VK_NULL_HANDLE;
        VkResult r = vkCreateSwapchainKHR(vk(), &ci, nullptr, &fresh);
        if (r == VK_SUCCESS) vk_gauge_swapchains().add(1);
        destroy_targets();
        if (old) {   // under the queue lock: the Reflex calls (lowlat.cpp) read the handle under it, from other threads
            std::lock_guard<std::mutex> ql(dev->queue_mutex());
            if (latency) latency->swapchain_destroyed(old);
            vkDestroySwapchainKHR(vk(), old, nullptr);
            vk_gauge_swapchains().sub(1);
        }
        swapchain = VK_NULL_HANDLE;
        if (r != VK_SUCCESS) {
            if (r == VK_ERROR_SURFACE_LOST_KHR) surface_lost = true;
            NXLOG_E(kTag, "vkCreateSwapchainKHR failed (%d)", static_cast<int>(r));
            if (r == VK_ERROR_DEVICE_LOST) device_lost("vkCreateSwapchainKHR (swapchain rebuild)", r, st.frames);
            return false;
        }
        swapchain = fresh;
        set_kind(got, chosen.colorSpace, chosen.format);
        extent = ext;
        if (latency) latency->swapchain_created(swapchain);
        apply_hdr_metadata();
        uint32_t count = 0;
        vkGetSwapchainImagesKHR(vk(), swapchain, &count, nullptr);
        std::vector<VkImage> imgs(count);
        vkGetSwapchainImagesKHR(vk(), swapchain, &count, imgs.data());
        for (VkImage im : imgs) {
            Target t;
            t.image = im;
            VkImageViewCreateInfo vi = {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
            vi.image = im;
            vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
            vi.format = format;
            vi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            if (vkCreateImageView(vk(), &vi, nullptr, &t.view) != VK_SUCCESS) return false;
            vk_gauge_image_views().add(1);
            if (!create_semaphore(&t.render_done)) return false;
            targets.push_back(t);
        }
        dirty = false;
        st.swapchain_creates++;
        const VkPhysicalDeviceProperties& p = dev->properties();
        const bool requested_supported = std::find(supported_modes.begin(), supported_modes.end(), to_vk(requested)) != supported_modes.end();
        const bool immediate_supported = std::find(supported_modes.begin(), supported_modes.end(), to_vk(PresentMode::Immediate)) != supported_modes.end();
        const bool from_ini = present_mode_ini && requested == ini_present_mode;
        const bool guarded_fallback = active != requested && !from_ini &&
            present_guard_applies(guard, p.vendorID, static_cast<int>(p.deviceType)) &&
            ((requested == PresentMode::Immediate && requested_supported) ||
             (requested == PresentMode::Mailbox && !requested_supported && immediate_supported));
        const char* mode_note = active == requested ? ""
                                : guarded_fallback ? (requested == PresentMode::Immediate ? " (immediate avoided by the present-mode guard, issue #72)"
                                                                                         : " (immediate fallback avoided by the present-mode guard, issue #72)")
                                                   : " (requested mode not available)";
        NXLOG_I(kTag, "swapchain %ux%u, %u images, format %d, color space %d (%s), present mode %s%s", ext.width, ext.height, count, static_cast<int>(format),
                static_cast<int>(color_space), extras::output_kind_name(kind), present_mode_name(active), mode_note);
        {
            char c[512];
            std::snprintf(c, sizeof c,
                          "  GPU: %s (vendor 0x%04x, device 0x%04x, %s, driver 0x%08x, Vulkan %u.%u.%u)\n"
                          "  window: %s, swapchain %ux%u, %u images, present mode %s, output %s; swapchains made %llu\n",
                          p.deviceName, p.vendorID, p.deviceID,
                          p.deviceType == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU ? "integrated" : p.deviceType == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ? "discrete" : "other",
                          p.driverVersion, VK_API_VERSION_MAJOR(p.apiVersion), VK_API_VERSION_MINOR(p.apiVersion), VK_API_VERSION_PATCH(p.apiVersion),
                          window_mode_name(), ext.width, ext.height, count, present_mode_name(active), extras::output_kind_name(kind),
                          static_cast<unsigned long long>(st.swapchain_creates));
            std::lock_guard<std::mutex> lk(g_lost_ctx_mu);
            g_lost_ctx = c;
        }
        return true;
    }

    void read_timestamps(Slot& s) {
        if (!s.ts_pending) return;
        s.ts_pending = false;
        uint64_t ts[2] = {};
        if (vkGetQueryPoolResults(vk(), s.queries, 0, 2, sizeof ts, ts, sizeof(uint64_t), VK_QUERY_RESULT_64_BIT) != VK_SUCCESS) return;
        const uint32_t bits = 64;   // timestampValidBits is queried by the device; assume a full counter and mask below
        (void)bits;
        const double ms = static_cast<double>(ts[1] - ts[0]) * static_cast<double>(dev->timestamp_period_ns()) * 1e-6;
        if (ms < 0 || ms > 1000.0) return;
        st.gpu_ms_last = ms;
        st.gpu_ms_avg = st.gpu_ms_avg == 0 ? ms : st.gpu_ms_avg * 0.95 + ms * 0.05;
    }

    bool create_slots() {
        for (uint32_t i = 0; i < desc.frames_in_flight; ++i) {
            Slot s;
            VkCommandPoolCreateInfo pi = {VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
            pi.queueFamilyIndex = dev->queue_family();
            if (vkCreateCommandPool(vk(), &pi, nullptr, &s.pool) != VK_SUCCESS) return false;
            vk_gauge_command_pools().add(1);
            VkCommandBufferAllocateInfo ai = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
            ai.commandPool = s.pool;
            ai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
            ai.commandBufferCount = 1;
            if (vkAllocateCommandBuffers(vk(), &ai, &s.cmd) != VK_SUCCESS) return false;
            vk_gauge_command_buffers().add(1);
            VkFenceCreateInfo fi = {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
            fi.flags = VK_FENCE_CREATE_SIGNALED_BIT;
            if (vkCreateFence(vk(), &fi, nullptr, &s.fence) != VK_SUCCESS) return false;
            vk_gauge_fences().add(1);
            if (!create_semaphore(&s.acquire)) return false;
            if (dev->timestamps_supported()) {
                VkQueryPoolCreateInfo qi = {VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO};
                qi.queryType = VK_QUERY_TYPE_TIMESTAMP;
                qi.queryCount = 2;
                if (vkCreateQueryPool(vk(), &qi, nullptr, &s.queries) != VK_SUCCESS) return false;
                vk_gauge_query_pools().add(1);
            }
            slots.push_back(s);
        }
        return true;
    }

    // A slot whose present submission (and its stand-in) failed: its fence was reset and will never be signalled, its acquire semaphore
    // holds a signal nothing will wait for. Both are made again (the fence signalled), after the queue has gone idle.
    void reset_slot_sync(Slot& s) {
        dev->wait_idle();
        if (s.acquire) { vkDestroySemaphore(vk(), s.acquire, nullptr); vk_gauge_semaphores().sub(1); s.acquire = VK_NULL_HANDLE; }
        if (s.fence) { vkDestroyFence(vk(), s.fence, nullptr); vk_gauge_fences().sub(1); s.fence = VK_NULL_HANDLE; }
        VkFenceCreateInfo fi = {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        fi.flags = VK_FENCE_CREATE_SIGNALED_BIT;
        if (vkCreateFence(vk(), &fi, nullptr, &s.fence) == VK_SUCCESS) vk_gauge_fences().add(1);
        else s.fence = VK_NULL_HANDLE;
        if (!create_semaphore(&s.acquire)) s.acquire = VK_NULL_HANDLE;
        s.ts_pending = false;
        if (!s.fence || !s.acquire) NXLOG_E(kTag, "could not create the frame slot's sync objects again");
    }

    // begin_frame: a bounded wait (fence or image) timed out. The frame is skipped; several in a row rebuild the swapchain.
    void stalled(const char* what) {
        ++st.skipped;
        if (++stalls == 1 || stalls % 10 == 0)
            NXLOG_W(kTag, "%s not ready after %llu ms (%u in a row): frame skipped", what, static_cast<unsigned long long>(frame_wait_ns() / 1000000), stalls);
        if (stalls % kStallRecreate == 0) dirty = true;
    }

    // Destroys the swapchain and the per-swapchain image views/semaphores; frame slots and scene pipelines stay.
    void destroy_swapchain() {
        destroy_targets();
        extras::framegen_swapchain_reset();
        if (swapchain) {
            std::lock_guard<std::mutex> ql(dev->queue_mutex());
            if (latency) latency->swapchain_destroyed(swapchain);
            vkDestroySwapchainKHR(vk(), swapchain, nullptr);
            vk_gauge_swapchains().sub(1);
        }
        swapchain = VK_NULL_HANDLE;
        extent = {0, 0};
    }

    // Android background / detach: the native window is going away, so the swapchain must be gone before the surface.
    // Idempotent; requires that no frame is open (end_frame first if one is).
    void suspend_for_surface() {
        if (headless || surface_suspended) return;
        dev->wait_idle();
        destroy_swapchain();
        // Release the VkSurfaceKHR while the ANativeWindow is still valid: Android destroys the window while the app is in
        // the background, and the surface is made from that window. A surface-lost path may already have lost it.
        dev->release_surface();
        dirty = true;
        surface_suspended = true;
        surface_lost = false;
        NXLOG_I(kTag, "swapchain and surface released: app background or native surface gone");
    }

    // Android resume: wrap the new ANativeWindow in a fresh VkSurfaceKHR and let begin_frame rebuild the swapchain.
    bool resume_surface() {
        if (headless || !surface_suspended) return true;
        if (!platform::app_active() || !platform::surface_available()) return false;
        std::string why;
        if (!dev->recreate_surface(&why)) {
            if (resume_fail_logs++ % 30 == 0) NXLOG_W(kTag, "Vulkan surface recreation failed: %s", why.c_str());
            return false;
        }
        resume_fail_logs = 0;
        surface_suspended = false;
        surface_lost = false;
        dirty = true;
        int pw = static_cast<int>(headless_w), ph = static_cast<int>(headless_h);
        platform::pixel_size(&pw, &ph);
        last_px_w = pw;
        last_px_h = ph;
        NXLOG_I(kTag, "native surface recreated: rebuilding the swapchain at %dx%d", pw, ph);
        return true;
    }

    void destroy_all() {
        dev->wait_idle();
        probe_stop_join();
        for (auto& s : slots) {
            if (s.queries) { vkDestroyQueryPool(vk(), s.queries, nullptr); vk_gauge_query_pools().sub(1); }
            if (s.acquire) { vkDestroySemaphore(vk(), s.acquire, nullptr); vk_gauge_semaphores().sub(1); }
            if (s.fence) { vkDestroyFence(vk(), s.fence, nullptr); vk_gauge_fences().sub(1); }
            if (s.pool) {   // frees its command buffer
                vkDestroyCommandPool(vk(), s.pool, nullptr);
                vk_gauge_command_pools().sub(1);
                if (s.cmd) vk_gauge_command_buffers().sub(1);
            }
        }
        slots.clear();
        grade_destroy();
        destroy_swapchain();
    }
};

std::unique_ptr<Renderer> Renderer::create(Device& dev, const RendererDesc& desc_in, std::string* error) {
    std::unique_ptr<Renderer> r(new Renderer());
    r->impl_ = new Impl();
    Impl& s = *r->impl_;
    s.dev = &dev;
    s.desc = desc_in;
    s.desc.frames_in_flight = static_cast<uint32_t>(std::clamp<int64_t>(config_get_int("gfx", "frames_in_flight", desc_in.frames_in_flight), 1, 3));
    PresentMode pm = desc_in.present_mode;
    const std::string cfg_pm = config_get_str("gfx", "present_mode", "");
    if (!cfg_pm.empty()) {
        if (parse_present_mode(cfg_pm.c_str(), &pm)) {
            s.present_mode_ini = true;
            s.ini_present_mode = pm;
        } else
            NXLOG_W(kTag, "unknown [gfx] present_mode '%s'", cfg_pm.c_str());
    }
    s.guard = parse_present_guard(config_get_str("gfx", "present_guard", "auto").c_str());
    s.requested = pm;
    s.headless = dev.headless();
    s.headless_w = desc_in.headless_width;
    s.headless_h = desc_in.headless_height;
    s.decide_output();
    s.latency = std::make_unique<extras::LowLatency>(dev);
    extras::lowlat_set(s.latency.get());
    if (!s.create_slots()) {
        if (error) *error = "could not create the frame slots";
        return nullptr;
    }
    int pw = static_cast<int>(s.headless_w), ph = static_cast<int>(s.headless_h);
    if (!s.headless) platform::pixel_size(&pw, &ph);
    if (!s.headless && (!platform::app_active() || !platform::surface_available())) {
        s.surface_suspended = true;   // started in the background / before surfaceCreated: begin_frame resumes it
        s.dirty = true;
    } else if (!s.headless && (pw == 0 || ph == 0)) {
        s.dirty = true;   // created while minimised: the first begin_frame builds the swapchain
    } else if (!s.recreate(static_cast<uint32_t>(pw), static_cast<uint32_t>(ph))) {
        if (error) *error = "could not create the swapchain";
        return nullptr;
    }
    s.last_px_w = pw;
    s.last_px_h = ph;
    return r;
}

Renderer::~Renderer() {
    if (impl_) {
        impl_->destroy_all();
        delete impl_;
    }
}

bool Renderer::begin_frame(FrameInfo* out) {
    Impl& s = *impl_;
    if (s.in_frame) end_frame();   // a forgotten end_frame must not wedge the slot
    if (!s.headless) {
        if (s.surface_lost) {
            // The surface itself is unusable (VK_ERROR_SURFACE_LOST_KHR): drop the swapchain first, then rebuild the surface.
            s.dev->wait_idle();
            s.destroy_swapchain();
            s.dev->release_surface();
            s.surface_lost = false;
            s.surface_suspended = true;
            s.dirty = true;
        }
        if (!platform::app_active() || !platform::surface_available()) {
            s.suspend_for_surface();
            s.st.skipped++;
            return false;
        }
        if (s.surface_suspended && !s.resume_surface()) {
            s.st.skipped++;
            return false;
        }
    }
    int pw = static_cast<int>(s.headless_w), ph = static_cast<int>(s.headless_h);
    if (!s.headless) platform::pixel_size(&pw, &ph);
    if (!s.headless && (pw == 0 || ph == 0)) {
        s.st.skipped++;
        return false;
    }
    if (pw != s.last_px_w || ph != s.last_px_h) {
        s.dirty = true;
        s.last_px_w = pw;
        s.last_px_h = ph;
    }
    if (s.dirty && !s.recreate(static_cast<uint32_t>(pw), static_cast<uint32_t>(ph))) {
        s.st.skipped++;
        return false;
    }
    if (s.extent.width == 0 || s.extent.height == 0) {
        s.st.skipped++;
        return false;
    }

    if (s.kind != extras::OutputKind::Sdr8 && extras::hdr_state().metadata_serial != s.md_serial) s.apply_hdr_metadata();   // the game declared new levels

    Impl::Slot& slot = s.slots[s.cur_slot];
    if (!slot.fence || !slot.acquire) {   // a reset_slot_sync that could not make them again: try once more
        s.reset_slot_sync(slot);
        if (!slot.fence || !slot.acquire) {
            s.st.skipped++;
            return false;
        }
    }
    {
        VkResult fr = vkWaitForFences(s.vk(), 1, &slot.fence, VK_TRUE, frame_wait_ns());
        if (fr == VK_SUCCESS && forced_device_lost_frame() != 0 && s.st.frames >= forced_device_lost_frame())
            fr = VK_ERROR_DEVICE_LOST;   // #37 test hook: the same handling a real loss gets, including the stop
        if (fr == VK_TIMEOUT) {
            s.stalled("the previous frame on this slot (GPU)");
            return false;
        }
        if (fr == VK_ERROR_DEVICE_LOST) device_lost("vkWaitForFences (frame slot)", fr, s.st.frames);
        if (fr != VK_SUCCESS) NXLOG_E(kTag, "vkWaitForFences failed (%d)", static_cast<int>(fr));
    }
    s.read_timestamps(slot);

    uint32_t idx = 0;
    if (s.headless) {
        idx = static_cast<uint32_t>(s.frame_number % s.targets.size());
    } else {
        VkResult r = vkAcquireNextImageKHR(s.vk(), s.swapchain, frame_wait_ns(), slot.acquire, VK_NULL_HANDLE, &idx);
        if (r == VK_TIMEOUT || r == VK_NOT_READY) {
            s.stalled("a swapchain image");
            return false;
        }
        if (r == VK_ERROR_DEVICE_LOST) device_lost("vkAcquireNextImageKHR", r, s.st.frames);
        if (r == VK_ERROR_OUT_OF_DATE_KHR || r == VK_ERROR_SURFACE_LOST_KHR) {
            if (r == VK_ERROR_SURFACE_LOST_KHR) s.surface_lost = true;
            s.dirty = true;
            s.st.out_of_date++;
            s.st.skipped++;
            return false;
        }
        if (r == VK_SUBOPTIMAL_KHR) {
            s.dirty = true;     // finish this frame, rebuild before the next
            s.st.out_of_date++;
        } else if (r != VK_SUCCESS) {
            NXLOG_E(kTag, "vkAcquireNextImageKHR failed (%d)", static_cast<int>(r));
            s.st.skipped++;
            return false;
        }
    }
    s.stalls = 0;
    vkResetFences(s.vk(), 1, &slot.fence);
    vkResetCommandPool(s.vk(), slot.pool, 0);
    VkCommandBufferBeginInfo bi = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    vkBeginCommandBuffer(slot.cmd, &bi);
    if (slot.queries) {
        vkCmdResetQueryPool(slot.cmd, slot.queries, 0, 2);
        vkCmdWriteTimestamp2(slot.cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, slot.queries, 0);
    }
    Impl::Target& t = s.targets[idx];
    barrier(slot.cmd, t.image, kUndefined, kColorAtt);

    s.cur_image = idx;
    s.info = FrameInfo{slot.cmd, t.image, t.view, s.format, s.extent, s.cur_slot, idx, s.frame_number, s.kind != extras::OutputKind::Sdr8};
    s.in_frame = true;
    if (out) *out = s.info;
    return true;
}

void Renderer::end_frame(SubmitPrefix* prefix) {
    Impl& s = *impl_;
    if (!s.in_frame) return;
    s.in_frame = false;
    Impl::Slot& slot = s.slots[s.cur_slot];
    Impl::Target& t = s.targets[s.cur_image];
    // A capture requested before this frame began with include_overlay=false skips the overlay hook entirely, so the image
    // holds the game frame only. A clean request raised from inside the overlay hook is deferred to the next frame below:
    // this frame has already drawn the overlay into its image.
    const bool capture_was_pending = s.cap_pending.load(std::memory_order_acquire);
    const bool skip_overlay = capture_was_pending && !s.cap_include_overlay.load(std::memory_order_relaxed);
    if (s.overlay && !skip_overlay) s.overlay(s.info);
    if (!s.probe_parsed) {
        s.probe_parsed = true;
        const char* e = std::getenv("NXRT_FRAME_END_PROBE");
        s.probe_on = e && *e && std::strcmp(e, "0") != 0;
    }
    if (s.probe_on && s.probe) {
        const DepthAtFrameEnd d = nvn_depth_at_frame_end();
        FrameEndProbe p;
        p.frame_number = s.info.frame_number;
        p.width = s.info.extent.width;
        p.height = s.info.extent.height;
        p.color_format = static_cast<uint32_t>(s.info.format);
        p.hdr_output = s.info.hdr_output;
        p.depth_present = d.present;
        p.depth_format = d.format;
        p.depth_samples = d.samples;
        p.depth_width = d.width;
        p.depth_height = d.height;
        p.depth_layout = d.layout;
        p.depth_attachment_layout = d.attachment_layout;
        p.depth_bound = d.bound;
        s.probe(p);
    }
    if (!s.grade_parsed) s.grade_parse();
    {
        float pic[4] = {1, 1, 0, 1};
        bool graded = false;
        {
            std::lock_guard<std::mutex> lk(s.mod_grade_mu);
            if (s.mod_grade_active) {
                graded = true;
                for (int i = 0; i < 4; ++i) pic[i] = s.mod_grade_pic[i];
            }
        }
        if (!graded && s.grade_enabled) {
            graded = true;
            for (int i = 0; i < 4; ++i) pic[i] = s.grade_pic[i];
        }
        if (graded && s.kind == extras::OutputKind::Sdr8) s.grade_apply(slot.cmd, t, pic);
    }

    const uint32_t w = s.extent.width, h = s.extent.height;
    const uint32_t bpp = s.format == VK_FORMAT_R16G16B16A16_SFLOAT ? 8u : 4u;
    // A requested capture this frame cannot serve has to be resolved here. Left
    // pending it would keep capture_pending() set, so every later request is
    // refused as "already capturing", nxp.capture's id would stay pending for
    // good, and wait_screenshot_writes() would wait at exit for a write that will
    // never happen. Report it as failed and give the slot back, then let the hook
    // run last so the caller can queue the next capture.
    auto abandon_capture = [&s](const char* why) {
        const std::string path = s.cap_path;
        const bool requested = !path.empty();
        std::function<void(bool, const std::string&)> hook = s.cap_done;
        s.cap_pending.store(false, std::memory_order_relaxed);
        s.cap_include_overlay.store(true, std::memory_order_relaxed);
        s.cap_path.clear();
        s.cap_out = nullptr;
        s.cap_w = s.cap_h = nullptr;
        NXLOG_E(kTag, "%s", why);
        if (!requested) return;
        g_png_writes.fetch_sub(1);
        if (hook) hook(false, path);
    };
    bool requested = s.cap_pending.load(std::memory_order_acquire);
    if (requested && !capture_was_pending && !s.cap_include_overlay.load(std::memory_order_relaxed)) {
        requested = false;   // deferred clean capture: cap_pending stays set, the next frame skips the overlay and serves it
    }
    const bool capturing = requested && (s.headless || s.capture_supported);
    if (requested && !capturing) abandon_capture("screenshot skipped: the presented image cannot be read back");
    Buffer cap;
    if (capturing && s.dev->create_buffer(static_cast<VkDeviceSize>(w) * h * bpp, VK_BUFFER_USAGE_TRANSFER_DST_BIT, MemoryUse::Readback, &cap, "screenshot") != VK_SUCCESS)
        abandon_capture("screenshot buffer allocation failed");
    if (cap) {
        barrier(slot.cmd, t.image, kColorAtt, kTransferSrc);
        VkBufferImageCopy2 region = {VK_STRUCTURE_TYPE_BUFFER_IMAGE_COPY_2};
        region.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
        region.imageExtent = {w, h, 1};
        VkCopyImageToBufferInfo2 ci = {VK_STRUCTURE_TYPE_COPY_IMAGE_TO_BUFFER_INFO_2};
        ci.srcImage = t.image;
        ci.srcImageLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
        ci.dstBuffer = cap.buffer;
        ci.regionCount = 1;
        ci.pRegions = &region;
        vkCmdCopyImageToBuffer2(slot.cmd, &ci);
        VkMemoryBarrier2 mb = {VK_STRUCTURE_TYPE_MEMORY_BARRIER_2};
        mb.srcStageMask = VK_PIPELINE_STAGE_2_TRANSFER_BIT;
        mb.srcAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT;
        mb.dstStageMask = VK_PIPELINE_STAGE_2_HOST_BIT;
        mb.dstAccessMask = VK_ACCESS_2_HOST_READ_BIT;
        VkDependencyInfo di = {VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
        di.memoryBarrierCount = 1;
        di.pMemoryBarriers = &mb;
        vkCmdPipelineBarrier2(slot.cmd, &di);
        if (!s.headless) barrier(slot.cmd, t.image, kTransferSrc, extras::ffx_fg_owns_swapchain() ? kFfxPresent : kPresent);
    } else if (!s.headless) {
        barrier(slot.cmd, t.image, kColorAtt, extras::ffx_fg_owns_swapchain() ? kFfxPresent : kPresent);
    }
    if (slot.queries) {
        vkCmdWriteTimestamp2(slot.cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, slot.queries, 1);
        slot.ts_pending = true;
    }
    vkEndCommandBuffer(slot.cmd);

    VkSemaphoreSubmitInfo wait = {VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO};
    wait.semaphore = slot.acquire;
    wait.stageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT;
    VkSemaphoreSubmitInfo signal = {VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO};
    signal.semaphore = t.render_done;
    signal.stageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    // One submit info per frame command buffer plus the present's own. The batch is normally a frame's submissions, so keep the infos on
    // the stack; a larger one falls back to the heap. This runs on every presented frame.
    constexpr size_t kInlineSubmits = 64;
    const uint32_t submit_count = (prefix ? prefix->count : 0) + 1;
    std::array<VkCommandBufferSubmitInfo, kInlineSubmits> inline_cbs;   // every used entry is assigned below
    std::vector<VkCommandBufferSubmitInfo> heap_cbs;
    VkCommandBufferSubmitInfo* cbs = inline_cbs.data();
    if (submit_count > kInlineSubmits) {
        heap_cbs.resize(submit_count);
        cbs = heap_cbs.data();
    }
    for (uint32_t i = 0; prefix && i < prefix->count; i++)
        cbs[i] = VkCommandBufferSubmitInfo{VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO, nullptr, prefix->cmds[i]};
    cbs[submit_count - 1] = VkCommandBufferSubmitInfo{VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO, nullptr, slot.cmd};
    VkSubmitInfo2 si = {VK_STRUCTURE_TYPE_SUBMIT_INFO_2};
    si.commandBufferInfoCount = submit_count;
    si.pCommandBufferInfos = cbs;
    VkSemaphoreSubmitInfo signals[3] = {};
    if (!s.headless) {
        si.waitSemaphoreInfoCount = 1;
        si.pWaitSemaphoreInfos = &wait;
        signals[si.signalSemaphoreInfoCount++] = signal;
    }
    if (prefix && prefix->timeline) {
        VkSemaphoreSubmitInfo& tl = signals[si.signalSemaphoreInfoCount++];
        tl = {VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO};
        tl.semaphore = prefix->timeline;
        tl.value = prefix->value;
        tl.stageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
    }
    si.pSignalSemaphoreInfos = signals;
    // low latency markers go outside the queue lock (they take it themselves: the validation layer wants calls on one swapchain from different threads apart)
    uint64_t present_id = 0;
    uint64_t probe_value = 0;
    if (!s.headless && s.latency) {
        const uint64_t id = s.latency->present_begin();
        if (s.latency->enabled() && s.latency->backend() == extras::LowLatency::Backend::Reflex) present_id = id;
        s.probe_init();
        if (s.probe_sem) {
            probe_value = ++s.probe_next;
            s.probe_ids[probe_value % 256] = s.latency->present_sim_id();
            VkSemaphoreSubmitInfo& pr = signals[si.signalSemaphoreInfoCount++];
            pr = {VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO};
            pr.semaphore = s.probe_sem;
            pr.value = probe_value;
            pr.stageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
        }
    }
    bool present_ok = true;
    {
        std::lock_guard<std::mutex> lk(s.dev->queue_mutex());
        nxrt::hardening::breadcrumb_marker("present_submit");
        nxrt::hardening::note_submission("vkQueueSubmit2 (present)", s.st.frames, "swapchain image present");
        VkResult r = vkQueueSubmit2(s.dev->queue(), 1, &si, slot.fence);
        if (r != VK_SUCCESS) {
            NXLOG_E(kTag, "vkQueueSubmit2 failed (%d)", static_cast<int>(r));
            if (r == VK_ERROR_DEVICE_LOST) device_lost("vkQueueSubmit2 (present)", r, s.st.frames);
            // The fence was reset in begin_frame and the present below waits for render_done: an empty submission stands in (it waits
            // for the acquire and signals both), so neither the next begin_frame nor the present hangs on something never signalled.
            VkSubmitInfo2 stand = {VK_STRUCTURE_TYPE_SUBMIT_INFO_2};
            if (!s.headless) {
                stand.waitSemaphoreInfoCount = 1;
                stand.pWaitSemaphoreInfos = &wait;
                stand.signalSemaphoreInfoCount = 1;
                stand.pSignalSemaphoreInfos = &signal;
            }
            nxrt::hardening::note_submission("vkQueueSubmit2 (present stand-in)", s.st.frames, "empty stand-in submit");
            const VkResult r2 = vkQueueSubmit2(s.dev->queue(), 1, &stand, slot.fence);
            if (r2 == VK_ERROR_DEVICE_LOST) device_lost("vkQueueSubmit2 (present stand-in)", r2, s.st.frames);
            if (r2 != VK_SUCCESS) {
                NXLOG_E(kTag, "the stand-in submission failed too (%d): the frame is not presented, the slot's sync objects are made again",
                        static_cast<int>(r2));
                present_ok = false;
            }
        } else if (probe_value) {
            s.probe_published.store(probe_value);
        }
        if (prefix) prefix->submitted = r == VK_SUCCESS;
        if (!present_ok) {
            s.dirty = true;     // the acquired image is never presented: a new swapchain gives it back
            s.st.skipped++;
        } else if (!s.headless) {
            VkPresentInfoKHR pi = {VK_STRUCTURE_TYPE_PRESENT_INFO_KHR};
            pi.waitSemaphoreCount = 1;
            pi.pWaitSemaphores = &t.render_done;
            pi.swapchainCount = 1;
            pi.pSwapchains = &s.swapchain;
            pi.pImageIndices = &s.cur_image;
            VkPresentIdKHR pid = {VK_STRUCTURE_TYPE_PRESENT_ID_KHR};
            if (present_id) {
                pid.swapchainCount = 1;
                pid.pPresentIds = &present_id;
                pi.pNext = &pid;
            }
            r = vkQueuePresentKHR(s.dev->queue(), &pi);
            if (r == VK_SUCCESS || r == VK_SUBOPTIMAL_KHR) {
                // A present that failed is not a frame on the display: counting every call as a present made a black window
                // report 60 fps of presents while nothing reached the screen (presents_failed keeps the other results).
                s.st.presents++;
                if (r == VK_SUBOPTIMAL_KHR) {
                    s.dirty = true;     // finish this frame, rebuild before the next
                    s.st.out_of_date++;
                }
                if (!s.first_frame) {
                    s.first_frame = true;
                    // st.frames counts a frame when end_frame() returns, after this, so the frame being shown is the next number.
                    NXLOG_I(kTag, "first frame presented: %ux%u, format %d, present mode %s, frame %llu", s.extent.width, s.extent.height,
                            static_cast<int>(s.format), present_mode_name(s.active), static_cast<unsigned long long>(s.st.frames + 1));
                }
            } else {
                s.st.presents_failed++;
                if (r == VK_ERROR_DEVICE_LOST) {
                    device_lost("vkQueuePresentKHR", r, s.st.frames);
                } else if (r == VK_ERROR_OUT_OF_DATE_KHR || r == VK_ERROR_SURFACE_LOST_KHR) {
                    if (r == VK_ERROR_SURFACE_LOST_KHR) s.surface_lost = true;
                    s.dirty = true;
                    s.st.out_of_date++;
                    NXLOG_W(kTag, "vkQueuePresentKHR: %s, the swapchain is rebuilt", r == VK_ERROR_SURFACE_LOST_KHR ? "surface lost" : "out of date");
                } else {
                    NXLOG_E(kTag, "vkQueuePresentKHR failed (%d)", static_cast<int>(r));
                }
            }
        }
    }
    if (!present_ok) s.reset_slot_sync(slot);   // outside the queue lock: it waits for the queue to go idle
    if (!s.headless && s.latency) s.latency->present_end();
    s.st.frames++;
    s.frame_number++;
    {   // [gfx] log_fps: one line per second with the presented frame rate and the GPU time of the present command buffer (output pass, FSR 1).
        // On by default: the launcher reads `gfx: fps` from this line for the game window's title bar.
        static const bool log_fps = config_get_bool("gfx", "log_fps", true);
        static uint64_t last_ns = 0, last_presents = 0, last_fg_total = 0;
        if (log_fps) {
            const uint64_t now = static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now().time_since_epoch()).count());
            if (now - last_ns >= 1000000000ull) {
                // With FSR 3 frame generation the FFX swapchain counts what is actually shown (60 game + 60 generated = 120); otherwise
                // the renderer's own present count is the same as the game's. The first FFX tick only sets the baseline.
                const uint64_t fg_total = extras::ffx_fg_present_count();
                const bool fg = fg_total > 0;
                // A headless frame goes to the offscreen ring, not to a swapchain, so st.presents stays 0 there; its completed frame is
                // the present this line reports. Otherwise the count is the renderer's own swapchain presents.
                const uint64_t current = fg ? fg_total : (s.headless ? s.st.frames : s.st.presents);
                if (last_ns) {
                    if (!fg || last_fg_total) {
                        const uint64_t previous = fg ? last_fg_total : last_presents;
                        if (current >= previous) {
                            const double fps = static_cast<double>(current - previous) * 1e9 / static_cast<double>(now - last_ns);
                            NXLOG_I(kTag, "fps %.1f, present pass GPU %.3f ms avg", fps, s.st.gpu_ms_avg);
                            // The title is written by the launcher from this line (ingame::refresh_title). Do
                            // not call the windowing API from the present thread: SDL_SetWindowTitle can wait
                            // on the main thread and freeze presentation.
                        }
                    }
                }
                last_ns = now;
                last_presents = fg ? s.st.presents : current;   // the same counter the next line reports
                last_fg_total = fg ? fg_total : 0;
            }
        }
    }
    s.cur_slot = (s.cur_slot + 1) % static_cast<uint32_t>(s.slots.size());

    if (cap) {
        vkWaitForFences(s.vk(), 1, &slot.fence, VK_TRUE, UINT64_MAX);
        std::vector<uint8_t> raw(static_cast<size_t>(w) * h * bpp);
        s.dev->invalidate_buffer(cap);
        std::memcpy(raw.data(), cap.mapped, raw.size());
        s.dev->destroy_buffer(cap);
        std::vector<uint8_t> px;
        if (s.kind != extras::OutputKind::Sdr8) {
            // HDR: the PNG is the picture clipped to SDR (paper white = 1.0); next to it a false-colour map of the brightness above paper white and a
            // PFM with the scene-linear values (1.0 = paper white), and the statistics in the log.
            const extras::HdrState hs = extras::hdr_state();
            const extras::CaptureFormat cf = s.format == VK_FORMAT_R16G16B16A16_SFLOAT ? extras::CaptureFormat::Rgba16F
                                           : s.format == VK_FORMAT_A2R10G10B10_UNORM_PACK32 ? extras::CaptureFormat::A2R10G10B10 : extras::CaptureFormat::A2B10G10R10;
            std::vector<float> lin;
            std::vector<uint8_t> map;
            extras::HdrCaptureStats cs;
            if (extras::decode_hdr_capture(cf, raw.data(), w, h, hs.paper_white_nits, &lin, &px, &map, &cs)) {
                if (!s.cap_path.empty()) {
                    std::string base = s.cap_path;
                    if (base.size() > 4 && base.compare(base.size() - 4, 4, ".png") == 0) base.resize(base.size() - 4);
                    save_png_rgba(base + ".hdrmap.png", map.data(), w, h);
                    extras::write_pfm(base + ".pfm", lin, w, h, hs.paper_white_nits / 100.0f);
                    NXLOG_I(kTag, "HDR screenshot: %s (paper white %.0f nits, peak %.0f)", extras::capture_stats_line(cs).c_str(), hs.paper_white_nits, hs.peak_nits);
                }
            } else {
                px.assign(static_cast<size_t>(w) * h * 4, 0);
            }
        } else {
            px = std::move(raw);
            if (s.format == VK_FORMAT_B8G8R8A8_UNORM || s.format == VK_FORMAT_B8G8R8A8_SRGB)
                for (size_t i = 0; i < px.size(); i += 4) std::swap(px[i], px[i + 2]);
            for (size_t i = 3; i < px.size(); i += 4) px[i] = 255;
        }
        if (!s.cap_path.empty()) {
            // the PNG encode takes seconds: write it on a worker so the frame is not held up (wait_screenshot_writes before exit)
            auto done_hook = s.cap_done;   // copied: the worker outlives this frame
            std::thread([path = s.cap_path, data = s.cap_out ? px : std::move(px), w, h, done_hook = std::move(done_hook)]() {
                const bool ok = save_png_rgba(path, data.data(), w, h);
                if (ok) NXLOG_I(kTag, "screenshot %ux%u written to %s", w, h, path.c_str());
                g_png_writes.fetch_sub(1);
                if (done_hook) done_hook(ok, path);   // last: the caller may queue the next capture here
            }).detach();
        }
        if (s.cap_out) *s.cap_out = std::move(px);
        if (s.cap_w) *s.cap_w = w;
        if (s.cap_h) *s.cap_h = h;
        s.cap_pending.store(false, std::memory_order_relaxed);
        s.cap_include_overlay.store(true, std::memory_order_relaxed);
        s.cap_path.clear();
        s.cap_out = nullptr;
        s.cap_w = s.cap_h = nullptr;
        s.st.screenshots++;
    }
}

void Renderer::set_overlay_hook(std::function<void(const FrameInfo&)> hook) { impl_->overlay = std::move(hook); }

bool Renderer::set_present_mode(PresentMode m) {
    Impl& s = *impl_;
    s.requested = m;
    // Not an explicit override: the Display page's vsync-off choice still goes through the Intel guard in resolve(). Only a
    // [gfx] present_mode entry (or NXRT_GFX_PRESENT_MODE) that names this same mode forces a mode by name.
    int pw = static_cast<int>(s.headless_w), ph = static_cast<int>(s.headless_h);
    if (!s.headless) platform::pixel_size(&pw, &ph);
    if (!s.headless && (pw == 0 || ph == 0)) {   // minimised: applied when the window is back
        s.dirty = true;
        return true;
    }
    return s.recreate(static_cast<uint32_t>(pw), static_cast<uint32_t>(ph));
}

PresentMode Renderer::requested_present_mode() const { return impl_->requested; }
PresentMode Renderer::present_mode() const { return impl_->active; }

bool Renderer::present_mode_supported(PresentMode m) const {
    if (impl_->headless) return true;
    return std::find(impl_->supported_modes.begin(), impl_->supported_modes.end(), to_vk(m)) != impl_->supported_modes.end();
}

void Renderer::suspend_surface() {
    Impl& s = *impl_;
    if (s.in_frame) end_frame();   // normally called between frames; never leave a half-recorded frame on a released swapchain
    s.suspend_for_surface();
}

bool Renderer::surface_suspended() const { return impl_->surface_suspended; }

bool Renderer::resize_headless(uint32_t w, uint32_t h) {
    Impl& s = *impl_;
    if (!s.headless || !w || !h) return false;
    s.headless_w = w;
    s.headless_h = h;
    s.dirty = true;
    return true;
}

extras::OutputKind Renderer::output_kind() const { return impl_->kind; }
VkColorSpaceKHR Renderer::color_space() const { return impl_->color_space; }
uint32_t Renderer::format_serial() const { return impl_->format_serial; }
VkSwapchainKHR Renderer::swapchain() const { return impl_->swapchain; }
extras::LowLatency* Renderer::low_latency() { return impl_->latency.get(); }

VkExtent2D Renderer::extent() const { return impl_->extent; }
VkFormat Renderer::format() const { return impl_->format; }
uint32_t Renderer::image_count() const { return static_cast<uint32_t>(impl_->targets.size()); }
uint32_t Renderer::frames_in_flight() const { return impl_->desc.frames_in_flight; }
Device& Renderer::device() { return *impl_->dev; }

bool Renderer::headless() const { return impl_->headless; }

void Renderer::set_frame_grade(bool active, float contrast, float saturation, float black, float gamma) {
    Impl& s = *impl_;
    std::lock_guard<std::mutex> lk(s.mod_grade_mu);
    s.mod_grade_active = active;
    s.mod_grade_pic[0] = std::clamp(contrast, 0.0f, 4.0f);
    s.mod_grade_pic[1] = std::clamp(saturation, 0.0f, 4.0f);
    s.mod_grade_pic[2] = std::clamp(black, -0.5f, 0.5f);
    s.mod_grade_pic[3] = std::clamp(gamma, 0.2f, 5.0f);
}

void Renderer::request_screenshot(const std::string& png_path, bool include_overlay) {
    g_png_writes.fetch_add(1);   // until the worker has written the file (wait_screenshot_writes)
    impl_->cap_path = png_path;
    impl_->cap_include_overlay.store(include_overlay, std::memory_order_relaxed);
    impl_->cap_pending.store(true, std::memory_order_release);   // after the path is set: end_frame reads the path once it sees the flag
}

void Renderer::capture_next_frame(std::vector<uint8_t>* rgba, uint32_t* width, uint32_t* height, bool include_overlay) {
    impl_->cap_out = rgba;
    impl_->cap_w = width;
    impl_->cap_h = height;
    impl_->cap_include_overlay.store(include_overlay, std::memory_order_relaxed);
    impl_->cap_pending.store(true, std::memory_order_release);
}

bool Renderer::capture_pending() const { return impl_->cap_pending.load(std::memory_order_relaxed); }

void Renderer::set_capture_done_hook(std::function<void(bool, const std::string&)> hook) { impl_->cap_done = std::move(hook); }

void Renderer::set_frame_end_probe(std::function<void(const FrameEndProbe&)> probe) { impl_->probe = std::move(probe); }

RendererStats Renderer::stats() const { return impl_->st; }
void Renderer::wait_idle() { impl_->dev->wait_idle(); }

}  // namespace nxrt::gfx
