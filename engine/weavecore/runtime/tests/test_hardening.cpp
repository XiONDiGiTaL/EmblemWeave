// SPDX-License-Identifier: GPL-3.0-or-later
// Shared-engine hardening guards: synthetic regression tests for the WeaveCore hardening pass.
#include "test_framework.h"

#include <atomic>
#include <chrono>
#include <cmath>
#include <filesystem>
#include <fstream>
#include <string>
#include <system_error>
#include <utility>
#include <vector>

#include "nxrt/hardening.h"

NXTEST_GROUP(hardening)

using namespace nxrt::hardening;

namespace {

struct TempRoot {
    std::filesystem::path root;
    TempRoot() {
        std::error_code ec;
        static std::atomic<unsigned> seq{0};
        root = std::filesystem::temp_directory_path(ec) /
               ("nxrt_hardening_" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()) + "_" +
                std::to_string(seq++));
        std::filesystem::create_directories(root, ec);
    }
    ~TempRoot() {
        std::error_code ec;
        std::filesystem::remove_all(root, ec);
    }
    std::string str() const {
        const std::u8string u = root.u8string();
        return std::string(reinterpret_cast<const char*>(u.data()), u.size());
    }
};

void touch(const std::filesystem::path& p) {
    std::error_code ec;
    std::filesystem::create_directories(p.parent_path(), ec);
    std::ofstream f(p, std::ios::binary);
    f << "x";
}

}  // namespace

// ---- Priority 1: long-session memory growth / residency telemetry ---------------------------

NXTEST(residency_telemetry_warns_only_after_sustained_pressure_without_demotion) {
    ResidencyTelemetry t;
    t.threshold_percent = 82;
    t.warn_after_ms = 30000;
    std::string warning;
    CHECK(!t.update(0, 85, 0, &warning));
    CHECK(!t.update(29999, 85, 0, &warning));
    CHECK(t.update(30000, 85, 0, &warning));
    CHECK(warning.find("85%") != std::string::npos);
    CHECK(warning.find("no demotion") != std::string::npos);
    CHECK(!t.update(31000, 85, 0, &warning));          // warning does not spam
    CHECK(!t.update(32000, 50, 0, &warning));          // pressure gone resets
    CHECK(!t.update(33000, 85, 0, &warning));          // new pressure window starts
    CHECK(t.update(63000, 85, 0, &warning));
}

NXTEST(residency_telemetry_demotion_resets_the_warning_window) {
    ResidencyTelemetry t;
    std::string warning;
    CHECK(!t.update(0, 90, 0));
    CHECK(!t.update(20000, 90, 1));                    // a demotion landed: reset the hold
    CHECK(!t.update(49999, 90, 1));
    CHECK(t.update(50000, 90, 1, &warning));
}

NXTEST(soak_json_line_records_scene_vram_and_demotions) {
    const std::string line = soak_json_line(120000, 1024, 2048, 4096, 50, 7, "cetus_transition", 3);
    CHECK(line.find("\"scene\":\"cetus_transition\"") != std::string::npos);
    CHECK(line.find("\"vram_percent\":50") != std::string::npos);
    CHECK(line.find("\"demotions\":7") != std::string::npos);
    CHECK(line.find("\"audio_batches\":3") != std::string::npos);
    CHECK(line.front() == '{' && line.back() == '}');
}

// ---- Priority 2: save timestamp clock audit ---------------------------------------------------

NXTEST(save_header_timestamp_uses_wall_clock_after_long_uptime) {
    const int64_t wall = 1800000000;                   // 2027-01-15 08:00:00 UTC
    const int64_t long_uptime = 10ll * 24 * 3600;     // 10 days of uptime
    const int64_t header = save_header_timestamp(wall, long_uptime);
    CHECK_EQ(header, wall);
    const SaveTimestampAudit a = audit_save_timestamp(header, wall, long_uptime);
    CHECK(a.wall_clock);
    CHECK_EQ(a.delta_seconds, 0);
}

NXTEST(save_timestamp_audit_rejects_an_uptime_based_header) {
    const int64_t wall = 1800000000;
    const int64_t uptime = 10ll * 24 * 3600;
    // A save written with a steady/uptime clock lands far from wall time.
    const SaveTimestampAudit bad = audit_save_timestamp(3600 + uptime, wall, uptime);
    CHECK(!bad.wall_clock);
    CHECK(bad.reason.find("uptime") != std::string::npos);
}

// ---- Priority 3: DLC/update layout validation ------------------------------------------------

NXTEST(dlc_layout_accepts_direct_and_numbered_romfs) {
    TempRoot tmp;
    const uint64_t base = 0x0100000000010000ull;
    touch(tmp.root / "0100000000011001" / "romfs" / "content.bin");
    touch(tmp.root / "0100000000011002" / "0" / "romfs" / "old.bin");
    touch(tmp.root / "0100000000011002" / "2" / "romfs" / "new.bin");
    const DlcScan scan = scan_dlc_layout(tmp.str(), base);
    CHECK_EQ(scan.diagnostics.size(), size_t(0));
    CHECK_EQ(scan.entries.size(), size_t(2));
    CHECK_EQ(scan.entries[0].data_id, base + 0x1001);
    CHECK(scan.entries[0].romfs.find("romfs") != std::string::npos);
    CHECK_EQ(scan.entries[1].data_id, base + 0x1002);
    CHECK(scan.entries[1].romfs.find("2") != std::string::npos);
    CHECK(scan.entries[1].romfs.find("old") == std::string::npos);
}

NXTEST(dlc_layout_reports_missing_partial_and_empty_romfs_loudly) {
    TempRoot tmp;
    const uint64_t base = 0x0100000000010000ull;
    std::filesystem::create_directories(tmp.root / "0100000000011003");                   // missing romfs
    std::filesystem::create_directories(tmp.root / "0100000000011004" / "0");           // numbered folder, no romfs
    std::filesystem::create_directories(tmp.root / "0100000000011005" / "romfs");       // empty romfs
    touch(tmp.root / "not-an-id" / "romfs" / "file.bin");                                 // invalid id
    const DlcScan scan = scan_dlc_layout(tmp.str(), base);
    CHECK_EQ(scan.entries.size(), size_t(0));
    CHECK_EQ(scan.diagnostics.size(), size_t(4));
    bool missing = false, partial = false, empty = false, invalid = false;
    for (const auto& d : scan.diagnostics) {
        CHECK(!d.reason.empty());
        CHECK(d.reason.find("romfs") != std::string::npos || d.status == DlcLayoutStatus::InvalidId);
        missing |= d.status == DlcLayoutStatus::MissingRomfs;
        partial |= d.status == DlcLayoutStatus::PartialRomfs;
        empty |= d.status == DlcLayoutStatus::EmptyRomfs;
        invalid |= d.status == DlcLayoutStatus::InvalidId;
    }
    CHECK(missing && partial && empty && invalid);
    CHECK(std::string(dlc_status_name(DlcLayoutStatus::PartialRomfs)) == "partial_romfs");
}

NXTEST(dlc_layout_reports_nup_embedded_dlc_with_a_named_reason) {
    TempRoot tmp;
    touch(tmp.root / "addon.nup");
    const DlcScan scan = scan_dlc_layout(tmp.str(), 0x0100000000010000ull);
    CHECK_EQ(scan.entries.size(), size_t(0));
    CHECK_EQ(scan.diagnostics.size(), size_t(1));
    CHECK(scan.diagnostics[0].status == DlcLayoutStatus::UnsupportedNup);
    CHECK(scan.diagnostics[0].reason.find("NUP-embedded DLC") != std::string::npos);
}

// ---- Priority 4: device-lost diagnostics ------------------------------------------------------

NXTEST(device_lost_bundle_contains_scene_gpu_driver_and_last_submissions) {
    clear_submissions_for_tests();
    note_submission("vkQueueSubmit2 (present)", 100, "present");
    note_submission("vkQueueSubmit2 (scene)", 101, "draws=42");
    DeviceLostBundle b;
    b.where = "vkWaitForFences (frame slot)";
    b.result = -4;
    b.frames = 102;
    b.scene = scene_label().empty() ? "cetus_battle_animation" : scene_label();
    b.gpu = "AMD Radeon RX 7900 XT";
    b.driver = "RADV 26.3.1";
    b.last_submissions = recent_submissions();
    b.breadcrumbs = "requested, VK_AMD_buffer_marker available, last stage: scene";
    const std::string text = format_device_lost_bundle(b);
    CHECK(text.find("cetus_battle_animation") != std::string::npos);
    CHECK(text.find("RX 7900 XT") != std::string::npos);
    CHECK(text.find("RADV 26.3.1") != std::string::npos);
    CHECK(text.find("frame 101: vkQueueSubmit2 (scene) [draws=42]") != std::string::npos);
    CHECK(text.find("VK_AMD_buffer_marker") != std::string::npos);
    clear_submissions_for_tests();
}

NXTEST(breadcrumb_state_reports_availability_and_last_stage) {
    set_breadcrumb_backend(true, true);
    breadcrumb_marker("scene");
    CHECK(breadcrumb_requested());
    CHECK(breadcrumb_available());
    const std::string t = breadcrumb_text();
    CHECK(t.find("VK_AMD_buffer_marker available") != std::string::npos);
    CHECK(t.find("last stage: scene") != std::string::npos);
    set_breadcrumb_backend(false, false);
    set_scene_label("");
}

// ---- Priority 5: shader cache completeness ----------------------------------------------------

NXTEST(shader_completeness_names_every_missing_module) {
    const std::vector<std::string> expected = {"aaa", "bbb", "ccc", "ddd"};
    const std::vector<std::string> present = {"aaa", "ccc"};
    const ShaderCompleteness c = check_shader_completeness(expected, present);
    CHECK_EQ(c.expected, size_t(4));
    CHECK_EQ(c.present, size_t(2));
    CHECK_EQ(c.missing, size_t(2));
    CHECK_EQ(c.missing_hashes.size(), size_t(2));
    CHECK_EQ(c.missing_hashes[0], std::string("bbb"));
    CHECK_EQ(c.missing_hashes[1], std::string("ddd"));
    const std::string log = shader_completeness_log(c, "shader_cache/spirv");
    CHECK(log.find("2 of 4 modules missing") != std::string::npos);
    CHECK(log.find("bbb") != std::string::npos && log.find("ddd") != std::string::npos);
    CHECK(log.find("Rebuild") != std::string::npos);
    CHECK(!shader_cache_rebuild_hint().empty());
}

NXTEST(shader_completeness_reports_complete_cache_without_a_warning) {
    const ShaderCompleteness c = check_shader_completeness({"a", "b"}, {"a", "b"});
    CHECK_EQ(c.missing, size_t(0));
    const std::string log = shader_completeness_log(c, "");
    CHECK(log.find("complete (2/2 modules present)") != std::string::npos);
    CHECK(log.find("INCOMPLETE") == std::string::npos);
}

// ---- Later guards ----------------------------------------------------------------------------

NXTEST(prep_counter_detects_unchanged_repeats_and_bc5_fallback) {
    PrepCounter p;
    CHECK(!p.record("hash-a"));
    CHECK(p.record("hash-a"));                       // same texture content prepared again
    CHECK(!p.record("hash-b"));
    CHECK(p.record("hash-b", true));
    CHECK_EQ(p.calls, uint64_t(4));
    CHECK_EQ(p.unchanged_repeats, uint64_t(2));
    CHECK_EQ(p.bc5_fallbacks, uint64_t(1));
}

NXTEST(present_trace_reports_60_and_120_hz_pacing) {
    std::vector<PresentSample> s60, s120;
    for (int i = 0; i < 120; ++i) {
        s60.push_back({static_cast<uint64_t>(i) * 17, 16.6667});
        s120.push_back({static_cast<uint64_t>(i) * 8, 8.3333});
    }
    const PresentTraceSummary a = summarize_present_trace(s60, 60.0);
    const PresentTraceSummary b = summarize_present_trace(s120, 120.0);
    CHECK(std::fabs(a.implied_fps - 60.0) < 0.01);
    CHECK(std::fabs(b.implied_fps - 120.0) < 0.01);
    CHECK_EQ(a.dropped_above_cap, 0);
    CHECK_EQ(b.dropped_above_cap, 0);
    CHECK_EQ(present_cap_fps(true), 30);
    CHECK_EQ(present_cap_fps(false), 0);
    const std::string fallback = upscaler_fallback_log("fsr4", "taau", "FSR 4 not offered on this GPU");
    CHECK(fallback.find("requested fsr4") != std::string::npos);
    CHECK(fallback.find("running taau") != std::string::npos);
    CHECK(fallback.find("not offered") != std::string::npos);
}

NXTEST(low_vram_plan_demotes_at_4gb_and_6gb_with_a_bounded_pass) {
    const uint64_t gb4 = 4ull << 30, gb6 = 6ull << 30;
    const LowVramPlan p4 = low_vram_plan(gb4 / 100 * 88, gb4, 82);
    const LowVramPlan p6 = low_vram_plan(gb6 / 100 * 85, gb6, 82);
    CHECK(p4.demote && p6.demote);
    CHECK(p4.target_bytes > 0 && p6.target_bytes > 0);
    CHECK(p4.target_bytes <= p4.max_pass_bytes);
    CHECK(p6.target_bytes <= p6.max_pass_bytes);
    CHECK(p4.max_pass_bytes == (512ull << 20));
    CHECK(!low_vram_plan(gb4 / 100 * 50, gb4, 82).demote);
}

NXTEST(patch_placement_rejects_alignment_gaps_and_non_executable_targets) {
    const std::vector<BufferRange> segs = {{0x1000, 0x2000, true}, {0x5000, 0x1000, true}, {0x8000, 0x1000, false}};
    CHECK(validate_patch_placement(0x1100, 4, segs).ok);
    const PatchPlacement gap = validate_patch_placement(0x3000, 4, segs);
    CHECK(!gap.ok);
    CHECK(gap.status == PatchPlacementStatus::AlignmentGap);
    CHECK(gap.reason.find("alignment gap") != std::string::npos);
    const PatchPlacement data = validate_patch_placement(0x8100, 4, segs);
    CHECK(!data.ok);
    CHECK(data.status == PatchPlacementStatus::NotExecutable);
    const PatchPlacement out = validate_patch_placement(0x9000, 4, segs);
    CHECK(!out.ok);
    CHECK(out.status == PatchPlacementStatus::OutsideSegments);
}

NXTEST(menu_entry_collisions_detect_duplicates_and_blank_labels) {
    const auto collisions = menu_entry_collisions({{"MID_Shop", "Shop"}, {"MID_Shop", "Other"}, {"MID_Mods", "   "}, {"", "x"}});
    CHECK_EQ(collisions.size(), size_t(3));
    bool dup = false, blank = false, empty = false;
    for (const auto& c : collisions) {
        dup |= c.find("duplicate menu entry id 'MID_Shop'") != std::string::npos;
        blank |= c.find("blank label") != std::string::npos;
        empty |= c.find("empty id") != std::string::npos;
    }
    CHECK(dup && blank && empty);
    CHECK(menu_entry_collisions({{"MID_Shop", "Shop"}, {"MID_Mods", "Mods"}}).empty());
}

NXTEST(ultrawide_layout_keeps_the_ui_centred_at_16_9_for_21_9_and_32_9) {
    for (auto [w, h] : std::vector<std::pair<int, int>>{{2560, 1080}, {3840, 1080}}) {
        const UltrawideLayout l = ultrawide_layout(w, h);
        CHECK(std::fabs(l.picture.w - w) < 1e-6);
        CHECK(std::fabs(l.ui_16_9.h - h) < 1e-6);
        CHECK(std::fabs(l.ui_16_9.w / l.ui_16_9.h - 16.0 / 9.0) < 1e-6);
        CHECK(l.ui_16_9.x > 0 && l.ui_16_9.x + l.ui_16_9.w < w);
        CHECK(std::fabs((l.ui_16_9.x + l.ui_16_9.w * 0.5) - w * 0.5) < 1e-6);
    }
}

NXTEST(controller_focus_after_load_ignores_stale_input_until_focus_returns) {
    FocusAfterLoad f;
    CHECK(f.update());
    f.on_load_start();
    CHECK(!f.update());
    f.on_focus(false);
    f.on_load_end();
    CHECK(!f.update());                              // focused lost during load: not accepted yet
    f.on_focus(true);
    CHECK(f.update());                               // both loaded and focused again
    f.on_controller(false);
    CHECK(!f.update());
    f.on_controller(true);
    CHECK(f.update());
}

NXTEST(audio_focus_clock_rebases_during_alt_tab_and_supports_5_1) {
    AudioFocusClock a;
    CHECK_EQ(a.update(true, 40, 40, 6), uint64_t(40));
    CHECK_EQ(a.update(false, 300, 40, 6), uint64_t(0));   // focused away: stop feeding stale queue
    CHECK_EQ(a.update(true, 300, 40, 6), uint64_t(40));   // return: rebased to target, no stale latency
    CHECK_EQ(a.update(true, 200, 40, 6), uint64_t(40));   // overgrown queue is also capped
    CHECK(a.underruns >= 1);
}

NXTEST(hdr_target_plan_selects_a_monitor_and_documents_float16_escape_hatch) {
    const HdrTargetPlan p = hdr_target_plan({true, true}, 1, true, true);
    CHECK(p.multiple_monitors);
    CHECK_EQ(p.target_index, 1);
    CHECK(p.enable_os_hdr);
    CHECK(!p.use_float16_scene);   // Intel/Mesa: float16_scene escape hatch is off
    CHECK(p.note.find("float16_scene = off") != std::string::npos);
    const HdrTargetPlan q = hdr_target_plan({true, false}, 1, true, false);
    CHECK(!q.enable_os_hdr);
    CHECK(q.use_float16_scene);
}

NXTEST(old_cpu_refusal_is_clear_and_names_missing_features) {
    const std::string msg = old_cpu_refusal(false, false, false);
    CHECK(msg.find("not supported") != std::string::npos);
    CHECK(msg.find("SSE4.2") != std::string::npos);
    CHECK(msg.find("POPCNT") != std::string::npos);
    CHECK(msg.find("CMPXCHG16B") != std::string::npos);
    CHECK(old_cpu_refusal(true, true, true).empty());
}
