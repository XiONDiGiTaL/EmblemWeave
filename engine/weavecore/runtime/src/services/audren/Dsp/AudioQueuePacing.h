// SPDX-License-Identifier: GPL-3.0-or-later
// Queue pacing policy for the audio renderer (AudioProcessor::Wait). The renderer keeps a small safety margin of audio queued on a
// device with its own clock. A CPU stall (shader compilation, asset loading, a busy cutscene) can empty that margin and cause an
// audible underrun. The policy then raises the target by one bounded step (40 -> 60 -> 80 ms) so a repeated spike does not click
// again, and lowers it slowly back to the 40 ms baseline after 30 s without another underrun. Latency therefore only grows when
// the machine has actually starved the device, and never exceeds 80 ms.
#pragma once
#include <algorithm>
#include <cstdint>

namespace nxrt::audren {

class AudioQueuePacing {
  public:
    static constexpr int64_t kBaseTargetNs = 40'000'000;
    static constexpr int64_t kMaxTargetNs = 80'000'000;
    static constexpr int64_t kRaiseStepNs = 20'000'000;
    static constexpr int64_t kDecayStepNs = 5'000'000;
    static constexpr int64_t kDecayAfterNs = 30'000'000'000;
    static constexpr int64_t kMinWaitNs = 1'000'000;

    // Start at the baseline target and take the sink's current underrun count as the reference.
    void reset(int64_t now_ns, uint64_t underruns) {
        target_ns_ = kBaseTargetNs;
        last_underruns_ = underruns;
        healthy_since_ns_ = now_ns;
    }

    int64_t target_ns() const { return target_ns_; }
    uint64_t last_underruns() const { return last_underruns_; }

    // Test seam: shorten the clean window so an integration test can observe the decay path without waiting 30 s. Reset keeps
    // the configured window; production leaves the 30 s default in place.
    void set_decay_after_ns_for_tests(int64_t decay_after_ns) { decay_after_ns_ = std::max<int64_t>(0, decay_after_ns); }

    // Feed the sink's total underrun count. Returns the new target in ns when it changed, otherwise 0.
    int64_t observe(uint64_t underruns, int64_t now_ns) {
        if (underruns > last_underruns_) {
            last_underruns_ = underruns;
            healthy_since_ns_ = now_ns;
            if (target_ns_ < kMaxTargetNs) {
                target_ns_ = std::min(kMaxTargetNs, target_ns_ + kRaiseStepNs);
                return target_ns_;
            }
            return 0;
        }
        if (underruns < last_underruns_) {
            // A new sink or a reopened stream starts its counters at zero. Keep the current target and restart the clean window.
            last_underruns_ = underruns;
            healthy_since_ns_ = now_ns;
            return 0;
        }
        if (target_ns_ > kBaseTargetNs && now_ns >= healthy_since_ns_ + decay_after_ns_) {
            target_ns_ = std::max(kBaseTargetNs, target_ns_ - kDecayStepNs);
            healthy_since_ns_ = now_ns;
            return target_ns_;
        }
        return 0;
    }

    // How long the pacing thread may sleep before it checks the queue again. Sleeps until the queue would drain to target_ns,
    // capped by the caller's give-up time. A positive wait is at least 1 ms so a tiny remainder does not turn into a spin.
    static int64_t wait_ns(int64_t queued_ns, int64_t target_ns, int64_t give_up_ns, int64_t now_ns) {
        if (queued_ns <= target_ns || now_ns >= give_up_ns) return 0;
        const int64_t drain = queued_ns - target_ns;
        const int64_t budget = give_up_ns - now_ns;
        return std::max(drain < budget ? drain : budget, kMinWaitNs);
    }

  private:
    int64_t target_ns_ = kBaseTargetNs;
    int64_t healthy_since_ns_ = 0;
    int64_t decay_after_ns_ = kDecayAfterNs;
    uint64_t last_underruns_ = 0;
};

}  // namespace nxrt::audren
