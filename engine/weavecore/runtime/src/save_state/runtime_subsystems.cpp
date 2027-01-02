// SPDX-License-Identifier: GPL-3.0-or-later
// Runtime-owned checkpoint subsystems for the restricted resumable execution model.
//
// Only the two subsystems that can genuinely capture and restore state today are registered here: guest memory and guest
// execution contexts (guest threads, CPU registers and CFI-reconstructed continuation frames). Graphics, audio, input,
// filesystem/package state and legacy-module execution are NOT registered, so save_state::capabilities() stays false.
#include "nxrt/save_state.h"

#include <memory>
#include <string>
#include <vector>

#include "nxrt/execution.h"
#include "nxrt/memory.h"

namespace nxrt::save_state {
namespace {

class RuntimeExecutionBarrier final : public ExecutionBarrier {
public:
    bool quiesce(std::string* err) override {
        const execution::BarrierOutcome outcome = execution::quiesce_runtime(&m_reason);
        if (err) *err = m_reason;
        if (outcome.quiesced()) m_owned = true;
        return outcome.quiesced();
    }
    execution::BarrierOutcome quiesce_outcome(std::string* err) override {
        const execution::BarrierOutcome outcome = execution::quiesce_runtime(err);
        m_reason = outcome.reason;
        if (outcome.quiesced()) m_owned = true;
        return outcome;
    }
    void resume() override {
        // A Busy/Unavailable/Unsafe/TimedOut/ShuttingDown request never acquired the global barrier: releasing it
        // here would wake threads parked by another operation.
        if (!m_owned) return;
        m_owned = false;
        execution::resume_runtime();
    }
    ~RuntimeExecutionBarrier() override { resume(); }

private:
    bool m_owned = false;
    std::string m_reason;
};

}  // namespace

std::unique_ptr<ExecutionBarrier> make_runtime_execution_barrier() {
    return std::make_unique<RuntimeExecutionBarrier>();
}

bool register_runtime_checkpoint_subsystems(SnapshotCoordinator& coordinator, std::string* err) {
    SnapshotSubsystem memory;
    memory.id = "guest_memory";
    memory.name = "Guest memory";
    memory.version = 1;
    memory.capture = [](std::vector<uint8_t>* payload, std::string* e) { return mem::snapshot_capture(payload, e); };
    memory.restore = [](const std::vector<uint8_t>& payload, std::string* e) { return mem::snapshot_restore(payload, e); };
    if (!coordinator.add_subsystem(std::move(memory), err)) return false;

    SnapshotSubsystem exec;
    exec.id = "execution";
    exec.name = "Guest execution contexts";
    exec.version = 1;
    exec.dependencies = {"guest_memory"};
    exec.capture = [](std::vector<uint8_t>* payload, std::string* e) { return execution::capture_state(payload, e); };
    exec.restore = [](const std::vector<uint8_t>& payload, std::string* e) { return execution::restore_state(payload, e); };
    if (!coordinator.add_subsystem(std::move(exec), err)) return false;
    return true;
}

}  // namespace nxrt::save_state
