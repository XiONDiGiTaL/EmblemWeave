// SPDX-License-Identifier: GPL-3.0-or-later
// Web (no-GPU yet) stand-ins for NVN back-end pieces that the pure front end references:
// DLSS is not built, and texture residency (which owns Vulkan buffers) is inert until a WebGPU back end exists.
#include <vector>

#include "nvn_impl.h"

namespace nxrt::nvn::be::gpu {
bool residency_on() { return false; }
bool spirv_pool_feedback(std::vector<uint32_t>&) { return true; }
void residency_unmarked() {}
}
