// SPDX-License-Identifier: GPL-3.0-or-later
// Single owner for the cheat files shared by the native runtime and the
// EmblemWeave launcher. Every read, read-merge-write and replacement holds the
// sidecar `<file>.lock` for the whole operation and writes through a temp file
// plus one atomic replacement. The Rust launcher implements the same contract
// in crates/ew-cheats-shared/src/file.rs.
#pragma once

#include <filesystem>
#include <functional>
#include <string>

namespace nxrt::cheat_files {

namespace fs = std::filesystem;

enum class ReadStatus { Ok, Missing, Error };
enum class UpdateAction { Write, Skip, Error };

/// Reads `path` under its sidecar lock. Missing means the file does not exist;
/// an unreadable existing file is an Error.
ReadStatus read(const fs::path& path, std::string* out);

/// Replaces `path` under its sidecar lock using a temp file and an atomic
/// replacement with a bounded Windows sharing-violation retry.
bool write(const fs::path& path, const std::string& text);

/// Runs one read-merge-write transaction under the sidecar lock. `transform`
/// receives the newest text (empty when absent); Write replaces the file with
/// `*next`, Skip leaves it unchanged, and Error aborts without writing. Returns
/// false on any lock, read, transform or write error.
bool update(const fs::path& path,
            const std::function<UpdateAction(const std::string& current, std::string* next)>& transform,
            std::string* committed = nullptr);

/// Removes `path` under its sidecar lock. Returns false when it was missing or
/// could not be removed.
bool remove(const fs::path& path);

}  // namespace nxrt::cheat_files
