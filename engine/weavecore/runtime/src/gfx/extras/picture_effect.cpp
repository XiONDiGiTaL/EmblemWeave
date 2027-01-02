// SPDX-License-Identifier: GPL-3.0-or-later
// Pure picture-effect name helpers shared by the runtime and the pre-game launcher.
#include "nxrt/extras.h"

#include <string>

namespace nxrt::extras {

const char* picture_effect_name(PictureEffect effect) {
    switch (effect) {
        case PictureEffect::None: return "none";
        case PictureEffect::RetroCrt: return "retro_crt";
        case PictureEffect::GameBoy: return "gameboy";
    }
    return "none";
}

bool picture_effect_parse(const std::string& word, PictureEffect* out) {
    if (word == "none" || word == "off" || word == "0" || word.empty()) { if (out) *out = PictureEffect::None; return true; }
    if (word == "retro_crt" || word == "retro" || word == "crt" || word == "1") { if (out) *out = PictureEffect::RetroCrt; return true; }
    if (word == "gameboy" || word == "game_boy" || word == "2") { if (out) *out = PictureEffect::GameBoy; return true; }
    return false;
}

}  // namespace nxrt::extras
