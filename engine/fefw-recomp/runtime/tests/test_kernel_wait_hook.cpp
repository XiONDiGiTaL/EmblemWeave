// SPDX-License-Identifier: GPL-3.0-or-later
#include <atomic>
#include <chrono>
#include <thread>

#include "nxrt/kernel.h"
#include "nxrt/platform.h"
#include "nxrt/services.h"
#include "test_framework.h"

NXTEST_GROUP(kernel_wait_hook)

using namespace nxrt;

// The window thread can be waiting for input that only its own blocked hook can deliver.
NXTEST(blocked_hook_can_wake_address_wait) {
    static uint32_t word = 0;
    kernel::set_blocked_hook(platform::thread_id(), +[] {
        kernel::signal_to_address(reinterpret_cast<uint64_t>(&word), 0, 0, 1);
    });
    const uint32_t rc = kernel::wait_for_address(reinterpret_cast<uint64_t>(&word), 2, 0, 200'000'000);
    kernel::set_blocked_hook(0, nullptr);
    CHECK_EQ(rc, kernel::kOk);
}

// An applet can finish while the window thread is servicing its keyboard. The
// event is already set when the hook returns, so no second wake is needed.
NXTEST(applet_event_signalled_by_blocked_hook) {
    static services::ServiceEvent event;
    static int calls;
    calls = 0;
    event.clear();
    const uint32_t handle = event.new_handle();
    int32_t index = -1;
    kernel::set_blocked_hook(platform::thread_id(), +[] {
        if (++calls == 1) event.signal();
    });
    const uint32_t rc = kernel::wait_synchronization(&handle, 1, 200'000'000, &index);
    kernel::set_blocked_hook(0, nullptr);
    kernel::handle_close(handle);
    CHECK_EQ(rc, kernel::kOk);
    CHECK_EQ(index, 0);
    CHECK_EQ(calls, 1);
}

// A new question can arrive after the first poll. Unrelated events must not
// keep the keyboard from polling again while the window thread is blocked.
NXTEST(blocked_hook_runs_during_frequent_notifications) {
    static services::ServiceEvent event;
    static int polls;
    polls = 0;
    event.clear();
    const uint32_t handle = event.new_handle();
    int32_t index = -1;
    kernel::set_blocked_hook(platform::thread_id(), +[] {
        if (++polls == 2) event.signal();
    });
    // The audio renderer signals an unrelated event every 5 ms. Waiting for
    // a quiet 10 ms interval would keep the keyboard from opening.
    std::atomic<bool> stop{false};
    std::thread audio([&] {
        while (!stop.load()) {
            kernel::notify_waitable_changed();
            std::this_thread::sleep_for(std::chrono::milliseconds(5));
        }
    });
    const uint32_t rc = kernel::wait_synchronization(&handle, 1, 200'000'000, &index);
    kernel::set_blocked_hook(0, nullptr);
    stop = true;
    audio.join();
    kernel::handle_close(handle);
    CHECK_EQ(rc, kernel::kOk);
    CHECK_EQ(index, 0);
}
