// SPDX-License-Identifier: GPL-3.0-or-later
// The opt-in GameBanana main-menu entry ([WeaveCore] gamebanana_menu = 1).
//
// The game's DLC entry is game text from Msg/<language>/System.msbt.zst, and
// pressing Yes asks the runtime for the eShop applet. Neither is reachable
// from a Trinity code mod: there is no asset writer and no applet handler in
// the NXP interface. This module supplies both halves in the host runtime:
//
//   * the text override is generated at start from the player's own Msg files
//     (never shipped, never written into the dump), replacing three labels;
//   * the shop applet opens the fixed GameBanana page in the default browser
//     and still ends as cancelled by the player, so the game stays on its
//     known-safe ShowShopPage branch.
//
// The browser is not opened unless the text override exists: a menu labeled
// "DLC" that opens GameBanana, or a "Mods" entry that does nothing, would be
// two different features. The setting defaults to off.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace nxrt::gamebanana {

// The one page this feature opens. It is a constant, not an ini value: no URL
// can be passed in, so neither the setting nor a mod can redirect the browser.
inline constexpr const char* kUrl = "https://gamebanana.com/games/26274";

// [WeaveCore] gamebanana_menu, default false.
bool enabled();

// Replace the main-menu labels in an uncompressed MSBT file.
// Every other label, section and control tag is left byte for byte. Returns
// the number of labels changed; on failure sets *error and leaves `file` as
// it was. The game's tables hold UTF-8 byte strings despite their BOM; a
// UTF-16LE table is refused, never rewritten in the wrong encoding.
size_t patch_msbt(std::vector<uint8_t>& file, std::string* error);

// Decompress a .msbt.zst frame, patch its menu labels and recompress it.
// Returns true when at least one label changed. Output is only written on
// success.
bool patch_msbt_zst(const std::vector<uint8_t>& compressed, std::vector<uint8_t>* out,
                    size_t* labels_changed, std::string* error);

// Generate the RomFS text override from the player's own game data. Sources
// are the extracted [fs] romfs folder and the folders of [fs] romfs_overlay;
// each Msg/<language>/System.msbt.zst found is patched into a temporary
// folder and served as an overlay below installed mods. Returns that folder,
// or an empty string when the feature is off or no source file could be read.
// The result is cached for the run.
std::string ensure_text_override();

// What a browser launch looks like to the tests. The runtime passes
// nxrt::platform::open_url; the test passes a recorder.
using Opener = bool (*)(const char* url);

// Called when the shop applet starts. When the setting is on and the text
// override exists, calls `opener(kUrl)` and returns its result. Otherwise
// returns false without calling the opener. The applet's result is the
// caller's business and stays cancelled either way.
bool open_for_shop(Opener opener);

// The applet path: open_for_shop on a detached host thread. Starting the
// default browser can take seconds (a cold profile, a first-run dialog), and
// the applet service must not hold its lock or the guest's Start call while
// it does. The result is logged by the thread; the applet still ends at once.
void open_for_shop_async();

// Forget the generated override and its cache. For tests that change [fs]
// paths or the setting in one process.
void reset_for_tests();

}  // namespace nxrt::gamebanana
