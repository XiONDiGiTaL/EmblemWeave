// SPDX-License-Identifier: GPL-3.0-or-later
// The machine the runtime runs on (include/nxrt/host_device.h). Based on the Steam Deck detection in tinfoil-chewer's Linux fork
// (tinfoil-chewer/pokopia-recomp-linux 8b150a4), widened to the Legion Go S and to Windows handhelds.
//
// The host calls are behind nxrt/platform.h (docs/LINUX.md, phase 2): the board strings come from the platform (the registry's
// BIOS key on Windows, /sys/class/dmi/id on POSIX) and the environment is the C library's on both, so this file has no branch
// on the platform it is built for.
#include "nxrt/host_device.h"

#include "nxrt/config.h"
#include "nxrt/log.h"
#include "nxrt/platform.h"

#include <algorithm>
#include <cctype>
#include <cstdlib>
#include <string>

namespace nxrt {

namespace {

std::string lower_trimmed(std::string s) {
    while (!s.empty() && std::isspace(static_cast<unsigned char>(s.back()))) s.pop_back();
    size_t i = 0;
    while (i < s.size() && std::isspace(static_cast<unsigned char>(s[i]))) ++i;
    s.erase(0, i);
    std::transform(s.begin(), s.end(), s.begin(), [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    return s;
}

// An SMBIOS string: the platform answers it from the registry's BIOS key (Windows, and Wine's wineboot fills it from SMBIOS) and
// from the Linux DMI files when the build is native. Both names are passed because each host has only one of them.
std::string smbios(const char* value, const char* dmi_file) {
    return lower_trimmed(platform::smbios_string(value, dmi_file));
}

bool detect(std::string* why) {
    const std::string forced = lower_trimmed(config_get_str("host", "handheld", "auto"));
    if (forced == "1" || forced == "on" || forced == "true" || forced == "yes") return *why = "[host] handheld = on", true;
    if (forced == "0" || forced == "off" || forced == "false" || forced == "no") return *why = "[host] handheld = off", false;
    if (const char* env = std::getenv("SteamDeck"); env && lower_trimmed(env) == "1") return *why = "Steam's SteamDeck=1", true;
    const std::string product = smbios("SystemProductName", "product_name"), family = smbios("SystemFamily", "product_family");
    // Steam Deck LCD / OLED. The Go S's product names are SKU codes (83N6, ...), its family names the model: "Legion Go S 8APU1".
    if (product == "jupiter" || product == "galileo" || family.rfind("legion go s", 0) == 0) return *why = "board " + product + " / " + family, true;
    *why = "not a known handheld (board '" + product + "' / '" + family + "')";
    return false;
}

}  // namespace

bool host_is_handheld() {
    static const bool handheld = [] {
        std::string why;
        const bool h = detect(&why);
        NXLOG_I("host", "handheld: %s (%s)", h ? "yes" : "no", why.c_str());
        return h;
    }();
    return handheld;
}

}  // namespace nxrt
