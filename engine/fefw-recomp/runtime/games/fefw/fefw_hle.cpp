// SPDX-License-Identifier: GPL-3.0-or-later
// Native routines that the lifted game code calls in place of a lifted guest function (GameConfig.inline_replace bodies; see
// recomp/games/fefw/config.py). They live in the game module (nxrt_game_fefw), which both fefw.exe and the release fefw_rt.dll
// link: the packaged exe imports them from the DLL and needs no zstd headers or objects on the player's PC. Each one keeps the
// guest function's results exactly or hands the call back to the lifted original (`orig`).
#include <zstd.h>

#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include "nxrecomp/ctx.h"
#include "nxrt/guest_memory.h"
#include "nxrt/diag.h"
#include "nxrt/log.h"

namespace {

// FEFW_HLE_ZSTD=0 turns the native zstd decoder off (every call goes to the lifted original).
int zstd_enabled() {
    static std::atomic<int> on{-1};
    int v = on.load(std::memory_order_relaxed);
    if (v < 0) {
        const char* e = std::getenv("FEFW_HLE_ZSTD");
        v = !(e && e[0] == '0');
        on.store(v, std::memory_order_relaxed);
    }
    return v;
}

uint32_t load32(uint64_t a) { return nxrt::guest::load<uint32_t>(a); }
uint64_t load64(uint64_t a) { return nxrt::guest::load<uint64_t>(a); }

}  // namespace

// The game's zstd (1.5.x, statically linked in main): ZSTD_decompressMultiFrame(dctx, dst, dstCapacity, src, srcSize, dict, dictSize,
// ddict), which ZSTD_decompressStream's single-pass shortcut and the one-shot API call when whole frames are in memory (the loading /
// area-change hot path: 50-75 % of some loading frames). Decoding is defined by the format, so any conforming decoder writes the same
// bytes and returns the same size. Without a dictionary the guest dctx contributes only parameters that make a frame fail (window
// limit, magicless format, checksum policy), and its internal tables are reset before the next frame: a native error therefore
// re-runs the call in the lifted original, and so does any call with a dictionary. The registers the call leaves are x0 = the size;
// x19-x29 and SP are untouched (callee-saved), the rest are free under the AAPCS64.
// The guest dctx fields read (this build's layout, as the lifted ZSTD_decompressMultiFrame / ZSTD_decompressStream use them): the
// frame format at +0x7598 (0 = ZSTD_f_zstd1, with magic) and maxWindowSize at +0x7638 (the default, 2^27 + 1): with anything else
// set, the call stays with the original, so a window limit or format the native decoder does not share cannot change a result.
extern "C" void nx_hle_zstd_multiframe(Ctx* c, void (*orig)(Ctx*)) {
    const uint64_t dctx = c->x[0];
    if (!zstd_enabled() || c->x[5] || c->x[6] || c->x[7] || load32(dctx + 0x7598) != 0 || load64(dctx + 0x7638) != (1ull << 27) + 1) {
        orig(c);
        return;
    }
    static thread_local ZSTD_DCtx* d = nullptr;
    if (!d && !(d = ZSTD_createDCtx())) {
        orig(c);
        return;
    }
    // Guest buffers may span page-table chunks and are never host pointers under NX_GUEST_PAGED: copy the compressed input to
    // host memory, decode into a host buffer and write the decoded bytes back through the guest accessors.
    const uint64_t dst = c->x[1], dst_cap = c->x[2], src = c->x[3], src_size = c->x[4];
    std::vector<uint8_t> in(static_cast<size_t>(src_size));
    if (src_size) nxrt::guest::read(src, in.data(), in.size());
    std::vector<uint8_t> out(static_cast<size_t>(dst_cap));
    const size_t r = ZSTD_decompressDCtx(d, out.data(), out.size(), in.data(), in.size());
    if (ZSTD_isError(r)) {
        // ZSTD_getErrorName names the error, not the asset. Prefer this thread's newest recent-file entry (the file the load was
        // reading), falling back to the newest entry overall; that is the title asset in the usual case. The note is kept for the
        // crash report's "last zstd error" section.
        char err[256];
        std::snprintf(err, sizeof err, "%s (code %lld, source %llu bytes, destination capacity %llu bytes)",
                      ZSTD_getErrorName(r), static_cast<long long>(r), static_cast<unsigned long long>(c->x[4]),
                      static_cast<unsigned long long>(c->x[2]));
        const std::string file = nxrt::diag_last_file();
        std::string note = "last file ";
        note += file.empty() ? "(none)" : file;
        note += "; ";
        note += err;
        NXLOG_W("zstd", "native decode failed: %s (falling back to the lifted decoder)", note.c_str());
        nxrt::diag_set_zstd_error(note.c_str());
        orig(c);
        return;
    }
    if (r) nxrt::guest::write(dst, out.data(), r);
    c->x[0] = r;
}
