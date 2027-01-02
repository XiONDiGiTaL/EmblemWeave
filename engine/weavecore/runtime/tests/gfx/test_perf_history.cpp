// SPDX-License-Identifier: GPL-3.0-or-later
// The local performance-session history: format integrity, bounded records, corruption recovery and baseline comparison.
#include "test_framework.h"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <string>
#include <vector>

#include "nxrt/perf_history.h"
#include "nxrt/platform.h"

NXTEST_GROUP(gfx_perf_history)

namespace {

namespace hist = nxrt::perf::history;

struct TempDir {
    std::filesystem::path dir;
    TempDir() {
        static int counter = 0;
        dir = std::filesystem::temp_directory_path() /
              ("wc-perfhist-" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()) + "-" +
               std::to_string(++counter));
        std::filesystem::create_directories(dir);
    }
    ~TempDir() {
        std::error_code ec;
        std::filesystem::remove_all(dir, ec);
    }
    std::string file(const char* name) const { return (dir / name).string(); }
};

std::string read_text(const std::string& path) {
    std::ifstream f(path, std::ios::binary);
    return std::string((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
}

void write_text(const std::string& path, const std::string& text) {
    std::ofstream f(path, std::ios::binary | std::ios::trunc);
    f << text;
}

void write_with_checksum(const std::string& path, const std::string& payload, int version = hist::kFormatVersion) {
    const std::string text = "weavecore-perf-history=" + std::to_string(version) + "\n" + payload + "checksum=" +
                             hist::checksum_hex(payload) + "\n";
    write_text(path, text);
}

hist::Record make_record(const std::string& id, double avg, double low1, double p99) {
    hist::Record r;
    r.completed = true;
    r.session_id = id;
    r.started_unix = 1700000000;
    r.updated_unix = 1700000100;
    r.engine_build = "abc123";
    r.config_hash = "feedfacecafebeef";
    r.gpu_name = "Radeon RX 7900 XT";
    r.gpu_vendor_id = 0x1002;
    r.gpu_device_id = 0x744c;
    r.gpu_driver_version = 0x0240e001;
    r.gpu_driver = "24.12.1";
    r.mode = "Manual";
    r.target_fps = 60;
    r.upscaler_configured = "DLSS";
    r.upscaler = "DLSS";
    r.upscaler_fallback = false;
    r.framegen = "off";
    r.render_w = 1280;
    r.render_h = 720;
    r.output_w = 1920;
    r.output_h = 1080;
    r.screen_w = 1920;
    r.screen_h = 1080;
    r.upscale_percent = 67;
    r.frames = 600;
    r.duration_ms = 10000;
    r.spikes = 2;
    r.adjustments = 1;
    r.avg_fps = avg;
    r.low1_fps = low1;
    r.low01_fps = low1 * 0.8;
    r.p50_ms = 15.0;
    r.p95_ms = 17.0;
    r.p99_ms = p99;
    r.worst_ms = p99 * 1.4;
    r.cpu_ms = 7.5;
    r.gpu_ms = 11.25;
    r.pacing_wait_ms = 0.5;
    r.vram_percent_peak = 61;
    r.shader_backlog_peak = 3;
    return r;
}

}  // namespace

NXTEST(checksum_and_names) {
    CHECK_EQ(hist::fnv1a64("", 0), 0xcbf29ce484222325ull);
    CHECK_EQ(hist::fnv1a64("a", 1), 0xaf63dc4c8601ec8cull);
    CHECK_EQ(hist::checksum_hex(""), std::string("cbf29ce484222325"));
    CHECK_EQ(hist::checksum_hex("hello"), std::string("a430d84680aabd0b"));
    CHECK_EQ(std::string(hist::kind_name(hist::Kind::Regression)), std::string("regression"));
    CHECK(hist::kind_from_word("improvement") == hist::Kind::Improvement);
    CHECK(hist::kind_from_word("nonsense") == hist::Kind::None);
    CHECK(hist::kind_from_word(nullptr) == hist::Kind::None);
    CHECK_EQ(std::string(hist::load_status_name(hist::LoadStatus::Unsupported)), std::string("unsupported"));
}

NXTEST(save_load_round_trip_and_atomic_replace) {
    TempDir tmp;
    const std::string path = tmp.file("history.txt");
    hist::Store store;
    const std::string temp_path = path + ".tmp." + std::to_string(nxrt::platform::process_id());

    hist::Record r = make_record("sess-1", 60.5, 51.25, 18.75);
    r.completed = false;
    r.upscaler_fallback = true;
    r.vram_percent_peak = -1;
    r.comparison = "improvement";
    r.baseline_count = 2;
    r.baseline_avg_fps = 55.5;
    r.baseline_low1_fps = 50.5;
    r.baseline_p99_ms = 17.5;
    r.avg_fps_change_pct = 9.0;
    r.low1_fps_change_pct = 1.5;
    r.p99_change_pct = 7.1;
    CHECK(hist::valid_record(r));
    CHECK_EQ(hist::append_session(store, r), 0u);
    std::string err;
    CHECK(hist::save_file(path, store, &err));
    CHECK_MSG(err.empty(), err.c_str());
    CHECK(!std::filesystem::exists(temp_path));
    const std::string raw = read_text(path);
    CHECK(raw.rfind("weavecore-perf-history=1\n", 0) == 0);
    CHECK(raw.find("checksum=") != std::string::npos);
    CHECK(raw.find("completed=0") != std::string::npos);
    CHECK(raw.find("gpu_name=Radeon RX 7900 XT") != std::string::npos);
    CHECK(raw.find("gpu_vendor_id=4098") != std::string::npos);
    CHECK(raw.find("gpu_device_id=29772") != std::string::npos);
    CHECK(raw.find("gpu_driver_version=37806081") != std::string::npos);
    CHECK(raw.find("gpu_driver=24.12.1") != std::string::npos);

    hist::Store loaded;
    loaded.records = {make_record("stale", 1, 1, 1)};
    loaded.current = 0;
    hist::LoadResult lr = hist::load_file(path, loaded);
    CHECK(lr.status == hist::LoadStatus::Loaded);
    CHECK_EQ(lr.dropped, 0u);
    CHECK_EQ(loaded.records.size(), 1u);
    CHECK(loaded.current == static_cast<std::size_t>(-1));
    const hist::Record& got = loaded.records[0];
    CHECK_EQ(got.completed, false);
    CHECK_EQ(got.session_id, std::string("sess-1"));
    CHECK_EQ(got.started_unix, 1700000000);
    CHECK_EQ(got.updated_unix, 1700000100);
    CHECK_EQ(got.engine_build, std::string("abc123"));
    CHECK_EQ(got.config_hash, std::string("feedfacecafebeef"));
    CHECK_EQ(got.gpu_name, std::string("Radeon RX 7900 XT"));
    CHECK_EQ(got.gpu_vendor_id, 0x1002u);
    CHECK_EQ(got.gpu_device_id, 0x744cu);
    CHECK_EQ(got.gpu_driver_version, 0x0240e001u);
    CHECK_EQ(got.gpu_driver, std::string("24.12.1"));
    CHECK_EQ(got.mode, std::string("Manual"));
    CHECK_EQ(got.target_fps, 60);
    CHECK_EQ(got.upscaler_configured, std::string("DLSS"));
    CHECK_EQ(got.upscaler, std::string("DLSS"));
    CHECK_EQ(got.upscaler_fallback, true);
    CHECK_EQ(got.framegen, std::string("off"));
    CHECK_EQ(got.render_w, 1280);
    CHECK_EQ(got.render_h, 720);
    CHECK_EQ(got.output_w, 1920);
    CHECK_EQ(got.output_h, 1080);
    CHECK_EQ(got.screen_w, 1920);
    CHECK_EQ(got.screen_h, 1080);
    CHECK_EQ(got.upscale_percent, 67);
    CHECK_EQ(got.frames, 600ull);
    CHECK_EQ(got.duration_ms, 10000ull);
    CHECK_EQ(got.spikes, 2ull);
    CHECK_EQ(got.adjustments, 1ull);
    CHECK_MSG(std::fabs(got.avg_fps - 60.5) < 1e-5, "avg_fps");
    CHECK_MSG(std::fabs(got.low1_fps - 51.25) < 1e-5, "low1_fps");
    CHECK_MSG(std::fabs(got.low01_fps - 41.0) < 1e-5, "low01_fps");
    CHECK_MSG(std::fabs(got.p50_ms - 15.0) < 1e-5, "p50_ms");
    CHECK_MSG(std::fabs(got.p95_ms - 17.0) < 1e-5, "p95_ms");
    CHECK_MSG(std::fabs(got.p99_ms - 18.75) < 1e-5, "p99_ms");
    CHECK_MSG(std::fabs(got.worst_ms - 26.25) < 1e-5, "worst_ms");
    CHECK_MSG(std::fabs(got.cpu_ms - 7.5) < 1e-5, "cpu_ms");
    CHECK_MSG(std::fabs(got.gpu_ms - 11.25) < 1e-5, "gpu_ms");
    CHECK_MSG(std::fabs(got.pacing_wait_ms - 0.5) < 1e-5, "pacing_wait_ms");
    CHECK_EQ(got.vram_percent_peak, -1);
    CHECK_EQ(got.shader_backlog_peak, 3);
    CHECK_EQ(got.comparison, std::string("improvement"));
    CHECK_EQ(got.baseline_count, 2);
    CHECK_MSG(std::fabs(got.baseline_avg_fps - 55.5) < 1e-5, "baseline_avg_fps");
    CHECK_MSG(std::fabs(got.baseline_low1_fps - 50.5) < 1e-5, "baseline_low1_fps");
    CHECK_MSG(std::fabs(got.baseline_p99_ms - 17.5) < 1e-5, "baseline_p99_ms");
    CHECK_MSG(std::fabs(got.avg_fps_change_pct - 9.0) < 1e-5, "avg change");
    CHECK_MSG(std::fabs(got.low1_fps_change_pct - 1.5) < 1e-5, "low1 change");
    CHECK_MSG(std::fabs(got.p99_change_pct - 7.1) < 1e-5, "p99 change");

    // Saving replaces the existing file atomically and removes this process's temporary file.
    write_text(temp_path, "stale temp");
    hist::Record second = make_record("sess-2", 61.0, 52.0, 18.0);
    CHECK_EQ(hist::append_session(store, second), 1u);
    CHECK(hist::save_file(path, store, &err));
    CHECK(!std::filesystem::exists(temp_path));
    CHECK(hist::load_file(path, loaded).status == hist::LoadStatus::Loaded);
    CHECK_EQ(loaded.records.size(), 2u);
    CHECK_EQ(loaded.records[0].session_id, std::string("sess-1"));
    CHECK_EQ(loaded.records[1].session_id, std::string("sess-2"));

    // Missing, empty and unwritable targets fail cleanly.
    hist::LoadResult missing = hist::load_file(tmp.file("absent.txt"), loaded);
    CHECK(missing.status == hist::LoadStatus::Missing);
    CHECK(loaded.records.empty());
    write_text(tmp.file("empty.txt"), "");
    CHECK(hist::load_file(tmp.file("empty.txt"), loaded).status == hist::LoadStatus::Corrupt);
    CHECK(!hist::save_file(tmp.file("no-such-folder/history.txt"), store, &err));
    CHECK(!err.empty());
}

NXTEST(corrupt_files_are_rejected_and_quarantined) {
    TempDir tmp;
    const std::string path = tmp.file("history.txt");
    hist::Store good;
    CHECK(hist::append_session(good, make_record("sess-1", 60, 55, 16)) == 0u);
    CHECK(hist::save_file(path, good));

    // A single changed payload byte fails the checksum.
    std::string damaged = read_text(path);
    const std::size_t pos = damaged.find("avg_fps=");
    REQUIRE(pos != std::string::npos);
    damaged[pos + 8] = damaged[pos + 8] == '6' ? '7' : '6';
    write_text(path, damaged);
    hist::Store loaded;
    loaded.records = {make_record("keep", 1, 1, 1)};
    hist::LoadResult lr = hist::load_file(path, loaded);
    CHECK(lr.status == hist::LoadStatus::Corrupt);
    CHECK_MSG(lr.detail.find("checksum") != std::string::npos, lr.detail.c_str());
    CHECK(loaded.records.empty());

    std::string preserved;
    CHECK(hist::quarantine_file(path, &preserved));
    CHECK_EQ(preserved, path + ".corrupt");
    CHECK(!std::filesystem::exists(path));
    CHECK_EQ(read_text(preserved), damaged);

    // A second damaged file keeps the first evidence and gets the next bounded name.
    write_text(path, "truncated");
    CHECK(hist::quarantine_file(path, &preserved));
    CHECK_EQ(preserved, path + ".corrupt.1");
    CHECK_EQ(read_text(path + ".corrupt"), damaged);
    CHECK_EQ(read_text(path + ".corrupt.1"), std::string("truncated"));
    CHECK(!hist::quarantine_file(path, &preserved));

    // Valid checksum but a malformed field is still corrupt.
    write_with_checksum(path, "[session]\ncompleted=2\nsession_id=x\n");
    CHECK(hist::load_file(path, loaded).status == hist::LoadStatus::Corrupt);
    write_with_checksum(path, "[session]\nsession_id=bad id\nframes=notanumber\n");
    CHECK(hist::load_file(path, loaded).status == hist::LoadStatus::Corrupt);
    // Truncated before the checksum line.
    std::string valid = read_text(preserved);
    write_text(path, valid.substr(0, valid.size() / 2));
    CHECK(hist::load_file(path, loaded).status == hist::LoadStatus::Corrupt);

    // A newer format is reported as Unsupported, not Corrupt, so callers leave it untouched.
    const std::string future = "weavecore-perf-history=2\nfuture payload\nchecksum=0000000000000000\n";
    write_text(path, future);
    lr = hist::load_file(path, loaded);
    CHECK(lr.status == hist::LoadStatus::Unsupported);
    CHECK_EQ(read_text(path), future);
    write_text(path, "weavecore-perf-history=0\nchecksum=0000000000000000\n");
    CHECK(hist::load_file(path, loaded).status == hist::LoadStatus::Corrupt);

    // With every quarantine slot occupied, the damaged file is left exactly where it is.
    for (int i = 2; i <= 9; ++i) write_text(path + ".corrupt." + std::to_string(i), "earlier evidence");
    const std::string last = read_text(path);
    preserved = "not cleared";
    CHECK(!hist::quarantine_file(path, &preserved));
    CHECK(preserved.empty());
    CHECK_EQ(read_text(path), last);
}

NXTEST(records_are_bounded_and_pruned) {
    hist::Store store;
    for (int i = 0; i < 35; ++i) {
        hist::Record r = make_record("s" + std::to_string(i), 60, 55, 16);
        const std::size_t idx = hist::append_session(store, r);
        CHECK(idx != static_cast<std::size_t>(-1));
    }
    CHECK_EQ(store.records.size(), hist::kMaxSessions);
    CHECK_EQ(store.records.front().session_id, std::string("s3"));
    CHECK_EQ(store.records.back().session_id, std::string("s34"));
    CHECK_EQ(store.current, hist::kMaxSessions - 1);

    hist::prune(store, 10);
    CHECK_EQ(store.records.size(), 10u);
    CHECK_EQ(store.records.front().session_id, std::string("s25"));
    CHECK_EQ(store.records.back().session_id, std::string("s34"));
    CHECK_EQ(store.current, 9u);

    hist::Record invalid = make_record("bad", 60, 55, 16);
    invalid.session_id.clear();
    CHECK(!hist::valid_record(invalid));
    CHECK(hist::append_session(store, invalid) == static_cast<std::size_t>(-1));
    CHECK_EQ(store.records.size(), 10u);
    CHECK_EQ(store.current, 9u);

    TempDir tmp;
    const std::string path = tmp.file("history.txt");
    hist::Store full;
    for (int i = 0; i < 35; ++i) hist::append_session(full, make_record("f" + std::to_string(i), 60, 55, 16));
    CHECK(hist::save_file(path, full));
    hist::Store loaded;
    CHECK(hist::load_file(path, loaded).status == hist::LoadStatus::Loaded);
    CHECK_EQ(loaded.records.size(), hist::kMaxSessions);
    CHECK_EQ(loaded.records.front().session_id, std::string("f3"));
    CHECK_EQ(loaded.records.back().session_id, std::string("f34"));
}

NXTEST(baseline_comparison_uses_median_and_same_render_path) {
    hist::Store store;
    hist::Record a = make_record("a", 58.0, 54.0, 16.0);
    hist::Record b = make_record("b", 60.0, 55.0, 16.6667);
    hist::Record c = make_record("c", 62.0, 56.0, 17.0);
    hist::append_session(store, a);
    hist::append_session(store, b);
    hist::append_session(store, c);
    store.current = static_cast<std::size_t>(-1);   // current is not in the store yet

    hist::Record current = make_record("current", 54.0, 51.0, 18.0);
    hist::Comparison comp = hist::compare(store, current);
    CHECK(comp.available);
    CHECK(comp.kind == hist::Kind::Regression);
    CHECK_EQ(comp.baseline_count, 3);
    CHECK_MSG(std::fabs(comp.baseline_avg_fps - 60.0) < 1e-6, "median average");
    CHECK_MSG(std::fabs(comp.baseline_low1_fps - 55.0) < 1e-6, "median 1% low");
    CHECK_MSG(std::fabs(comp.baseline_p99_ms - 16.6667) < 1e-4, "median P99");
    CHECK_MSG(std::fabs(comp.avg_fps_change_pct + 10.0) < 1e-4, "average dropped 10%");
    CHECK(comp.note.find("regression") != std::string::npos);
    CHECK(comp.note.find("3 prior sessions") != std::string::npos);
    hist::Record annotated = current;
    hist::apply_comparison(annotated, comp);
    CHECK_EQ(annotated.comparison, std::string("regression"));
    CHECK_EQ(annotated.baseline_count, 3);
    CHECK_MSG(std::fabs(annotated.avg_fps_change_pct + 10.0) < 1e-4, "saved comparison");

    hist::Record better = make_record("better", 66.0, 60.0, 17.5);
    comp = hist::compare(store, better);
    CHECK(comp.kind == hist::Kind::Improvement);
    hist::Record same = make_record("same", 60.5, 55.2, 16.9);
    comp = hist::compare(store, same);
    CHECK(comp.kind == hist::Kind::Stable);

    // A P99 regression or a 1% low regression alone is enough to report a regression.
    hist::Record p99_bad = make_record("p99bad", 60.0, 55.0, 19.0);
    CHECK(hist::compare(store, p99_bad).kind == hist::Kind::Regression);
    hist::Record low_bad = make_record("lowbad", 60.0, 45.0, 16.6667);
    CHECK(hist::compare(store, low_bad).kind == hist::Kind::Regression);

    // Different configuration, resolution or upscaler is not a comparable baseline.
    hist::Store other = store;
    other.records[0].config_hash = "different";
    other.records[1].render_w = 1920;
    other.records[2].upscaler = "FSR 3.1";
    comp = hist::compare(other, current);
    CHECK(!comp.available);
    CHECK(comp.kind == hist::Kind::None);
    CHECK_EQ(comp.baseline_count, 0);
    CHECK(comp.note.find("no comparable") != std::string::npos);

    // Short prior sessions are ignored as evidence.
    hist::Store short_prior;
    hist::Record s = make_record("short", 100.0, 100.0, 5.0);
    s.frames = hist::kMinFrames - 1;
    hist::append_session(short_prior, s);
    short_prior.current = static_cast<std::size_t>(-1);
    comp = hist::compare(short_prior, current);
    CHECK(!comp.available);
    CHECK(!hist::compare(store, s).available);

    // The last five comparable sessions form the baseline; older ones are outside the window.
    hist::Store window;
    for (int i = 0; i < 7; ++i) hist::append_session(window, make_record("w" + std::to_string(i), 10.0 + 10.0 * i, 55.0, 16.6667));
    window.current = static_cast<std::size_t>(-1);
    const hist::Record wcur = make_record("wcur", 50.0, 55.0, 16.6667);   // last five: 30,40,50,60,70 -> median 50
    comp = hist::compare(window, wcur);
    CHECK(comp.available);
    CHECK_EQ(comp.baseline_count, 5);
    CHECK_MSG(std::fabs(comp.baseline_avg_fps - 50.0) < 1e-6, "window median");
    CHECK(comp.kind == hist::Kind::Stable);

    // With two baselines the median is the mean of the middle two values (50, 60 -> 55).
    hist::Store two;
    hist::append_session(two, make_record("t1", 50.0, 55.0, 16.6667));
    hist::append_session(two, make_record("t2", 60.0, 55.0, 16.6667));
    two.current = static_cast<std::size_t>(-1);
    comp = hist::compare(two, make_record("tcur", 55.0, 55.0, 16.6667));
    CHECK(comp.available);
    CHECK_EQ(comp.baseline_count, 2);
    CHECK_MSG(std::fabs(comp.baseline_avg_fps - 55.0) < 1e-6, "even median");
    CHECK(comp.kind == hist::Kind::Stable);

    // store.current is never part of its own baseline.
    hist::Store with_current;
    hist::append_session(with_current, make_record("prior", 60.0, 55.0, 16.6667));
    hist::append_session(with_current, make_record("now", 54.0, 55.0, 16.6667));
    comp = hist::compare(with_current, with_current.records[with_current.current]);
    CHECK_EQ(comp.baseline_count, 1);
    CHECK(comp.kind == hist::Kind::Regression);
}

NXTEST(gpu_and_driver_identity_must_match_for_baseline) {
    hist::Store store;
    CHECK_EQ(hist::append_session(store, make_record("prior", 60.0, 55.0, 16.0)), 0u);
    store.current = static_cast<std::size_t>(-1);
    hist::Record current = make_record("current", 54.0, 55.0, 16.0);
    CHECK(hist::compare(store, current).available);

    // A raw driver-version update must not turn slower frames into a regression against the old driver.
    hist::Record new_driver = current;
    new_driver.gpu_driver_version = 0x0240e002;
    hist::Comparison comp = hist::compare(store, new_driver);
    CHECK(!comp.available);
    CHECK(comp.kind == hist::Kind::None);
    CHECK_EQ(comp.baseline_count, 0);
    CHECK_MSG(comp.note.find("no comparable") != std::string::npos, comp.note.c_str());
    CHECK(hist::comparison_key(new_driver) != hist::comparison_key(current));
    new_driver.gpu_driver = "25.1.1";
    CHECK(!hist::compare(store, new_driver).available);

    // A different GPU (name or vendor/device id) is also not comparable.
    hist::Record new_gpu = current;
    new_gpu.gpu_name = "Radeon RX 9070 XT";
    CHECK(!hist::compare(store, new_gpu).available);
    hist::Record other_vendor = current;
    other_vendor.gpu_vendor_id = 0x10de;
    CHECK(!hist::compare(store, other_vendor).available);
    hist::Record other_device = current;
    other_device.gpu_device_id = 0x1234;
    CHECK(!hist::compare(store, other_device).available);

    // The formatted driver text is saved for display; the raw identity tuple decides comparability.
    hist::Record reformatted = current;
    reformatted.gpu_driver = "24.12.1 (formatting changed)";
    CHECK(hist::compare(store, reformatted).available);

    // A legacy record without GPU/driver fields cannot match a recorded identity.
    hist::Store legacy_store;
    hist::Record legacy = make_record("legacy", 60.0, 55.0, 16.0);
    legacy.gpu_name.clear();
    legacy.gpu_vendor_id = 0;
    legacy.gpu_device_id = 0;
    legacy.gpu_driver_version = 0;
    legacy.gpu_driver.clear();
    CHECK_EQ(hist::append_session(legacy_store, legacy), 0u);
    legacy_store.current = static_cast<std::size_t>(-1);
    CHECK(!hist::compare(legacy_store, current).available);

    // An old-format v1 file saved without the GPU/driver keys still loads and never matches a device identity.
    TempDir tmp;
    const std::string path = tmp.file("legacy-history.txt");
    write_with_checksum(path,
        "[session]\ncompleted=1\nsession_id=legacy\nengine_build=abc123\nconfig_hash=feedfacecafebeef\n"
        "mode=Manual\ntarget_fps=60\nupscaler_configured=DLSS\nupscaler=DLSS\nupscaler_fallback=0\n"
        "framegen=off\nrender_width=1280\nrender_height=720\noutput_width=1920\noutput_height=1080\n"
        "screen_width=1920\nscreen_height=1080\nupscale_percent=67\nframes=600\nduration_ms=10000\n"
        "avg_fps=60\nlow1_fps=55\np99_ms=16\n");
    hist::Store legacy_file;
    CHECK(hist::load_file(path, legacy_file).status == hist::LoadStatus::Loaded);
    CHECK_EQ(legacy_file.records.size(), 1u);
    CHECK(legacy_file.records[0].gpu_name.empty());
    CHECK_EQ(legacy_file.records[0].gpu_vendor_id, 0u);
    CHECK_EQ(legacy_file.records[0].gpu_device_id, 0u);
    CHECK_EQ(legacy_file.records[0].gpu_driver_version, 0u);
    CHECK(legacy_file.records[0].gpu_driver.empty());
    legacy_file.current = static_cast<std::size_t>(-1);
    CHECK(!hist::compare(legacy_file, current).available);
}

NXTEST(config_fingerprint_is_stable_and_bounded) {
    TempDir tmp;
    const std::string path = tmp.file("emblemweave.ini");
    CHECK_EQ(hist::config_fingerprint(path), std::string("missing"));
    write_text(path, "");
    CHECK_EQ(hist::config_fingerprint(path), hist::checksum_hex(""));
    write_text(path, "[perf]\nmode = manual\n");
    const std::string first = hist::config_fingerprint(path);
    CHECK_EQ(first.size(), 16u);
    CHECK_EQ(hist::config_fingerprint(path), first);
    write_text(path, "[perf]\nmode = aggressive\n");
    CHECK(hist::config_fingerprint(path) != first);
    write_text(path, std::string(1024 * 1024 + 1, 'x'));
    CHECK_EQ(hist::config_fingerprint(path), std::string("too-large"));
}
