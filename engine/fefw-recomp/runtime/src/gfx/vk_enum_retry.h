// SPDX-License-Identifier: GPL-3.0-or-later
// Bounded retry helper for Vulkan's count/fill enumeration functions.
#pragma once

#include <cstddef>
#include <cstdint>
#include <vector>

namespace nxrt::gfx {

namespace vk_enum_detail {
constexpr std::int32_t kVkSuccess = 0;
constexpr std::int32_t kVkIncomplete = 5;
constexpr std::uint32_t kMaxEnumeratedItems = 4096;
constexpr std::size_t kEnumerationRetries = 3;
}  // namespace vk_enum_detail

// Run a Vulkan count/fill enumeration with bounded retries for VK_INCOMPLETE and
// reject unreasonable driver-reported counts. A driver may shrink the written
// count on success; growing it beyond the allocation is treated as an error.
template <typename T, typename Query>
std::vector<T> enumerate_retry(Query&& query) {
    using namespace vk_enum_detail;
    for (std::size_t attempt = 0; attempt < kEnumerationRetries; ++attempt) {
        std::uint32_t count = 0;
        const std::int32_t status = query(&count, nullptr);
        if (status == kVkIncomplete) continue;
        if (status != kVkSuccess || count == 0 || count > kMaxEnumeratedItems) return {};
        std::vector<T> values(count);
        const std::int32_t fill = query(&count, values.data());
        if (fill == kVkSuccess) {
            if (count > values.size()) return {};
            values.resize(count);
            return values;
        }
        if (fill != kVkIncomplete) return {};
    }
    return {};
}

}  // namespace nxrt::gfx
