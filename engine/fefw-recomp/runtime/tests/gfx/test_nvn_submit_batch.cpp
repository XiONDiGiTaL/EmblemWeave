// SPDX-License-Identifier: GPL-3.0-or-later
// [nvn] submit_batch = auto: frame batching where a kernel submission walks imported host-memory pools.
#include "nvn_gpu_internal.h"
#include "test_framework.h"

NXTEST_GROUP(gfx_nvn_submit_batch)

using namespace nxrt::nvn::be::gpu;

NXTEST(auto_selects_frame_batching_for_linux_and_wine_non_nvidia) {
    CHECK(submit_batch_auto_frame(false, true, false));    // native Linux, RADV/ANV
    CHECK(submit_batch_auto_frame(true, false, false));    // Wine, non-NVIDIA
    CHECK(!submit_batch_auto_frame(false, false, false));  // native Windows, non-NVIDIA
    CHECK(!submit_batch_auto_frame(false, true, true));    // native Linux, NVIDIA
    CHECK(!submit_batch_auto_frame(true, false, true));    // Wine, NVIDIA
    CHECK(!submit_batch_auto_frame(false, false, true));   // native Windows, NVIDIA
    CHECK(!submit_batch_auto_frame(true, true, true));     // NVIDIA stays unbatched if both flags are set
}
