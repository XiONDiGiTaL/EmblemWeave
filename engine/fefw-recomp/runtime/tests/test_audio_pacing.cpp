// SPDX-License-Identifier: GPL-3.0-or-later
// The audio renderer's queue pacing policy (src/services/audren/Dsp/AudioQueuePacing.h) and the active-sink snapshot
// (src/services/audio_sink.cpp): when an underrun is seen, the safety queue target grows in bounded steps and falls slowly back;
// the wait between queue checks is computed from the queue level instead of polling every millisecond.
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

#include "../src/services/audren/Dsp/AudioQueuePacing.h"
#include "nxrt/audio_sink.h"
#include "test_framework.h"

NXTEST_GROUP(audio_pacing)

using namespace nxrt;

namespace {
constexpr int64_t kMs = 1'000'000;
}

NXTEST(queue_pacing_raises_after_an_underrun_and_decays_when_clean) {
    audren::AudioQueuePacing pacing;
    pacing.reset(0, 0);
    CHECK_EQ(pacing.target_ns(), 40 * kMs);

    // One new underrun raises the target one step; asking again with the same total does nothing.
    CHECK_EQ(pacing.observe(1, 1'000 * kMs), 60 * kMs);
    CHECK_EQ(pacing.observe(1, 2'000 * kMs), 0);
    CHECK_EQ(pacing.target_ns(), 60 * kMs);
    CHECK_EQ(pacing.observe(2, 3'000 * kMs), 80 * kMs);
    CHECK_EQ(pacing.observe(3, 4'000 * kMs), 0);
    CHECK_EQ(pacing.target_ns(), 80 * kMs);   // never above the 80 ms ceiling

    // The clean window restarts at the last underrun: 29 s later nothing has changed, just after 30 s it steps down 5 ms.
    CHECK_EQ(pacing.observe(3, 33'000 * kMs), 0);
    CHECK_EQ(pacing.observe(3, 34'001 * kMs), 75 * kMs);
    CHECK_EQ(pacing.target_ns(), 75 * kMs);
    // Slowly back to the 40 ms baseline, never below it.
    int64_t now = 34'001 * kMs;
    for (int i = 0; i < 20; ++i) {
        now += 30'001 * kMs;
        pacing.observe(3, now);
    }
    CHECK_EQ(pacing.target_ns(), 40 * kMs);

    // A sink that is replaced starts its counters at zero: the target is kept and the clean window restarts.
    pacing.observe(4, now + 1 * kMs);
    const int64_t raised = pacing.target_ns();
    CHECK_EQ(raised, 60 * kMs);
    const int64_t at_reset = now + 2 * kMs;
    CHECK_EQ(pacing.observe(0, at_reset), 0);
    CHECK_EQ(pacing.target_ns(), raised);
}

NXTEST(queue_pacing_sleeps_until_the_queue_reaches_the_target) {
    constexpr int64_t kTarget = 40 * kMs;
    constexpr int64_t kGiveUp = 100 * kMs;
    CHECK_EQ(audren::AudioQueuePacing::wait_ns(45 * kMs, kTarget, kGiveUp, 0), 5 * kMs);
    CHECK_EQ(audren::AudioQueuePacing::wait_ns(40 * kMs, kTarget, kGiveUp, 0), 0);
    CHECK_EQ(audren::AudioQueuePacing::wait_ns(39 * kMs, kTarget, kGiveUp, 0), 0);
    // The wait is capped by the give-up time so a stuck device cannot stall the guest.
    CHECK_EQ(audren::AudioQueuePacing::wait_ns(500 * kMs, kTarget, kGiveUp, 0), 100 * kMs);
    CHECK_EQ(audren::AudioQueuePacing::wait_ns(45 * kMs, kTarget, kGiveUp, kGiveUp), 0);
    // A tiny remainder still sleeps at least 1 ms instead of spinning.
    CHECK_EQ(audren::AudioQueuePacing::wait_ns(40 * kMs + 1000, kTarget, kGiveUp, 0), audren::AudioQueuePacing::kMinWaitNs);
}

NXTEST(active_sink_snapshot_reports_name_queue_and_counters) {
    auto paced = audio::make_paced_sink();
    audio::set_sink(paced);
    REQUIRE(paced->open(48000, 2));
    std::vector<int16_t> pcm(4800 * 2, 0);   // 100 ms
    CHECK_EQ(paced->write(pcm.data(), 4800), 4800u);

    const audio::AudioSnapshot snap = audio::snapshot();
    CHECK_EQ(snap.sink, std::string("paced"));
    CHECK_EQ(snap.stats.sample_rate, 48000u);
    CHECK_EQ(snap.stats.frames_written, 4800ull);
    CHECK_EQ(snap.stats.frames_accepted, 4800ull);
    CHECK_EQ(snap.stats.underruns, 0ull);
    CHECK(snap.queued_frames > 0u);
    CHECK(snap.queued_frames <= 4800u);

    audio::set_sink(std::make_shared<audio::NullSink>());
    const audio::AudioSnapshot null_snap = audio::snapshot();
    CHECK_EQ(null_snap.sink, std::string("null"));
}
