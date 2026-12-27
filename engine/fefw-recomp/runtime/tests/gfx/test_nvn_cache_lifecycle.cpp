// SPDX-License-Identifier: GPL-3.0-or-later
// Long-session cache lifetime (src/gfx/nvn/nvn_pipeline.cpp, nvn_replay.cpp, nvn_prewarm.cpp): the [hdr] and alpha-test variant
// shader modules, their patched words, the generated pass-through tessellation control shaders, the image-query-only binding cache
// and the prewarm key metadata are bounded and cleared with their owners (module_cache_clear / replay_shutdown / prewarm_shutdown).
// Gauges report them (nvn.shader_modules.*, nvn.replay.tess_cache, nvn.replay.query_only, nvn.prewarm.metadata).
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <memory>
#include <string>
#include <vector>

#include "nvn_gpu.h"
#include "nvn_gpu_internal.h"
#include "nvn_pipeline.h"
#include "nvn_shaders.h"
#include "nxrt/config.h"
#include "nxrt/extras.h"
#include "nxrt/gauge.h"
#include "nxrt/gfx.h"
#include "test_framework.h"

NXTEST_GROUP(gfx_nvn_cache_lifecycle)

namespace gpu = nxrt::nvn::be::gpu;
using nxrt::gfx::Device;
using nxrt::gfx::DeviceDesc;
using nxrt::nvn::be::gpu::GraphicsKey;
using nxrt::nvn::be::ScalarType;
using nxrt::nvn::be::ShaderInfo;
using nxrt::nvn::be::ShaderIo;
using nxrt::nvn::be::ShaderStage;
namespace extras = nxrt::extras;

namespace {

int64_t gauge(const char* name) {
    for (const auto& kv : nxrt::gauge_read_all())
        if (kv.first == name) return kv.second;
    return -1;
}

// A fragment shader with one vec4 float output at Location 0: the shape spirv_scale_output0 and spirv_alpha_test rewrite.
const std::vector<uint32_t>& frag_spirv() {
    static const std::vector<uint32_t> w = {
        0x07230203u, 0x00010000u, 0u, 11u, 0u,
        (2u << 16) | 17u, 1u,                          // OpCapability Shader
        (3u << 16) | 14u, 0u, 1u,                      // OpMemoryModel Logical GLSL450
        (5u << 16) | 15u, 4u, 1u, 0x6e69616du, 7u,     // OpEntryPoint Fragment %1 "main" %7
        (3u << 16) | 16u, 1u, 7u,                      // OpExecutionMode %1 OriginUpperLeft
        (4u << 16) | 71u, 7u, 30u, 0u,                 // OpDecorate %7 Location 0
        (2u << 16) | 19u, 2u,                          // %2 = OpTypeVoid
        (3u << 16) | 33u, 3u, 2u,                      // %3 = OpTypeFunction %2
        (3u << 16) | 22u, 4u, 32u,                     // %4 = OpTypeFloat 32
        (4u << 16) | 23u, 5u, 4u, 4u,                  // %5 = OpTypeVector %4 4
        (4u << 16) | 32u, 6u, 3u, 5u,                  // %6 = OpTypePointer Output %5
        (4u << 16) | 43u, 4u, 8u, 0x3f800000u,         // %8 = OpConstant %4 1.0
        (7u << 16) | 44u, 5u, 9u, 8u, 8u, 8u, 8u,      // %9 = OpConstantComposite %5 1 1 1 1
        (4u << 16) | 59u, 6u, 7u, 3u,                  // %7 = OpVariable %6 Output
        (5u << 16) | 54u, 2u, 1u, 0u, 3u,              // %1 = OpFunction %2 None %3
        (2u << 16) | 248u, 10u,                        // %10 = OpLabel
        (3u << 16) | 62u, 7u, 9u,                      // OpStore %7 %9
        (1u << 16) | 253u,                             // OpReturn
        (1u << 16) | 56u,                              // OpFunctionEnd
    };
    return w;
}

// The Vulkan layer on a headless device (tests of nvn_gpu_*.cpp); false with the reason printed when no device is available.
bool bring_up(std::unique_ptr<Device>& out) {
    DeviceDesc dd;
    dd.validation = 1;
    dd.headless = 1;
    std::string err;
    out = Device::create(dd, &err);
    if (!out) {
        std::printf("    device: %s\n", err.c_str());
        return false;
    }
    if (!gpu::init_for_test(*out, nullptr)) {
        std::printf("    back end did not start\n");
        out.reset();
        return false;
    }
    return true;
}

// Puts the HDR state back when a case ends, on any return.
struct HdrRestore {
    extras::HdrState saved = extras::hdr_state();
    ~HdrRestore() { extras::hdr_set_state(saved); }
};

}  // namespace

// The [hdr] gain/alpha-test variant caches are cleared by module_cache_clear and pipeline_shutdown; the patched words stay for the
// session so that a variant cleared at a preparation-batch boundary is rebuilt from them on its next draw.
NXTEST(variant_caches_clear_and_rebuild) {
    std::unique_ptr<Device> dev;
    if (!bring_up(dev)) { nxtest::skip("no headless Vulkan device"); return; }
    HdrRestore hdr;
    extras::HdrState hs = extras::hdr_state();
    hs.scene_hdr = true;
    extras::hdr_set_state(hs);

    ShaderInfo fs;
    fs.hash = "0123456789abcdef";
    fs.stage = ShaderStage::Fragment;
    fs.spirv = frag_spirv();

    // A plain key runs the fragment shader through hdr_fragment_module: no tone-map variant for this shader, so the cache keeps
    // the g_modules-owned handle (owned = false) and must not destroy it a second time when the caches clear.
    GraphicsKey plain_key;
    plain_key.stage[1] = &fs;
    gpu::StageModules pmods;
    REQUIRE(gpu::resolve_stage_modules(plain_key, &pmods));
    CHECK(pmods.m[1] != VK_NULL_HANDLE);
    CHECK_EQ(gauge("nvn.shader_modules.hdr"), 1);
    CHECK_EQ(gauge("nvn.shader_modules"), 1);
    gpu::module_cache_clear();
    CHECK_EQ(gauge("nvn.shader_modules.hdr"), 0);
    CHECK_EQ(gauge("nvn.shader_modules"), 0);

    // Single [hdr] modules (grade, sharpen): one each, destroyed and rebuilt with the module caches.
    GraphicsKey grade_key;
    grade_key.stage[1] = &fs;
    grade_key.grade = 1;
    REQUIRE(gpu::resolve_stage_modules(grade_key, &pmods));
    CHECK(pmods.m[1] != VK_NULL_HANDLE);
    CHECK_EQ(gauge("nvn.shader_modules.single"), 1);
    GraphicsKey sharpen_key;
    sharpen_key.stage[1] = &fs;
    sharpen_key.sharpen = 1;
    REQUIRE(gpu::resolve_stage_modules(sharpen_key, &pmods));
    CHECK(pmods.m[1] != VK_NULL_HANDLE);
    CHECK_EQ(gauge("nvn.shader_modules.single"), 2);
    gpu::module_cache_clear();
    CHECK_EQ(gauge("nvn.shader_modules.single"), 0);

    // Bloom composite: its output-scaled words are kept for the session; its module leaves with the caches.
    ShaderInfo bloom_fs;
    bloom_fs.hash = "cb69dc121eec3329";
    bloom_fs.stage = ShaderStage::Fragment;
    bloom_fs.spirv = frag_spirv();
    CHECK(gpu::bloom_shader(&bloom_fs));
    CHECK_EQ(gauge("nvn.shader_modules.words"), 1);
    GraphicsKey bloom_key;
    bloom_key.stage[1] = &bloom_fs;
    bloom_key.bloom = 1;
    REQUIRE(gpu::resolve_stage_modules(bloom_key, &pmods));
    CHECK(pmods.m[1] != VK_NULL_HANDLE);
    CHECK_EQ(gauge("nvn.shader_modules.bloom"), 1);
    gpu::module_cache_clear();
    CHECK_EQ(gauge("nvn.shader_modules.bloom"), 0);
    CHECK_EQ(gauge("nvn.shader_modules.words"), 1);

    CHECK(gpu::hdr_gain_shader(&fs));
    CHECK_EQ(gauge("nvn.shader_modules.words"), 2);
    CHECK_EQ(gauge("nvn.shader_modules.gain"), 0);

    GraphicsKey gain_key;
    gain_key.stage[1] = &fs;
    gain_key.scene_gain = 1;
    gpu::StageModules mods;
    REQUIRE(gpu::resolve_stage_modules(gain_key, &mods));
    CHECK(mods.m[1] != VK_NULL_HANDLE);
    CHECK_EQ(gauge("nvn.shader_modules.gain"), 1);
    CHECK_EQ(gauge("nvn.shader_modules"), 0);   // the variant module is not in g_modules
    REQUIRE(gpu::resolve_stage_modules(gain_key, &mods));   // cache hit
    CHECK(mods.m[1] != VK_NULL_HANDLE);
    CHECK_EQ(gauge("nvn.shader_modules.gain"), 1);

    GraphicsKey alpha_key;
    alpha_key.stage[1] = &fs;
    alpha_key.alpha_func = 2;
    gpu::StageModules amods;
    REQUIRE(gpu::resolve_stage_modules(alpha_key, &amods));
    CHECK(amods.m[1] != VK_NULL_HANDLE);
    CHECK(amods.m[1] != mods.m[1]);
    CHECK_EQ(gauge("nvn.shader_modules.alpha_test"), 1);

    gpu::module_cache_clear();   // between two preparation batches
    CHECK_EQ(gauge("nvn.shader_modules.gain"), 0);
    CHECK_EQ(gauge("nvn.shader_modules.alpha_test"), 0);
    CHECK_EQ(gauge("nvn.shader_modules.words"), 2);   // kept: the variants are rebuilt from them

    gpu::StageModules again;
    REQUIRE(gpu::resolve_stage_modules(gain_key, &again));
    CHECK(again.m[1] != VK_NULL_HANDLE);
    CHECK_EQ(gauge("nvn.shader_modules.gain"), 1);

    gpu::finish();
    gpu::shutdown_for_test();
    CHECK_EQ(gauge("nvn.shader_modules.gain"), 0);
    CHECK_EQ(gauge("nvn.shader_modules.alpha_test"), 0);
    CHECK_EQ(gauge("nvn.shader_modules.hdr"), 0);
    CHECK_EQ(gauge("nvn.shader_modules.int_samplers"), 0);
    CHECK_EQ(gauge("nvn.shader_modules.single"), 0);
    CHECK_EQ(gauge("nvn.shader_modules.words"), 0);
}

// The generated pass-through control shader cache and the image-query-only binding cache (both keyed by ShaderInfo*) are cleared
// by replay_shutdown; their gauges return to zero with them.
NXTEST(replay_shader_caches_clear_on_shutdown) {
    std::unique_ptr<Device> dev;
    if (!bring_up(dev)) { nxtest::skip("no headless Vulkan device"); return; }

    ShaderInfo vs, tes;
    vs.hash = "1111111111111111";
    vs.stage = ShaderStage::Vertex;
    vs.refl.stage = ShaderStage::Vertex;
    ShaderIo out;
    out.location = 0;
    out.component = 0;
    out.type = ScalarType::Float;
    out.components = 4;
    out.array = 1;
    vs.refl.outputs.push_back(out);
    tes.hash = "2222222222222222";
    tes.stage = ShaderStage::TessEval;
    tes.refl.stage = ShaderStage::TessEval;
    ShaderIo in = out;
    in.array = 32;   // gl_in[]: a per-vertex evaluation input
    tes.refl.inputs.push_back(in);

    const ShaderInfo* tcs = gpu::passthrough_tcs_for_test(&vs, &tes);
    CHECK(tcs != nullptr);
    CHECK(gpu::passthrough_tcs_for_test(&vs, &tes) == tcs);
    CHECK_EQ(gauge("nvn.replay.tess_cache"), 1);

    ShaderInfo cs;
    cs.hash = "3333333333333333";
    cs.stage = ShaderStage::Compute;
    cs.spirv = frag_spirv();
    CHECK(!gpu::spv_query_only_for_test(&cs, 0, 0));
    CHECK(!gpu::spv_query_only_for_test(&cs, 0, 0));
    CHECK_EQ(gauge("nvn.replay.query_only"), 1);

    gpu::finish();
    gpu::shutdown_for_test();
    CHECK_EQ(gauge("nvn.replay.tess_cache"), 0);
    CHECK_EQ(gauge("nvn.replay.query_only"), 0);
}

// The prewarm key metadata map (prewarm_note_key_request) keeps one entry per requested key up to its bound and is cleared by
// prewarm_shutdown; no GPU back end is needed (nothing is recorded or built).
NXTEST(prewarm_metadata_is_bounded_and_cleared) {
    const std::string old_keys = nxrt::config_get_str("nvn", "pipeline_keys", "pipeline_keys.bin");
    const std::string old_cache = nxrt::config_get_str("nvn", "pipeline_cache", "pipeline_cache.bin");
    const std::string old_prewarm = nxrt::config_get_str("nvn", "prewarm", "1");
    nxrt::config_set("nvn", "pipeline_keys", "nxrt_test_missing_pipeline_keys.bin");
    nxrt::config_set("nvn", "pipeline_cache", "nxrt_test_missing_pipeline_cache.bin");
    nxrt::config_set("nvn", "prewarm", "1");
    struct Restore {
        std::string keys, cache, prewarm;
        ~Restore() {
            gpu::prewarm_shutdown();
            nxrt::config_set("nvn", "pipeline_keys", keys.c_str());
            nxrt::config_set("nvn", "pipeline_cache", cache.c_str());
            nxrt::config_set("nvn", "prewarm", prewarm.c_str());
        }
    } restore{old_keys, old_cache, old_prewarm};

    ShaderInfo vs;
    vs.hash = "0123456789abcdef";
    vs.stage = ShaderStage::Vertex;
    GraphicsKey key;
    key.stage[0] = &vs;
    key.color_format[0] = 37;   // VK_FORMAT_R8G8B8A8_UNORM; a field of the recorded key bytes

    // A key requested before prewarm_init: prewarm_shutdown (nothing inited yet) still drops the metadata entry.
    gpu::prewarm_note_key_request(key);
    CHECK_EQ(gauge("nvn.prewarm.metadata"), 1);
    gpu::prewarm_shutdown();
    CHECK_EQ(gauge("nvn.prewarm.metadata"), 0);

    gpu::prewarm_init();
    CHECK_EQ(gauge("nvn.prewarm.metadata"), 0);
    gpu::prewarm_note_key_request(key);
    CHECK_EQ(gauge("nvn.prewarm.metadata"), 1);

    for (uint32_t i = 1; i < 70000; ++i) {
        key.color_format[0] = 37 + i;
        gpu::prewarm_note_key_request(key);
    }
    CHECK_EQ(gauge("nvn.prewarm.metadata"), 65536);   // kMaxMetadata in nvn_prewarm.cpp
    CHECK(gpu::prewarm_stats().metadata_lookups >= 70000);

    gpu::prewarm_shutdown();
    CHECK_EQ(gauge("nvn.prewarm.metadata"), 0);
    CHECK_EQ(gauge("nvn.prewarm.records"), 0);
    CHECK_EQ(gauge("nvn.prewarm.queue"), 0);
}

// The usage database ([nvn] pipeline_usage, default auto) persists frequencies and ages across a restart, orders the
// boot queue by them, ignores a corrupt file, and the live re-sort is throttled to one pass per kReorderIntervalFrames.
// No workers (prewarm_max_workers=0) keep the queue intact and no GPU back end is needed.
NXTEST(prewarm_usage_database_persists_and_reorders) {
    const std::string old_keys = nxrt::config_get_str("nvn", "pipeline_keys", "pipeline_keys.bin");
    const std::string old_cache = nxrt::config_get_str("nvn", "pipeline_cache", "pipeline_cache.bin");
    const std::string old_prewarm = nxrt::config_get_str("nvn", "prewarm", "1");
    const std::string old_usage = nxrt::config_get_str("nvn", "pipeline_usage", "auto");
    const std::string old_workers = nxrt::config_get_str("nvn", "prewarm_max_workers", "2");
    const std::string old_boot = nxrt::config_get_str("nvn", "prewarm_boot", "1");
    const std::string old_priority = nxrt::config_get_str("nvn", "prewarm_metadata_priority", "1");
    const std::string old_gpl = nxrt::config_get_str("nvn", "gpl", "1");
    const std::string stamp = std::to_string(static_cast<unsigned long long>(std::chrono::steady_clock::now().time_since_epoch().count()));
    const std::filesystem::path dir = std::filesystem::temp_directory_path() / ("nxrt_prewarm_usage_" + stamp);
    std::error_code ec;
    std::filesystem::create_directories(dir, ec);
    const std::filesystem::path keys_path = dir / "pipeline_keys.bin";
    const std::filesystem::path usage_path = dir / "pipeline_keys.usage.bin";
    nxrt::config_set("nvn", "pipeline_keys", keys_path.string().c_str());
    nxrt::config_set("nvn", "pipeline_cache", (dir / "pipeline_cache.bin").string().c_str());
    nxrt::config_set("nvn", "pipeline_usage", "auto");
    nxrt::config_set("nvn", "prewarm_max_workers", "0");
    nxrt::config_set("nvn", "prewarm_boot", "1");
    nxrt::config_set("nvn", "prewarm_metadata_priority", "1");
    nxrt::config_set("nvn", "prewarm", "1");
    nxrt::config_set("nvn", "gpl", "0");   // no GPU device here: queue_parts must not start the pipeline-library back end
    struct Restore {
        std::string keys, cache, prewarm, usage, workers, boot, priority, gpl;
        std::filesystem::path dir;
        ~Restore() {
            gpu::prewarm_shutdown();
            gpu::gpl_shutdown();   // drops the gpl=0 state so the next group reads its own configuration
            nxrt::config_set("nvn", "pipeline_keys", keys.c_str());
            nxrt::config_set("nvn", "pipeline_cache", cache.c_str());
            nxrt::config_set("nvn", "prewarm", prewarm.c_str());
            nxrt::config_set("nvn", "pipeline_usage", usage.c_str());
            nxrt::config_set("nvn", "prewarm_max_workers", workers.c_str());
            nxrt::config_set("nvn", "prewarm_boot", boot.c_str());
            nxrt::config_set("nvn", "prewarm_metadata_priority", priority.c_str());
            nxrt::config_set("nvn", "gpl", gpl.c_str());
            std::error_code ec;
            std::filesystem::remove_all(dir, ec);
        }
    } restore{old_keys, old_cache, old_prewarm, old_usage, old_workers, old_boot, old_priority, old_gpl, dir};

    ShaderInfo vs;
    vs.hash = "fedcba9876543210";
    vs.stage = ShaderStage::Vertex;
    GraphicsKey k1, k2, k3;
    for (GraphicsKey* k : {&k1, &k2, &k3}) {
        k->stage[0] = &vs;
        k->color_format[0] = 37;
    }
    k1.color_format[0] = 37;
    k2.color_format[0] = 38;
    k3.color_format[0] = 39;
    const uint64_t d1 = gpu::prewarm_digest_for_test(k1), d2 = gpu::prewarm_digest_for_test(k2), d3 = gpu::prewarm_digest_for_test(k3);
    CHECK(d1 != 0 && d2 != 0 && d3 != 0 && d1 != d2 && d2 != d3 && d1 != d3);

    // Session 1: record k1, k2, k3 in that order; draws ask for k3 twice and k1 once.
    gpu::prewarm_init();
    gpu::prewarm_record(k1);
    gpu::prewarm_record(k2);
    gpu::prewarm_record(k3);
    gpu::prewarm_shutdown();
    CHECK_EQ(gauge("nvn.prewarm.records"), 0);
    CHECK(std::filesystem::exists(keys_path));

    gpu::prewarm_init();
    CHECK_EQ(gauge("nvn.prewarm.records"), 3);
    CHECK_EQ(gpu::prewarm_queue_order_for_test().size(), static_cast<size_t>(3));
    gpu::prewarm_update_frame(1);
    gpu::prewarm_note_key_request(k3);
    gpu::prewarm_note_key_request(k1);
    gpu::prewarm_note_key_request(k3);
    gpu::prewarm_update_frame(1 + 60);
    {
        const auto order = gpu::prewarm_queue_order_for_test();
        CHECK_EQ(order.size(), static_cast<size_t>(3));
        if (order.size() == 3) {
            CHECK_EQ(order[0], d3);
            CHECK_EQ(order[1], d1);
            CHECK_EQ(order[2], d2);
        }
    }
    gpu::prewarm_shutdown();
    CHECK(std::filesystem::exists(usage_path));
    CHECK(!std::filesystem::exists(usage_path.string() + ".tmp"));

    // Session 2: the boot queue is ordered by the saved usage (k3, k1), then untouched k2 in first-use order.
    gpu::prewarm_init();
    {
        const auto order = gpu::prewarm_queue_order_for_test();
        CHECK_EQ(order.size(), static_cast<size_t>(3));
        if (order.size() == 3) {
            CHECK_EQ(order[0], d3);
            CHECK_EQ(order[1], d1);
            CHECK_EQ(order[2], d2);
        }
    }

    // Live re-sort is throttled: the first reorder after boot sorts by the new requests, then requests inside
    // the next kReorderIntervalFrames (60) wait for the interval.
    for (int i = 0; i < 5; ++i) gpu::prewarm_note_key_request(k2);
    gpu::prewarm_update_frame(1);   // first reorder: k2 is now the most requested key
    {
        const auto order = gpu::prewarm_queue_order_for_test();
        CHECK_EQ(order.size(), static_cast<size_t>(3));
        if (order.size() == 3) CHECK_EQ(order[0], d2);
    }
    for (int i = 0; i < 8; ++i) gpu::prewarm_note_key_request(k1);
    gpu::prewarm_update_frame(2);   // inside the interval: order does not change yet
    {
        const auto order = gpu::prewarm_queue_order_for_test();
        CHECK_EQ(order.size(), static_cast<size_t>(3));
        if (order.size() == 3) CHECK_EQ(order[0], d2);
    }
    gpu::prewarm_update_frame(1 + 60);   // interval elapsed: k1 is now the most requested key
    {
        const auto order = gpu::prewarm_queue_order_for_test();
        CHECK_EQ(order.size(), static_cast<size_t>(3));
        if (order.size() == 3) CHECK_EQ(order[0], d1);
    }
    gpu::prewarm_shutdown();
    CHECK_EQ(gauge("nvn.prewarm.metadata"), 0);

    // A corrupt usage database is ignored (a warning only): the queue falls back to first-use order.
    {
        std::ofstream bad(usage_path, std::ios::binary | std::ios::trunc);
        bad << "not a usage database";
    }
    gpu::prewarm_init();
    {
        const auto order = gpu::prewarm_queue_order_for_test();
        CHECK_EQ(order.size(), static_cast<size_t>(3));
        if (order.size() == 3) {
            CHECK_EQ(order[0], d1);
            CHECK_EQ(order[1], d2);
            CHECK_EQ(order[2], d3);
        }
    }
    gpu::prewarm_shutdown();
    CHECK_EQ(gauge("nvn.prewarm.records"), 0);
}
