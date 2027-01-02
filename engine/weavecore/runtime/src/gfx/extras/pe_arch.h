// SPDX-License-Identifier: GPL-3.0-or-later
// Minimal PE machine check for vendor DLLs that the x64 runtime loads by name.
// An SDK archive can hold an ARM64 or x86 DLL with the expected file name; the
// Windows loader rejects it only later with error 193, after the launcher and
// runtime have already reported the upscaler as available.
#pragma once

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <string>

namespace nxrt::extras::pe_arch {

inline constexpr uint16_t kMachineAmd64 = 0x8664;
inline constexpr uint16_t kMachineArm64 = 0xAA64;
inline constexpr uint16_t kMachineI386 = 0x014C;

struct Check {
    bool ok = false;
    bool exists = false;
    std::string reason;
};

inline Check machine_result(uint16_t machine) {
    if (machine == kMachineAmd64) return {true, true, "is an x64 PE image"};
    if (machine == kMachineArm64) return {false, true, "is an ARM64 PE image (need x64 / IMAGE_FILE_MACHINE_AMD64)"};
    if (machine == kMachineI386) return {false, true, "is an x86 PE image (need x64 / IMAGE_FILE_MACHINE_AMD64)"};
    char buf[96];
    std::snprintf(buf, sizeof buf, "is a PE image for machine 0x%04x (need x64 / IMAGE_FILE_MACHINE_AMD64)", machine);
    return {false, true, buf};
}

inline uint16_t u16le(const std::uint8_t* p) {
    return static_cast<uint16_t>(p[0]) | (static_cast<uint16_t>(p[1]) << 8);
}

inline uint32_t u32le(const std::uint8_t* p) {
    return static_cast<uint32_t>(p[0]) | (static_cast<uint32_t>(p[1]) << 8) | (static_cast<uint32_t>(p[2]) << 16) |
           (static_cast<uint32_t>(p[3]) << 24);
}

inline Check check_bytes(const std::uint8_t* data, std::size_t size) {
    if (!data || size < 2) return {false, true, "is truncated before the MZ header"};
    if (data[0] != 'M' || data[1] != 'Z') return {false, true, "is not a PE image (missing MZ header)"};
    if (size < 0x40) return {false, true, "is truncated before the PE offset"};
    const uint32_t pe_at = u32le(data + 0x3C);
    if (pe_at > size || size - pe_at < 6) return {false, true, "is truncated before the PE header"};
    if (data[pe_at] != 'P' || data[pe_at + 1] != 'E' || data[pe_at + 2] != '\0' || data[pe_at + 3] != '\0')
        return {false, true, "is not a PE image (missing PE header)"};
    return machine_result(u16le(data + pe_at + 4));
}

inline Check check_file(const std::filesystem::path& path) {
    std::ifstream file(path, std::ios::binary);
    if (!file) return {false, false, "cannot be opened"};
    std::uint8_t dos[0x40] = {};
    file.read(reinterpret_cast<char*>(dos), sizeof dos);
    const std::streamsize got = file.gcount();
    if (got < static_cast<std::streamsize>(sizeof dos)) {
        if (got < 2 || dos[0] != 'M' || dos[1] != 'Z') return {false, true, "is truncated before the MZ header"};
        return {false, true, "is truncated before the PE offset"};
    }
    if (dos[0] != 'M' || dos[1] != 'Z') return {false, true, "is not a PE image (missing MZ header)"};
    const uint32_t pe_at = u32le(dos + 0x3C);
    file.clear();
    file.seekg(static_cast<std::streamoff>(pe_at), std::ios::beg);
    if (!file) return {false, true, "is truncated before the PE header"};
    std::uint8_t pe_header[6] = {};
    file.read(reinterpret_cast<char*>(pe_header), sizeof pe_header);
    if (file.gcount() < static_cast<std::streamsize>(sizeof pe_header))
        return {false, true, "is truncated before the PE header"};
    if (pe_header[0] != 'P' || pe_header[1] != 'E' || pe_header[2] != '\0' || pe_header[3] != '\0')
        return {false, true, "is not a PE image (missing PE header)"};
    return machine_result(u16le(pe_header + 4));
}

}  // namespace nxrt::extras::pe_arch
