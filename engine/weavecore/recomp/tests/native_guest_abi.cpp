// SPDX-License-Identifier: GPL-3.0-or-later
//
// Native compilation smoke test for the generated-code contract. It does not
// lift or run a game; it makes the ABI header and the non-MSVC compiler flags
// (C++20, no exceptions/RTTI, 128-bit atomics) a CI gate.
#include <nxrecomp/ctx.h>

#include <cstdio>

namespace {

void sample_function(Ctx*, uint64_t) {}

}  // namespace

int main() {
    // The generated modules use the same descriptor shape. Keeping one local
    // descriptor here checks that the header is usable without Windows SDK
    // types or MSVC-only attributes.
    const NxModule module{"native-abi-smoke", 0, 0, 0, nullptr, 0, nullptr, 0, nullptr, 0, nullptr};
    if (module.name == nullptr || module.index != 0) return 1;
    sample_function(nullptr, 0);
    std::printf("native guest ABI smoke: %s, ABI %u\n", module.name, NXRECOMP_ABI_VERSION);
    return NXRECOMP_ABI_VERSION == 3 ? 0 : 1;
}
