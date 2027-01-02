// SPDX-License-Identifier: GPL-3.0-or-later
// Web (Emscripten) stand-in for the small dav1d API surface movie_vdec.cpp uses: packets are handed to a page-side WebCodecs
// AV1 VideoDecoder through shared wasm memory (see the control/slot layout below), and decoded I420 pictures come back through
// fixed slot buffers. Only the fields movie_vdec.cpp reads or writes are present.
#pragma once

#include <cstddef>
#include <cstdint>

// Shared-memory layout between the wasm movie decoder worker and the page (web/c2/presenter.js).
// Control words (uint32_t, volatile):
//   [0] cmdSeq              incremented by C++ for every command (open/packet/flush/close)
//   [1] cmdAck              page stores the processed cmdSeq here and wakes futex on [1]
//   [2] cmdType             1=open/configure, 2=packet, 3=flush, 4=close
//   [3] cmdId               decoder id
//   [4] cmdSize             config bytes (open) or packet bytes (packet)
//   [5] cmdTimeLo           packet timestamp low 32 bits
//   [6] cmdTimeHi           packet timestamp high 32 bits
//   [7] flushDoneSeq        page stores the flush cmdSeq once VideoDecoder.flush() resolves
//   [8] frameNotify         incremented by the page (and notified) whenever a slot becomes ready or flush completes
//   [9] pageFrames          frames copied so far (diagnostics)
//  [10] pageErrors          decode/config errors (diagnostics)
//  [11] pageConfigured      last decoder id configured
// Slot i (6 slots, 8 words each, starting at word 64): state(0 free,1 copying,2 ready), w, h, timeLo, timeHi, decId, frameSeq, flags
// Data areas: config[4096], packet[4 MiB], slots[6][6 MiB].
namespace nxrt::media::webmovie {
constexpr uint32_t kSlotWords = 8;
constexpr uint32_t kSlots = 6;
// Control words [0..63] followed by the slot metadata words [64..111] (slot i starts at word 64 + 8*i): one array so the
// C++ accesses are in bounds and the slots cannot overlap the neighbouring config/packet buffers.
constexpr uint32_t kCtrlWords = 64 + kSlots * kSlotWords;
constexpr uint32_t kCfgMax = 4096;
constexpr uint32_t kPktMax = 4u << 20;
constexpr uint32_t kSlotStride = 6u << 20;   // covers 2560x1440 I420 (5,529,600 bytes) with room for odd sizes
constexpr uint32_t kWordCmdSeq = 0, kWordCmdAck = 1, kWordCmdType = 2, kWordCmdId = 3, kWordCmdSize = 4;
constexpr uint32_t kWordTimeLo = 5, kWordTimeHi = 6, kWordFlushDone = 7, kWordFrameNotify = 8;
constexpr uint32_t kWordPageFrames = 9, kWordPageErrors = 10, kWordPageConfigured = 11;
constexpr uint32_t kSlotBaseWord = 64;
constexpr uint32_t kCmdOpen = 1, kCmdPacket = 2, kCmdFlush = 3, kCmdClose = 4;
}  // namespace nxrt::media::webmovie

struct Dav1dContext;
struct Dav1dSettings {
    int n_threads;
    int max_frame_delay;
};
struct Dav1dData {
    uint8_t* data;
    size_t sz;
    struct { int64_t timestamp; } m;
};
struct Dav1dPicture {
    struct {
        int w, h;
        int bpc;
        int layout;
    } p;
    struct { int64_t timestamp; } m;
    void* data[3];
    ptrdiff_t stride[2];
    void* alloc;
};
#define DAV1D_PIXEL_LAYOUT_I420 1
#define DAV1D_ERR(x) (-(x))

extern "C" {
void dav1d_default_settings(Dav1dSettings* s);
int dav1d_open(Dav1dContext** out, const Dav1dSettings* s);
int dav1d_send_data(Dav1dContext* c, Dav1dData* in);
int dav1d_get_picture(Dav1dContext* c, Dav1dPicture* out);
void dav1d_data_unref(Dav1dData* in);
uint8_t* dav1d_data_create(Dav1dData* in, size_t sz);
void dav1d_picture_unref(Dav1dPicture* p);
int dav1d_close(Dav1dContext** c);
}
