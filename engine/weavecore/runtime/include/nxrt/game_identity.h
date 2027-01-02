// SPDX-License-Identifier: GPL-3.0-or-later
// The installed game's build identity: the NSO build ID from the ExeFS main executable's header when it is present
// (the authoritative identifier; no game file is modified), otherwise a clearly labeled deterministic fingerprint of the
// ExeFS files. Used by the mod compatibility check, the runtime report and save-state compatibility.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

namespace nxrt::game_identity {

struct Identity {
    bool known = false;          // false: no exefs main was found; unknown is not compatible
    bool authoritative = false;  // true: the id is the 20-byte NSO build ID from main's header
    bool supported = false;      // true: the id is in the game module's known-build table
    std::string build;           // "nso:<40 uppercase hex>", "exefs-fnv1a64:<16 lowercase hex>", or empty when unknown
    std::string version;         // the game version for a listed build; empty when unknown or not listed
    std::string source;          // "nso-header", "exefs-fingerprint", or empty when unknown
    std::string detail;          // diagnostic text; never used as the identity
};

// Detects (once) and returns the identity of the installed game. Cheap after the first call: the NSO header is read once;
// the fallback fingerprint uses a cache file validated against the exefs file list, sizes and modification times.
const Identity& current();
void reset_for_tests();
void set_current_for_tests(const Identity& id);

// Parses a 20-byte NSO build ID at header offset 0x40:0x54. False when the buffer is too short, the magic is not NSO0,
// or the id is all zero.
bool nso_build_id(const uint8_t* header, size_t size, std::string* build_hex);

// Canonical identity strings.
std::string format_nso(const std::string& hex40);
std::string format_fingerprint(uint64_t fnv);
// Human-readable line for reports and the F1 menu.
std::string describe(const Identity& id);

// Resolves the identity from an exefs directory (main NSO, or the exefs fingerprint with a validated cache). The cache path
// defaults to the launcher data folder; `cache_path_override` and an empty string (no cache) are for tests.
Identity detect_from_exefs(const std::string& exefs_dir, const char* cache_path_override = nullptr);
// Same, for an explicitly named main executable (e.g. [fs] main); the fingerprint fallback hashes `exefs_dir`.
Identity detect_from_main(const std::string& main_path, const std::string& exefs_dir, const char* cache_path_override = nullptr);

}  // namespace nxrt::game_identity
