// SPDX-License-Identifier: GPL-3.0-or-later
// Shared internal declarations for AETHER runtime modules.
#pragma once

#include "nxrt/aether.h"
#include "nxrt/aether_bar.h"

namespace nxrt::aether::detail {

// Queries CPU, memory, power and handheld state through the platform layer.
Capabilities detect_capabilities();

// BAR Intelligence state hooks owned by bar.cpp. AETHER calls these from its
// init/shutdown, Oracle evaluation, gauges, summary and JSON paths.
void bar_reset();
void bar_configure(bool enabled, bool log);
void bar_oracle_observe(bool memory_pressure, bool calm);
void bar_register_gauges();
std::string bar_summary();
std::string bar_json();

}  // namespace nxrt::aether::detail
