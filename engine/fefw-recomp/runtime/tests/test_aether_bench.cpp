// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER Benchmark Lab test: validates the deterministic component benchmarks
// (cache conflict/spread traces and Oracle overhead), prints the JSON report,
// and writes it when NXRT_AETHER_BENCH_JSON is set.
#include "test_framework.h"

#include <cmath>
#include <cstdlib>
#include <string>

#include "nxrt/aether.h"

NXTEST_GROUP(aether_bench)

NXTEST(component_benchmarks_are_correct_and_deterministic) {
    using namespace nxrt::aether;
    const bench::Report r = bench::run();
    // Every result must account for all measured requests with a consistent
    // hit rate. Timing comparisons are reported but not asserted here because
    // host load can vary. The production choice rule is documented in
    // AETHER_PERFORMANCE.md and AETHER_DEVELOPMENT.md.
    auto check_result = [](const bench::CacheResult& c) {
        CHECK_EQ(c.lookups, static_cast<std::uint64_t>(1000000));
        CHECK_EQ(c.hits + c.misses, c.lookups);
        CHECK_EQ(c.misses, c.lookups - c.hits);
        CHECK(c.hit_rate >= 0.0 && c.hit_rate <= 1.0);
        CHECK(std::fabs(c.hit_rate - static_cast<double>(c.hits) / static_cast<double>(c.lookups)) < 1e-6);
        CHECK(c.ns_per_lookup > 0.0);
    };
    check_result(r.conflict_direct);
    check_result(r.conflict_two_way);
    check_result(r.conflict_four_way);
    check_result(r.spread_direct);
    check_result(r.spread_two_way);
    check_result(r.spread_four_way);
    CHECK_EQ(r.conflict_four_way.misses, static_cast<std::uint64_t>(0));
    CHECK(r.spread_direct.misses > 0);
    CHECK(r.spread_four_way.misses > 0);
    CHECK(r.conflict_direct.correct);
    CHECK(r.conflict_two_way.correct);
    CHECK(r.conflict_four_way.correct);
    CHECK(r.spread_direct.correct);
    CHECK(r.spread_two_way.correct);
    CHECK(r.spread_four_way.correct);
    // Three targets share one direct-mapped set. The 4-way AETHER cache keeps all three after warm-up.
    CHECK(r.conflict_four_way.hit_rate > 0.99);
    CHECK(r.conflict_two_way.hit_rate > 0.55 && r.conflict_two_way.hit_rate < 0.80);
    CHECK(r.conflict_direct.hit_rate > 0.25 && r.conflict_direct.hit_rate < 0.40);   // three targets per set: last one hit
    CHECK(r.conflict_four_way.hit_rate > r.conflict_direct.hit_rate);
    CHECK(r.conflict_four_way.hit_rate > r.conflict_two_way.hit_rate);
    // A 350-target random hot set exceeds direct-mapped set capacity; associativity recovers the hits.
    CHECK(r.spread_four_way.hit_rate > 0.99);
    CHECK(r.spread_direct.hit_rate > 0.75 && r.spread_direct.hit_rate < 0.95);
    CHECK(r.spread_four_way.hit_rate > r.spread_direct.hit_rate);
    CHECK(r.oracle_frames == 3600);
    CHECK(r.oracle_decisions >= 1);
    CHECK(r.oracle_rollbacks >= 1);
    CHECK(r.oracle_ns_per_frame > 0.0);
    const std::string json = bench::report_json(r);
    CHECK(json.find("\"scope\":\"synthetic component microbenchmark; not gameplay FPS\"") != std::string::npos);
    CHECK(json.find("\"four_way\"") != std::string::npos);
    CHECK(json.find("\"misses\"") != std::string::npos);
    CHECK(json.find("\"hit_rate\"") != std::string::npos);
    CHECK(json.find("\"ns_per_lookup\"") != std::string::npos);
    std::printf("AETHER_BENCH_JSON %s\n", json.c_str());
    if (const char* path = std::getenv("NXRT_AETHER_BENCH_JSON"); path && *path) {
        CHECK_MSG(bench::write_report_json(r, path), std::string("could not write ") + path);
    }
}
