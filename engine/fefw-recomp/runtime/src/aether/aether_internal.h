// SPDX-License-Identifier: GPL-3.0-or-later
// Shared internal declarations for AETHER runtime modules.
#pragma once

#include "nxrt/aether.h"

namespace nxrt::aether::detail {

// Queries CPU, memory, power and handheld state through the platform layer.
Capabilities detect_capabilities();

}  // namespace nxrt::aether::detail
