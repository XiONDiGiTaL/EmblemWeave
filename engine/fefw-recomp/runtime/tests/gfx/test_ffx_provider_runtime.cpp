// SPDX-License-Identifier: GPL-3.0-or-later
// Regression test for the real FidelityFX provider path: an SDK 2.4 upscaler DLL is installed, but ffxQuery lists only
// FSR 3.1.6. The runtime probe must mark FSR 4.1.2 unavailable with the provider reason, and the replay fallback path
// must put that reason in the live render status. A second child covers a folder with the loader DLL beside the upscaler
// DLL, so ffx_find_upscaler must select the loader.
#include <string>

#include "extras/ffx_files.h"
#include "extras/temporal.h"
#include "nvn_dlss_status.h"
#include "nxrt/config.h"
#include "nxrt/gfx.h"
#include "nxrt/render_status.h"
#include "test_framework.h"
#include "test_win32.h"

NXTEST_GROUP(ffx_provider_runtime)

#if defined(_WIN32) && NXRT_UPSCALER_FSR && defined(NXRT_TEST_FFX_SDK24_DLL) && defined(NXRT_TEST_FFX_SDK24_LOADER_DLL)

namespace {

int run_sdk24_provider_child(const std::string& expected_dll) {
    _putenv_s("NXRT_UPSCALE_FSR_DLL", "");
    nxrt::config_set("upscale", "fsr_dll", expected_dll.c_str());

    bool ok = true;
    const auto check = [&](bool condition, const std::string& what) {
        if (condition) return;
        std::printf("    check failed: %s\n", what.c_str());
        ok = false;
    };

    const nxrt::extras::FfxFind found = nxrt::extras::ffx_find_upscaler();
    const std::string found_dll = nxrt::extras::ffx_narrow(found.dll);
    check(!found.dll.empty(), "no fixture FidelityFX DLL was selected");
    check(found.version == "v2.4.0", "fixture version is not v2.4.0: " + found.version);
    check(found_dll == expected_dll, "ffx_find_upscaler selected \"" + found_dll + "\", wanted \"" + expected_dll + "\"");

    nxrt::gfx::DeviceDesc desc;
    desc.validation = 0;
    desc.headless = 1;
    std::string error;
    const auto device = nxrt::gfx::Device::create(desc, &error);
    if (!device) {
        std::printf("    device creation failed: %s\n", error.c_str());
        return 1;
    }

    nxrt::extras::temporal_ffx_probe_device(device.get());
    const nxrt::extras::Fsr4Capability cap = nxrt::extras::temporal_ffx_fsr4_capability();
    const std::string gpu = !device->gpu().name.empty()         ? device->gpu().name
                             : device->properties().deviceName[0] ? device->properties().deviceName
                                                                   : std::string("this GPU");

    check(nxrt::extras::temporal_ffx_available(), "the fixture SDK 2.4 DLL was not found");
    check(cap.checked, "the capability was not checked");
    check(!cap.available, "FSR 4.1.2 was reported available from an FSR 3.1-only provider list");
    check(cap.provider.empty(), "an unavailable capability named a provider");
    check(cap.fallback == "FSR 3.1.6", "fallback provider is not FSR 3.1.6: " + cap.fallback);
    const std::string provider_reason = "The FidelityFX provider on " + gpu + " offers FSR 3.1.6, not FSR 4.1.2.";
    if (cap.reason != provider_reason)
        check(false, "provider reason was \"" + cap.reason + "\", wanted \"" + provider_reason + "\"");

    // The replay's status publication records configured FSR 4, actual FSR 3, and the FSR 4 fallback reason.
    nxrt::nvn::be::dlss_status::publish(nxrt::render_status::Backend::Fsr3, true, nxrt::extras::UpscaleMode::Fsr4, false,
                                        1920, 1080, 3840, 2160);
    const nxrt::render_status::Snapshot snapshot = nxrt::render_status::snapshot();
    check(snapshot.seen, "render status did not record the evaluation");
    check(snapshot.configured == nxrt::render_status::Backend::Fsr4, "configured backend is not FSR 4.1.2");
    check(snapshot.actual == nxrt::render_status::Backend::Fsr3, "actual backend is not FSR 3.1");
    check(snapshot.fallback, "render status did not record a fallback");
    const std::string note = "FSR 4.1.2 is unavailable: " + provider_reason +
                             " Your FSR 4 selection is kept, but FSR 4 does not run. The FidelityFX path falls back to FSR 3.1.6.";
    if (std::string(snapshot.reason) != note)
        check(false, "render status reason was \"" + std::string(snapshot.reason) + "\", wanted \"" + note + "\"");
    check(snapshot.reason[sizeof(snapshot.reason) - 1] == '\0', "render status reason is not terminated");
    return ok ? 0 : 1;
}

}  // namespace

NXTEST_CHILD(ffx_provider_runtime_sdk24_only_fsr31) {
    // The fixture folder holds only amd_fidelityfx_upscaler_vk.dll, so ffx_find_upscaler selects the upscaler.
    return run_sdk24_provider_child(NXRT_TEST_FFX_SDK24_DLL);
}

NXTEST_CHILD(ffx_provider_runtime_sdk24_loader_and_upscaler) {
    // The fixture folder holds amd_fidelityfx_loader_vk.dll beside amd_fidelityfx_upscaler_vk.dll, so
    // ffx_find_upscaler selects the loader; the probe loads and queries it through that path.
    return run_sdk24_provider_child(NXRT_TEST_FFX_SDK24_LOADER_DLL);
}

NXTEST(sdk24_provider_with_only_fsr31_records_render_status_fallback) {
    const int rc = nxtest::run_self_child("ffx_provider_runtime_sdk24_only_fsr31");
    CHECK_MSG(rc == 0, std::string("child ffx_provider_runtime_sdk24_only_fsr31 returned ") + std::to_string(rc));
}

NXTEST(sdk24_loader_and_upscaler_present_selects_loader) {
    const int rc = nxtest::run_self_child("ffx_provider_runtime_sdk24_loader_and_upscaler");
    CHECK_MSG(rc == 0, std::string("child ffx_provider_runtime_sdk24_loader_and_upscaler returned ") + std::to_string(rc));
}

#else

NXTEST(sdk24_provider_with_only_fsr31_records_render_status_fallback) {
    nxtest::skip("needs the Windows FidelityFX build and its SDK 2.4 provider fixture DLLs");
}

NXTEST(sdk24_loader_and_upscaler_present_selects_loader) {
    nxtest::skip("needs the Windows FidelityFX build and its SDK 2.4 provider fixture DLLs");
}

#endif
