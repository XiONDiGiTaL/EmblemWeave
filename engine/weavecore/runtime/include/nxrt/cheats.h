// SPDX-License-Identifier: GPL-3.0-or-later
// Cheats that run inside the engine, so the F1 Cheats tab works with the launcher closed.
//
// The guest's memory is this process's memory, identity mapped (main module at 0x7100000000, heap at 0x7800000000), so a cheat is a read
// or a write at a guest address after a protection check, not a call into another process. src/cheats.cpp holds the code runner and the
// record checks; this header is what the menu and the frame hook use.
#pragma once
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace nxrt::cheats {

/// Guest memory, guarded: both fail instead of touching a page the game has not committed, so a bad code cannot end the process.
bool read_bytes(uint64_t addr, void* out, size_t n);
bool write_bytes(uint64_t addr, const void* data, size_t n);

// ---- Atmosphere cheat codes -----------------------------------------------------------------------------------------------------
// `[name]` headers with hex words below them, the format the dmnt cheat VM reads. The codes live in cheats/*.txt beside emblemweave.ini, the
// same folder the launcher uses, and the switched-on names are kept in [cheats] on. A code runs once per game frame while it is on.
struct Code {
    std::string name;
    std::string file;
    std::vector<uint32_t> words;
    bool on = false;
    std::string unsupported;   // why this build cannot run it (empty: it can)
};

std::string dir();                 // <folder of emblemweave.ini>/cheats
void reload();                     // reads that folder and [cheats] on
std::vector<Code> codes();         // a copy: the page keeps it while the list is unchanged
size_t code_count();
bool set_code_on(size_t index, bool on);   // false for an index that is not there
std::string last_error();          // the last folder or file problem, for the page

// ---- the frame tick -------------------------------------------------------------------------------------------------------------
/// Runs the switched-on codes once. Play mode's frame hook calls this every frame; tests may call it directly.
void tick();

}  // namespace nxrt::cheats
