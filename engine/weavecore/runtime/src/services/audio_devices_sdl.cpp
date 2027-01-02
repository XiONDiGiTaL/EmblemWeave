// SPDX-License-Identifier: GPL-3.0-or-later
// Playback endpoint enumeration for the SDL3 host sink. The ids are SDL's device ids as decimal strings; [audio] device accepts
// either one or part of the friendly name. With no audio server SDL may expose only its dummy/disk driver, which is not playback:
// the list is empty so the sink selection falls back to the null sink instead of pretending to play.
#include <SDL3/SDL.h>

#include <cstring>
#include <mutex>
#include <string>
#include <vector>

#include "nxrt/audio_sink.h"
#include "nxrt/log.h"

namespace nxrt::audio {
namespace {

std::mutex g_mu;

bool output_driver_ok(const char* driver) {
    return driver && std::strcmp(driver, "dummy") != 0 && std::strcmp(driver, "disk") != 0;
}

// Starts SDL audio for the duration of a call. `owned` says whether this call must balance it with SDL_QuitSubSystem().
bool begin_audio(bool* owned) {
    *owned = false;
    if (!SDL_WasInit(SDL_INIT_AUDIO)) {
        if (!SDL_InitSubSystem(SDL_INIT_AUDIO)) {
            NXLOG_D("audio", "SDL3 audio did not start for device enumeration (%s)", SDL_GetError());
            return false;
        }
        *owned = true;
    }
    if (!output_driver_ok(SDL_GetCurrentAudioDriver())) return false;
    return true;
}

void end_audio(bool owned) {
    if (owned) SDL_QuitSubSystem(SDL_INIT_AUDIO);
}

}  // namespace

std::vector<OutputDevice> list_output_devices() {
    std::lock_guard<std::mutex> lk(g_mu);
    std::vector<OutputDevice> out;
    bool owned = false;
    if (!begin_audio(&owned)) {
        end_audio(owned);
        return out;
    }

    int count = 0;
    SDL_AudioDeviceID* ids = SDL_GetAudioPlaybackDevices(&count);
    if (ids && count > 0) {
        const char* default_name = SDL_GetAudioDeviceName(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK);
        out.reserve(static_cast<size_t>(count));
        bool marked_default = false;
        for (int i = 0; i < count; i++) {
            OutputDevice d;
            d.id = std::to_wstring(static_cast<unsigned long long>(ids[i]));
            const char* name = SDL_GetAudioDeviceName(ids[i]);
            d.name = name && *name ? name : ("SDL audio device " + std::to_string(ids[i]));
            if (!marked_default && default_name && d.name == default_name) {
                d.is_default = true;
                marked_default = true;
            }
            out.push_back(std::move(d));
        }
        // SDL can change the default between the two calls, or the backend may not name it. The list still has a usable device,
        // so make the first one the default rather than reporting that there is none.
        if (!out.empty() && !marked_default) out.front().is_default = true;
    }
    if (ids) SDL_free(ids);
    end_audio(owned);
    return out;
}

std::wstring default_output_id() {
    const std::vector<OutputDevice> devices = list_output_devices();
    for (const OutputDevice& d : devices) {
        if (d.is_default) return d.id;
    }
    return devices.empty() ? std::wstring() : devices.front().id;
}

}  // namespace nxrt::audio
