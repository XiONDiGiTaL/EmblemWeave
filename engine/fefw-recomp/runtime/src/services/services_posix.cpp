// SPDX-License-Identifier: GPL-3.0-or-later
// Service stubs on POSIX platforms, each an explicit absence rather than a silent gap. logfault is not one of them: it is portable
// and builds from src/services/logfault.cpp on every platform.
//
//   * Windows code-mod DLL loading (src/services/mods_dll.cpp): the mod API, notices, hook-clash reporting and file edits are
//     portable and build on POSIX; only LoadLibrary on an exefs/*.dll is absent, and that absence is logged per DLL.
//   * the XAudio2 sink (src/services/audio_xaudio2.cpp) is Windows-only. make_xaudio2_sink returns null so an explicit
//     [audio] sink = xaudio2 falls back cleanly; the native Linux sink is SDL3 (src/services/audio_sdl.cpp).
//
// docs/LINUX.md lists these with the other absent services.
#ifndef _WIN32

#include <cstdint>
#include <memory>
#include <string>
#include <vector>

#include "nxrt/audio_sink.h"
#include "nxrt/mod_panels.h"
#include "nxrt/services_api.h"
#include "services_internal.h"

namespace nxrt::services {

// modapi is portable except for loading Windows DLLs; src/services/mods_dll.cpp provides it on POSIX too.

}  // namespace nxrt::services

namespace nxrt::audio {

std::shared_ptr<AudioSink> make_xaudio2_sink() { return nullptr; }

}  // namespace nxrt::audio

#endif  // !_WIN32
