// SPDX-License-Identifier: GPL-3.0-or-later
// AMD FSR 4 / 3 through the FidelityFX API (temporal.h). The Vulkan DLLs are loaded at run time (ffx_files.h: the FSR SDK v2.4.0
// amd_fidelityfx_upscaler_vk.dll, through amd_fidelityfx_loader_vk.dll when it sits beside it, or the v1.1.4 amd_fidelityfx_vk.dll; MIT,
// signed by AMD). FSR 4 and FSR 3 are providers in the same DLL: [upscale] mode = fsr4 asks for FSR 4.1.2 and pins it
// when the provider lists it (falling back to the newest listed provider otherwise). Every other mode asks for FSR 3 and
// pins it; FSR 4 is never selected just because the SDK's newest provider is 4.x.
#include <windows.h>

#include <atomic>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <string>
#include <vector>

#include "extras/ffx_device_proc.h"
#include "extras/ffx_files.h"
#include "extras/ffx_provider_select.h"
#include "extras/temporal.h"
#include "nxrt/extras.h"
#include "nxrt/gfx.h"
#include "nxrt/log.h"

#include "../../../third_party/amd_ffx_api/api/include/ffx_api.h"
#include "../../../third_party/amd_ffx_api/api/include/ffx_api_types.h"
#include "../../../third_party/amd_ffx_api/api/include/vk/ffx_api_vk.h"
#include "../../../third_party/amd_ffx_api/upscalers/include/ffx_upscale.h"

namespace nxrt::extras {
namespace {

constexpr const char* kTag = "fsr3";

// Whether the current context runs an FSR 4 provider (FSR 4.1.2) rather than FSR 3.1. Written on the render thread when a context is made
// and read by the F1 menu's live state, so it is atomic.
std::atomic<bool> g_fsr4{false};

void on_message(uint32_t type, const wchar_t* msg) {
    char buf[512];
    WideCharToMultiByte(CP_UTF8, 0, msg ? msg : L"", -1, buf, sizeof buf, nullptr, nullptr);
    if (type == FFX_API_MESSAGE_TYPE_ERROR) NXLOG_E(kTag, "%s", buf);
    else NXLOG_W(kTag, "%s", buf);
}

// The shared KHR-alias resolver (ffx_device_proc.h), with a miss logged under this module's tag.
VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL device_proc(VkDevice d, const char* name) { return ffx_device_proc(d, name, kTag); }

FfxApiResource resource(const TemporalImage& t, uint32_t state, uint32_t usage) {
    FfxApiResource r = {};
    r.resource = reinterpret_cast<void*>(t.image);
    r.state = state;
    r.description.type = FFX_API_RESOURCE_TYPE_TEXTURE2D;
    r.description.format = t.format == VK_FORMAT_R16G16B16A16_SFLOAT ? FFX_API_SURFACE_FORMAT_R16G16B16A16_FLOAT
                         : t.format == VK_FORMAT_R16G16_SFLOAT     ? FFX_API_SURFACE_FORMAT_R16G16_FLOAT
                         : t.format == VK_FORMAT_R32_SFLOAT        ? FFX_API_SURFACE_FORMAT_R32_FLOAT
                                                                   : FFX_API_SURFACE_FORMAT_UNKNOWN;
    r.description.width = t.width;
    r.description.height = t.height;
    r.description.depth = 1;
    r.description.mipCount = 1;
    r.description.flags = FFX_API_RESOURCE_FLAGS_NONE;
    r.description.usage = usage;
    return r;
}

using Version = ffx_select::Version;

// The providers the SDK 2.4 DLL lists for a device. A version query is a null-context query; the device context is
// the same one the Vulkan backend receives.
std::vector<Version> query_versions_raw(PfnFfxQuery query, const VkDeviceContext& dc) {
    std::vector<Version> versions;
    if (!query) return versions;
    ffxQueryDescGetVersions q = {};
    q.header.type = FFX_API_QUERY_DESC_TYPE_GET_VERSIONS;
    q.createDescType = FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE;
    q.device = const_cast<VkDeviceContext*>(&dc);
    uint64_t count = 0;
    q.outputCount = &count;
    if (query(nullptr, &q.header) != FFX_API_RETURN_OK || count == 0) return versions;
    if (count > 64) count = 64;
    std::vector<uint64_t> ids(count);
    std::vector<const char*> names(count, nullptr);
    uint64_t got = count;
    q.outputCount = &got;
    q.versionIds = ids.data();
    q.versionNames = names.data();
    if (query(nullptr, &q.header) != FFX_API_RETURN_OK) return versions;
    for (uint64_t i = 0; i < got; ++i) {
        const std::string name = names[i] ? names[i] : "";   // copy: the SDK may reuse its name storage
        versions.push_back(Version{ids[i], name});
    }
    return versions;
}

// The provider's version names are "4.1.2" / "3.1.6" (FSR 4.1.2, FSR 3.1.6); some builds add the prefix already.
std::string fsr_label(const std::string& name) {
    if (name.empty()) return {};
    if (name.rfind("FSR", 0) == 0) return name;
    return "FSR " + name;
}

// The provider the FidelityFX path falls back to when FSR 4 is not listed: the FSR 3 provider the selector would pin
// for every other mode (empty when the list has no other usable provider).
std::string fallback_label(const std::vector<Version>& versions) {
    const ffx_select::Choice c = ffx_select::choose(versions, false);
    return c.kind == ffx_select::Choice::Kind::Pinned ? fsr_label(c.name) : std::string();
}

void note_fsr4_available(const std::string& provider) {
    Fsr4Capability cap;
    cap.checked = true;
    cap.available = true;
    cap.provider = provider;
    temporal_ffx_set_fsr4_capability(cap);
}

class Ffx final : public TemporalBackend {
public:
    const char* name() const override { return version_.empty() ? "FSR" : version_.c_str(); }

    bool load(gfx::Device& dev) {
        dev_ = &dev;
        const FfxFind found = ffx_find_upscaler();
        const std::wstring& path = found.dll;
        if (path.empty()) {
            NXLOG_W(kTag, "FSR upscaling is not available: %s. Put AMD's DLLs in upscalers\\fsr next to the launcher (the release package has "
                          "them there) or name their folder in [upscale] fsr_dll; the built-in upscaler is used", found.missing.c_str());
            return false;
        }
        mod_ = LoadLibraryW(path.c_str());
        if (!mod_) {
            NXLOG_E(kTag, "LoadLibrary of %s failed (error %lu): the built-in upscaler is used", ffx_narrow(path).c_str(), GetLastError());
            return false;
        }
        create_ = reinterpret_cast<PfnFfxCreateContext>(GetProcAddress(mod_, "ffxCreateContext"));
        destroy_ = reinterpret_cast<PfnFfxDestroyContext>(GetProcAddress(mod_, "ffxDestroyContext"));
        query_ = reinterpret_cast<PfnFfxQuery>(GetProcAddress(mod_, "ffxQuery"));
        dispatch_ = reinterpret_cast<PfnFfxDispatch>(GetProcAddress(mod_, "ffxDispatch"));
        if (!create_ || !destroy_ || !query_ || !dispatch_) {
            NXLOG_E(kTag, "the DLL does not export the FidelityFX API");
            return false;
        }
        modern_ = found.version == "v2.4.0";
        NXLOG_I(kTag, "FidelityFX API loaded from %s (FidelityFX SDK %s files; FSR 4/3 provider selection is %s)", ffx_narrow(path).c_str(),
                found.version.c_str(), modern_ ? "on" : "not available in this DLL");
        return true;
    }

    bool evaluate(VkCommandBuffer cb, const TemporalFrame& f) override {
        const UpscaleMode mode = upscale_mode();
        if (failed_) {
            // A failure belongs to the mode that was tried (for example FSR 4 refused because the provider lists only
            // FSR 4 while the mode is not fsr4). A live mode change in F1 gets a fresh attempt.
            if (failed_mode_ == mode) return false;
            failed_ = false;
        }
        if (!ctx_ || made_mode_ != mode || f.render.width > max_render_.width || f.render.height > max_render_.height ||
            f.out.width != max_out_.width || f.out.height != max_out_.height) {
            if (!make(f.render, f.out)) {
                failed_ = true;
                failed_mode_ = mode;
                return false;
            }
        }
        ffxDispatchDescUpscale d = {};
        d.header.type = FFX_API_DISPATCH_DESC_TYPE_UPSCALE;
        d.commandList = reinterpret_cast<void*>(cb);
        d.color = resource(f.color, FFX_API_RESOURCE_STATE_UNORDERED_ACCESS, FFX_API_RESOURCE_USAGE_UAV);
        d.depth = resource(f.depth, FFX_API_RESOURCE_STATE_UNORDERED_ACCESS, FFX_API_RESOURCE_USAGE_UAV);
        d.motionVectors = resource(f.motion, FFX_API_RESOURCE_STATE_UNORDERED_ACCESS, FFX_API_RESOURCE_USAGE_UAV);
        d.output = resource(f.output, FFX_API_RESOURCE_STATE_UNORDERED_ACCESS, FFX_API_RESOURCE_USAGE_UAV);
        d.jitterOffset = {f.jitter_px[0], f.jitter_px[1]};
        d.motionVectorScale = {f.mv_scale[0], f.mv_scale[1]};
        d.renderSize = {f.render.width, f.render.height};
        d.upscaleSize = {f.out.width, f.out.height};
        d.enableSharpening = f.sharpness > 0.0f;
        d.sharpness = f.sharpness;
        d.frameTimeDelta = f.frame_ms;
        d.preExposure = 1.0f;
        d.reset = f.reset;
        d.cameraNear = f.near_z;   // FSR orders near / far itself from the inverted-depth flag
        d.cameraFar = f.far_z;
        d.cameraFovAngleVertical = f.fov_y;
        d.viewSpaceToMetersFactor = 1.0f;
        const ffxReturnCode_t r = dispatch_(&ctx_, &d.header);
        if (r != FFX_API_RETURN_OK) {
            NXLOG_E(kTag, "ffxDispatch failed (%u): FSR off", r);
            failed_ = true;
            failed_mode_ = mode;
            return false;
        }
        return true;
    }

private:
    // The providers the SDK 2.4 DLL offers for this device, logged once when the first context is made.
    std::vector<Version> query_versions(const VkDeviceContext& dc, bool log) {
        if (!modern_ || !query_) return {};
        const std::vector<Version> versions = query_versions_raw(query_, dc);
        if (log)
            for (const Version& v : versions)
                NXLOG_I(kTag, "FidelityFX provider: %s (version id %llu)", v.name.c_str(), static_cast<unsigned long long>(v.id));
        return versions;
    }

    bool make(VkExtent2D render, VkExtent2D out) {
        if (ctx_) {
            dev_->wait_idle();
            destroy_(&ctx_, nullptr);
            ctx_ = nullptr;
        }
        version_.clear();
        g_fsr4.store(false, std::memory_order_relaxed);
        VkDeviceContext dc = {};
        dc.vkDevice = dev_->device();
        dc.vkPhysicalDevice = dev_->physical();
        dc.vkDeviceProcAddr = &device_proc;

        ffxCreateBackendVKDesc be = {};
        be.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK;
        be.deviceContext = dc;
        ffxCreateContextDescUpscale cd = {};
        cd.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE;
        cd.header.pNext = &be.header;
        cd.flags = FFX_UPSCALE_ENABLE_HIGH_DYNAMIC_RANGE | FFX_UPSCALE_ENABLE_DEPTH_INVERTED | FFX_UPSCALE_ENABLE_AUTO_EXPOSURE;
        cd.maxRenderSize = {render.width, render.height};
        cd.maxUpscaleSize = {out.width, out.height};
        cd.fpMessage = &on_message;

        // FSR 4 and FSR 3 live in the same SDK 2.4 DLL, and without an override the newest provider wins. Only
        // [upscale] mode = fsr4 may run FSR 4: every other mode pins FSR 3 (or the newest non-FSR 4 provider) and
        // refuses a context that reports FSR 4. A requested FSR 4 that the driver does not list falls back to the
        // newest provider it does list, which is FSR 3.1 on older Radeon GPUs.
        const UpscaleMode want = upscale_mode();
        const bool wants_fsr4 = want == UpscaleMode::Fsr4;
        const char* wanted = wants_fsr4 ? "FSR 4" : "FSR 3";
        bool pinned = false;
        uint64_t version_id = 0;
        static bool logged_versions = false;
        if (modern_) {
            const std::vector<Version> versions = query_versions(dc, !logged_versions);
            logged_versions = true;
            const ffx_select::Choice choice = ffx_select::choose(versions, wants_fsr4);
            if (choice.kind == ffx_select::Choice::Kind::Pinned) {
                pinned = true;
                version_id = choice.id;
                NXLOG_I(kTag, "%s selected: %s (version id %llu%s)", wanted, choice.name.c_str(), static_cast<unsigned long long>(version_id),
                        wants_fsr4 ? "" : "; Upscaling mode is not fsr4");
            } else if (choice.kind == ffx_select::Choice::Kind::FallbackNewest) {
                NXLOG_W(kTag, "the FidelityFX provider lists no FSR 4 version on this GPU/driver: FSR 4.1.2 is unavailable and the newest listed provider (FSR 3.1) is used");
                temporal_ffx_note_fsr4_unavailable("The FidelityFX provider does not list FSR 4.1.2 for this GPU/driver.", fallback_label(versions));
            } else if (choice.kind == ffx_select::Choice::Kind::RejectOnlyFsr4) {
                NXLOG_W(kTag, "the FidelityFX provider lists only FSR 4 (%s), but the Upscaling mode is not fsr4: FSR 4 does not run and the built-in upscaler is used",
                        choice.name.c_str());
                return false;
            }
        }

        ffxCreateContextDescUpscaleVersion vd = {};
        ffxOverrideVersion ov = {};
        if (pinned) {
            vd.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION;
            vd.version = FFX_UPSCALER_VERSION;
            ov.header.type = FFX_API_DESC_TYPE_OVERRIDE_VERSION;
            ov.versionId = version_id;
            cd.header.pNext = &vd.header;
            vd.header.pNext = &ov.header;
            ov.header.pNext = &be.header;
        }

        ffxReturnCode_t r = create_(&ctx_, &cd.header, nullptr);
        uint32_t refused_code = 0;
        if (r != FFX_API_RETURN_OK && pinned) {
            if (wants_fsr4) {
                NXLOG_W(kTag, "the %s context was refused (%u): the provider's default is used", wanted, r);
                refused_code = static_cast<uint32_t>(r);
                pinned = false;
                ctx_ = nullptr;
                cd.header.pNext = &be.header;
                r = create_(&ctx_, &cd.header, nullptr);
            } else {
                NXLOG_W(kTag, "the %s context was refused (%u): FSR 4 is not requested, so no unpinned fallback is tried", wanted, r);
                ctx_ = nullptr;
            }
        }
        if (r != FFX_API_RETURN_OK) {   // the v1.1.4 DLL knows only the older backend descriptor
            ffxCreateBackendVKDesc_DEPRECATED old = {};
            old.header.type = FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_VK_DEPRECATED;
            old.vkDevice = dev_->device();
            old.vkPhysicalDevice = dev_->physical();
            old.vkDeviceProcAddr = &device_proc;
            cd.header.pNext = &old.header;
            ctx_ = nullptr;
            r = create_(&ctx_, &cd.header, nullptr);
        }
        if (r != FFX_API_RETURN_OK) {
            NXLOG_E(kTag, "ffxCreateContext (upscale %ux%u -> %ux%u) failed (%u): FSR off", render.width, render.height, out.width, out.height, r);
            ctx_ = nullptr;
            return false;
        }
        max_render_ = render;
        max_out_ = out;
        made_mode_ = want;
        ffxQueryGetProviderVersion pv = {};
        pv.header.type = FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION;
        if (query_(&ctx_, &pv.header) == FFX_API_RETURN_OK && pv.versionName) version_ = std::string("FSR ") + pv.versionName;
        const bool is_fsr4 = version_.find("FSR 4") != std::string::npos || version_.find(" 4.") != std::string::npos;
        if (wants_fsr4) {
            if (is_fsr4) {
                note_fsr4_available(version_.empty() ? "FSR 4" : version_);
            } else if (refused_code) {
                temporal_ffx_note_fsr4_unavailable("The FidelityFX provider refused the FSR 4.1.2 context (code " + std::to_string(refused_code) + "); " +
                                                       (version_.empty() ? std::string("FSR 3.1") : fsr_label(version_)) + " runs instead.",
                                                   fsr_label(version_));
            } else {
                temporal_ffx_note_fsr4_unavailable("The FidelityFX provider returned " + (version_.empty() ? std::string("no named version") : fsr_label(version_)) +
                                                       " instead of FSR 4.1.2 on this GPU/driver.",
                                                   fsr_label(version_));
            }
        }
        if (modern_ && !wants_fsr4 && (is_fsr4 || version_.empty())) {
            NXLOG_W(kTag, "%s, but the Upscaling mode is not fsr4: FSR 4 does not run and the built-in upscaler is used",
                    version_.empty() ? "the FidelityFX provider did not name its version" : version_.c_str());
            dev_->wait_idle();
            destroy_(&ctx_, nullptr);
            ctx_ = nullptr;
            version_.clear();
            g_fsr4.store(false, std::memory_order_relaxed);
            return false;
        }
        g_fsr4.store(is_fsr4, std::memory_order_relaxed);
        NXLOG_I(kTag, "context made: %s, %ux%u -> %ux%u, HDR, inverted depth, auto exposure%s", name(), render.width, render.height, out.width, out.height,
                pinned ? " (pinned)" : "");
        return true;
    }

    gfx::Device* dev_ = nullptr;
    HMODULE mod_ = nullptr;
    PfnFfxCreateContext create_ = nullptr;
    PfnFfxDestroyContext destroy_ = nullptr;
    PfnFfxQuery query_ = nullptr;
    PfnFfxDispatch dispatch_ = nullptr;
    ffxContext ctx_ = nullptr;
    VkExtent2D max_render_ = {}, max_out_ = {};
    std::string version_;
    UpscaleMode made_mode_ = UpscaleMode::Off;
    UpscaleMode failed_mode_ = UpscaleMode::Off;
    bool modern_ = false;
    bool failed_ = false;
};

}  // namespace

void temporal_ffx_probe_device(void* gfx_device) {
    if (!gfx_device) return;
    static std::mutex mu;
    static void* probed = nullptr;
    std::lock_guard<std::mutex> lk(mu);
    if (probed == gfx_device && temporal_ffx_fsr4_capability().checked) return;
    gfx::Device* dev = static_cast<gfx::Device*>(gfx_device);
    const std::string gpu = !dev->gpu().name.empty() ? dev->gpu().name
                             : dev->properties().deviceName[0] ? dev->properties().deviceName
                                                              : std::string("this GPU");
    const auto unavailable = [&](const std::string& reason, const std::string& fallback) {
        Fsr4Capability cap;
        cap.checked = true;
        cap.available = false;
        cap.fallback = fallback;
        cap.reason = reason;
        temporal_ffx_set_fsr4_capability(cap);
        NXLOG_I(kTag, "FSR 4 capability on %s: unavailable (%s)", gpu.c_str(), reason.c_str());
        probed = gfx_device;
    };
    const FfxFind found = ffx_find_upscaler();
    if (found.dll.empty()) {
        unavailable("The AMD FidelityFX SDK 2.4 Vulkan DLLs (amd_fidelityfx_upscaler_vk.dll with amd_fidelityfx_loader_vk.dll) are not installed.",
                    {});
        return;
    }
    if (found.version != "v2.4.0") {
        unavailable("The installed FidelityFX DLL is " + found.version + ", which offers FSR 3.1 only; FSR 4 needs the SDK 2.4 upscaler.", "FSR 3.1");
        return;
    }
    HMODULE mod = LoadLibraryW(found.dll.c_str());
    if (!mod) {
        unavailable("The FidelityFX DLL could not be loaded (Windows error " + std::to_string(GetLastError()) + ").", {});
        return;
    }
    const PfnFfxQuery query = reinterpret_cast<PfnFfxQuery>(GetProcAddress(mod, "ffxQuery"));
    if (!query) {
        unavailable("The loaded FidelityFX DLL does not export the FidelityFX query API.", {});
        return;
    }
    VkDeviceContext dc = {};
    dc.vkDevice = dev->device();
    dc.vkPhysicalDevice = dev->physical();
    dc.vkDeviceProcAddr = &device_proc;
    const std::vector<Version> versions = query_versions_raw(query, dc);
    const ffx_select::Choice choice = ffx_select::choose(versions, true);
    if (choice.kind == ffx_select::Choice::Kind::Pinned) {
        Fsr4Capability cap;
        cap.checked = true;
        cap.available = true;
        cap.provider = fsr_label(choice.name);
        temporal_ffx_set_fsr4_capability(cap);
        NXLOG_I(kTag, "FSR 4 capability on %s: available (%s)", gpu.c_str(), cap.provider.c_str());
        probed = gfx_device;
        return;
    }
    std::string listed;
    for (const Version& v : versions) listed += (listed.empty() ? "" : ", ") + v.name;
    if (versions.empty())
        unavailable("The FidelityFX provider did not list any upscaler version for " + gpu + ".", {});
    else
        unavailable("The FidelityFX provider on " + gpu + " offers FSR " + listed + ", not FSR 4.1.2.", fallback_label(versions));
}

bool temporal_ffx_available() { return !ffx_find_upscaler().dll.empty(); }

bool temporal_ffx_fsr4() { return g_fsr4.load(std::memory_order_relaxed); }

TemporalBackend* temporal_ffx(void* gfx_device) {
    static Ffx* inst = nullptr;
    static bool tried = false;
    if (!tried && gfx_device) {
        tried = true;
        auto* f = new Ffx();
        if (f->load(*static_cast<gfx::Device*>(gfx_device))) inst = f;
        else delete f;
    }
    return inst;
}

}  // namespace nxrt::extras
