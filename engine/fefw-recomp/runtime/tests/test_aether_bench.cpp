// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER Benchmark Lab test: validates the deterministic component benchmarks
// (cache conflict/spread traces and Oracle overhead), prints the JSON report,
// and writes it when NXRT_AETHER_BENCH_JSON is set.
#include "test_framework.h"

#include <cstdlib>
#include <string>

#include "nxrt/aether.h"

NXTEST_GROUP(aether_bench)

NXTEST(component_benchmarks_are_correct_and_deterministic) {
    using namespace nxrt::aether;
    const bench::Report r = bench::run();
    CHECK(r.conflict_direct.lookups == 200000);
    CHECK_EQ(r.conflict_direct.lookups, r.conflict_two_way.lookups);
    CHECK_EQ(r.conflict_direct.lookups, r.conflict_four_way.lookups);
    CHECK_EQ(r.spread_direct.lookups, static_cast<std::size_t>(200000));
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
    CHECK(r.conflict_four_way.ns_per_lookup > 0.0);
    CHECK(r.oracle_frames == 3600);
    CHECK(r.oracle_decisions >= 1);
    CHECK(r.oracle_rollbacks >= 1);
    CHECK(r.oracle_ns_per_frame > 0.0);
    const std::string json = bench::report_json(r);
    CHECK(json.find("\"scope\":\"synthetic component microbenchmark; not gameplay FPS\"") != std::string::npos);
    CHECK(json.find("\"four_way\"") != std::string::npos);
    std::printf("AETHER_BENCH_JSON %s\n", json.c_str());
    if (const char* path = std::getenv("NXRT_AETHER_BENCH_JSON"); path && *path) {
        CHECK_MSG(bench::write_report_json(r, path), std::string("could not write ") + path);
    }
}
