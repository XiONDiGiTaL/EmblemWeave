// SPDX-License-Identifier: GPL-3.0-or-later
// movie::VideoDecoder (the Switch 2 movie library; Fortune's Weave's subsdk2) on the host, decoding AV1 with dav1d or, optionally, FFmpeg's libavcodec. include/nxrt/movie_vdec.h.
//
// Ported from nxnative-penis6 dm/host/hle_nx2_movie.c (MIT; commits 9d1a455e17 and 3f9113b10e). The library's own decoder drives nn::codec,
// the NVDEC of the skipped GPU boot. Its nn::movie::MediaExtractor runs as it is, so the game demuxes and this decodes. The player (main
// 0x1900000-0x1907xxx) registers VideoFrames with its own buffers, hands packets to DecodeAsync on the input event, takes pictures with
// AcquireVideoFrame on the output event and gives them back with ReleaseVideoFrame. The frames are the game's: this writes the fields their
// accessors read. Pictures are NV12 at the picture's width: the player's CPU-frame path. The console's player uses native images, which the
// host cannot fill, so the game module selects the other path (games/fefw/fefw_play.cpp).
//
// Unlike the fork, a host thread per decoder decodes ahead (a 1440p picture takes tens of milliseconds, which stalled the game's main thread
// when it was decoded inside ReleaseVideoFrame). Up to g_ahead pictures ([media] video_decode_ahead) wait in host memory; a guest call or the
// worker copies them into free frames. The game's player waits for a late picture and its sound drops out meanwhile; once the pictures catch
// up with the clock the sound stays behind (Fortune's Weave: 0.9 s late pictures at 43-51 s of a 1440p movie, two dropouts, then the sound out
// of step to the end). The cushion of decoded pictures rides over a stretch the decoder takes longer for than the movie's frame rate allows;
// on Windows the vendored dav1d's x86-64 assembly (NXRT_DAV1D_ASM, needs NASM at build time) makes every picture faster; on POSIX the
// distribution's libdav1d is linked (NXRT_DAV1D_SYSTEM) and its build options belong to that package. The input and output events are host
// kernel events attached to the guest's SystemEventTypes (as vi's vsync), so the worker can wake the player.
//
// Layouts (SDK 22.2): VideoFrame +0x08 buffer, +0x28 / +0x30 bytes of luma / chroma written, +0x48 buffer size, +0x78 time, +0x88 end of
// stream (u8); nn::movie::Buffer +0x00 data, +0x10 bytes, +0x18 time, +0x20 flags (8: end of stream). The host state hangs off the guest
// object's first word (where the library keeps its own), with a marker in the second.
//   [media] movies = host | skip          host (default for a title with game::Info::movie_video_decoder); skip: every movie fails to open
//                                         (Fortune's Weave's Obelisk Chamber crashes when its AV1 movie cannot open; keep host for this title)
//   [media] movie_decoder = dav1d|ffmpeg  dav1d (default) is built in. ffmpeg loads the player's FFmpeg 8.x shared DLLs
//                                         (avcodec-62.dll, avutil-60.dll, swresample-6.dll) from [media] ffmpeg_dir or upscalers\ffmpeg.
//   [media] movie_hwaccel = 1             FFmpeg only: 1 asks for D3D11VA and copies NV12 frames back; 0 uses its libdav1d decoder.
//   [media] video_decoder_threads = 0     dav1d worker threads per decoder; 0 (default): half the logical processors, 4 to 8
//   [media] video_decode_ahead = 30       decoded pictures held ahead of the player (4 to 120; 30 is about 1 s, 165 MiB at 2560x1440)
//   [media] video_decoder_priority = above  Priority of the decode worker and dav1d's task threads: above (default), highest or
//                                         normal (as before). On Windows the process runs in the high class and the guest threads sit at
//                                         above normal and higher (kernel/sched.cpp), so at normal dav1d got only the CPU the game left: on a
//                                         CPU with few cores the 1440p movies fell behind (#40). Power throttling is off for them unless normal.
//                                         On POSIX the worker requests the matching nice value (needs CAP_SYS_NICE or a negative
//                                         RLIMIT_NICE to go above normal), while the system libdav1d task threads keep their default
//                                         priority because it does not call dav1d_nxrt_thread_hook.
//   [media] video_decoder_log = 1         one log line per decoder call (verbose)
#include <algorithm>
#include <chrono>
#include <cmath>
#include <atomic>
#include <cctype>
#include <cerrno>
#include <condition_variable>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <deque>
#include <mutex>
#include <string>
#include <thread>
#include <vector>
#include <unordered_map>

#ifdef _WIN32
#include <windows.h>
#else
#include "nxrt/platform.h"
#endif

#include "nxrt/abi.h"
#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "nxrt/dispatch.h"
#include "nxrt/game.h"
#include "nxrt/guest_memory.h"
#include "nxrt/kernel.h"
#include "nxrt/log.h"
#include "nxrt/module.h"
#include "nxrt/movie_vdec.h"
#include "nxrt/services.h"

#include "movie_ffmpeg.h"
#include "movie_vdec_internal.h"

#if defined(__EMSCRIPTEN__)
#include <emscripten.h>
#include <emscripten/threading.h>
#include <malloc.h>
#include "movie_web_dav1d.h"
extern "C" {
alignas(64) volatile uint32_t g_web_movie_ctrl[nxrt::media::webmovie::kCtrlWords] = {};
alignas(64) uint8_t g_web_movie_cfg[nxrt::media::webmovie::kCfgMax] = {};
alignas(64) uint8_t g_web_movie_pkt[nxrt::media::webmovie::kPktMax] = {};
alignas(64) uint8_t g_web_movie_slots[nxrt::media::webmovie::kSlots][nxrt::media::webmovie::kSlotStride] = {};
}
#elif NXRT_HAVE_DAV1D
#include <dav1d/dav1d.h>
extern "C" void (*dav1d_nxrt_thread_hook)(int begin);   // third_party/dav1d/src/win32/thread.c
#endif


#if defined(__EMSCRIPTEN__)
// A 64 KiB guest chunk mapped into the paged guest address space at a high, unused guest address. Under NX_GUEST_PAGED lifted
// guest code translates every pointer through nx_guest_page_table, so host pointers (Decoder::in_ev, C string literals passed to
// nn::movie::MediaProperty) cannot be handed to guest functions: event structs, scratch and key strings live in this chunk instead.
extern "C" uint8_t** nx_guest_page_table;
namespace {
std::mutex g_web_guest_mu;
uint8_t* g_web_guest_host = nullptr;
uint32_t g_web_guest_off = 0;
// Top 64 KiB of the guest window, outside every reserved region (stack 0x7c.., kernel 0x7e..): the kernel region starts at
// 0x7e00000000, where the main guest thread's stack lives, so a chunk mapped there would replace the stack's page-table entry.
constexpr uint64_t kWebGuestBase = 0x7FFFFF0000ull;
constexpr uint32_t kWebGuestSize = 65536;
}  // namespace
uint64_t web_guest_alloc(uint32_t bytes, const void* init = nullptr) {
    std::lock_guard<std::mutex> lk(g_web_guest_mu);
    if (!g_web_guest_host) {
        if (!nx_guest_page_table) { NXLOG_E("movie", "web guest arena: page table not ready"); return 0; }
        void* p = nullptr;
        if (posix_memalign(&p, 65536, kWebGuestSize) != 0 || !p) return 0;
        g_web_guest_host = static_cast<uint8_t*>(p);
        std::memset(g_web_guest_host, 0, kWebGuestSize);
        nx_guest_page_table[(kWebGuestBase - 0x100000000ull) >> 16] = g_web_guest_host;
    }
    bytes = (bytes + 63u) & ~63u;
    if (g_web_guest_off + bytes > kWebGuestSize) return 0;
    const uint64_t addr = kWebGuestBase + g_web_guest_off;
    if (init && bytes) std::memcpy(g_web_guest_host + g_web_guest_off, init, bytes);
    g_web_guest_off += bytes;
    return addr;
}
uint64_t web_guest_cstr(const char* s) {
    if (!s) return 0;
    return web_guest_alloc(static_cast<uint32_t>(std::strlen(s) + 1), s);
}
void web_guest_host_write(uint64_t addr, const void* src, size_t n) {
    if (!g_web_guest_host || addr < kWebGuestBase || addr + n > kWebGuestBase + kWebGuestSize) return;
    std::memcpy(g_web_guest_host + (addr - kWebGuestBase), src, n);
}
#endif

#if defined(__EMSCRIPTEN__)
// ---- WebCodecs movie decoder bridge (page side in web/c2/presenter.js) ------------------------------------------------
struct Dav1dContext {
    uint32_t id = 0;
    int w = 0, h = 0;
    uint32_t packet_epoch = 0;   // bumped by send_data
    uint32_t returned = 0;       // pictures returned for the current packet
    uint32_t expected = 0;       // pictures to wait for before further get_picture calls return EAGAIN
    bool warned_timeout = false;
};

namespace {

constexpr const char* kWebTag = "movie.web";

EM_JS(void, nx_web_movie_notify, (), {
    try {
        if (typeof BroadcastChannel === 'undefined') return;
        if (!self.__nxNvnBc) self.__nxNvnBc = new BroadcastChannel('nxrt-nvn-webgpu');
        self.__nxNvnBc.postMessage({ type: 'movie' });
    } catch (e) {}
});

struct WebFrame {
    uint8_t* i420 = nullptr;   // tight I420 or NV12 as delivered by the page; see nv12
    uint32_t w = 0, h = 0;
    int64_t time = 0;
    bool nv12 = false;
};

// Returns a tight I420 copy of `f` (freeing f.i420 when it converts) or nullptr on allocation failure.
uint8_t* web_frame_to_i420(WebFrame& f) {
    if (!f.nv12) return f.i420;
    const uint32_t cw = (f.w + 1) / 2, ch = (f.h + 1) / 2;
    const size_t ysz = static_cast<size_t>(f.w) * f.h;
    const size_t csz = static_cast<size_t>(cw) * ch;
    uint8_t* out = static_cast<uint8_t*>(std::malloc(ysz + 2 * csz));
    if (!out) { std::free(f.i420); f.i420 = nullptr; return nullptr; }
    std::memcpy(out, f.i420, ysz);
    const uint8_t* uv = f.i420 + ysz;
    uint8_t* up = out + ysz;
    uint8_t* vp = up + csz;
    for (uint32_t r = 0; r < ch; ++r) {
        const uint8_t* row = uv + static_cast<size_t>(r) * f.w;
        for (uint32_t x = 0; x < cw && 2 * x + 1 < f.w; ++x) {
            up[static_cast<size_t>(r) * cw + x] = row[2 * x];
            vp[static_cast<size_t>(r) * cw + x] = row[2 * x + 1];
        }
    }
    std::free(f.i420);
    f.i420 = out;
    f.nv12 = false;
    return out;
}

std::mutex g_web_cmd_mu;
std::atomic<uint32_t> g_web_next_id{1};
uint32_t g_web_frame_counter = 0;

inline uint32_t web_now_ms() {
    return static_cast<uint32_t>(emscripten_get_now());
}

void web_futex_wait(volatile uint32_t* addr, uint32_t expected, double ms) {
    emscripten_futex_wait(const_cast<uint32_t*>(addr), expected, ms);
}

// Copies one ready slot belonging to `id` (lowest frameSeq first) into `out` and frees the slot. Returns false when none is ready.
bool web_take_slot(uint32_t id, WebFrame& out) {
    using namespace nxrt::media::webmovie;
    for (;;) {
        uint32_t best = kSlots, best_seq = 0;
        for (uint32_t i = 0; i < kSlots; ++i) {
            volatile uint32_t* base = &g_web_movie_ctrl[kSlotBaseWord + i * kSlotWords];
            if (__atomic_load_n(&base[5], __ATOMIC_ACQUIRE) != id) continue;
            if (__atomic_load_n(&base[0], __ATOMIC_ACQUIRE) != 2) continue;
            const uint32_t seq = __atomic_load_n(&base[6], __ATOMIC_ACQUIRE);
            if (best == kSlots || seq < best_seq) { best = i; best_seq = seq; }
        }
        if (best == kSlots) return false;
        volatile uint32_t* base = &g_web_movie_ctrl[kSlotBaseWord + best * kSlotWords];
        const uint32_t w = __atomic_load_n(&base[1], __ATOMIC_RELAXED);
        const uint32_t h = __atomic_load_n(&base[2], __ATOMIC_RELAXED);
        const uint32_t lo = __atomic_load_n(&base[3], __ATOMIC_RELAXED);
        const uint32_t hi = __atomic_load_n(&base[4], __ATOMIC_RELAXED);
        const uint32_t flags = __atomic_load_n(&base[7], __ATOMIC_RELAXED);
        const size_t size = static_cast<size_t>(w) * h + 2 * static_cast<size_t>((w + 1) / 2) * ((h + 1) / 2);
        if (w == 0 || h == 0 || size > kSlotStride) {
            __atomic_store_n(&base[0], 0, __ATOMIC_RELEASE);
            continue;
        }
        uint8_t* copy = static_cast<uint8_t*>(std::malloc(size));
        if (!copy) { __atomic_store_n(&base[0], 0, __ATOMIC_RELEASE); return false; }
        std::memcpy(copy, g_web_movie_slots[best], size);
        __atomic_store_n(&base[5], 0, __ATOMIC_RELEASE);
        __atomic_store_n(&base[0], 0, __ATOMIC_RELEASE);
        out.i420 = copy;
        out.w = w; out.h = h;
        out.nv12 = (flags & 1u) != 0;
        out.time = static_cast<int64_t>((static_cast<uint64_t>(hi) << 32) | lo);
        return true;
    }
}

// Writes and dispatches one command, waiting for the page to consume it (cmdAck). Returns the command seq, or 0 on timeout.
uint32_t web_cmd(uint32_t type, uint32_t id, const uint8_t* payload, size_t size, uint32_t time_lo, uint32_t time_hi) {
    using namespace nxrt::media::webmovie;
    if (size > (type == kCmdOpen ? kCfgMax : kPktMax)) {
        if (type == kCmdPacket) {
            static bool logged = false;
            if (!logged) { logged = true; std::fprintf(stderr, "movie.web: packet of %zu bytes exceeds the shared packet buffer\n", size); }
        }
        return 0;
    }
    std::lock_guard<std::mutex> lk(g_web_cmd_mu);
    if (size) {
        if (type == kCmdOpen) std::memcpy(g_web_movie_cfg, payload, size);
        else                  std::memcpy(g_web_movie_pkt, payload, size);
    }
    __atomic_store_n(&g_web_movie_ctrl[kWordCmdType], type, __ATOMIC_RELAXED);
    __atomic_store_n(&g_web_movie_ctrl[kWordCmdId], id, __ATOMIC_RELAXED);
    __atomic_store_n(&g_web_movie_ctrl[kWordCmdSize], static_cast<uint32_t>(size), __ATOMIC_RELAXED);
    __atomic_store_n(&g_web_movie_ctrl[kWordTimeLo], time_lo, __ATOMIC_RELAXED);
    __atomic_store_n(&g_web_movie_ctrl[kWordTimeHi], time_hi, __ATOMIC_RELAXED);
    const uint32_t seq = __atomic_load_n(&g_web_movie_ctrl[kWordCmdSeq], __ATOMIC_RELAXED) + 1;
    __atomic_store_n(&g_web_movie_ctrl[kWordCmdSeq], seq, __ATOMIC_RELEASE);
    nx_web_movie_notify();
    const uint32_t t0 = web_now_ms();
    for (;;) {
        const uint32_t ack = __atomic_load_n(&g_web_movie_ctrl[kWordCmdAck], __ATOMIC_ACQUIRE);
        if (ack == seq) return seq;
        if (static_cast<uint32_t>(web_now_ms() - t0) > 5000u) break;
        web_futex_wait(&g_web_movie_ctrl[kWordCmdAck], ack, 25.0);
    }
    static std::atomic<bool> warned{false};
    if (!warned.exchange(true)) NXLOG_W(kWebTag, "movie command %u timed out waiting for the page bridge (cmdSeq %u, ack %u)", type, seq,
                                         __atomic_load_n(&g_web_movie_ctrl[kWordCmdAck], __ATOMIC_ACQUIRE));
    return 0;
}

// Drains every ready slot for `id` into frames (ordered by frameSeq).
void web_drain_slots(uint32_t id, std::vector<WebFrame>& frames) {
    WebFrame f;
    while (web_take_slot(id, f)) frames.push_back(f);
}

// Sends Flush and waits until the page's VideoDecoder.flush() resolved, collecting every picture it emitted before that.
void web_flush_and_drain(Dav1dContext* ctx, std::vector<WebFrame>& frames) {
    using namespace nxrt::media::webmovie;
    const uint32_t seq = web_cmd(kCmdFlush, ctx->id, nullptr, 0, 0, 0);
    if (!seq) { web_drain_slots(ctx->id, frames); return; }
    const uint32_t t0 = web_now_ms();
    for (;;) {
        web_drain_slots(ctx->id, frames);
        const uint32_t done = __atomic_load_n(&g_web_movie_ctrl[kWordFlushDone], __ATOMIC_ACQUIRE);
        if (done == seq) {
            web_drain_slots(ctx->id, frames);
            return;
        }
        if (static_cast<uint32_t>(web_now_ms() - t0) > 3000u) {
            web_drain_slots(ctx->id, frames);
            return;
        }
        const uint32_t note = __atomic_load_n(&g_web_movie_ctrl[kWordFrameNotify], __ATOMIC_ACQUIRE);
        web_futex_wait(&g_web_movie_ctrl[kWordFrameNotify], note, 20.0);
    }
}

}  // namespace

// ---- fake dav1d entry points used by the host movie decoder ------------------------------------------------------------

extern "C" {

void dav1d_default_settings(Dav1dSettings* s) {
    s->n_threads = 1;
    s->max_frame_delay = 1;
}

int dav1d_open(Dav1dContext** out, const Dav1dSettings*) {
    auto* c = new Dav1dContext();
    c->id = g_web_next_id.fetch_add(1, std::memory_order_relaxed);
    *out = c;
    return 0;
}

uint8_t* dav1d_data_create(Dav1dData* in, size_t sz) {
    in->data = static_cast<uint8_t*>(std::malloc(sz ? sz : 1));
    in->sz = in->data ? sz : 0;
    return in->data;
}

void dav1d_data_unref(Dav1dData* in) {
    std::free(in->data);
    in->data = nullptr;
    in->sz = 0;
}

void dav1d_picture_unref(Dav1dPicture* p) {
    std::free(p->alloc);
    p->alloc = nullptr;
    p->data[0] = p->data[1] = p->data[2] = nullptr;
}

int dav1d_send_data(Dav1dContext* c, Dav1dData* in) {
    if (!c || !in) return -1;
    const uint64_t t = static_cast<uint64_t>(in->m.timestamp);
    const uint32_t seq = web_cmd(nxrt::media::webmovie::kCmdPacket, c->id, in->data, in->sz, static_cast<uint32_t>(t & 0xffffffffu),
                                 static_cast<uint32_t>(t >> 32));
    (void)seq;
    std::free(in->data);
    in->data = nullptr;
    in->sz = 0;
    c->packet_epoch++;
    c->returned = 0;
    c->expected = 1;
    return 0;
}

int dav1d_get_picture(Dav1dContext* c, Dav1dPicture* out) {
    using namespace nxrt::media::webmovie;
    if (!c || !out) return -1;
    if (c->returned >= c->expected) {
        // A delayed picture from an earlier packet may already be waiting; hand it out without blocking.
        WebFrame f;
        if (!web_take_slot(c->id, f)) return -EAGAIN;
        uint8_t* pix = web_frame_to_i420(f);
        if (!pix) return -EAGAIN;
        std::memset(out, 0, sizeof *out);
        out->p.w = static_cast<int>(f.w); out->p.h = static_cast<int>(f.h); out->p.bpc = 8; out->p.layout = DAV1D_PIXEL_LAYOUT_I420;
        out->m.timestamp = f.time;
        const uint32_t cw = (f.w + 1) / 2, ch = (f.h + 1) / 2;
        const size_t ysz = static_cast<size_t>(f.w) * f.h, csz = static_cast<size_t>(cw) * ch;
        out->data[0] = pix;
        out->data[1] = pix + ysz;
        out->data[2] = pix + ysz + csz;
        out->stride[0] = f.w;
        out->stride[1] = cw;
        out->alloc = pix;
        c->returned++;
        return 0;
    }
    const uint32_t t0 = web_now_ms();
    for (;;) {
        WebFrame f;
        if (web_take_slot(c->id, f)) {
            uint8_t* pix = web_frame_to_i420(f);
            if (!pix) return -EAGAIN;
            std::memset(out, 0, sizeof *out);
            out->p.w = static_cast<int>(f.w); out->p.h = static_cast<int>(f.h); out->p.bpc = 8; out->p.layout = DAV1D_PIXEL_LAYOUT_I420;
            out->m.timestamp = f.time;
            const uint32_t cw = (f.w + 1) / 2, ch = (f.h + 1) / 2;
            const size_t ysz = static_cast<size_t>(f.w) * f.h, csz = static_cast<size_t>(cw) * ch;
            out->data[0] = pix;
            out->data[1] = pix + ysz;
            out->data[2] = pix + ysz + csz;
            out->stride[0] = f.w;
            out->stride[1] = cw;
            out->alloc = pix;
            c->returned++;
            return 0;
        }
        // WebCodecs decode is asynchronous and hardware decoders hold several pictures in flight: do not block the host decode
        // worker for a picture per packet (a 120 ms wait made the whole movie run at ~8 pictures/s). Return EAGAIN quickly so the
        // worker feeds the next packet; the delayed picture is picked up by a later get_picture call.
        if (web_now_ms() - t0 > 4u) {
            c->returned = c->expected;   // do not block again for this packet
            return -EAGAIN;
        }
        const uint32_t note = __atomic_load_n(&g_web_movie_ctrl[kWordFrameNotify], __ATOMIC_ACQUIRE);
        web_futex_wait(&g_web_movie_ctrl[kWordFrameNotify], note, 1.0);
    }
}

int dav1d_close(Dav1dContext** pc) {
    if (!pc || !*pc) return 0;
    Dav1dContext* c = *pc;
    web_cmd(nxrt::media::webmovie::kCmdClose, c->id, nullptr, 0, 0, 0);
    delete c;
    *pc = nullptr;
    return 0;
}

}  // extern "C"
#endif

namespace nxrt::nvn::be::gpu {   // gfx/nvn/nvn_gpu.h (its header needs the NVN include path)
uint64_t last_serial();
bool serial_done(uint64_t serial);
}  // namespace nxrt::nvn::be::gpu

namespace nxrt::media {

namespace {
std::atomic<bool> g_enabled{false};
}

#if NXRT_HAVE_DAV1D || defined(__EMSCRIPTEN__)
namespace {

using namespace vdec;

#define A(i) (c->x[i])
#define RET(v) (c->x[0] = static_cast<uint64_t>(v))

constexpr const char* kTag = "movie";
constexpr uint64_t kMarker = 0x4e5852434d564443ull;   // "NXRCMVDC" at +8 of the guest object
constexpr uint64_t kBufData = 0x00, kBufFilled = 0x10, kBufTime = 0x18, kBufFlags = 0x20;
constexpr uint32_t kBufFlagEos = 8;
constexpr uint32_t kAutoClear = 1;         // nn::os::EventClearMode_AutoClear
constexpr size_t kMaxFrames = 64;
// The player must not hand the decoder an unbounded stream: the old queue took every packet as fast as the demuxer produced it (3301 packets
// in 11 s of a 60 fps movie on a 1440p opening) while only ~330 pictures decoded. The feed thread then blocked here until the worker had
// room, so the decoder ran on the current picture instead of a queue's worth of stale ones and memory stayed bounded. The byte cap keeps a
// few large 4K packets from taking the same room as hundreds of small ones.
//
// Normal backpressure never drops a packet: dropping one AV1 packet loses the decoder's reference state until the next keyframe, so every
// frame after it can be wrong. DecodeAsync runs on the guest's MovieVideoHandler thread, which also acquires the frames; the player releases
// them on a different thread (the log shows guest-118 feeding and main releasing). A released frame takes the next picture once the GPU
// passed it (the worker polls that), which lets the worker pop a packet, and the worker wakes this thread after every queue pop.
//
// A player can still stop releasing frames altogether, and when it is closing the panel that is a deadlock the game itself cannot break: the
// player's teardown waits for this thread (it joins the movie handler), the player holds every registered frame and asks for no more, so no
// release can ever arrive. That case is not guessed from a timeout: the kernel counts the WaitSynchronization calls blocked on a thread, and
// player_is_tearing_down() sees the join on the thread running this call. The stream ends at once (within kTeardownPoll) and the handler
// returns, so the player's join finishes. A player that stops without joining is still caught after kNoProgressLimit with no queue pop and no
// deliver() while the game presented frames. A game that presents (almost) nothing is stalled as a whole, by a load or a hitch on its main
// thread, and that thread is the one that releases the frames: that wait goes on, up to kGameStallLimit, because stopping the movie there cut
// a legitimate hitch short (4d79b8a1; a one-second timer would break the same 7 s hitch that was fixed for). abort_stalled() then stops the
// movie: it marks the decoder
// failed, clears the stalled input/decoded state (the only place packets are discarded), returns any safe ready/free frame as an EOS frame,
// and wakes both guest events. When the player holds every frame, the EOS is owed instead and deliver() queues it on the first frame the
// player gives back; without it the player waited for an end that never came and the movie froze on its last picture. A subsequent
// DecodeAsync returns kResultDecoderStalled instead of waiting. vd_flush() resets the failure for the next stream, and stop_worker() still
// joins the worker on finalize.
constexpr auto kNoProgressLimit = std::chrono::seconds(5);
constexpr auto kGameStallLimit = std::chrono::seconds(30);
constexpr uint64_t kGameRunningFrames = 10;   // presented within kNoProgressLimit (2 a second): the game runs, so the stall is the player's
// How often the wait looks for the player's join while it sleeps: the join can appear at any time and the wait's own deadline is five seconds away.
constexpr auto kTeardownPoll = std::chrono::milliseconds(50);

bool g_log = false;
int g_threads = 4;
size_t g_ahead = 30;                        // decoded pictures held in host memory while no frame is free ([media] video_decode_ahead)
// Of the decode worker and dav1d's task threads ([media] video_decoder_priority). It is the platform layer's scale, not the
// Windows constants: the two hosts rank a thread differently and each backend applies its own.
platform::ThreadPriority g_priority = platform::ThreadPriority::AboveNormal;
#ifdef _WIN32
int win_priority(platform::ThreadPriority p) {
    switch (p) {
        case platform::ThreadPriority::Lowest: return THREAD_PRIORITY_LOWEST;
        case platform::ThreadPriority::BelowNormal: return THREAD_PRIORITY_BELOW_NORMAL;
        case platform::ThreadPriority::Normal: return THREAD_PRIORITY_NORMAL;
        case platform::ThreadPriority::AboveNormal: return THREAD_PRIORITY_ABOVE_NORMAL;
        case platform::ThreadPriority::Highest: return THREAD_PRIORITY_HIGHEST;
        case platform::ThreadPriority::TimeCritical: return THREAD_PRIORITY_TIME_CRITICAL;
    }
    return THREAD_PRIORITY_NORMAL;
}
#endif
bool g_hwaccel = true;                      // FFmpeg's D3D11VA path ([media] movie_hwaccel)
enum class Av1Backend { Dav1d, Ffmpeg };
Av1Backend g_backend = Av1Backend::Dav1d;   // [media] movie_decoder
std::atomic<int> g_dav1d_threads{0};        // dav1d task threads alive (numbers their names)
#ifndef _WIN32
std::atomic<bool> g_priority_warned{false};  // one warning if the platform refused the requested nice value
#endif

// The calling thread as a movie decoder thread: its priority, no power throttling (EcoQoS would clock it down on a hybrid or a laptop CPU),
// and a diag registration, so place_log, the sampling profiler and the freeze watchdog see it.
void decoder_thread_begin(const char* name) {
    log_set_thread_name(name);
    diag_register_thread(name, nullptr);
#ifdef _WIN32
    SetThreadPriority(GetCurrentThread(), win_priority(g_priority));
    THREAD_POWER_THROTTLING_STATE st = {};
    st.Version = THREAD_POWER_THROTTLING_CURRENT_VERSION;
    st.ControlMask = THREAD_POWER_THROTTLING_EXECUTION_SPEED;
    st.StateMask = 0;   // explicitly not throttled
    SetThreadInformation(GetCurrentThread(), ThreadPowerThrottling, &st, sizeof st);
#else
    // No power throttling knob; the priority is the platform's (see docs/LINUX.md). Going above nice 0 needs privilege, so a
    // refusal is reported once and the thread keeps running at its current nice value.
    if (!platform::thread_set_priority(platform::thread_self(), g_priority) &&
        !g_priority_warned.exchange(true, std::memory_order_relaxed)) {
        NXLOG_W(kTag, "[media] video_decoder_priority could not raise a movie decoder thread above normal priority (setpriority needs "
                "CAP_SYS_NICE or a negative RLIMIT_NICE); the thread keeps its current nice value");
    }
#endif
}

void dav1d_thread_hook(int begin) {
    if (!begin) {
        diag_unregister_thread();
        g_dav1d_threads.fetch_sub(1, std::memory_order_relaxed);
        return;
    }
    char name[32];
    snprintf(name, sizeof name, "movie-av1-%d", g_dav1d_threads.fetch_add(1, std::memory_order_relaxed));
    decoder_thread_begin(name);
}
std::atomic<uint64_t> s_packets{0}, s_pictures{0}, s_acquired{0}, s_released{0}, s_skipped{0}, s_acquire_nf{0};
// Decode time of the packets since the last stats line (worker threads): total and the slowest, in microseconds.
std::atomic<uint64_t> s_dec_us{0}, s_dec_n{0}, s_dec_max_us{0};
// The input queue as the player sees it (packets and bytes waiting for the worker), and the times the feed thread waited for room. Read
// without the decoder lock by stats_tick.
std::atomic<uint64_t> s_queue_packets{0}, s_queue_bytes{0}, s_max_queue_packets{0}, s_blocked{0}, s_blocked_us{0};
// Pacing of the pictures the player takes: host time between successful AcquireVideoFrame calls, kept in a coarse histogram so the 5 s
// stats line can report p95/p99 without holding every gap. The edges are the upper bounds of the buckets, in milliseconds.
constexpr double kGapEdgesMs[] = {16.0, 20.0, 25.0, 30.0, 33.4, 40.0, 50.0, 66.7, 100.0, 150.0, 250.0, 1000.0};
constexpr int kGapBuckets = static_cast<int>(sizeof(kGapEdgesMs) / sizeof(kGapEdgesMs[0]));
std::atomic<uint64_t> s_gap_n{0}, s_gap_us{0}, s_gap_max_us{0};
std::atomic<uint64_t> s_gap_hist[kGapBuckets]{};

double gap_percentile(double p) {
    const uint64_t total = s_gap_n.load(std::memory_order_relaxed);
    if (!total) return 0.0;
    const uint64_t want = static_cast<uint64_t>(total * p);
    uint64_t cum = 0;
    for (int i = 0; i < kGapBuckets; ++i) {
        cum += s_gap_hist[i].load(std::memory_order_relaxed);
        if (cum > want) return kGapEdgesMs[i];
    }
    return kGapEdgesMs[kGapBuckets - 1];
}

// A stats line at most every 5 s while a movie plays: packets in, pictures decoded, frames acquired and released by the player, the
// input queue, and how evenly the acquired frames were spaced. The queue line is what shows backpressure working: it stays at
// kMovieMaxQueuedPackets instead of growing without bound.
void stats_tick() {
    static std::atomic<int64_t> last_ns{0};
    const int64_t now = static_cast<int64_t>(platform::tick_count_ms()) * 1000000;
    int64_t prev = last_ns.load(std::memory_order_relaxed);
    if (prev && now - prev < 5'000'000'000ll) return;
    if (!last_ns.compare_exchange_strong(prev, now)) return;
    const uint64_t n = s_dec_n.exchange(0), us = s_dec_us.exchange(0), mx = s_dec_max_us.exchange(0);
    uint64_t over50 = 0;   // 50 ms is 1.5 frames at 30 fps: a visible gap in the movie's cadence
    for (int i = 7; i < kGapBuckets; ++i) over50 += s_gap_hist[i].load(std::memory_order_relaxed);
    NXLOG_I(kTag, "stats: packets %llu, pictures %llu, frames acquired %llu (no-frame asks %llu), released %llu, queue %llu packets (%.1f MiB, max %llu), feed waits %llu (%.1f ms); decode %.2f ms per packet (slowest %.1f) over %llu, %llu late pictures skipped; frame gaps %.1f ms mean (p95 <= %.1f, p99 <= %.1f, max %.1f), %llu over 50 ms",
            static_cast<unsigned long long>(s_packets.load()), static_cast<unsigned long long>(s_pictures.load()),
            static_cast<unsigned long long>(s_acquired.load()), static_cast<unsigned long long>(s_acquire_nf.load()), static_cast<unsigned long long>(s_released.load()),
            static_cast<unsigned long long>(s_queue_packets.load()), s_queue_bytes.load() / 1048576.0,
            static_cast<unsigned long long>(s_max_queue_packets.load()), static_cast<unsigned long long>(s_blocked.load()),
            s_blocked_us.load() / 1000.0, n ? us / 1000.0 / n : 0.0, mx / 1000.0, static_cast<unsigned long long>(n),
            static_cast<unsigned long long>(s_skipped.load()),
            s_gap_n.load() ? s_gap_us.load() / 1000.0 / s_gap_n.load() : 0.0, gap_percentile(0.95), gap_percentile(0.99),
            s_gap_max_us.load() / 1000.0, static_cast<unsigned long long>(over50));
}

inline uint64_t rd64(uint64_t a) { return nxrt::guest::load<uint64_t>(a); }
inline uint32_t rd32(uint64_t a) { return nxrt::guest::load<uint32_t>(a); }
inline void wr64(uint64_t a, uint64_t v) { nxrt::guest::store<uint64_t>(a, v); }
inline void wr8(uint64_t a, uint8_t v) { nxrt::guest::store<uint8_t>(a, v); }

// A guest function called from a handler, on the guest thread that called the import; returns x0.
uint64_t gcall(::Ctx* c, uint64_t fn, uint64_t a0, uint64_t a1 = 0, uint64_t a2 = 0, uint64_t a3 = 0) {
    if (!fn) return 0;
    uint64_t save[9];
    std::memcpy(save, c->x, sizeof save);
    const uint64_t lr = c->x[30], f = c->fn;
    c->x[0] = a0; c->x[1] = a1; c->x[2] = a2; c->x[3] = a3;
    dispatch_call(c, fn);
    const uint64_t r = c->x[0];
    std::memcpy(c->x, save, sizeof save);
    c->x[30] = lr;
    c->fn = f;
    return r;
}

struct Fns {
    uint64_t create_event, attach_event, get_int32, set_int32, set_size;
};
const Fns& fns() {
    static const Fns f = [] {
        Fns o{};
        o.create_event = module_find_symbol("_ZN2nn2os17CreateSystemEventEPNS0_15SystemEventTypeENS0_14EventClearModeEb");
        o.attach_event = module_find_symbol("_ZN2nn2os33AttachReadableHandleToSystemEventEPNS0_15SystemEventTypeEjbNS0_14EventClearModeE");
        o.get_int32 = module_find_symbol("_ZNK2nn5movie13MediaProperty8GetInt32EPiPKc");
        o.set_int32 = module_find_symbol("_ZN2nn5movie13MediaProperty8SetInt32EPKci");
        o.set_size = module_find_symbol("_ZN2nn5movie13MediaProperty7SetSizeEPKcm");
        if (!o.create_event || !o.attach_event || !o.get_int32 || !o.set_int32 || !o.set_size)
            NXLOG_E(kTag, "guest nn::os / nn::movie::MediaProperty functions missing: movies will not play");
        return o;
    }();
    return f;
}

Decoder* dec_of(uint64_t self) {
    if (!self || rd64(self + 8) != kMarker) return nullptr;
    return reinterpret_cast<Decoder*>(rd64(self));
}

// I420 to NV12, rows packed at the picture's width, chroma interleaved.
void to_nv12(uint8_t* o, uint32_t w, uint32_t h, const uint8_t* py, ptrdiff_t sy, const uint8_t* pu, const uint8_t* pv, ptrdiff_t suv) {
    const uint32_t cw = (w + 1) / 2, ch = (h + 1) / 2;
    for (uint32_t r = 0; r < h; ++r) std::memcpy(o + static_cast<uint64_t>(r) * w, py + static_cast<ptrdiff_t>(r) * sy, w);
    uint8_t* q = o + static_cast<uint64_t>(w) * h;
    for (uint32_t r = 0; r < ch; ++r) {
        const uint8_t* u = pu + static_cast<ptrdiff_t>(r) * suv;
        const uint8_t* v = pv + static_cast<ptrdiff_t>(r) * suv;
        for (uint32_t x = 0; x < cw; ++x) { *q++ = u[x]; *q++ = v[x]; }
    }
}

uint64_t nv12_size(uint32_t w, uint32_t h) { return static_cast<uint64_t>(w) * h + static_cast<uint64_t>((w + 1) / 2) * 2 * ((h + 1) / 2); }

// A player that shows one picture a frame plays a 60 fps movie at the game's frame rate: Ocarina of Time's AV1 movies ran far below real time
// with their sound ahead while the game drew 10 to 30 frames a second. So pictures go by the clock, as a video player does (nxnative oot2
// 3b588ca6): the timestamps from the first picture against the host clock, and of the waiting pictures the newest one that is due, the late
// ones before it dropped. A picture is late once the next is 50 ms overdue (no slack would make a game one frame behind skip every other
// picture). A stall over a second (a load, a pause) or a timestamp going back (a loop, a new stream) starts the clock again; Flush too.
// A game that keeps up drops nothing. [media] movie_clock = 0 turns it off. The timestamp unit (us or ns) is learned from the spacing.
double host_seconds() { return std::chrono::duration<double>(std::chrono::steady_clock::now().time_since_epoch()).count(); }

void learn_unit(Decoder& d, int64_t t) {
    if (d.unit == 0 && d.last_time && t > d.last_time) {
        const int64_t dt = t - d.last_time;   // one picture: ~16,667 at 60 fps in us, ~16,666,667 in ns, ~17 in ms
        if (dt >= 2000 && dt <= 200000) d.unit = 1e-6;
        else if (dt >= 2000000 && dt <= 200000000) d.unit = 1e-9;
        else if (dt >= 2 && dt <= 200) d.unit = 1e-3;
        if (d.unit != 0) NXLOG_I(kTag, "movie clock: timestamps in %s (picture spacing %lld)", d.unit == 1e-6 ? "us" : d.unit == 1e-9 ? "ns" : "ms",
                                 static_cast<long long>(dt));
    }
    d.last_time = t;
}

void skip_late(Decoder& d) {   // lock held, at least one decoded picture
    static const bool on = config_get_bool("media", "movie_clock", true);
    if (!on || d.unit == 0 || d.decoded.front().eos) return;
    const double now = host_seconds();
    const int64_t ts = d.decoded.front().time;
    if (!d.clk_on || ts < d.clk_last || now - (d.clk_t0 + static_cast<double>(ts - d.clk_ts0) * d.unit) > 1.0) {
        d.clk_on = true;
        d.clk_ts0 = ts;
        d.clk_t0 = now;
        return;
    }
    while (d.decoded.size() > 1 && !d.decoded[1].eos && d.clk_t0 + static_cast<double>(d.decoded[1].time - d.clk_ts0) * d.unit <= now - 0.05) {
        d.decoded.pop_front();
        ++s_skipped;
        if (!d.skipped++) NXLOG_I(kTag, "movie clock: late pictures skipped to keep the movie in time (the game shows fewer pictures a second than the movie has)");
    }
}

bool queue_eos(Decoder& d);

// Moves decoded pictures into free frames (caller holds the lock) and wakes the player when one is ready.
void deliver(Decoder& d) {
    bool any = false;
    while (!d.pending_free.empty() && g_gpu.serial_done(d.pending_free.front().second)) {
        d.free_.push_back(d.pending_free.front().first);
        d.pending_free.pop_front();
    }
    if (d.eos_owed && queue_eos(d)) d.eos_owed = false;
    while (!d.decoded.empty() && !d.free_.empty()) {
        skip_late(d);
        Picture& p = d.decoded.front();
        if (!p.eos) {
            learn_unit(d, p.time);
            d.clk_last = p.time;
        }
        const uint64_t f = d.free_.back();
        d.free_.pop_back();
        uint64_t y = 0, uv = 0;
        if (!p.eos) {
            y = static_cast<uint64_t>(p.w) * p.h;
            uv = nv12_size(p.w, p.h) - y;
            const uint64_t buf = rd64(f + kVfBuf), cap = rd64(f + kVfSize);
            if (buf && y + uv <= cap) nxrt::guest::write(buf, p.nv12.data(), static_cast<size_t>(y + uv));
            else {
                if (!d.warned_size) NXLOG_W(kTag, "a %ux%u picture (%llu bytes) does not fit its frame's %llu-byte buffer (frame %llx, buf %llx, size field at +0x48): frames left empty", p.w, p.h,
                                            static_cast<unsigned long long>(y + uv), static_cast<unsigned long long>(cap),
                                            static_cast<unsigned long long>(f), static_cast<unsigned long long>(buf));
                d.warned_size = true;
                y = uv = 0;
            }
        }
        wr64(f + kVfFilled, y);
        wr64(f + kVfFilled + 8, uv);
        wr64(f + kVfTime, static_cast<uint64_t>(p.time));
        wr8(f + kVfEos, p.eos ? 1 : 0);
        d.ready.push_back(f);
#if defined(__EMSCRIPTEN__)
        {
            static int dcnt = 0;
            if (dcnt < 4) {
                ++dcnt;
                NXLOG_I(kTag, "web deliver frame %llx: filled=%llu+%llu time=%lld eos=%d",
                        static_cast<unsigned long long>(f), static_cast<unsigned long long>(y), static_cast<unsigned long long>(uv),
                        static_cast<long long>(p.time), p.eos ? 1 : 0);
            }
        }
#endif
        d.decoded.pop_front();
        any = true;
    }
    if (any) {
        ++d.progress;
        d.out_ready.signal();
        d.cv.notify_all();   // room in `decoded` again
    }
}

// Gives the player an end-of-stream frame without overwriting a frame it still owns: a ready frame not acquired yet is preferred, then a free
// one. Leaves the remaining ready frames for the last pictures. Caller holds the lock; true when a frame was queued.
bool queue_eos(Decoder& d) {
    uint64_t f = 0;
    if (!d.ready.empty()) {
        f = d.ready.back();
        d.ready.pop_back();
    } else if (!d.free_.empty()) {
        f = d.free_.back();
        d.free_.pop_back();
    } else {
        return false;
    }
    wr64(f + kVfFilled, 0);
    wr64(f + kVfFilled + 8, 0);
    wr64(f + kVfTime, static_cast<uint64_t>(d.last_time));
    wr8(f + kVfEos, 1);
    d.ready.push_back(f);
    d.out_ready.signal();
    return true;
}

// Milliseconds since `t`, or -1 when it never happened.
long long ms_since(std::chrono::steady_clock::time_point t, std::chrono::steady_clock::time_point now) {
    if (t == std::chrono::steady_clock::time_point{}) return -1;
    return static_cast<long long>(std::chrono::duration_cast<std::chrono::milliseconds>(now - t).count());
}

// Stops a decoder that has made no progress for `stalled` while the game presented `presented` frames. Called with d.mu held. The feed thread
// is waiting on cv; marking failed and notifying makes it return without queueing the held packet. The worker sees failed after its current
// decode and drops that result; Flush can revive the decoder, Finalize still joins the worker. True when an EOS frame could be made.
bool abort_stalled(Decoder& d, std::chrono::steady_clock::duration stalled, uint64_t presented, bool teardown = false) {
    if (d.failed) return false;
    d.failed = true;
    // The state as the stall found it, before deliver() and the clears below change it: which side stopped is in these numbers. Frames
    // ready but not asked for: the player stopped. Asked for while none were ready and frames wait in pending_free: the GPU serial they
    // wait for did not complete. None ready, free or pending: the player holds every frame.
    const auto now = std::chrono::steady_clock::now();
    const uint64_t oldest = d.pending_free.empty() ? 0 : d.pending_free.front().second;
    char gpu[96];
    if (oldest)
        std::snprintf(gpu, sizeof gpu, "oldest serial %llu %s, last reserved %llu", static_cast<unsigned long long>(oldest),
                      nvn::be::gpu::serial_done(oldest) ? "done" : "not done", static_cast<unsigned long long>(nvn::be::gpu::last_serial()));
    else
        std::snprintf(gpu, sizeof gpu, "last reserved serial %llu", static_cast<unsigned long long>(nvn::be::gpu::last_serial()));
    const size_t queued = d.queue.size(), decoded_pictures = d.decoded.size();
    NXLOG_I(kTag, "movie %s state: queue %zu packets (%zu bytes), decoded %zu, ready %zu, free %zu, pending GPU %zu of %zu frames (%s); "
                  "player asked %lld ms ago, acquired %lld ms ago, released %lld ms ago",
            teardown ? "teardown" : "stall", d.queue.size(), d.queued_bytes, d.decoded.size(), d.ready.size(), d.free_.size(),
            d.pending_free.size(), d.frames.size(), gpu, ms_since(d.last_ask, now), ms_since(d.last_acquire, now),
            ms_since(d.last_release, now));
    deliver(d);   // harvest any frame whose GPU copy already finished, so EOS has a safe frame when possible
    d.queue.clear();
    d.queued_bytes = 0;
    d.decoded.clear();
    s_queue_packets.store(0);
    s_queue_bytes.store(0);
    const bool eos = queue_eos(d);
    d.eos_owed = !eos;
    d.cv.notify_all();
    d.in_ready.signal();
    if (!eos) d.out_ready.signal();   // wake a player waiting for output even when no frame can carry EOS yet
    if (teardown)
        NXLOG_I(kTag, "movie: the player is joining this handler (teardown): ending the stream so the join can finish (%zu queued packets and "
                       "%zu decoded pictures discarded; EOS %s)",
                queued, decoded_pictures, eos ? "queued" : "follows on the first frame the player gives back");
    else
        NXLOG_E(kTag, "movie decoder made no progress for %.1f s while the game presented %llu frame%s; stopping the movie (stalled queue and "
                      "decoded pictures discarded; EOS %s)",
                std::chrono::duration<double>(stalled).count(), static_cast<unsigned long long>(presented), presented == 1 ? "" : "s",
                eos ? "queued" : "follows on the first frame the player gives back");
    return eos;
}

// Waits for room in the input queue. Normal backpressure continues as long as the worker/decode/frame path makes progress. The wait ends
// early when the held packet's generation is no longer current (Flush), the decoder is stopped, it has been marked failed, or the player is
// joining this handler (teardown). Five seconds with no queue pop and no deliver() while the game presents frames is a stall; with the game
// presenting none, kGameStallLimit. abort_stalled stops the movie and this returns Stalled (or StalledEos when an EOS frame could be made).
enum class FeedWait { Keep, Stopped, Flushed, Stalled, StalledEos };
FeedWait wait_for_room(Decoder& d, std::unique_lock<std::mutex>& lk, uint64_t packet_bytes, uint64_t packet_generation) {
    const auto invalidated = [&] {
        return !movie_held_packet_is_valid(packet_generation, d.generation, d.stop);
    };
    const auto has_room = [&] {
        return invalidated() || d.failed || movie_packet_queue_has_room(d.queue.size(), d.queued_bytes, packet_bytes);
    };
    if (invalidated()) return d.stop ? FeedWait::Stopped : FeedWait::Flushed;
    if (has_room()) return d.failed ? FeedWait::Stalled : FeedWait::Keep;
    ++s_blocked;
    const auto t0 = std::chrono::steady_clock::now();
    uint64_t seen = d.progress;
    auto moved = t0;                                     // the last queue pop or deliver()
    uint64_t frames_moved = diag_frame_count();          // frames the game had presented then
    uint64_t frames_window = frames_moved;               // and when the current window began
    auto deadline = t0 + kNoProgressLimit;
    const auto progressed = [&](std::chrono::steady_clock::time_point now) {
        seen = d.progress;
        moved = now;
        frames_moved = frames_window = diag_frame_count();
        deadline = now + kNoProgressLimit;
    };
    const auto end_for_teardown = [&](std::chrono::steady_clock::time_point now) {
        const bool eos = abort_stalled(d, now - moved, diag_frame_count() - frames_moved, true);
        s_blocked_us += static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(now - t0).count());
        return eos ? FeedWait::StalledEos : FeedWait::Stalled;
    };
    while (!has_room()) {
        const auto now = std::chrono::steady_clock::now();
        // The thread that would give a frame back is waiting to join this one: no release can arrive, so end the stream now instead of
        // waiting out the stall window (and, if the game is not presenting either, the hitch limit).
        if (player_is_tearing_down()) return end_for_teardown(now);
        // The join can appear at any time while this sleeps: look again at least every kTeardownPoll, not only at the five-second deadline.
        if (d.cv.wait_until(lk, std::min(deadline, now + kTeardownPoll)) == std::cv_status::timeout) {
            const auto woke = std::chrono::steady_clock::now();
            if (d.progress != seen) {
                progressed(woke);
                continue;
            }
            if (player_is_tearing_down()) return end_for_teardown(woke);
            if (woke < deadline) continue;   // a teardown poll, not the end of the five-second window
            // Next to no frame presented in this window either: the game itself stands still, and its main thread is the one that releases
            // the frames. Wait on for it, up to kGameStallLimit after the last progress (a load or a hitch, not a player that stopped).
            const uint64_t frames = diag_frame_count();
            if (frames - frames_window < kGameRunningFrames && woke - moved < kGameStallLimit) {
                frames_window = frames;
                deadline = std::min(woke + kNoProgressLimit, moved + kGameStallLimit);
                continue;
            }
            const bool eos = abort_stalled(d, woke - moved, frames - frames_moved);
            s_blocked_us += static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(woke - t0).count());
            return eos ? FeedWait::StalledEos : FeedWait::Stalled;
        }
        if (d.progress != seen) progressed(std::chrono::steady_clock::now());
    }
    s_blocked_us += static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::microseconds>(
        std::chrono::steady_clock::now() - t0).count());
    if (invalidated()) return d.stop ? FeedWait::Stopped : FeedWait::Flushed;
    return d.failed ? FeedWait::Stalled : FeedWait::Keep;
}

#if defined(__EMSCRIPTEN__)
// WebCodecs fast path: takes the lowest-sequence ready slot for `id` straight into a Picture as NV12 (one copy from the shared
// slot), no I420 round trip through dav1d_get_picture/decode_packet's converter.
bool web_take_picture(uint32_t id, Picture& pic) {
    using namespace nxrt::media::webmovie;
    for (;;) {
        uint32_t best = kSlots, best_seq = 0;
        for (uint32_t i = 0; i < kSlots; ++i) {
            volatile uint32_t* base = &g_web_movie_ctrl[kSlotBaseWord + i * kSlotWords];
            if (__atomic_load_n(&base[5], __ATOMIC_ACQUIRE) != id) continue;
            if (__atomic_load_n(&base[0], __ATOMIC_ACQUIRE) != 2) continue;
            const uint32_t seq = __atomic_load_n(&base[6], __ATOMIC_ACQUIRE);
            if (best == kSlots || seq < best_seq) { best = i; best_seq = seq; }
        }
        if (best == kSlots) return false;
        volatile uint32_t* base = &g_web_movie_ctrl[kSlotBaseWord + best * kSlotWords];
        const uint32_t w = __atomic_load_n(&base[1], __ATOMIC_RELAXED);
        const uint32_t h = __atomic_load_n(&base[2], __ATOMIC_RELAXED);
        const uint32_t lo = __atomic_load_n(&base[3], __ATOMIC_RELAXED);
        const uint32_t hi = __atomic_load_n(&base[4], __ATOMIC_RELAXED);
        const uint32_t flags = __atomic_load_n(&base[7], __ATOMIC_RELAXED);
        const size_t total = static_cast<size_t>(nv12_size(w, h));
        if (w == 0 || h == 0 || total > kSlotStride) {
            __atomic_store_n(&base[0], 0, __ATOMIC_RELEASE);
            continue;
        }
        pic.w = w; pic.h = h;
        pic.nv12.resize(total);
        pic.time = static_cast<int64_t>((static_cast<uint64_t>(hi) << 32) | lo);
        const uint8_t* src = g_web_movie_slots[best];
        if (flags & 1u) {
            std::memcpy(pic.nv12.data(), src, total);
        } else {
            const uint32_t cw = (w + 1) / 2, ch = (h + 1) / 2;
            const size_t ysz = static_cast<size_t>(w) * h, csz = static_cast<size_t>(cw) * ch;
            to_nv12(pic.nv12.data(), w, h, src, w, src + ysz, src + ysz + csz, cw);
        }
        __atomic_store_n(&base[5], 0, __ATOMIC_RELEASE);
        __atomic_store_n(&base[0], 0, __ATOMIC_RELEASE);
        return true;
    }
}
#endif

// Decodes one packet into pictures (worker thread, without the lock). `decoder` is the worker's own context.
void decode_packet(Decoder& d, Av1& decoder, const Packet& k, std::vector<Picture>& out) {
    if (decoder.ff) {
        std::vector<ffmpeg::Frame> frames;
        ffmpeg::decode(decoder.ff, k.data.data(), k.data.size(), k.time, frames);
        for (ffmpeg::Frame& f : frames) out.push_back(Picture{std::move(f.nv12), f.width, f.height, f.time, false});
        return;
    }
    Dav1dContext* av1 = decoder.dav1d;
    if (!av1) return;
#if defined(__EMSCRIPTEN__)
    // WebCodecs async decoder: hand the packet to the page bridge, then drain whatever pictures it has put into slots.
    {
        const uint64_t t = static_cast<uint64_t>(k.time);
        if (!k.data.empty())
            web_cmd(nxrt::media::webmovie::kCmdPacket, av1->id, k.data.data(), k.data.size(), static_cast<uint32_t>(t),
                    static_cast<uint32_t>(t >> 32));
        for (;;) {
            Picture pic;
            if (!web_take_picture(av1->id, pic)) break;
            out.push_back(std::move(pic));
        }
        return;
    }
#endif
    Dav1dData in{};
    uint8_t* b = dav1d_data_create(&in, k.data.size());
    if (!b) {
        NXLOG_E(kTag, "out of memory for a %zu-byte packet", k.data.size());
        return;
    }
    std::memcpy(b, k.data.data(), k.data.size());
    in.m.timestamp = k.time;
#if defined(__EMSCRIPTEN__)
    double d_send_ms = 0, d_get_ms = 0;
#endif
    for (int guard = 0; in.sz && guard < 64; ++guard) {
#if defined(__EMSCRIPTEN__)
        const int64_t t_send0 = platform::now_ns();
        const int r = dav1d_send_data(av1, &in);
        d_send_ms += static_cast<double>(platform::now_ns() - t_send0) / 1e6;
#else
        const int r = dav1d_send_data(av1, &in);
#endif
        if (r < 0 && r != DAV1D_ERR(EAGAIN)) {
            if (!d.warned_error) NXLOG_E(kTag, "AV1 decode error %d (packet at %lld): its data is dropped", r, static_cast<long long>(k.time));
            d.warned_error = true;
            break;
        }
        for (;;) {
            Dav1dPicture p{};
#if defined(__EMSCRIPTEN__)
            const int64_t t_get0 = platform::now_ns();
            const int gr = dav1d_get_picture(av1, &p);
            d_get_ms += static_cast<double>(platform::now_ns() - t_get0) / 1e6;
            if (gr < 0) break;
#else
            if (dav1d_get_picture(av1, &p) < 0) break;
#endif
            if (p.p.bpc == 8 && p.p.layout == DAV1D_PIXEL_LAYOUT_I420) {
                Picture pic;
                pic.w = static_cast<uint32_t>(p.p.w);
                pic.h = static_cast<uint32_t>(p.p.h);
                pic.time = p.m.timestamp;
                pic.nv12.resize(nv12_size(pic.w, pic.h));
                to_nv12(pic.nv12.data(), pic.w, pic.h, static_cast<const uint8_t*>(p.data[0]), p.stride[0], static_cast<const uint8_t*>(p.data[1]),
                        static_cast<const uint8_t*>(p.data[2]), p.stride[1]);
                out.push_back(std::move(pic));
            } else {
                if (!d.warned_format) NXLOG_W(kTag, "a picture dropped: %d bits, layout %d (only 4:2:0 8-bit is converted)", p.p.bpc, static_cast<int>(p.p.layout));
                d.warned_format = true;
            }
            dav1d_picture_unref(&p);
        }
    }
    if (in.sz) dav1d_data_unref(&in);
#if defined(__EMSCRIPTEN__)
    {
        static double acc_send = 0, acc_get = 0;
        static int acc_n = 0;
        acc_send += d_send_ms; acc_get += d_get_ms; ++acc_n;
        if (acc_n % 30 == 0)
            NXLOG_I(kWebTag, "web decode timing: %d packets, avg send(ack)=%.1f ms, get(picture)=%.1f ms", acc_n, acc_send / acc_n, acc_get / acc_n);
    }
#endif
}

// The library's codec configuration is either the configOBUs themselves (this title's record is a bare sequence-header OBU) or an av1C
// record with its four header bytes; movie_av1_config_offset() tells them apart. Feeding the OBUs to dav1d up front gives it the sequence
// header before the first packet, so a movie whose temporal units leave it out still decodes.
static std::vector<uint8_t> extract_av1_obus(const std::vector<uint8_t>& config) {
    const size_t offset = movie_av1_config_offset(config.data(), config.size());
    if (offset == kMovieAv1ConfigInvalid) {
        NXLOG_W(kTag, "AV1 config: %zu bytes are neither configOBUs nor an av1C record: no sequence header is fed to the decoder", config.size());
        return {};
    }
    if (offset == 0) NXLOG_I(kTag, "AV1 config: %zu bytes of configOBUs", config.size());
    else NXLOG_I(kTag, "AV1 config: av1C record, %zu bytes of configOBUs", config.size() - offset);
    return std::vector<uint8_t>(config.begin() + offset, config.end());
}

#if defined(__EMSCRIPTEN__)
// Hands the decoder configuration to the page's WebCodecs VideoDecoder (config bytes travel in the shared config block).
void web_configure_decoder(Dav1dContext* ctx, Decoder& d) {
    ctx->w = d.w; ctx->h = d.h;
    const uint32_t seq = web_cmd(nxrt::media::webmovie::kCmdOpen, ctx->id, d.config.data(), d.config.size(), static_cast<uint32_t>(d.w),
                                 static_cast<uint32_t>(d.h));
    if (!seq) NXLOG_W(kTag, "WebCodecs configure command did not reach the page (decoder %u, %dx%d)", ctx->id, d.w, d.h);
    NXLOG_I(kTag, "VideoDecoder: WebCodecs AV1 decoder %u configured (%dx%d, %zu config bytes)", ctx->id, d.w, d.h, d.config.size());
}

// Flushes the page's WebCodecs decoder at end of stream and converts every remaining picture to NV12 for the player.
void web_flush_decoder(Dav1dContext* ctx, std::vector<Picture>& out) {
    std::vector<WebFrame> frames;
    web_flush_and_drain(ctx, frames);
    for (WebFrame& f : frames) {
        Picture pic;
        pic.w = f.w; pic.h = f.h; pic.time = f.time;
        pic.nv12.resize(static_cast<size_t>(nv12_size(f.w, f.h)));
        const uint32_t cw = (f.w + 1) / 2, ch = (f.h + 1) / 2;
        const size_t ysz = static_cast<size_t>(f.w) * f.h;
        uint8_t* pix = web_frame_to_i420(f);
        if (!pix) continue;
        to_nv12(pic.nv12.data(), f.w, f.h, pix, f.w, pix + ysz, pix + ysz + static_cast<size_t>(cw) * ch, cw);
        std::free(pix);
        out.push_back(std::move(pic));
    }
}
#endif

Av1 open_av1(Decoder& d, const std::vector<uint8_t>& config) {
    Av1 out;
#if defined(__EMSCRIPTEN__)
    (void)config;
    Dav1dSettings s;
    dav1d_default_settings(&s);
    s.n_threads = 1;
    s.max_frame_delay = 1;
    Dav1dContext* av1 = nullptr;
    if (dav1d_open(&av1, &s) < 0) {
        NXLOG_E(kTag, "WebCodecs decoder could not be created");
        return out;
    }
    out.dav1d = av1;
    web_configure_decoder(av1, d);
    return out;
#else
    if (g_backend == Av1Backend::Ffmpeg) {
        out.ff = ffmpeg::open(config, g_threads, g_hwaccel);
        if (out.ff) return out;
        static std::atomic<bool> warned{false};
        if (!warned.exchange(true))
            NXLOG_W(kTag, "FFmpeg is selected but its AV1 decoder could not start: using dav1d (put matching avcodec-62.dll, avutil-60.dll and swresample-6.dll in upscalers\\ffmpeg)");
    }
    Dav1dSettings s;
    dav1d_default_settings(&s);
    s.n_threads = g_threads;
    s.max_frame_delay = 1;   // a picture per packet: the player's output event wants no decoder delay
    Dav1dContext* av1 = nullptr;
    if (dav1d_open(&av1, &s) < 0) {
        NXLOG_E(kTag, "dav1d failed to start");
        return out;
    }
    out.dav1d = av1;
    auto obus = extract_av1_obus(config);
    if (!obus.empty()) {
        Packet k;
        k.data = std::move(obus);
        std::vector<Picture> none;
        decode_packet(d, out, k, none);
    }
    return out;

#endif
}

void worker_main(Decoder* d) {
    decoder_thread_begin("movie-vdec");
    Av1 av1;
    std::unique_lock<std::mutex> lk(d->mu);
    uint64_t gen = d->generation;
    for (;;) {
        const auto can_work = [&] { return d->stop || (!d->queue.empty() && d->decoded.size() < g_ahead); };
        while (!can_work()) {
            // Nothing pending: no timeout, as release() wakes it when a frame it gets back has to wait for the GPU while pictures wait.
            if (d->pending_free.empty()) d->cv.wait(lk);
            else {   // frames wait for the GPU: look again shortly (deliver frees them and wakes the player)
                d->cv.wait_for(lk, std::chrono::milliseconds(1));
                if (!d->decoded.empty() || d->eos_owed) deliver(*d);
            }
        }
        if (d->stop) break;
        if (gen != d->generation) {
            gen = d->generation;
            lk.unlock();
            if (av1.dav1d) dav1d_close(&av1.dav1d);
            if (av1.ff) ffmpeg::close(av1.ff);
            av1 = {};
            lk.lock();
            continue;
        }
        Packet k = std::move(d->queue.front());
        d->queue.pop_front();
        d->queued_bytes -= std::min(d->queued_bytes, k.data.size());
        ++d->progress;   // room for the feed thread: reset its no-progress deadline
        s_queue_packets.store(d->queue.size());
        s_queue_bytes.store(d->queued_bytes);
        d->cv.notify_all();   // room for the feed thread, which may be waiting in DecodeAsync
        const bool reopen = !av1.dav1d && !av1.ff && !k.eos && d->mime == kMimeAv1;
        const std::vector<uint8_t> config = reopen ? d->config : std::vector<uint8_t>{};
        lk.unlock();
        std::vector<Picture> out;
        if (reopen) av1 = open_av1(*d, config);
        if (k.eos) {
            if (av1.ff) {
                std::vector<ffmpeg::Frame> frames;
                ffmpeg::drain(av1.ff, frames);
                for (ffmpeg::Frame& f : frames) out.push_back(Picture{std::move(f.nv12), f.width, f.height, f.time, false});
            }
#if defined(__EMSCRIPTEN__)
            if (av1.dav1d) web_flush_decoder(av1.dav1d, out);
#endif
            out.emplace_back();
            out.back().eos = true;
        } else if (av1.dav1d || av1.ff) {
            const int64_t t0 = platform::now_ns();
            decode_packet(*d, av1, k, out);
            const uint64_t us = static_cast<uint64_t>((platform::now_ns() - t0) / 1000);
            s_dec_us += us;
            s_dec_n++;
            for (uint64_t m = s_dec_max_us.load(); us > m && !s_dec_max_us.compare_exchange_weak(m, us);) {}
        } else if (d->mime != kMimeAv1 && !d->warned_mime) {
            NXLOG_W(kTag, "video of MIME type %d is not decoded on the host (AV1 only): pictures left out", d->mime);
            d->warned_mime = true;
        }
        lk.lock();
        if (!d->failed && gen == d->generation) {
            for (Picture& p : out) {
                if (!p.eos) {
                    ++d->pictures;
                    s_pictures++;
                }
                d->decoded.push_back(std::move(p));
            }
#if defined(__EMSCRIPTEN__)
            // The WebCodecs fast path can take several finished pictures from the page slots at once (hardware decode is
            // asynchronous and batches outputs), so d->decoded may overshoot g_ahead by more than one. Trim the oldest excess
            // pictures: otherwise a release that delivers one picture leaves d->decoded.size() >= g_ahead, the worker stays
            // idle, the input queue stays full, and the guest feed thread blocked in DecodeAsync deadlocks the player.
            if (d->decoded.size() > g_ahead) {
                const size_t drop = d->decoded.size() - g_ahead;
                for (size_t i = 0; i < drop && d->decoded.size() > 1; ++i) {
                    d->decoded.pop_front();
                    s_skipped++;
                }
            }
#endif
            deliver(*d);
            s_queue_packets.store(d->queue.size());
            s_queue_bytes.store(d->queued_bytes);
            if (d->queue.empty()) d->in_ready.signal();
        }
    }
    if (av1.dav1d) dav1d_close(&av1.dav1d);
    if (av1.ff) ffmpeg::close(av1.ff);
    diag_unregister_thread();
}

// Attaches a host event to the guest's SystemEventType (managed handle, auto clear: each wait takes one signal), as vi's vsync event.
void attach_event(::Ctx* c, uint64_t guest_ev, services::ServiceEvent& host) {
    const uint32_t h = host.new_handle();
    if (!h) {
        NXLOG_E(kTag, "no handle for a decoder event");
        return;
    }
    const uint64_t r = gcall(c, fns().attach_event, guest_ev, h, 1, kAutoClear);
#if defined(__EMSCRIPTEN__)
    {
        static int cnt = 0;
        if (cnt < 4) {
            ++cnt;
            uint64_t ev[4] = {};
            nxrt::guest::read(guest_ev, ev, sizeof ev);
            NXLOG_I(kTag, "web attach_event(guest %llx, handle %u) -> %llu; SystemEventType=[%llx %llx %llx %llx]",
                    static_cast<unsigned long long>(guest_ev), h, static_cast<unsigned long long>(r),
                    static_cast<unsigned long long>(ev[0]), static_cast<unsigned long long>(ev[1]),
                    static_cast<unsigned long long>(ev[2]), static_cast<unsigned long long>(ev[3]));
        }
    }
#else
    (void)r;
#endif
}

#if defined(__EMSCRIPTEN__)
uint64_t web_in_ev(const Decoder& d) { return d.web_guest_ev + 0x000; }
uint64_t web_out_ev(const Decoder& d) { return d.web_guest_ev + 0x100; }
uint64_t web_fmt_ev(const Decoder& d) { return d.web_guest_ev + 0x200; }
uint64_t web_scratch(const Decoder& d) { return d.web_guest_ev + 0x300; }
#endif

int prop_int(::Ctx* c, Decoder& d, uint64_t prop, const char* name, int fallback) {
    if (!prop) return fallback;
#if defined(__EMSCRIPTEN__)
    const int32_t z = 0;
    web_guest_host_write(web_scratch(d), &z, 4);
    const uint64_t ok = gcall(c, fns().get_int32, prop, web_scratch(d), web_guest_cstr(name));
    int32_t val = 0;
    nxrt::guest::read(web_scratch(d), &val, 4);
    return (ok & 1) && val > 0 ? val : fallback;
#else
    d.scratch[0] = 0;
    const uint64_t ok = gcall(c, fns().get_int32, prop, reinterpret_cast<uint64_t>(&d.scratch[0]), reinterpret_cast<uint64_t>(name));
    return (ok & 1) && d.scratch[0] > 0 ? d.scratch[0] : fallback;
#endif
}

#if defined(__EMSCRIPTEN__)
uint64_t web_key(const char* s) {
    static std::mutex mu;
    static std::unordered_map<std::string, uint64_t> cache;
    std::lock_guard<std::mutex> lk(mu);
    auto it = cache.find(s);
    if (it != cache.end()) return it->second;
    const uint64_t a = web_guest_cstr(s);
    cache.emplace(s, a);
    return a;
}
#endif

// What the library's own decoder writes (subsdk2 +0x3400, the names checked in its strings), so the player sizes its frames: NV12.
void write_props(::Ctx* c, const Decoder& d, uint64_t prop) {
    if (!prop) return;
    const Fns& f = fns();
#if defined(__EMSCRIPTEN__)
    auto K = [](const char* s) { return web_key(s); };
#else
    auto K = [](const char* s) { return reinterpret_cast<uint64_t>(s); };
#endif
    gcall(c, f.set_int32, prop, K("width"), static_cast<uint64_t>(d.w));
    gcall(c, f.set_int32, prop, K("height"), static_cast<uint64_t>(d.h));
    gcall(c, f.set_size, prop, K("output-buf-size"), static_cast<uint64_t>(d.w) * d.h * 3 / 2);
    gcall(c, f.set_size, prop, K("input-buf-size"), 0x400000);
    gcall(c, f.set_int32, prop, K("color-standard"), static_cast<uint64_t>(d.color[0]));
    gcall(c, f.set_int32, prop, K("color-range"), static_cast<uint64_t>(d.color[1]));
    gcall(c, f.set_int32, prop, K("color-transfer"), static_cast<uint64_t>(d.color[2]));
}

}  // namespace

// ---- the frame handoff (movie_vdec_internal.h) -----------------------------------------------------------------------------------------

namespace vdec {

GpuFence g_gpu{nvn::be::gpu::last_serial, nvn::be::gpu::serial_done};

std::atomic<bool> g_teardown_test{false};   // tests that have no guest threads: pretend the handler is being joined

bool player_is_tearing_down() {
    if (g_teardown_test.load(std::memory_order_relaxed)) return true;
    const kernel::KThread* t = kernel::current_thread();
    return t && kernel::thread_being_joined(*t);
}

void start_worker(Decoder& d) { d.worker = std::thread(worker_main, &d); }

void stop_worker(Decoder& d) {
    {
        std::lock_guard<std::mutex> lk(d.mu);
        d.stop = true;
    }
    d.cv.notify_all();
    if (d.worker.joinable()) d.worker.join();
}

void register_frames(Decoder& d, const uint64_t* frames, size_t count) {
    std::lock_guard<std::mutex> lk(d.mu);
    d.frames.assign(frames, frames + count);
    d.free_.assign(d.frames.rbegin(), d.frames.rend());
    d.pending_free.clear();
    d.ready.clear();
    deliver(d);
    if (g_log) NXLOG_I(kTag, "VideoDecoder: %zu frames registered", count);
}

uint32_t decode_async(Decoder& d, const uint8_t* data, uint64_t size, int64_t time, bool eos) {
    FeedWait wait = FeedWait::Keep;
    {
        std::unique_lock<std::mutex> lk(d.mu);
        if (d.failed) wait = FeedWait::Stalled;
        else if (player_is_tearing_down()) {
            // The player is joining this handler: it will never take another picture, so do not queue this packet or wait for room.
            abort_stalled(d, std::chrono::steady_clock::duration::zero(), 0, true);
            wait = FeedWait::Stalled;
        } else if (size && data) {
            // Keep the packet: see the queue comment above. This is the guest's feed thread; the wait ends as the main thread gives frames
            // back. Normal room waits reset on every queue pop or delivered picture in wait_for_room().
            //
            // The end-of-stream packet is the one exception: it is a few bytes and the player waits for it before it lets go of the movie, so
            // making it queue behind a full queue deadlocks both (the player holds every frame, so no pop can ever make room). It is queued
            // whatever the room, as the queue comment promises.
            const uint64_t generation = d.generation;
            wait = eos ? FeedWait::Keep : wait_for_room(d, lk, size, generation);
            if (wait == FeedWait::Flushed && g_log)
                NXLOG_I(kTag, "DecodeAsync: stream flush invalidated the held packet at %lld", static_cast<long long>(time));
            if (wait == FeedWait::Keep) {
                Packet k;
                k.data.assign(data, data + size);
                k.time = time;
                d.queued_bytes += k.data.size();
                d.queue.push_back(std::move(k));
                ++d.packets;
                ++s_packets;
            }
        }
        if (wait == FeedWait::Keep && !d.stop && eos) {
            Packet k;
            k.eos = true;
            d.queue.push_back(std::move(k));
        }
        uint64_t maxq = s_max_queue_packets.load();
        if (d.queue.size() > maxq && !s_max_queue_packets.compare_exchange_weak(maxq, d.queue.size())) {}
        s_queue_packets.store(d.queue.size());
        s_queue_bytes.store(d.queued_bytes);
        if (g_log && wait == FeedWait::Keep)
            NXLOG_I(kTag, "DecodeAsync: %llu bytes at %lld%s; queued %zu, decoded %zu, ready %zu, free %zu", static_cast<unsigned long long>(size),
                    static_cast<long long>(time), eos ? " (end of stream)" : "", d.queue.size(), d.decoded.size(), d.ready.size(),
                    d.free_.size());
    }
    d.cv.notify_all();
    return wait == FeedWait::Stalled ? kResultDecoderStalled : 0;
}

uint32_t acquire(Decoder& d, uint64_t* frame, int* index) {
    std::lock_guard<std::mutex> lk(d.mu);
    const auto now = std::chrono::steady_clock::now();
    d.last_ask = now;
    if (d.ready.empty()) {
        *frame = 0;
        return kResultNoFrame;
    }
    if (d.last_acquire != std::chrono::steady_clock::time_point{}) {
        const double ms = std::chrono::duration<double, std::milli>(now - d.last_acquire).count();
        s_gap_n.fetch_add(1, std::memory_order_relaxed);
        s_gap_us.fetch_add(static_cast<uint64_t>(ms * 1000.0), std::memory_order_relaxed);
        const uint64_t us = static_cast<uint64_t>(ms * 1000.0);
        uint64_t old = s_gap_max_us.load(std::memory_order_relaxed);
        while (us > old && !s_gap_max_us.compare_exchange_weak(old, us, std::memory_order_relaxed)) {}
        int b = 0;
        while (b < kGapBuckets - 1 && ms >= kGapEdgesMs[b]) ++b;
        s_gap_hist[b].fetch_add(1, std::memory_order_relaxed);
    }
    d.last_acquire = now;
    *frame = d.ready.front();
    d.ready.pop_front();
    if (!d.ready.empty()) d.out_ready.signal();   // one signal per wait: the next ready frame needs its own
    if (index) {
        *index = -1;
        for (size_t i = 0; i < d.frames.size(); ++i)
            if (d.frames[i] == *frame) *index = static_cast<int>(i);
    }
    return 0;
}

void release(Decoder& d, uint64_t frame) {
    std::lock_guard<std::mutex> lk(d.mu);
    const bool known = std::find(d.frames.begin(), d.frames.end(), frame) != d.frames.end();
    const bool already = std::find(d.free_.begin(), d.free_.end(), frame) != d.free_.end();
    const bool pending = std::any_of(d.pending_free.begin(), d.pending_free.end(), [frame](const auto& p) { return p.first == frame; });
    if (frame && known && !already && !pending && d.free_.size() + d.pending_free.size() < kMaxFrames)
        d.pending_free.emplace_back(frame, g_gpu.last_serial());
    s_released++;
    d.last_release = std::chrono::steady_clock::now();
    if (g_log) NXLOG_I(kTag, "ReleaseVideoFrame: %llx%s; queued %zu, decoded %zu, ready %zu, free %zu", static_cast<unsigned long long>(frame),
                       known ? (already ? " (already free)" : "") : " (not registered)", d.queue.size(), d.decoded.size(), d.ready.size(),
                       d.free_.size());
    deliver(d);
    // The frame waits for its GPU serial, and only the worker polls that; a worker that went to sleep with no frame pending sleeps without a
    // timeout. So wake it while pictures wait for a frame: otherwise, once the main thread had given back its last frame and the handler sat
    // in DecodeAsync waiting for room, nothing called in again, and the stall guard stopped the movie after 5 s.
    if (!d.pending_free.empty() && !d.decoded.empty()) d.cv.notify_all();
    // A frame still waiting for the GPU: the worker polls pending frames, so the owed EOS follows once the GPU passed it.
    if (d.eos_owed) d.cv.notify_all();
}

void flush(Decoder& d) {
    {
        std::lock_guard<std::mutex> lk(d.mu);
        ++d.generation;
        d.failed = false;   // a flush starts a new stream; the worker was left alive by abort_stalled()
        d.eos_owed = false;
        ++d.progress;
        d.clk_on = false;
        d.last_time = 0;
        d.queue.clear();
        d.queued_bytes = 0;
        s_queue_packets.store(0);
        s_queue_bytes.store(0);
        d.decoded.clear();
        d.ready.clear();
        d.pending_free.clear();
        d.free_.assign(d.frames.rbegin(), d.frames.rend());
    }
    d.cv.notify_all();
    if (g_log) NXLOG_I(kTag, "VideoDecoder flushed");
    d.in_ready.signal();
}

}  // namespace vdec

namespace {

// ---- movie::VideoDecoder ---------------------------------------------------------------------------------------------------------------

void vd_ctor(::Ctx* c) {   // (self)
    if (A(0)) { wr64(A(0), 0); wr64(A(0) + 8, 0); }
}

// Finalize and the destructor stop the worker but leave the Decoder (and the guest events in it) allocated: the player may still hold the
// events, and a game makes few decoders.
void retire(uint64_t self, Decoder* d) {
    if (d) {
        stop_worker(*d);
        std::lock_guard<std::mutex> lk(d->mu);
        d->queue.clear();
        d->decoded.clear();
        d->ready.clear();
        d->pending_free.clear();
        d->free_.clear();
        d->frames.clear();
    }
    if (self) { wr64(self, 0); wr64(self + 8, 0); }
}

void vd_dtor(::Ctx* c) {   // (self)
    retire(A(0), dec_of(A(0)));
}

void vd_initialize(::Ctx* c) {   // (self, void* mem, size_t size, MediaMimeType, VideoDecoderOutputFormat, VideoCodecMode)
    const uint64_t self = A(0);
    const int mime = static_cast<int>(A(3)), fmt = static_cast<int>(A(4)), mode = static_cast<int>(A(5));
    if (!self) { RET(0); return; }
    auto* d = new Decoder();
    d->mime = mime;
#if defined(__EMSCRIPTEN__)
    d->web_guest_ev = web_guest_alloc(0x400);
    if (!d->web_guest_ev) NXLOG_E(kTag, "VideoDecoder: no guest event block");
#endif
    wr64(self, reinterpret_cast<uint64_t>(d));
    wr64(self + 8, kMarker);
#if defined(__EMSCRIPTEN__)
    attach_event(c, web_in_ev(*d), d->in_ready);
    attach_event(c, web_out_ev(*d), d->out_ready);
    gcall(c, fns().create_event, web_fmt_ev(*d), kAutoClear, 0);   // the format never changes
#else
    attach_event(c, reinterpret_cast<uint64_t>(d->in_ev), d->in_ready);
    attach_event(c, reinterpret_cast<uint64_t>(d->out_ev), d->out_ready);
    gcall(c, fns().create_event, reinterpret_cast<uint64_t>(d->fmt_ev), kAutoClear, 0);   // the format never changes
#endif
    start_worker(*d);
    NXLOG_I(kTag, "VideoDecoder: MIME type %d%s, output format %d, mode %d", mime, mime == kMimeAv1 ? " (AV1)" : "", fmt, mode);
    RET(0);
}

void vd_finalize(::Ctx* c) {   // (self)
    retire(A(0), dec_of(A(0)));
    RET(0);
}

void vd_configure(::Ctx* c) {   // (self, const MediaProperty*, const void* config, size_t)
    Decoder* d = dec_of(A(0));
    if (!d) { RET(0); return; }
    const uint64_t cfg_addr = A(2);
    const size_t n = A(3);
    const int w = prop_int(c, *d, A(1), "width", 1920), h = prop_int(c, *d, A(1), "height", 1080);
    const int cs = prop_int(c, *d, A(1), "color-standard", 0), cr = prop_int(c, *d, A(1), "color-range", 0), ct = prop_int(c, *d, A(1), "color-transfer", 0);
    std::vector<uint8_t> cfg;
    if (cfg_addr && n) {
        cfg.resize(n);
        nxrt::guest::read(cfg_addr, cfg.data(), n);
    }
    {
        std::lock_guard<std::mutex> lk(d->mu);
        d->config = std::move(cfg);
        d->w = w;
        d->h = h;
        d->color[0] = cs;
        d->color[1] = cr;
        d->color[2] = ct;
    }
    NXLOG_I(kTag, "VideoDecoder: %dx%d, colour standard %d range %d transfer %d, %zu bytes of codec configuration", w, h, cs, cr, ct, n);
    RET(0);
}

void vd_frame_requirements(::Ctx* c) {   // (self, MediaProperty*): also GetOutputFrameProperties
    if (Decoder* d = dec_of(A(0))) write_props(c, *d, A(1));
    RET(0);
}

void vd_register_frames(::Ctx* c) {   // (self, VideoFrame** frames, int n)
    Decoder* d = dec_of(A(0));
    const uint64_t list = A(1);
    int n = static_cast<int>(A(2));
    if (!d || !list || n <= 0) { RET(0); return; }
    if (static_cast<size_t>(n) > kMaxFrames) {
        NXLOG_W(kTag, "%d frames registered, %zu used", n, kMaxFrames);
        n = static_cast<int>(kMaxFrames);
    }
    uint64_t frames[kMaxFrames];
    for (int i = 0; i < n; ++i) frames[i] = rd64(list + 8ull * i);
#if defined(__EMSCRIPTEN__)
    if (g_log) {
        for (int i = 0; i < n && i < 6; ++i) {
            const uint64_t f = frames[i];
            std::string dump = "web VideoFrame[" + std::to_string(i) + "] @" + std::to_string(f) + ":";
            for (uint64_t off = 0; f && off < 0x90; off += 8) {
                char b[40]; std::snprintf(b, sizeof b, " +%02llx=%llx", static_cast<unsigned long long>(off), static_cast<unsigned long long>(rd64(f + off)));
                dump += b;
            }
            NXLOG_I(kTag, "%s", dump.c_str());
        }
    }
#endif
    register_frames(*d, frames, static_cast<size_t>(n));
    RET(0);
}

void vd_input_event(::Ctx* c) {   // (self, SystemEventType** out)
    Decoder* d = dec_of(A(0));
#if defined(__EMSCRIPTEN__)
    if (A(1)) wr64(A(1), d ? web_in_ev(*d) : 0);
#else
    if (A(1)) wr64(A(1), d ? reinterpret_cast<uint64_t>(d->in_ev) : 0);
#endif
    RET(0);
}
void vd_output_event(::Ctx* c) {
    Decoder* d = dec_of(A(0));
#if defined(__EMSCRIPTEN__)
    if (A(1)) wr64(A(1), d ? web_out_ev(*d) : 0);
#else
    if (A(1)) wr64(A(1), d ? reinterpret_cast<uint64_t>(d->out_ev) : 0);
#endif
    RET(0);
}
void vd_format_event(::Ctx* c) {   // the format never changes
    Decoder* d = dec_of(A(0));
#if defined(__EMSCRIPTEN__)
    if (A(1)) wr64(A(1), d ? web_fmt_ev(*d) : 0);
#else
    if (A(1)) wr64(A(1), d ? reinterpret_cast<uint64_t>(d->fmt_ev) : 0);
#endif
    RET(0);
}

void vd_start(::Ctx* c) {   // (self)
    if (Decoder* d = dec_of(A(0))) d->in_ready.signal();
    RET(0);
}

void vd_stop(::Ctx* c) {
    // The library's Stop: logged because a call here would be an explicit teardown the decoder could honour (it is a no-op for now; the
    // teardown this title performs is the join on the handler, which the decoder sees through the kernel's wait graph).
    if (Decoder* d = dec_of(A(0)); d && g_log) NXLOG_I(kTag, "VideoDecoder::Stop");
    RET(0);
}

void vd_decode_async(::Ctx* c) {   // (self, const nn::movie::Buffer*)
    Decoder* d = dec_of(A(0));
    const uint64_t buf = A(1);
    if (!d || !buf) { RET(0); return; }
    const uint64_t data_addr = rd64(buf + kBufData), data_size = rd64(buf + kBufFilled);
    const bool eos = (rd32(buf + kBufFlags) & kBufFlagEos) != 0;
    std::vector<uint8_t> data;
    if (data_addr && data_size) {
        data.resize(static_cast<size_t>(data_size));
        nxrt::guest::read(data_addr, data.data(), data.size());
    }
    RET(decode_async(*d, data.empty() ? nullptr : data.data(), data_size, static_cast<int64_t>(rd64(buf + kBufTime)), eos));
}

void vd_acquire(::Ctx* c) {   // (self, VideoFrame** out)
    Decoder* d = dec_of(A(0));
    uint64_t f = 0;
    const uint32_t r = d ? acquire(*d, &f, nullptr) : kResultNoFrame;
    if (!f) s_acquire_nf.fetch_add(1, std::memory_order_relaxed);
    if (A(1)) wr64(A(1), f);
    if (f) {
        s_acquired++;
        if (g_log) NXLOG_I(kTag, "AcquireVideoFrame: %llx at %lld (luma %llu, chroma %llu bytes%s)", static_cast<unsigned long long>(f),
                           static_cast<long long>(rd64(f + kVfTime)), static_cast<unsigned long long>(rd64(f + kVfFilled)),
                           static_cast<unsigned long long>(rd64(f + kVfFilled + 8)), (rd32(f + kVfEos) & 0xff) ? ", end of stream" : "");
    }
    stats_tick();
    RET(r);
}

void vd_acquire_index(::Ctx* c) {   // (self, VideoFrame** out, int* index)
    Decoder* d = dec_of(A(0));
    uint64_t f = 0;
    int idx = -1;
    const uint32_t r = d ? acquire(*d, &f, &idx) : kResultNoFrame;
    if (A(1)) wr64(A(1), f);
    if (A(2)) nxrt::guest::store<int32_t>(A(2), idx);
    if (f) s_acquired++;
    RET(r);
}

void vd_release(::Ctx* c) {   // (self, VideoFrame*)
    if (Decoder* d = dec_of(A(0))) release(*d, A(1));
    RET(0);
}

void vd_flush(::Ctx* c) {   // (self)
    if (Decoder* d = dec_of(A(0))) flush(*d);
    RET(0);
}

void vd_set_core_mask(::Ctx* c) { (void)c; }
void vd_get_core_mask(::Ctx* c) { RET(1); }
void vd_set_priority(::Ctx* c) { (void)c; }
void vd_get_priority(::Ctx* c) { RET(16); }

struct Import {
    const char* name;
    HleFn fn;
};
const Import kImports[] = {
    {"_ZN5movie12VideoDecoderC1Ev", vd_ctor},
    {"_ZN5movie12VideoDecoderC2Ev", vd_ctor},
    {"_ZN5movie12VideoDecoderD1Ev", vd_dtor},
    {"_ZN5movie12VideoDecoderD2Ev", vd_dtor},
    {"_ZN5movie12VideoDecoder10InitializeEPvmN2nn5movie13MediaMimeTypeENS_24VideoDecoderOutputFormatENS_14VideoCodecModeE", vd_initialize},
    {"_ZN5movie12VideoDecoder8FinalizeEv", vd_finalize},
    {"_ZN5movie12VideoDecoder9ConfigureEPKN2nn5movie13MediaPropertyEPKvm", vd_configure},
    {"_ZN5movie12VideoDecoder25GetVideoFrameRequirementsEPN2nn5movie13MediaPropertyE", vd_frame_requirements},
    {"_ZN5movie12VideoDecoder24GetOutputFramePropertiesEPN2nn5movie13MediaPropertyE", vd_frame_requirements},
    {"_ZN5movie12VideoDecoder18RegisterVideoFrameEPPNS_10VideoFrameEi", vd_register_frames},
    {"_ZN5movie12VideoDecoder18GetInputReadyEventEPPN2nn2os15SystemEventTypeE", vd_input_event},
    {"_ZN5movie12VideoDecoder19GetOutputReadyEventEPPN2nn2os15SystemEventTypeE", vd_output_event},
    {"_ZN5movie12VideoDecoder21GetFormatChangedEventEPPN2nn2os15SystemEventTypeE", vd_format_event},
    {"_ZN5movie12VideoDecoder5StartEv", vd_start},
    {"_ZN5movie12VideoDecoder4StopEv", vd_stop},
    {"_ZN5movie12VideoDecoder11DecodeAsyncEPKN2nn5movie6BufferE", vd_decode_async},
    {"_ZN5movie12VideoDecoder17AcquireVideoFrameEPPNS_10VideoFrameE", vd_acquire},
    {"_ZN5movie12VideoDecoder17AcquireVideoFrameEPPNS_10VideoFrameEPi", vd_acquire_index},
    {"_ZN5movie12VideoDecoder17ReleaseVideoFrameEPNS_10VideoFrameE", vd_release},
    {"_ZN5movie12VideoDecoder5FlushEv", vd_flush},
    {"_ZN5movie12VideoDecoder17SetThreadCoreMaskEm", vd_set_core_mask},
    {"_ZN5movie12VideoDecoder17GetThreadCoreMaskEv", vd_get_core_mask},
    {"_ZN5movie12VideoDecoder17SetThreadPriorityEi", vd_set_priority},
    {"_ZN5movie12VideoDecoder17GetThreadPriorityEv", vd_get_priority},
};

}  // namespace

bool install_movie_decoder_hle() {
    static std::once_flag once;
    std::call_once(once, [] {
        const game::Info& gi = game::info();
        if (gi.platform != game::Platform::Switch2 || !gi.movie_video_decoder) return;
        if (config_get_str("media", "movies", "host") == "skip") {
            NXLOG_W(kTag, "[media] movies = skip: every movie fails to open; Fortune's Weave crashes in the Obelisk Chamber when its movie cannot open");
            return;
        }
        std::string decoder = config_get_str("media", "movie_decoder", "dav1d");
        for (char& ch : decoder) ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
        if (decoder == "ffmpeg") {
            g_hwaccel = config_get_bool("media", "movie_hwaccel", true);
            if (ffmpeg::available()) g_backend = Av1Backend::Ffmpeg;
            else             NXLOG_W(kTag, "[media] movie_decoder = ffmpeg, but the FFmpeg DLLs are missing or the wrong version: using dav1d (avcodec-62.dll, avutil-60.dll and swresample-6.dll in upscalers\\ffmpeg)");
        } else if (decoder != "dav1d" && decoder != "cpu") {
            NXLOG_W(kTag, "[media] movie_decoder = %s is not dav1d or ffmpeg: using dav1d", decoder.c_str());
        }
        g_log = config_get_bool("media", "video_decoder_log", false);
        const int64_t auto_threads = std::clamp<int64_t>(static_cast<int64_t>(std::thread::hardware_concurrency()) / 2, 4, 8);
        const int64_t threads = config_get_int("media", "video_decoder_threads", 0);
        g_threads = static_cast<int>(threads <= 0 ? auto_threads : std::clamp<int64_t>(threads, 1, 16));
        g_ahead = static_cast<size_t>(std::clamp<int64_t>(config_get_int("media", "video_decode_ahead", 30), 4, 120));
        {
            std::string p = config_get_str("media", "video_decoder_priority", "above");
            for (char& ch : p) ch = static_cast<char>(std::tolower(static_cast<unsigned char>(ch)));
            if (p == "normal") g_priority = platform::ThreadPriority::Normal;
            else if (p == "highest") g_priority = platform::ThreadPriority::Highest;
            else {
                if (p != "above" && p != "above_normal") NXLOG_W(kTag, "[media] video_decoder_priority = %s is not above, highest or normal: above", p.c_str());
                g_priority = platform::ThreadPriority::AboveNormal;
            }
        }
#if NXRT_HAVE_DAV1D
        dav1d_nxrt_thread_hook = dav1d_thread_hook;   // called by the vendored Windows dav1d; system libdav1d on POSIX ignores it
#endif
        for (const Import& im : kImports) {
            hle_register(im.name, im.fn);
            module_override_symbol(im.name);
        }
        g_enabled = true;
        const char* prio_name = g_priority == platform::ThreadPriority::Normal    ? "normal"
                                : g_priority == platform::ThreadPriority::Highest ? "highest"
                                                                                  : "above normal";
#ifdef _WIN32
        const std::string thread_note = std::to_string(g_threads) + " threads at " + prio_name + " priority";
#else
        // POSIX links the distribution's dav1d, which does not call dav1d_nxrt_thread_hook: only the decode worker asks the
        // platform for the requested nice value, on a best-effort basis, and the task threads stay at the default priority.
        const std::string thread_note = std::to_string(g_threads) + " threads; decode worker requests " + prio_name +
                                        " priority (best effort), system dav1d task threads keep their default priority";
#endif
        if (g_backend == Av1Backend::Ffmpeg) {
            NXLOG_I(kTag, "movie::VideoDecoder on the host: AV1 through FFmpeg %s (%s, %s, %zu pictures ahead), %zu imports routed",
                    ffmpeg::version(), g_hwaccel ? "D3D11VA requested" : "software", thread_note.c_str(), g_ahead,
                    sizeof kImports / sizeof kImports[0]);
        } else {
#if defined(__EMSCRIPTEN__)
            NXLOG_I(kTag, "movie::VideoDecoder on the host: AV1 through WebCodecs (Chrome VideoDecoder, %s, %zu pictures ahead), %zu imports routed",
                    thread_note.c_str(), g_ahead, sizeof kImports / sizeof kImports[0]);
#elif defined(NXRT_DAV1D_SYSTEM)
            NXLOG_I(kTag, "movie::VideoDecoder on the host: AV1 through dav1d %s (system library, %s, %zu pictures ahead), %zu imports routed",
                    dav1d_version(), thread_note.c_str(), g_ahead, sizeof kImports / sizeof kImports[0]);
#elif NXRT_DAV1D_ASM
            NXLOG_I(kTag, "movie::VideoDecoder on the host: AV1 through dav1d %s with x86-64 assembly (%s, %zu pictures ahead), %zu imports routed",
                    dav1d_version(), thread_note.c_str(), g_ahead, sizeof kImports / sizeof kImports[0]);
#else
            // A runtime built without NASM: 1440p pictures take 30-50 ms instead of 10-15, so the movies play below 30 fps (choppy cutscenes).
            NXLOG_W(kTag, "movie::VideoDecoder on the host: AV1 through dav1d %s, C only: built without NASM, movies decode several times slower "
                    "and may play below their frame rate (%s, %zu pictures ahead), %zu imports routed", dav1d_version(), thread_note.c_str(), g_ahead, sizeof kImports / sizeof kImports[0]);
#endif
        }
    });
    return g_enabled;
}

uint64_t movie_frames_acquired() { return s_acquired.load(std::memory_order_relaxed); }

#else   // built without dav1d

bool install_movie_decoder_hle() {
    static bool logged = false;
    if (!logged && game::info().movie_video_decoder) {
        logged = true;
        NXLOG_W("movie", "built without dav1d (NXRT_HAVE_DAV1D): AV1 movies cannot open; Fortune's Weave's Obelisk Chamber crashes without movie playback");
    }
    return false;
}

uint64_t movie_frames_acquired() { return 0; }

#endif

bool movie_decoder_enabled() { return g_enabled; }

}  // namespace nxrt::media
