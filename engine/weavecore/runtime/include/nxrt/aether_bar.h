// SPDX-License-Identifier: GPL-3.0-or-later
// AETHER BAR Intelligence: CPU-visible GPU memory capability reporting and
// BAR-aware allocation/transfer policy. The engine's Vulkan device layer and
// VMA remain the owners of allocation; this module only describes capabilities
// and chooses a strategy that the device layer applies through VMA.
#pragma once

#include <cstdint>
#include <string>

namespace nxrt::aether {

constexpr std::uint32_t kBarMaxMemoryHeaps = 16;
constexpr std::uint32_t kBarMaxMemoryTypes = 32;
constexpr std::uint32_t kBarInvalidType = 0xffffffffu;

// Portable mirrors of the Vulkan memory property bits AETHER needs. Keeping
// them independent of Vulkan headers lets policy tests run without a GPU.
constexpr std::uint32_t kBarHostVisible = 1u << 0;
constexpr std::uint32_t kBarHostCoherent = 1u << 1;
constexpr std::uint32_t kBarHostCached = 1u << 2;
constexpr std::uint32_t kBarDeviceLocal = 1u << 3;
constexpr std::uint32_t kBarDeviceCoherent = 1u << 4;
constexpr std::uint32_t kBarProtected = 1u << 5;

struct BarHeapInfo {
    std::uint64_t size_bytes = 0;
    std::uint64_t budget_bytes = 0;
    std::uint64_t usage_bytes = 0;
    bool device_local = false;
};

struct BarMemoryTypeInfo {
    std::uint32_t heap_index = 0;
    std::uint32_t flags = 0;
};

struct BarCapabilities {
    bool detected = false;                 // queried from Vulkan memory properties
    bool host_visible = false;
    bool host_coherent = false;
    bool host_cached = false;
    bool cpu_visible_vram = false;         // a host-visible device-local type exists
    bool cpu_visible_vram_coherent = false;
    bool unified_memory = false;
    bool memory_budget_available = false;  // VK_EXT_memory_budget returned usable figures
    bool pci_bus_info_available = false;   // VK_EXT_pci_bus_info was queried
    bool memory_priority_available = false;
    bool pageable_device_local_available = false;
    bool buffer_device_address_available = false;
    // Vulkan memory properties cannot prove ReBAR configuration. This is
    // always false; cpu_visible_vram only reports the CPU-visible VRAM capability.
    bool rebar_claimed = false;
    std::uint32_t direct_memory_type = kBarInvalidType;
    std::uint32_t host_memory_type = kBarInvalidType;
    std::uint32_t readback_memory_type = kBarInvalidType;
    std::uint32_t non_coherent_atom_bytes = 0;
    std::uint32_t heap_count = 0;
    BarHeapInfo heaps[kBarMaxMemoryHeaps] = {};
    std::uint32_t memory_type_count = 0;
    BarMemoryTypeInfo memory_types[kBarMaxMemoryTypes] = {};
    std::uint32_t pci_domain = 0, pci_bus = 0, pci_device = 0, pci_function = 0;
    char source[32] = {};
};

enum class MemoryStrategy : std::uint8_t {
    Fallback = 0,   // leave the existing allocator path unchanged
    DirectBar,      // persistent mapped coherent CPU-visible device-local memory
    Staging,        // conventional host-visible staging transfer
    GpuLocal,       // device-local GPU resource
    HostSystem,     // coherent host memory used directly by the GPU
    ReadbackHost,   // host-cached readback memory
};

enum class TransferCategory : std::uint8_t {
    DynamicBuffer = 0,
    TextureUpload,
    Readback,
    Other,
};

struct BarRequest {
    std::uint64_t size_bytes = 0;
    bool host_write = false;
    bool host_read = false;
    bool gpu_read = false;
    bool gpu_write = false;
    bool persistent_cpu_access = false;
    bool texture = false;
    bool staging = false;
    bool dynamic = false;
    bool memory_pressure = false;
    bool direct_disabled = false;
    bool direct_cap_reached = false;
};

struct BarDecision {
    MemoryStrategy strategy = MemoryStrategy::Fallback;
    std::uint32_t memory_type = kBarInvalidType;
    bool persistent_map = false;
    bool coherent = false;
    bool flush_required = false;
    std::uint32_t atom_bytes = 0;
    const char* reason = "fallback to existing allocator";
};

struct BarTransferSample {
    TransferCategory category = TransferCategory::Other;
    MemoryStrategy strategy = MemoryStrategy::Staging;
    std::uint64_t bytes = 0;
    std::uint64_t cpu_ns = 0;
    bool batched = false;
};

struct BarCategoryStats {
    std::uint64_t transfers = 0;
    std::uint64_t bytes = 0;
    std::uint64_t cpu_ns = 0;
    std::uint64_t direct_transfers = 0;
    std::uint64_t direct_bytes = 0;
    std::uint64_t staging_transfers = 0;
    std::uint64_t staging_bytes = 0;
};

struct BarStats {
    std::uint64_t allocations = 0;
    std::uint64_t allocation_bytes = 0;
    std::uint64_t direct_allocations = 0;
    std::uint64_t direct_alloc_bytes = 0;
    std::uint64_t direct_active_count = 0;
    std::uint64_t direct_active_bytes = 0;
    std::uint64_t staging_allocations = 0;
    std::uint64_t staging_alloc_bytes = 0;
    std::uint64_t staging_active_bytes = 0;
    std::uint64_t host_allocations = 0;
    std::uint64_t host_alloc_bytes = 0;
    std::uint64_t fallback_allocations = 0;
    std::uint64_t fallback_alloc_bytes = 0;
    std::uint64_t flush_calls = 0;
    std::uint64_t flush_bytes = 0;
    std::uint64_t invalidate_calls = 0;
    std::uint64_t invalidate_bytes = 0;
    std::uint64_t transfers = 0;
    std::uint64_t transfer_bytes = 0;
    std::uint64_t transfer_cpu_ns = 0;
    std::uint64_t direct_transfers = 0;
    std::uint64_t direct_transfer_bytes = 0;
    std::uint64_t staging_transfers = 0;
    std::uint64_t staging_transfer_bytes = 0;
    std::uint64_t texture_transfers = 0;
    std::uint64_t texture_bytes = 0;
    std::uint64_t texture_cpu_ns = 0;
    std::uint64_t batched_transfers = 0;
    std::uint64_t oracle_decisions = 0;
    std::uint64_t rollbacks = 0;
    bool direct_allowed = true;
    bool pressure_suppressed = false;
    bool measurement_rollback = false;
    double direct_ns_per_byte = 0.0;
    double staging_ns_per_byte = 0.0;
    BarCategoryStats dynamic_buffer;
    BarCategoryStats texture_upload;
    BarCategoryStats readback;
    BarCategoryStats other;
};

constexpr const char* kBarVersion = "1";
constexpr std::uint64_t kBarDirectMaxBytes = 16ull << 20;
constexpr std::uint64_t kBarDirectActiveMaxBytes = 64ull << 20;   // total active direct BAR placement limit

const char* memory_strategy_name(MemoryStrategy strategy);
const char* transfer_category_name(TransferCategory category);

// Pure policy calculation, exposed for tests and diagnostics.
std::uint64_t bar_direct_limit_bytes(const BarCapabilities& caps);
BarDecision plan_bar(const BarCapabilities& caps, const BarRequest& request);

// Runtime policy: uses the registered capabilities, current AETHER Oracle
// pressure/rollback state, and optional device budgets.
BarDecision bar_choose(const BarRequest& request);
BarCapabilities bar_capabilities();
BarStats bar_stats();
bool bar_active();
bool bar_direct_available();

// Called by the Vulkan device layer with queried VkPhysicalDeviceMemoryProperties2
// data. Optional extensions are represented by the false flags and zero values
// when they are unavailable.
void register_bar_capabilities(const BarCapabilities& caps);
void bar_record_allocation(MemoryStrategy strategy, std::uint64_t bytes);
void bar_record_release(MemoryStrategy strategy, std::uint64_t bytes);
void bar_record_transfer(const BarTransferSample& sample);
void bar_record_flush(std::uint64_t bytes);
void bar_record_invalidate(std::uint64_t bytes);

}  // namespace nxrt::aether
