// SPDX-License-Identifier: GPL-3.0-or-later
// The x64 runtime must not accept an ARM64 or x86 Streamline DLL just because
// its file name matches. These fixtures exercise the header parser used before
// LoadLibraryW.
#include <chrono>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

#include "extras/pe_arch.h"
#include "test_framework.h"

NXTEST_GROUP(gfx_pe_arch)

using nxrt::extras::pe_arch::Check;
using nxrt::extras::pe_arch::check_bytes;
using nxrt::extras::pe_arch::check_file;

namespace {

std::vector<std::uint8_t> pe_image(std::uint16_t machine, std::uint32_t pe_at = 0x80, bool signature = true) {
    std::vector<std::uint8_t> bytes(static_cast<std::size_t>(pe_at) + 6, 0);
    bytes[0] = 'M';
    bytes[1] = 'Z';
    bytes[0x3C] = static_cast<std::uint8_t>(pe_at);
    bytes[0x3D] = static_cast<std::uint8_t>(pe_at >> 8);
    bytes[0x3E] = static_cast<std::uint8_t>(pe_at >> 16);
    bytes[0x3F] = static_cast<std::uint8_t>(pe_at >> 24);
    if (signature) {
        bytes[pe_at] = 'P';
        bytes[pe_at + 1] = 'E';
    }
    bytes[pe_at + 4] = static_cast<std::uint8_t>(machine);
    bytes[pe_at + 5] = static_cast<std::uint8_t>(machine >> 8);
    return bytes;
}

std::filesystem::path temp_dir() {
    const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
    const std::filesystem::path dir = std::filesystem::temp_directory_path() / ("nxrt-pe-arch-" + std::to_string(stamp));
    std::error_code ec;
    std::filesystem::create_directories(dir, ec);
    return dir;
}

void write_file(const std::filesystem::path& path, const std::vector<std::uint8_t>& bytes) {
    std::ofstream out(path, std::ios::binary);
    out.write(reinterpret_cast<const char*>(bytes.data()), static_cast<std::streamsize>(bytes.size()));
}

}  // namespace

NXTEST(accepts_x64_pe) {
    const std::vector<std::uint8_t> bytes = pe_image(0x8664);
    const Check c = check_bytes(bytes.data(), bytes.size());
    CHECK_MSG(c.ok, c.reason);
    CHECK_MSG(c.reason.find("x64") != std::string::npos, c.reason);
}

NXTEST(rejects_arm64_pe) {
    const std::vector<std::uint8_t> bytes = pe_image(0xAA64);
    const Check c = check_bytes(bytes.data(), bytes.size());
    CHECK(!c.ok);
    CHECK_MSG(c.reason.find("ARM64") != std::string::npos, c.reason);
}

NXTEST(rejects_x86_and_unknown_machine) {
    const std::vector<std::uint8_t> x86 = pe_image(0x014C);
    const Check c86 = check_bytes(x86.data(), x86.size());
    CHECK(!c86.ok);
    CHECK_MSG(c86.reason.find("x86") != std::string::npos, c86.reason);

    const std::vector<std::uint8_t> unknown = pe_image(0x200);
    const Check cu = check_bytes(unknown.data(), unknown.size());
    CHECK(!cu.ok);
    CHECK_MSG(cu.reason.find("0x0200") != std::string::npos, cu.reason);
}

NXTEST(rejects_truncated_and_non_pe_bytes) {
    CHECK(!check_bytes(nullptr, 0).ok);
    CHECK(!check_bytes(nullptr, 64).ok);
    const std::uint8_t short_mz[] = {'M', 'Z'};
    CHECK(!check_bytes(short_mz, sizeof short_mz).ok);

    const std::vector<std::uint8_t> not_mz = {'N', 'O', 'P', 'E'};
    CHECK(!check_bytes(not_mz.data(), not_mz.size()).ok);

    const std::vector<std::uint8_t> bad_sig = pe_image(0x8664, 0x80, false);
    const Check cs = check_bytes(bad_sig.data(), bad_sig.size());
    CHECK(!cs.ok);
    CHECK_MSG(cs.reason.find("PE header") != std::string::npos, cs.reason);

    std::vector<std::uint8_t> truncated = pe_image(0x8664);
    truncated.resize(0x80 + 5);
    CHECK(!check_bytes(truncated.data(), truncated.size()).ok);
}

NXTEST(checks_files_and_missing_files) {
    const std::filesystem::path dir = temp_dir();
    const std::filesystem::path good = dir / "x64.dll";
    const std::filesystem::path arm = dir / "arm64.dll";
    const std::filesystem::path missing = dir / "missing.dll";
    write_file(good, pe_image(0x8664));
    write_file(arm, pe_image(0xAA64));

    const Check cg = check_file(good);
    CHECK_MSG(cg.ok, cg.reason);
    const Check ca = check_file(arm);
    CHECK(!ca.ok);
    CHECK_MSG(ca.reason.find("ARM64") != std::string::npos, ca.reason);
    const Check cm = check_file(missing);
    CHECK(!cm.ok);
    CHECK(!cm.exists);

    std::error_code ec;
    std::filesystem::remove_all(dir, ec);
}
