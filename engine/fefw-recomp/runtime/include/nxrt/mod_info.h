// SPDX-License-Identifier: GPL-3.0-or-later
// The mod pages the launcher read from GameBanana, for the F1 menu's Mods tab.
//
// The launcher downloads a mod's page (name, author, version, description, preview image) and keeps it in its data
// folder (`mod-info-cache.json`) and its decoded previews (`mod-thumbs/<id>.ewthumb`). The engine reads those files
// instead of making requests of its own: it has no HTTP client, and a preview is what the launcher already showed.
// The preview file is raw RGBA with a 12-byte header ("EWTH", width, height, little-endian), so no image decoder is
// needed here.
//
// Everything is a read of files the launcher owns. A missing launcher folder or a malformed file gives an empty
// result, never an error the menu must handle: the Mods tab then shows what it showed before.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace nxrt::mod_info {

struct Page {
    unsigned long long id = 0;   // GameBanana mod id
    std::string name;
    std::string author;
    std::string version;
    std::string description;     // plain text, line breaks kept
};

// The launcher's data folder: %APPDATA%\EmblemWeave on Windows, $XDG_CONFIG_HOME/EmblemWeave (else
// ~/.config/EmblemWeave) elsewhere. Empty when the host names no such folder.
std::string launcher_dir();

// The page address for a mod id. Built from the id, never read from a file, so the browser can only be sent to a
// GameBanana mod page.
std::string page_url(unsigned long long id);

// Pages the launcher kept, in the order its cache holds them. A lenient reader: bad entries are skipped.
std::vector<Page> launcher_pages();

// The first page with this id, or nullptr.
const Page* find(const std::vector<Page>& pages, unsigned long long id);

// The GameBanana id an installed mod records in its own `emblemweave.json`, or 0 when it records none. `folder` is
// that mod's folder on disk.
unsigned long long installed_id(const std::string& folder);

// True only for an https address on a host the menu may open: GameBanana and GitHub. A mod's own metadata is data the
// menu does not control, so the address it names is checked before the browser is asked for it and anything else is
// refused. The check is the whole host, not a prefix: `https://github.com.example/` is not GitHub.
bool allowed_source_url(const std::string& url);

// Where a mod's own page is. A GameBanana id gives its mod page. Otherwise the mod's `emblemweave.json` `source` is
// used when it passes allowed_source_url (Trinity and Trinity Core ship one, pointing at their repository), and
// UNBURGER, which has no page and no record, is named here. Empty when nothing is known: the menu then shows no link.
std::string source_url(const std::string& folder, unsigned long long gamebanana_id);

// The launcher's decoded preview of one page: RGBA8 rows from the top, `w` x `h` pixels. False when the launcher
// has no preview for that id.
bool thumbnail(unsigned long long id, std::vector<unsigned char>* rgba, int* w, int* h);

}  // namespace nxrt::mod_info
