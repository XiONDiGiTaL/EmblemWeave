// SPDX-License-Identifier: GPL-3.0-or-later
// Vulkan count/fill enumeration retry and validation behavior (vk_enum_retry.h).
#include <cstdint>
#include <vector>

#include "test_framework.h"
#include "vk_enum_retry.h"
NXTEST_GROUP(gfx_vk_enum_retry)

using namespace nxrt::gfx;

namespace {

std::int32_t fill_values(uint32_t* count, int* out, uint32_t written, int first) {
    if (out) {
        for (uint32_t i = 0; i < written; ++i) out[i] = first + static_cast<int>(i);
    }
    *count = written;
    return vk_enum_detail::kVkSuccess;
}

}  // namespace

NXTEST(retries_when_the_initial_count_query_is_incomplete) {
    int calls = 0;
    const auto values = enumerate_retry<int>([&](uint32_t* count, int* out) {
        ++calls;
        if (calls == 1) {
            *count = 2;
            return vk_enum_detail::kVkIncomplete;
        }
        if (calls == 2) {
            *count = 1;
            return vk_enum_detail::kVkSuccess;
        }
        return fill_values(count, out, 1, 42);
    });
    CHECK(values == std::vector<int>{42});
    CHECK_EQ(calls, 3);
}

NXTEST(retries_when_the_fill_is_incomplete) {
    int calls = 0;
    const auto values = enumerate_retry<int>([&](uint32_t* count, int* out) {
        ++calls;
        if (calls == 1) {
            *count = 1;
            return vk_enum_detail::kVkSuccess;
        }
        if (calls == 2) {
            *count = 2;
            return vk_enum_detail::kVkIncomplete;
        }
        if (calls == 3) {
            *count = 2;
            return vk_enum_detail::kVkSuccess;
        }
        return fill_values(count, out, 2, 11);
    });
    CHECK(values == (std::vector<int>{11, 12}));
    CHECK_EQ(calls, 4);
}

NXTEST(stops_after_a_bounded_number_of_incomplete_results) {
    int calls = 0;
    const auto values = enumerate_retry<int>([&](uint32_t* count, int*) {
        ++calls;
        if (calls % 2 == 1) {
            *count = 1;
            return vk_enum_detail::kVkSuccess;
        }
        return vk_enum_detail::kVkIncomplete;
    });
    CHECK(values.empty());
    CHECK_EQ(calls, static_cast<int>(vk_enum_detail::kEnumerationRetries * 2));
}

NXTEST(rejects_an_error_status_from_the_count_query) {
    int calls = 0;
    const auto values = enumerate_retry<int>([&](uint32_t* count, int*) {
        ++calls;
        *count = 1;
        return static_cast<std::int32_t>(-3);
    });
    CHECK(values.empty());
    CHECK_EQ(calls, 1);
}

NXTEST(rejects_a_zero_count) {
    int calls = 0;
    const auto values = enumerate_retry<int>([&](uint32_t* count, int*) {
        ++calls;
        *count = 0;
        return vk_enum_detail::kVkSuccess;
    });
    CHECK(values.empty());
    CHECK_EQ(calls, 1);
}

NXTEST(refuses_unreasonable_driver_reported_counts) {
    int calls = 0;
    const auto values = enumerate_retry<int>([&](uint32_t* count, int*) {
        ++calls;
        *count = vk_enum_detail::kMaxEnumeratedItems + 1;
        return vk_enum_detail::kVkSuccess;
    });
    CHECK(values.empty());
    CHECK_EQ(calls, 1);
}

NXTEST(truncates_a_shrunk_written_count) {
    const auto values = enumerate_retry<int>([](uint32_t* count, int* out) {
        if (!out) {
            *count = 2;
            return vk_enum_detail::kVkSuccess;
        }
        out[0] = 11;
        out[1] = 22;
        *count = 1;
        return vk_enum_detail::kVkSuccess;
    });
    CHECK(values == std::vector<int>{11});
}

NXTEST(rejects_a_written_count_larger_than_the_allocation) {
    const auto values = enumerate_retry<int>([](uint32_t* count, int* out) {
        if (!out) {
            *count = 1;
            return vk_enum_detail::kVkSuccess;
        }
        out[0] = 11;
        *count = 2;
        return vk_enum_detail::kVkSuccess;
    });
    CHECK(values.empty());
}

NXTEST(rejects_an_error_status_from_the_fill_query) {
    const auto values = enumerate_retry<int>([](uint32_t* count, int* out) {
        if (!out) {
            *count = 1;
            return vk_enum_detail::kVkSuccess;
        }
        return static_cast<std::int32_t>(-3);
    });
    CHECK(values.empty());
}
