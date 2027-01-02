// SPDX-License-Identifier: GPL-3.0-or-later
// Movie playback counters (include/nxrt/movie.h). The two decoders that own these -- Media Foundation for Switch 1 movies,
// FFmpeg for Switch 2 -- are Windows-only builds today (docs/LINUX.md), so on a Linux build nothing plays a movie and every
// counter stays at zero. timestep.cpp reads them for its CSV and its per-frame log line, and a missing definition would stop
// the whole runtime from linking over a statistics line.
//
// On Windows movie_mf.cpp defines this function; the guard keeps this file an empty translation unit there rather than a
// duplicate symbol.
#ifndef _WIN32

#include "nxrt/movie.h"

namespace nxrt::media {

MovieStats movie_stats() { return MovieStats{}; }

}  // namespace nxrt::media

#endif  // !_WIN32
