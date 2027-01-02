// SPDX-License-Identifier: GPL-3.0-or-later
// C2 WebGPU back end of the NVN boundary for the paged wasm64 runtime.
//
// The game's wasm runs in a pthread worker whose synchronous main() never returns to the JS event loop, so
// this back end records and resolves NVN work into a compact stream (JSON metadata + one binary blob) posted
// over BroadcastChannel to web/c2/presenter.js, which owns the WebGPU device and the visible canvas.
// Every texture upload / draw / clear / copy is executed there in order; `present` blits a display texture.
#include <array>
#include <set>
#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <memory>
#include <mutex>
#include <shared_mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include <emscripten.h>
#include <emscripten/heap.h>
#include <webgpu/webgpu.h>
#if defined(__wasm_simd128__)
#include <wasm_simd128.h>
#endif

#include "api_dlss.h"
#include "nxrt/config.h"
#include "nxrt/guest_memory.h"
#include "nxrt/log.h"
#include "nvn_cmd.h"
#include "nvn_core.h"
#include "nvn_decoded.h"
#include "nvn_format.h"
#include "nvn_gpu.h"
#include "nvn_shaders.h"
#include "nvn_texdata.h"

#ifndef NX_WEB_PROF
#define NX_WEB_PROF 0   // 1: per-draw replay stage timers (compile_nvn_web.py --prof)
#endif

namespace nxrt::nvn::abi { extern thread_local double t_thunk_ms; extern thread_local unsigned long long t_thunk_calls; }

namespace nxrt::nvn::be::gpu { void note_remote_texture_destroyed(uint32_t id); }
namespace nxrt::nvn::be {
struct TexGpu {
    WGPUTexture tex = nullptr;
};
Texture::~Texture() {
    lifetime_texture_freed(this);
    if (id) gpu::note_remote_texture_destroyed(id);
    if (gpu) gpu::destroy_texture_gpu(gpu);
    gpu = nullptr;
}
MemoryPool::~MemoryPool() {
    lifetime_pool_freed(this);
    if (gpu) gpu::destroy_pool_gpu(gpu);
    gpu = nullptr;
}
}  // namespace nxrt::nvn::be

namespace nxrt::nvn::be::gpu {
namespace {

constexpr const char* kTag = "nvn.webgpu";

// Flow control between the wasm game worker and the page presenter.  BroadcastChannel copies every batch into the
// renderer's queue; without a limit a slow presenter lets movie frames and scene-loading uploads pile up to gigabytes.
// The presenter stores the highest fully processed batch sequence into g_batch_ack_word (shared wasm memory).
// 3 ring slots x (36 MiB blob + 4 MiB JSON text) = 120 MiB shared staging (8 MiB more than the previous 4 x 28 MiB).
// The 36 MiB slots and 28 MiB split threshold keep the densest 3D frames (~23 MiB of commands + vertex data) in one
// batch instead of splitting at 16 MiB, while still leaving 8 MiB of headroom before a new record is appended.
constexpr size_t kBatchRingSlots = 3;
constexpr size_t kBatchRingSlotCap = 36ull << 20;
constexpr size_t kBatchTextCap = 4ull << 20;             // JSON text bytes staged after each slot's blob area
constexpr size_t kBatchRingSlotStride = kBatchRingSlotCap + kBatchTextCap;
constexpr size_t kBatchFlushBytes = 28ull << 20;
constexpr size_t kBatchFlushJson = 2ull << 20;
alignas(64) uint32_t g_batch_ack_word = 0;
// Wait for the presenter to ack a batch: the page stores the ack word and calls Atomics.notify on it, so a wasm
// atomic wait wakes immediately instead of a 200 us nanosleep poll (which overshoots by up to ~1 ms under load).
inline void wait_batch_ack_slice() {
#if defined(__EMSCRIPTEN__)
    const uint32_t seen = __atomic_load_n(&g_batch_ack_word, __ATOMIC_ACQUIRE);
    __builtin_wasm_memory_atomic_wait32(reinterpret_cast<int32_t*>(&g_batch_ack_word), static_cast<int32_t>(seen), 1000000LL);
#else
    std::this_thread::sleep_for(std::chrono::microseconds(200));
#endif
}
uint32_t g_batch_post_seq = 0, g_batch_ack_seen = 0;
uint64_t g_batch_out_bytes = 0, g_batch_pending_bytes[256] = {};
constexpr uint32_t kMaxInflightBatches = 3;
constexpr uint64_t kMaxInflightBytes = 128ull << 20;
uint8_t* g_batch_ring_base = nullptr;

// Small persistent storage buffers (compute-written, e.g. the auto-exposure histogram) live in page-side GPU buffers.
// To stay coherent with the guest's memory (the game zeroes/reuses those NVN buffers on the CPU), the page writes small
// readbacks of GPU-written buffers back into guest memory through this ring; the C++ side notices later CPU writes by
// comparing guest bytes against the last synced snapshot.
constexpr int kGpuSyncSlots = 32;
constexpr uint32_t kGpuSyncMax = 1024;
struct GpuSyncRecord {
    volatile uint32_t seq;
    volatile uint32_t addrLo;
    volatile uint32_t addrHi;
    volatile uint32_t size;
    uint8_t data[kGpuSyncMax];
};
struct GpuSyncBlock {
    volatile uint32_t written;      // highest record sequence published (page writes with Atomics.store)
    uint32_t pad[3];
    GpuSyncRecord rec[kGpuSyncSlots];
};
static GpuSyncBlock g_gpu_sync = {};

EM_JS(void, nx_wgpu_post_batch, (const char* js, int js_len, const void* text_ptr, const void* bin_ptr, int bin_len,
                                 uint32_t seq, const void* ack_ptr, int in_ring), {
    try {
        if (typeof BroadcastChannel === 'undefined') return;
        if (!self.__nxNvnBc) self.__nxNvnBc = new BroadcastChannel('nxrt-nvn-webgpu');
        const base = Number(bin_ptr), textAt = text_ptr ? Number(text_ptr) : 0;
        const inRing = !!in_ring && bin_len > 0;
        let payload = null;
        if (!inRing && bin_len > 0) payload = HEAPU8.slice(base, base + bin_len).buffer;
        let text = null;
        if (!textAt) {
            // Fallback when the JSON did not fit the ring text area: decode with the browser's native decoder
            // (UTF8ToString walks byte-by-byte). TextDecoder rejects views over shared memory, so stage the bytes in a
            // reusable non-shared scratch buffer first.
            if (!self.__nxTd) { try { self.__nxTd = new TextDecoder('utf-8'); } catch (e) { self.__nxTd = null; } }
            if (self.__nxTd) {
                const n = js_len >>> 0, from = Number(js);
                if (!self.__nxTdb || self.__nxTdb.length < n) self.__nxTdb = new Uint8Array(n < 65536 ? 65536 : n);
                self.__nxTdb.set(HEAPU8.subarray(from, from + n), 0);
                text = self.__nxTd.decode(self.__nxTdb.subarray(0, n));
            } else {
                text = UTF8ToString(Number(js), js_len);
            }
        }
        // With ring staging the message stays tiny: both the JSON text and the blob live in shared wasm memory until the
        // page copies/decodes them (TextDecoder on the page needs a non-shared copy anyway) and acks the batch.
        const msg = { type: 'batch', text: text, textOff: textAt, textLen: textAt ? (js_len >>> 0) : 0,
                      bin: inRing ? null : payload, binOff: inRing ? base : 0, binLen: inRing ? bin_len : 0,
                      seq: seq >>> 0, ackAddr: Number(ack_ptr) };
        if (payload) self.__nxNvnBc.postMessage(msg, [payload]);
        else self.__nxNvnBc.postMessage(msg);
    } catch (e) {
        console.error('nx_wgpu_post_batch failed: ' + (e && e.stack || e));
    }
});

#if defined(__EMSCRIPTEN__)
extern "C" size_t nx_guest_chunk_bytes();
extern "C" volatile uint32_t g_web_input_state[16];
extern "C" volatile uint32_t g_web_movie_ctrl[];
extern "C" uint8_t g_web_movie_cfg[];
extern "C" uint8_t g_web_movie_pkt[];
extern "C" uint8_t g_web_movie_slots[][6u << 20];
#endif
EM_JS(void, nx_wgpu_post_present, (int id, int w, int h, int cx, int cy, int cw, int ch, const void* input_addr,
                                  const void* movie_ctrl, const void* movie_cfg, const void* movie_pkt, const void* movie_slots,
                                  const void* sync_block), {
    try {
        if (typeof BroadcastChannel === 'undefined') return;
        if (!self.__nxNvnBc) self.__nxNvnBc = new BroadcastChannel('nxrt-nvn-webgpu');
        // The page holds the shared WebAssembly.Memory object; publishing the input state address lets it write state via Atomics.
        self.__nxNvnBc.postMessage({ type: 'present', id: id, w: w, h: h, cx: cx, cy: cy, cw: cw, ch: ch,
            inputAddr: Number(input_addr), movieCtrl: Number(movie_ctrl), movieCfg: Number(movie_cfg),
            moviePkt: Number(movie_pkt), movieSlots: Number(movie_slots), syncAddr: Number(sync_block) });
    } catch (e) {
        console.error('nx_wgpu_post_present failed: ' + (e && e));
    }
});

// ---- small JSON + blob batch writer ---------------------------------------------------------------------------
void json_escape(std::string& out, const std::string& s) {
    out += '"';
    size_t run = 0;
    for (size_t i = 0; i < s.size(); ++i) {
        const unsigned char c = static_cast<unsigned char>(s[i]);
        if (c >= 0x20 && c != '"' && c != '\\') continue;
        if (i > run) out.append(s.data() + run, i - run);
        switch (c) {
        case '"': out.append("\\\"", 2); break;
        case '\\': out.append("\\\\", 2); break;
        case '\n': out.append("\\n", 2); break;
        case '\r': out.append("\\r", 2); break;
        case '\t': out.append("\\t", 2); break;
        default: {
            char b[8];
            std::snprintf(b, sizeof b, "\\u%04x", c);
            out.append(b, 6);
        } break;
        }
        run = i + 1;
    }
    if (run < s.size()) out.append(s.data() + run, s.size() - run);
    out += '"';
}

// Growable raw byte buffer without value-initialisation: std::vector::resize zero-fills every new byte before the caller
// overwrites it, and a geometric vector growth doubles the peak footprint of the batch blob.
struct ByteBuf {
    uint8_t* p = nullptr;
    size_t sz = 0, cap = 0;
    bool owns = true;
    ByteBuf() = default;
    ByteBuf(const ByteBuf&) = delete;
    ByteBuf& operator=(const ByteBuf&) = delete;
    ~ByteBuf() { if (owns) std::free(p); }
    uint8_t* data() { return p; }
    const uint8_t* data() const { return p; }
    size_t size() const { return sz; }
    size_t capacity() const { return cap; }
    bool empty() const { return sz == 0; }
    void clear() { sz = 0; }
    // Point at an external buffer (shared-memory batch staging ring).  If the data outgrows `n`, reserve() transparently
    // switches to an owned heap buffer and the batch falls back to the copy path.
    void use_external(uint8_t* mem, size_t n) {
        if (owns) std::free(p);
        p = mem;
        sz = 0;
        cap = n;
        owns = false;
    }
    void reserve(size_t n) {
        if (n <= cap) return;
        size_t nc = cap ? cap : (8u << 20);
        while (nc < n) nc += nc / 2;
        uint8_t* q = static_cast<uint8_t*>(std::malloc(nc));
        if (!q) std::abort();
        if (sz) std::memcpy(q, p, sz);
        if (owns) std::free(p);
        p = q;
        cap = nc;
        owns = true;
    }
    void shrink(size_t keep) {
        if (!owns) return;
        if (!p || cap <= keep * 2) return;
        uint8_t* q = static_cast<uint8_t*>(std::malloc(keep));
        if (!q) return;
        if (sz) std::memcpy(q, p, sz < keep ? sz : keep);
        std::free(p);
        p = q;
        cap = keep;
        owns = true;
    }
    uint8_t* alloc(size_t n) {
        if (sz + n > cap) reserve(sz + n);
        uint8_t* q = p + sz;
        sz += n;
        return q;
    }
};

inline void append_u64(std::string& s, uint64_t v) {
    char b[24];
    char* const e = b + sizeof b;
    char* p = e;
    do { *--p = static_cast<char>('0' + (v % 10)); v /= 10; } while (v);
    s.append(p, static_cast<size_t>(e - p));
}
inline void append_i64(std::string& s, long long v) {
    if (v < 0) { s += '-'; append_u64(s, static_cast<uint64_t>(-(v + 1)) + 1ull); }
    else append_u64(s, static_cast<uint64_t>(v));
}
// Fixed-point formatting into a caller buffer (viewport/scissor floats): snprintf("%.4f") dominated per-draw JSON
// emission on web. Mirrors the common finite-value range and falls back to snprintf for huge magnitudes.
inline char* put_fixed(char* p, double v, int prec) {
    static const uint64_t kScale[7] = {1ull, 10ull, 100ull, 1000ull, 10000ull, 100000ull, 1000000ull};
    if (!std::isfinite(v)) { *p++ = '0'; return p; }
    const bool neg = std::signbit(v);
    const double av = neg ? -v : v;
    if (av >= 1e12) {
        if (neg) *p++ = '-';
        const int n = std::snprintf(p, 32, "%.*f", prec, av);
        return p + (n > 0 ? n : 0);
    }
    const uint64_t scale = kScale[prec];
    const uint64_t q = static_cast<uint64_t>(av * static_cast<double>(scale) + 0.5);
    if (neg) *p++ = '-';
    uint64_t ip = q / scale, fp = q % scale;
    char tmp[24];
    int n = 0;
    do { tmp[n++] = static_cast<char>('0' + ip % 10); ip /= 10; } while (ip);
    while (n) *p++ = tmp[--n];
    if (prec > 0) {
        *p++ = '.';
        for (int d = prec - 1; d >= 0; --d) { tmp[d] = static_cast<char>('0' + fp % 10); fp /= 10; }
        for (int d = 0; d < prec; ++d) *p++ = tmp[d];
    }
    return p;
}
// Tiny stack line writer for the per-draw binding fragments (bindsJson): one append to the batch string per binding
// instead of several libc++ std::string operations per JSON field.
struct JLine {
    char* p;
    explicit JLine(char* out) : p(out) {}
    template <size_t N> void raw(const char (&s)[N]) { std::memcpy(p, s, N - 1); p += N - 1; }
    void mem(const char* s, size_t n) { std::memcpy(p, s, n); p += n; }
    void u64(uint64_t v) {
        char t[24]; char* const e = t + sizeof t; char* q = e;
        do { *--q = static_cast<char>('0' + (v % 10)); v /= 10; } while (v);
        const size_t l = static_cast<size_t>(e - q);
        std::memcpy(p, q, l); p += l;
    }
    void i64(long long v) { if (v < 0) { *p++ = '-'; u64(static_cast<uint64_t>(-(v + 1)) + 1); } else u64(static_cast<uint64_t>(v)); }
    void qstr(const char* s) { *p++ = '"'; const size_t l = std::strlen(s); std::memcpy(p, s, l); p += l; *p++ = '"'; }
};
struct Batch {
    std::string js;
    ByteBuf blob;
    int cmds = 0;
    Batch() { js.reserve(1 << 20); }

    // Command/key prefixes are built in a small stack buffer and appended in one std::string::append: the string grows
    // geometrically and keeps its capacity between batches (cleared in flush_batch), so the per-op reserve + three
    // appends the hot path used before only added capacity checks and memcpy setup per draw field.
    void openRaw(const char* op, size_t n) {
        const bool comma = cmds++ != 0;
        char buf[96];
        if (n <= sizeof buf - 10) {
            char* p = buf;
            if (comma) *p++ = ',';
            std::memcpy(p, "{\"op\":\"", 7); p += 7;
            std::memcpy(p, op, n); p += n;
            *p++ = '"';
            js.append(buf, static_cast<size_t>(p - buf));
            return;
        }
        if (comma) js += ',';
        js.append("{\"op\":\"", 7);
        js.append(op, n);
        js += '"';
    }
    void open(const char* op) { openRaw(op, std::strlen(op)); }
    template <size_t N> void open(const char (&op)[N]) { openRaw(op, N - 1); }
    void close() { js += '}'; }
    Batch& keyRaw(const char* key, size_t n) {
        char buf[96];
        if (n <= sizeof buf - 4) {
            std::memcpy(buf, ",\"", 2);
            std::memcpy(buf + 2, key, n);
            buf[n + 2] = '"';
            buf[n + 3] = ':';
            js.append(buf, n + 4);
            return *this;
        }
        js.append(",\"", 2);
        js.append(key, n);
        js.append("\":", 2);
        return *this;
    }
    Batch& k(const char* key) { return keyRaw(key, std::strlen(key)); }
    template <size_t N> Batch& k(const char (&key)[N]) { return keyRaw(key, N - 1); }
    Batch& key(const char* key) { return k(key); }
    template <size_t N> Batch& key(const char (&key)[N]) { return k(key); }
    Batch& i(long long v) { append_i64(js, v); return *this; }
    Batch& u(uint32_t v) { append_u64(js, v); return *this; }
    Batch& b(bool v) { js += v ? "true" : "false"; return *this; }
    Batch& f(double v) {
        if (!std::isfinite(v)) v = 0.0;
        char buf[64];
        std::snprintf(buf, sizeof buf, "%.9g", v);
        js += buf;
        return *this;
    }
    Batch& s(const std::string& v) { json_escape(js, v); return *this; }
    Batch& raw(const char* text) { js += text; return *this; }
    Batch& keyi(const char* key, long long v) { return k(key).i(v); }
    template <size_t N> Batch& keyi(const char (&key)[N], long long v) { return k(key).i(v); }
    Batch& keyu(const char* key, uint32_t v) { return k(key).u(v); }
    template <size_t N> Batch& keyu(const char (&key)[N], uint32_t v) { return k(key).u(v); }
    Batch& keyb(const char* key, bool v) { return k(key).b(v); }
    template <size_t N> Batch& keyb(const char (&key)[N], bool v) { return k(key).b(v); }
    Batch& keyf(const char* key, double v) { return k(key).f(v); }
    template <size_t N> Batch& keyf(const char (&key)[N], double v) { return k(key).f(v); }
    Batch& keys(const char* key, const std::string& v) { return k(key).s(v); }
    template <size_t N> Batch& keys(const char (&key)[N], const std::string& v) { return k(key).s(v); }
    uint8_t* add_uninit(size_t n, size_t* offOut = nullptr) {
        const size_t off = blob.size();
        if (offOut) *offOut = off;
        return n ? blob.alloc(n) : blob.data() + off;
    }
    size_t add(const void* p, size_t n) {
        const size_t off = blob.size();
        if (n) {
            uint8_t* d = blob.alloc(n);
            std::memcpy(d, p, n);
        }
        return off;
    }
    uint64_t cat[8] = {};
    size_t add_cat(int c, const void* p, size_t n) { cat[c] += n; return add(p, n); }
};

// ---- WebGPU format mapping (from Vulkan formats, which FormatInfo / prepare_texture produce) -------------------
struct FmtInfo {
    const char* name = nullptr;
    bool filterable = false;
    bool depth = false;
    bool stencil = false;
};

FmtInfo vk_to_wgpu(VkFormat f) {
    switch (f) {
    case VK_FORMAT_R8_UNORM: return {"r8unorm", true};
    case VK_FORMAT_R8_SNORM: return {"r8snorm", true};
    case VK_FORMAT_R8_UINT: return {"r8uint"};
    case VK_FORMAT_R8_SINT: return {"r8sint"};
    case VK_FORMAT_R8G8_UNORM: return {"rg8unorm", true};
    case VK_FORMAT_R8G8_SNORM: return {"rg8snorm", true};
    case VK_FORMAT_R8G8_UINT: return {"rg8uint"};
    case VK_FORMAT_R8G8_SINT: return {"rg8sint"};
    case VK_FORMAT_R8G8B8A8_UNORM: return {"rgba8unorm", true};
    case VK_FORMAT_R8G8B8A8_SRGB: return {"rgba8unorm-srgb", true};
    case VK_FORMAT_R8G8B8A8_SNORM: return {"rgba8snorm", true};
    case VK_FORMAT_R8G8B8A8_UINT: return {"rgba8uint"};
    case VK_FORMAT_R8G8B8A8_SINT: return {"rgba8sint"};
    case VK_FORMAT_B8G8R8A8_UNORM: return {"bgra8unorm", true};
    case VK_FORMAT_B8G8R8A8_SRGB: return {"bgra8unorm-srgb", true};
    case VK_FORMAT_R16_UINT: return {"r16uint"};
    case VK_FORMAT_R16_SINT: return {"r16sint"};
    case VK_FORMAT_R16_SFLOAT: return {"r16float", true};
    case VK_FORMAT_R16G16_UINT: return {"rg16uint"};
    case VK_FORMAT_R16G16_SINT: return {"rg16sint"};
    case VK_FORMAT_R16G16_SFLOAT: return {"rg16float", true};
    case VK_FORMAT_R16G16B16A16_UINT: return {"rgba16uint"};
    case VK_FORMAT_R16G16B16A16_SINT: return {"rgba16sint"};
    case VK_FORMAT_R16G16B16A16_SFLOAT: return {"rgba16float", true};
    case VK_FORMAT_R32_UINT: return {"r32uint"};
    case VK_FORMAT_R32_SINT: return {"r32sint"};
    case VK_FORMAT_R32_SFLOAT: return {"r32float", true};
    case VK_FORMAT_R32G32_UINT: return {"rg32uint"};
    case VK_FORMAT_R32G32_SINT: return {"rg32sint"};
    case VK_FORMAT_R32G32_SFLOAT: return {"rg32float", true};
    case VK_FORMAT_R32G32B32A32_UINT: return {"rgba32uint"};
    case VK_FORMAT_R32G32B32A32_SINT: return {"rgba32sint"};
    case VK_FORMAT_R32G32B32A32_SFLOAT: return {"rgba32float", true};
    case VK_FORMAT_A2B10G10R10_UNORM_PACK32: return {"rgb10a2unorm", true};
    case VK_FORMAT_A2B10G10R10_UINT_PACK32: return {"rgb10a2uint"};
    case VK_FORMAT_B10G11R11_UFLOAT_PACK32: return {"rg11b10ufloat", true};
    case VK_FORMAT_E5B9G9R9_UFLOAT_PACK32: return {"rgb9e5ufloat"};
    case VK_FORMAT_BC1_RGB_UNORM_BLOCK:
    case VK_FORMAT_BC1_RGBA_UNORM_BLOCK: return {"bc1-rgba-unorm", true};
    case VK_FORMAT_BC1_RGB_SRGB_BLOCK:
    case VK_FORMAT_BC1_RGBA_SRGB_BLOCK: return {"bc1-rgba-unorm-srgb", true};
    case VK_FORMAT_BC2_UNORM_BLOCK: return {"bc2-rgba-unorm", true};
    case VK_FORMAT_BC2_SRGB_BLOCK: return {"bc2-rgba-unorm-srgb", true};
    case VK_FORMAT_BC3_UNORM_BLOCK: return {"bc3-rgba-unorm", true};
    case VK_FORMAT_BC3_SRGB_BLOCK: return {"bc3-rgba-unorm-srgb", true};
    case VK_FORMAT_BC4_UNORM_BLOCK: return {"bc4-r-unorm", true};
    case VK_FORMAT_BC4_SNORM_BLOCK: return {"bc4-r-snorm", true};
    case VK_FORMAT_BC5_UNORM_BLOCK: return {"bc5-rg-unorm", true};
    case VK_FORMAT_BC5_SNORM_BLOCK: return {"bc5-rg-snorm", true};
    case VK_FORMAT_BC6H_UFLOAT_BLOCK: return {"bc6h-rgb-ufloat", true};
    case VK_FORMAT_BC6H_SFLOAT_BLOCK: return {"bc6h-rgb-float", true};
    case VK_FORMAT_BC7_UNORM_BLOCK: return {"bc7-rgba-unorm", true};
    case VK_FORMAT_BC7_SRGB_BLOCK: return {"bc7-rgba-unorm-srgb", true};
    case VK_FORMAT_D16_UNORM: return {"depth16unorm", false, true};
    case VK_FORMAT_D32_SFLOAT: return {"depth32float", false, true};
    case VK_FORMAT_X8_D24_UNORM_PACK32: return {"depth32float", false, true};
    case VK_FORMAT_D24_UNORM_S8_UINT: return {"depth24plus-stencil8", false, true, true};
    case VK_FORMAT_D32_SFLOAT_S8_UINT: return {"depth32float-stencil8", false, true, true};
    case VK_FORMAT_S8_UINT: return {"stencil8", false, false, true};
    default: return {};
    }
}

struct VFmt {
    const char* name = nullptr;
    int cls = 0;   // 0 float (incl unorm/snorm), 1 sint, 2 uint
};
VFmt vk_vertex_format(VkFormat f) {
    switch (f) {
    case VK_FORMAT_R8G8_UNORM: return {"unorm8x2", 0};
    case VK_FORMAT_R8G8_SNORM: return {"snorm8x2", 0};
    case VK_FORMAT_R8G8_UINT: return {"uint8x2", 2};
    case VK_FORMAT_R8G8_SINT: return {"sint8x2", 1};
    case VK_FORMAT_R8G8B8A8_UNORM: return {"unorm8x4", 0};
    case VK_FORMAT_R8G8B8A8_SNORM: return {"snorm8x4", 0};
    case VK_FORMAT_R8G8B8A8_UINT: return {"uint8x4", 2};
    case VK_FORMAT_R8G8B8A8_SINT: return {"sint8x4", 1};
    case VK_FORMAT_B8G8R8A8_UNORM: return {"unorm8x4-bgra", 0};
    case VK_FORMAT_R16_UNORM: return {"unorm16", 0};
    case VK_FORMAT_R16_SNORM: return {"snorm16", 0};
    case VK_FORMAT_R16_UINT: return {"uint16", 2};
    case VK_FORMAT_R16_SINT: return {"sint16", 1};
    case VK_FORMAT_R16_SFLOAT: return {"float16", 0};
    case VK_FORMAT_R16G16_UNORM: return {"unorm16x2", 0};
    case VK_FORMAT_R16G16_SNORM: return {"snorm16x2", 0};
    case VK_FORMAT_R16G16_UINT: return {"uint16x2", 2};
    case VK_FORMAT_R16G16_SINT: return {"sint16x2", 1};
    case VK_FORMAT_R16G16_SFLOAT: return {"float16x2", 0};
    case VK_FORMAT_R16G16B16A16_UNORM: return {"unorm16x4", 0};
    case VK_FORMAT_R16G16B16A16_SNORM: return {"snorm16x4", 0};
    case VK_FORMAT_R16G16B16A16_UINT: return {"uint16x4", 2};
    case VK_FORMAT_R16G16B16A16_SINT: return {"sint16x4", 1};
    case VK_FORMAT_R16G16B16A16_SFLOAT: return {"float16x4", 0};
    case VK_FORMAT_R32_UINT: return {"uint32", 2};
    case VK_FORMAT_R32_SINT: return {"sint32", 1};
    case VK_FORMAT_R32_SFLOAT: return {"float32", 0};
    case VK_FORMAT_R32G32_UINT: return {"uint32x2", 2};
    case VK_FORMAT_R32G32_SINT: return {"sint32x2", 1};
    case VK_FORMAT_R32G32_SFLOAT: return {"float32x2", 0};
    case VK_FORMAT_R32G32B32_UINT: return {"uint32x3", 2};
    case VK_FORMAT_R32G32B32_SINT: return {"sint32x3", 1};
    case VK_FORMAT_R32G32B32_SFLOAT: return {"float32x3", 0};
    case VK_FORMAT_R32G32B32A32_UINT: return {"uint32x4", 2};
    case VK_FORMAT_R32G32B32A32_SINT: return {"sint32x4", 1};
    case VK_FORMAT_R32G32B32A32_SFLOAT: return {"float32x4", 0};
    case VK_FORMAT_A2B10G10R10_UNORM_PACK32: return {"unorm10-10-10-2", 0};
    default: return {};
    }
}

// Vertex attribute formats WebGPU cannot fetch directly get converted in the runtime's per-draw vertex staging copy
// into a synthetic float32x4 stream:
//   1 = NVN RGB10A2SN (signed normalized 10_10_10_2) -> float32x4 normalized (normals/tangents)
//   2/3/4 = R8UI / RG8UI / RGBA8UI -> float32x4 whose component bit patterns are the raw zero-extended bytes (the
//           lifted vertex shaders read bone indices with bitcast<i32>(component); NVN integer fetch keeps raw bits)
static int vk_vertex_conv_kind(int nvn_format) {
    switch (nvn_format) {
    case NVN_FORMAT_RGB10A2SN: return 1;
    case NVN_FORMAT_R8UI: return 2;
    case NVN_FORMAT_RG8UI: return 3;
    case NVN_FORMAT_RGBA8UI: return 4;
    default: return 0;
    }
}

// ---- state -----------------------------------------------------------------------------------------------------
struct ClearState {
    bool has = false;
    float color[4] = {0, 0, 0, 1};
    uint32_t mask = 0;
    int kind = 0;
    uint64_t serial = 0;
};

struct BufRange {
    uint64_t addr = 0, size = 0;
};

struct RTex {
    bool created = false;
    bool failed = false;
    bool depth = false;
    bool filterable = false;
    bool full = false;  // created with render-attachment/copy/storage usage (not sample-only)
    int texClass = 0;   // 0 float, 1 sint, 2 uint, 3 depth/stencil
    bool touched = false;
    int srcFormat = -1;
    int32_t srcW = 0, srcH = 0, srcLayers = 0, srcLevels = 0;
    bool srcIs3d = false;
    bool uploadedOnce = false;
    uint64_t lastUse = 0;      // presents counter at the last use (idle-eviction scan)
    Texture* owner = nullptr;  // guest texture this GPU allocation belongs to (for idle full-target reclamation)
    uint32_t w = 0, h = 0, layers = 0, mips = 1;
    std::string format;
};

struct AttrState {
    int format = 0, stream = 0;
    ptrdiff_t offset = 0;
};

struct BatchDedupeKey {
    uint64_t a = 0, b = 0, c = 0, d = 0;
    bool operator==(const BatchDedupeKey& o) const { return a == o.a && b == o.b && c == o.c && d == o.d; }
};
struct BatchDedupeHash {
    size_t operator()(const BatchDedupeKey& k) const {
        uint64_t h = k.a * 0x9E3779B97F4A7C15ull;
        h ^= k.b + 0x9E3779B97F4A7C15ull + (h << 6) + (h >> 2);
        h ^= k.c + 0x9E3779B97F4A7C15ull + (h << 6) + (h >> 2);
        h ^= k.d + 0x9E3779B97F4A7C15ull + (h << 6) + (h >> 2);
        return static_cast<size_t>(h ^ (h >> 32));
    }
};
struct IbDedupeVal { size_t off = 0; uint32_t len = 0, maxIdx = 0, minIdx = 0; };

// ---- WGSL variable declarations (Tint output is one global per line) --------------------------------------------
struct WgslVar {
    uint32_t group = 0, binding = 0;
    std::string name;
    std::string space;   // "", "uniform", "storage" / "storage, read" / "storage, read_write"
    std::string type;    // "tint_symbol_10", "texture_2d<f32>", "sampler", ...
    // static classification (filled once by wgsl_info)
    uint8_t kind = 0;    // 0 unknown, 1 uniform, 2 storage, 3 sampler, 4 sampler_comparison, 5 stx, 6 tex
    uint8_t scalar = 0;  // 0 float, 1 sint, 2 uint
    bool rw = false;     // storage read_write space
    bool isDepth = false;
    bool isFloat32Tex = false;   // texture_*<f32>
    bool usesTextureSample = true;
    std::string dim;     // view dimension string ("2d", "cube", ...)
    std::string tyn;     // whitespace-stripped type
    std::string base;    // name without _image/_texture/_tex or _sampler/_smp suffix
    std::string stxFmt, stxAcc;   // storage texture format / access
    uint8_t stxUses = 0; // bit0 cached, bit1 textureLoad, bit2 textureStore
    uint8_t logMask = 0; // one-shot diagnostic log bits
};

// Per-binding resolved-state caches (graphics bind loop): the resolution + JSON fragments of a texture/sampler
// binding only depend on the raw handle, the pool registrations and the remote-texture generation, so they are reused
// across draws while those match.
struct TexBindCache {
    bool valid = false;
    uint64_t handle = 0;
    const void* tpool = nullptr;
    uint64_t tpUid = 0, tpVer = 0;
    uint32_t texGen = 0;
    uint32_t id = 0, mip = 0, mips = 1, layer = 0, layers = 1;
    bool depthAsFloat = false, intAsFloat = false, hasSwz = false;
    std::array<int, 4> swz{{0, 1, 2, 3}};
    const char* intFmt = nullptr;
    const char* sampleType = "float";
    std::string bindFrag;
};
struct SmpBindCache {
    bool valid = false;
    uint64_t handle = 0;
    const void* spool = nullptr;
    uint64_t spUid = 0, spVer = 0;
    bool cmp = false, nf = false;
    std::string bindFrag;
};

// Shader pair (VS, FS) -> merged binding plan, cached across draws.
struct LBind {
    uint32_t g = 0, b = 0;
    const WgslVar* var = nullptr;
    const ShaderInfo* sh = nullptr;
    int stageId = 0;
    const DescriptorBinding* refl = nullptr;
    int vis = 0;
    uint8_t* loggedFlag = nullptr;   // bit0: TEX/SAMPLER log emitted, bit1: depth/int-as-float log emitted
    mutable TexBindCache txc;
    mutable SmpBindCache smc;
};
struct BindUniConv { uint32_t g, b; };
struct BindPlan {
    const void* vs = nullptr;
    const void* fs = nullptr;
    std::string vsHash, fsHash;
    std::vector<LBind> binds;
    std::vector<BindUniConv> uniConvs;
    bool usesRT = false;     // vs/fs WGSL uses the experimental resource table (cached per shader pair)
    bool hasHoist = false;   // vs/fs WGSL contains getResource<sampler> (checked once per shader pair)
};
struct ShaderPairKey { const void* a; const void* b; bool operator==(const ShaderPairKey& o) const { return a == o.a && b == o.b; } };
struct ShaderPairHash {
    size_t operator()(const ShaderPairKey& k) const {
        uint64_t x = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(k.a)), y = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(k.b));
        uint64_t h = x * 0x9E3779B97F4A7C15ull ^ (y + 0x9E3779B97F4A7C15ull + (x << 6) + (x >> 2));
        return static_cast<size_t>(h ^ (h >> 32));
    }
};
// 128-bit structural key for the graphics-pipeline cache (two independent accumulators over every pipeline-state input).
struct DrawPipeKey {
    uint64_t a = 0, b = 0;
    bool operator==(const DrawPipeKey& o) const { return a == o.a && b == o.b; }
};
struct DrawPipeKeyHash {
    size_t operator()(const DrawPipeKey& k) const {
        return static_cast<size_t>(k.a ^ (k.b * 0x9E3779B97F4A7C15ull) ^ ((k.a >> 29) | (k.b << 35)));
    }
};
struct PipeHasher {
    uint64_t a = 1469598103934665603ull, b = 0x9E3779B97F4A7C15ull;
    void u64(uint64_t v) {
        a = (a ^ v) * 1099511628211ull;
        b ^= v + 0x9E3779B97F4A7C15ull + (b << 6) + (b >> 2);
        b *= 0xBF58476D1CE4E5B9ull;
    }
    void i64(int64_t v) { u64(static_cast<uint64_t>(v)); }
    void u32(uint32_t v) { u64(v); }
    void i32(int32_t v) { u64(static_cast<uint64_t>(static_cast<int64_t>(v))); }
    void f64(double v) { uint64_t x = 0; std::memcpy(&x, &v, 8); u64(x); }
    void str(const char* s) {
        const char* e = s + std::strlen(s);
        const size_t n = static_cast<size_t>(e - s);
        while (e - s >= 8) {
            uint64_t w;
            std::memcpy(&w, s, 8);
            u64(w);
            s += 8;
        }
        if (s < e) {
            uint64_t t = 0;
            for (size_t i = 0; s + i < e; ++i) t |= static_cast<uint64_t>(static_cast<unsigned char>(s[i])) << (8 * i);
            u64(t);
        }
        u64(0x9E3779B97F4A7C15ull ^ static_cast<uint64_t>(n));
        u64(0xFF6D6978ull);
    }
};

// Per-draw pipeline keys hash the same vertex/fragment shader hash strings hundreds of times per frame. Cache a
// 128-bit PipeHasher digest of each ShaderInfo::hash string in a tiny recently-used set (draws switch programs rarely).
struct PipeStrCache {
    struct Ent { const void* owner = nullptr; uint64_t lo = 0, hi = 0; };
    Ent e[4];
    unsigned next = 0;
    void add(PipeHasher& h, const void* owner, const std::string& s) {
        for (const Ent& x : e) {
            if (x.owner == owner) { h.u64(x.lo); h.u64(x.hi); return; }
        }
        PipeHasher d;
        d.str(s.c_str());
        Ent& dst = e[next++ & 3u];
        dst.owner = owner; dst.lo = d.a; dst.hi = d.b;
        h.u64(dst.lo); h.u64(dst.hi);
    }
};

// Scratch containers reused across replay_graphics_draw calls (cleared each draw, capacity retained) so the per-draw
// hot path does not allocate/free several small vectors per draw.
struct DrawVBBComp { int nvnSlot; uint32_t stride; uint32_t off; };
struct DrawVBConv { uint32_t srcOff; uint32_t dstOff; uint8_t kind; };
struct DrawVBB { int nvnSlot; bool dummy; uint32_t stride; bool inst; std::vector<DrawVBBComp> extra; std::vector<DrawVBConv> conv; uint32_t srcStride = 0; };
struct DrawVBA { int loc; int slot; uint32_t off; const char* fmt; };
struct DrawRTarget { uint32_t id = 0, mip = 0, layer = 0; const std::string* fmt = nullptr; };
struct DrawVBData { int slot; size_t off; uint32_t len; };
struct DrawVBSrc { int nvnSlot; uint32_t stride; uint32_t off; };
// Compact per-binding layout record: the pipeline structural hash and (only on a pipeline-cache miss) the layoutJson /
// pkey strings are derived from these, so cache-hit draws do not serialize per-binding JSON and key text.
struct DrawBindRec {
    uint32_t g = 0, b = 0;
    int32_t vis = 0;
    uint8_t kind = 0;    // 0 uniform/support, 1 storage, 2 sampler, 3 storage texture, 4 texture
    uint8_t flags = 0;   // 0: uniConv; 1: ro; 2: cmp|nf<<1; 3: mirror; 4: depthAsFloat|hasSwz<<1
    int32_t swz[4] = {0, 1, 2, 3};
    const char* s1 = nullptr;   // 3: dim; 4: sampleType
    const char* s2 = nullptr;   // 4: dim
    char sxFmt[24] = {};
    char sxAcc[12] = {};
};
// Per-binding WGSL specialization entries collected in bind-plan order (already sorted by group/binding), so vectors
// replace the per-draw std::map allocations while preserving the same iteration order.
struct DrawIntFloatKey { uint32_t g = 0, b = 0; const char* fmt = "u32"; };
struct DrawSwzKey { uint32_t g = 0, b = 0; std::array<int, 4> swz{{0, 1, 2, 3}}; };
// Integer key of a guest storage-buffer range (address, byte size): the small-shadow and GPU-dirty maps used std::string
// keys formatted with storage_buf_key (hex + decimal) on every dispatch/binding lookup, allocating a string per lookup.
struct BufKey {
    uint64_t addr = 0;
    uint32_t n = 0;
    bool operator==(const BufKey& o) const { return addr == o.addr && n == o.n; }
};
struct BufKeyHash {
    size_t operator()(const BufKey& k) const {
        uint64_t x = k.addr ^ (static_cast<uint64_t>(k.n) * 0x9E3779B97F4A7C15ull);
        x ^= x >> 33; x *= 0xff51afd7ed558ccdull; x ^= x >> 33;
        return static_cast<size_t>(x);
    }
};
// Compact structural binding-layout entry for compute dispatches. The layout JSON string is only consumed when a new
// compute pipeline variant is created (first sight of a variant), so the per-dispatch loop records these small fixed-size
// entries and the JSON text is formatted only on the pipeline-miss path.
struct CompLayEnt {
    uint8_t kind = 0;    // 0 uniform (bit0 uniConv), 1 storage (bit0 ro), 2 sampler (bit0 cmp, bit1 nf),
                         // 3 stx (s1 fmt, s2 acc, s3 dim), 4 sampled texture (s1 st, s2 dim)
    uint8_t flags = 0;
    uint16_t g = 0, b = 0;
    char s1[24] = {}, s2[12] = {}, s3[12] = {};
};
inline void lay_setstr(char* dst, size_t cap, const char* s) {
    if (!s) { dst[0] = 0; return; }
    size_t i = 0;
    for (; s[i] && i + 1 < cap; ++i) dst[i] = s[i];
    dst[i] = 0;
}
inline CompLayEnt mkLay(uint8_t kind, uint32_t flags, uint32_t g, uint32_t b, const char* s1 = nullptr,
                        const char* s2 = nullptr, const char* s3 = nullptr) {
    CompLayEnt e;
    e.kind = kind;
    e.flags = static_cast<uint8_t>(flags);
    e.g = static_cast<uint16_t>(g);
    e.b = static_cast<uint16_t>(b);
    if (s1) lay_setstr(e.s1, sizeof e.s1, s1);
    if (s2) lay_setstr(e.s2, sizeof e.s2, s2);
    if (s3) lay_setstr(e.s3, sizeof e.s3, s3);
    return e;
}

struct GpuState {
    std::mutex mu;
    Batch batch;
    PipeStrCache pipe_str_cache;
    std::vector<DrawVBB> sc_vbs;
    std::vector<DrawVBA> sc_vattrs;
    std::vector<DrawRTarget> sc_rts;
    std::vector<std::pair<const std::string*, const char*>> sc_varSampleType;
    std::vector<DrawVBData> sc_vbdata;
    std::vector<DrawVBSrc> sc_comps;
    std::vector<DrawBindRec> sc_bind_recs;
    std::vector<DrawIntFloatKey> sc_int_float;
    std::vector<DrawSwzKey> sc_swz;
    std::vector<CompLayEnt> sc_lay;
    struct ComputeVariant { uint64_t sig = 0; uint32_t pid = 0; bool hasRT = false; };
    std::atomic<uint32_t> texGen{1};   // bumped when any texture's remote shape/format/format-class or dirty state changes
    bool blobSafeFlush = false;        // set while no command holds blob offsets (table pool sync: bulk uploads may flush)
    std::unordered_map<const ShaderInfo*, std::vector<ComputeVariant>> compute_variants;   // cached WGSL specialization per shader
    std::unordered_map<DrawPipeKey, uint32_t, DrawPipeKeyHash> draw_pipes;   // structural pipeline-state key -> pipeline id
    struct SpecEntry { std::string hash; std::string code; bool changed = false; };
    std::unordered_map<std::string, SpecEntry> spec_cache;   // shader specialization variants keyed by base hash + specialization keys
    std::unordered_map<ShaderPairKey, BindPlan, ShaderPairHash> bind_plans;   // (vs, fs) -> merged bindings + uniform conversions
    const BindPlan* last_bp = nullptr;   // one-entry cache: draws repeat the same program for many consecutive commands
    const void* last_bp_vs = nullptr;
    const void* last_bp_fs = nullptr;
    std::uint8_t* tmp_bytes(size_t n) {
        if (tmpcap < n) { tmpbuf.reset(new uint8_t[n]); tmpcap = n; }
        return tmpbuf.get();
    }
    std::unique_ptr<uint8_t[]> tmpbuf;
    size_t tmpcap = 0;
    std::string sc_layout, sc_binds, sc_pkey;
    struct SmpJsonEnt { uint64_t hash = 0; uint32_t id = 0; std::string json; };
    std::vector<SmpJsonEnt> smp_json_cache;
    uint32_t smp_next_id = 0;
    std::unordered_map<BatchDedupeKey, std::pair<size_t, uint32_t>, BatchDedupeHash> vb_dedupe;
    std::unordered_map<BatchDedupeKey, IbDedupeVal, BatchDedupeHash> ib_dedupe;
    std::unordered_map<BatchDedupeKey, std::pair<size_t, uint32_t>, BatchDedupeHash> guest_dedupe;  // per-batch identical guest-memory copies
    std::unordered_map<BatchDedupeKey, std::pair<size_t, uint32_t>, BatchDedupeHash> host_dedupe;   // per-batch identical host-state copies
    uint64_t dedupe_saved = 0, dedupe_total = 0;
    uint64_t last_flush_ms = 0;
    double prof_submit = 0, prof_walk = 0, prof_flush_wait = 0, prof_flush = 0, prof_present = 0, prof_blob_bytes = 0;
    double prof_pace = 0, prof_ppost = 0, prof_fw_inflight = 0, prof_fw_ring = 0;
    double prof_b_pre = 0, prof_b_uni = 0, prof_b_stg = 0, prof_b_smp = 0, prof_b_stx = 0, prof_b_tex = 0;
    double prof_c_uni = 0, prof_c_stg = 0, prof_c_smp = 0, prof_c_stx = 0, prof_c_tex = 0;
    double prof_d_ib = 0, prof_d_vb = 0, prof_d_rt = 0, prof_d_bind = 0, prof_d_pipe = 0, prof_d_emit = 0, prof_d_sync = 0, prof_d_json = 0;
    uint64_t prof_d_n = 0;
    double prof_op_ms[static_cast<int>(Op::Count) + 1] = {};
    double prof_drain = 0, prof_dump = 0, prof_flush_post = 0, prof_flush_serial = 0;
    double prof_c_loop = 0, prof_c_slow = 0, prof_c_sync = 0;
    uint64_t prof_c_hit = 0, prof_c_miss = 0;
    double prof_t_bind = 0, prof_t_pipe = 0, prof_t_json = 0;
    uint64_t prof_table_tex = 0, prof_table_smp = 0;
    uint64_t prof_vb_want = 0, prof_vb_size = 0, prof_vb_base = 0, prof_vb_first = 0, prof_vb_copy_n = 0, prof_vb_hit_n = 0;
    uint64_t prof_vb_full = 0;
    uint64_t prof_batches = 0, prof_cat[8] = {};
    uint64_t vb_frame_total = 0, vb_frame_unique = 0, vb_total = 0, vb_unique = 0, vb_frames = 0;
    std::unordered_set<uint64_t> vb_frame_keys;
    uint64_t dbg_vb_plain = 0, dbg_vb_hit = 0, dbg_vb_conv = 0, dbg_vb_conv_bytes = 0, dbg_vb_merged = 0, dbg_vb_merged_bytes = 0;
    std::unique_ptr<uint8_t[]> scratch;
    size_t scratch_cap = 0;
    uint8_t* scratch_bytes(size_t n) {
        if (scratch_cap < n) { scratch.reset(new uint8_t[n]); scratch_cap = n; }
        return scratch.get();
    }
    std::unique_ptr<uint8_t[]> vb_src;
    size_t vb_src_cap = 0;
    uint8_t* vb_src_bytes(size_t n) {
        if (vb_src_cap < n) { vb_src.reset(new uint8_t[n]); vb_src_cap = n; }
        return vb_src.get();
    }
    bool warned_no_bc = false;
    std::atomic<uint64_t> serial{0}, submits{0}, presents{0}, clears{0}, draws{0}, ops{0};

    // replay state (persists across command lists like the console's GPU state)
    Ref<Texture> color_target[8];
    TextureViewInfo color_view[8];
    bool color_has_view[8] = {};
    uint32_t color_targets = 0;
    Ref<Texture> depth_target;
    TextureViewInfo depth_view;
    bool depth_has_view = false;
    Ref<Program> bound_program;
    Ref<TexturePool> tpool;
    Ref<SamplerPool> spool;
    BufRange vtx[16], ubo[6][16], ssbo[6][16];
    uint64_t tex[6][64] = {};
    uint64_t img[6][16] = {};
    AttrState attr[16];
    uint32_t attr_count = 0;
    VertexStreamInfo stream[16];
    uint32_t stream_count = 0;
    BlendInfo blend[8];
    ColorInfo color;
    ChannelMaskInfo chmask;
    DepthStencilInfo ds;
    PolygonInfo poly;
    MultisampleInfo ms;
    float vp[16][4] = {};
    uint32_t nvp = 0;
    int32_t sc[16][4] = {};
    uint32_t nsc = 0;
    float dr[16][2] = {};
    uint32_t ndr = 0;
    uint32_t stencil_ref[2] = {0, 0}, stencil_vmask[2] = {0xff, 0xff}, stencil_wmask[2] = {0xff, 0xff};
    float blend_color[4] = {};
    float alpha_ref = 0, line_width = 1, point_size = 1;
    float bias_factor = 0, bias_units = 0, bias_clamp = 0;
    uint32_t sample_mask = 0xffffffffu;
    bool rasterizer_discard = false, depth_clamp = false, prim_restart = false;
    uint32_t restart_index = 0;
    uint8_t push_gfx[8][256] = {};
    uint8_t push_cmp[8 * 256] = {};
    std::unordered_map<Texture*, ClearState> clear_by_texture;
    int window_origin = 0, depth_mode = 0;

    std::unordered_map<uint32_t, RTex> rtex;
    struct PoolSyncState {
        uint64_t t_uid = 0, t_ver = ~0ull, t_seen = 0, t_seq = ~0ull;
        uint64_t s_uid = 0, s_ver = ~0ull, s_seen = 0, s_seq = ~0ull;
        bool has_tpool = false, has_spool = false;
        const TexturePool* tp = nullptr;
    };
    std::unordered_map<const void*, PoolSyncState> pool_sync;
    std::unordered_map<uint32_t, Texture*> table_textures;   // textures placed in the page resource table (non-owning: the pool/guest owns them)
    std::unordered_set<uint32_t> pool_skipped;               // pool textures left un-emitted until they get GPU state again
    std::unordered_set<uint32_t> table_rt_dirty;                  // table textures rendered to since last tableTex
    std::mutex dirty_mu;
    std::vector<Texture*> dirty_queue;
    std::unordered_map<std::string, uint32_t> pipelines;
    std::unordered_set<std::string> shaders_sent;
    std::unordered_set<BufKey, BufKeyHash> gpu_buf_dirty;   // storage buffer ranges the GPU wrote (persistent page-side buffers hold the data)
    std::unordered_map<BufKey, std::vector<uint8_t>, BufKeyHash> small_shadow;   // guest bytes of small persistent storage buffers as last uploaded/synced
    std::unordered_set<BufKey, BufKeyHash> buf_batch_used;   // small coherent storage buffers already bound in the current batch
    std::unordered_map<BufKey, uint64_t, BufKeyHash> buf_last_use;   // storage buffer ranges bound by draws/dispatches; idle ones are released on the page
    uint64_t buf_evict_frame = 0;
    struct SmallDbg { uint64_t first = 0, reuse = 0, midchg = 0, guestchg = 0; uint32_t cur0 = 0, prev0 = 0; };
    std::map<std::string, SmallDbg> small_dbg;
    uint64_t gsync_records = 0, gsync_applied = 0, gsync_discarded = 0;
    uint32_t gpu_sync_seen = 0;
    std::unordered_set<uint32_t> depth_target_ids;   // textures ever bound as a depth attachment
    uint32_t next_pipeline = 1;
    uint64_t nextEvictFrame = 0;
    std::unordered_map<std::string, bool> logged_once;

    struct Stats {
        uint64_t start_ms = 0, next_dump_ms = 0;
        uint64_t op_counts[static_cast<int>(Op::Count)] = {};
        uint64_t draws = 0, draws_sent = 0;
        std::map<std::string, uint64_t> draws_by_shaders;
        std::map<std::string, uint64_t> disp_by_pipe;
        std::map<std::string, uint64_t> skip_reasons;
        std::map<std::string, uint64_t> tex_formats;
        uint64_t uploads = 0, pipelines = 0, uploadBytes = 0, drawBytes = 0;
        bool bindings_printed = false;
        std::unordered_map<std::string, const ShaderInfo*> stages;
    } st;
};

GpuState& S() {
    static GpuState* s = new GpuState();
    static bool ring_init = false;
    if (!ring_init) {
        ring_init = true;
        // Shared-memory batch staging ring, allocated at the very start of the runtime so its wasm-memory offsets stay
        // low (the page creates zero-copy Uint8Array views over window.__nxWasmMemory for each batch blob).
        void* p = std::malloc(kBatchRingSlotStride * kBatchRingSlots);
        if (p) {
            g_batch_ring_base = static_cast<uint8_t*>(p);
            s->batch.blob.use_external(g_batch_ring_base + (1 % kBatchRingSlots) * kBatchRingSlotStride, kBatchRingSlotCap);
        }
        // Size the per-batch dedupe tables for a dense battle-map frame once; clear() keeps the buckets between batches.
        s->vb_dedupe.reserve(4096);
        s->ib_dedupe.reserve(2048);
        s->guest_dedupe.reserve(8192);
        s->host_dedupe.reserve(2048);
        s->gpu_buf_dirty.reserve(256);
        s->small_shadow.reserve(64);
        s->buf_batch_used.reserve(64);
        s->buf_last_use.reserve(512);
        s->draw_pipes.reserve(1024);
        s->pipelines.reserve(512);
    }
    return *s;
}

uint64_t mono_ms() {
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}
double prof_ms() {
    return std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now().time_since_epoch()).count();
}

bool once_known(GpuState& g, const std::string& key) { return g.logged_once.find(key) != g.logged_once.end(); }

void once_log(GpuState& g, const std::string& key, const char* fmt, ...) {
    if (g.logged_once.count(key)) return;
    g.logged_once[key] = true;
    char buf[1024];
    va_list ap;
    va_start(ap, fmt);
    std::vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    NXLOG_I(kTag, "%s", buf);
}

// Fast equality compare (wasm SIMD when available): musl's memcmp byte loop took 4.2% of the battle-map main worker
// wall through the per-draw uniform dedupe compare (guest_equals_mem) and the small-storage-buffer shadow checks.
inline bool nx_bytes_eq(const void* a, const void* b, size_t n) {
    const uint8_t* pa = static_cast<const uint8_t*>(a);
    const uint8_t* pb = static_cast<const uint8_t*>(b);
#if defined(__wasm_simd128__)
    size_t i = 0;
    for (; i + 16 <= n; i += 16) {
        if (!wasm_i8x16_all_true(wasm_i8x16_eq(wasm_v128_load(pa + i), wasm_v128_load(pb + i)))) return false;
    }
    if (i < n) {
        if (n >= 16) {
            const size_t j = n - 16;
            if (!wasm_i8x16_all_true(wasm_i8x16_eq(wasm_v128_load(pa + j), wasm_v128_load(pb + j)))) return false;
            return true;
        }
        for (; i < n; ++i) if (pa[i] != pb[i]) return false;
    }
    return true;
#else
    return std::memcmp(a, b, n) == 0;
#endif
}
#if defined(NX_GUEST_PAGED)
#define NX_GR_LIKELY(x) __builtin_expect(!!(x), 1)
// Inline single-chunk fast paths around the out-of-line nx_guest_read/write loop: most NVN copies (uniform blocks, push
// constants, small index/vertex slices) stay inside one 64 KiB chunk, so avoid the extra call and chunk loop. Larger
// slices walk the page table directly per chunk (one chunk-table load + one memcpy per 64 KiB) instead of calling
// nx_guest_host (range check + lazy-resolve branch) for every chunk.
inline void guest_read_fast(uint64_t addr, void* dst, size_t n) {
    if (n && n <= 0x10000u) {
        const uint64_t off = addr - NX_GUEST_PAGE_BASE;
        const size_t in = static_cast<size_t>(off & 0xFFFFu);
        if (NX_GR_LIKELY(off < (NX_GUEST_PAGE_LIMIT - NX_GUEST_PAGE_BASE) && n <= 0x10000u - in)) {
            const uint8_t* p = nx_guest_page_table ? nx_guest_page_table[off >> 16] : nullptr;
            if (NX_GR_LIKELY(p != nullptr)) { std::memcpy(dst, p + in, n); return; }
        }
        nx_guest_read(addr, dst, n);
        return;
    }
    if (n > 0x10000u && nx_guest_page_table) {
        uint8_t* d = static_cast<uint8_t*>(dst);
        size_t left = n;
        while (left) {
            const uint64_t off = addr - NX_GUEST_PAGE_BASE;
            if (off >= (NX_GUEST_PAGE_LIMIT - NX_GUEST_PAGE_BASE)) break;
            const size_t in = static_cast<size_t>(off & 0xFFFFu);
            const uint8_t* p = nx_guest_page_table[off >> 16];
            if (!p) break;
            const size_t take = std::min(left, static_cast<size_t>(0x10000u - in));
            std::memcpy(d, p + in, take);
            d += take; addr += take; left -= take;
        }
        if (!left) return;
        nx_guest_read(addr, d, left);
        return;
    }
    nx_guest_read(addr, dst, n);
}
inline void guest_write_fast(uint64_t addr, const void* src, size_t n) {
    if (n && n <= 0x10000u) {
        const uint64_t off = addr - NX_GUEST_PAGE_BASE;
        const size_t in = static_cast<size_t>(off & 0xFFFFu);
        if (NX_GR_LIKELY(off < (NX_GUEST_PAGE_LIMIT - NX_GUEST_PAGE_BASE) && n <= 0x10000u - in)) {
            uint8_t* p = nx_guest_page_table ? nx_guest_page_table[off >> 16] : nullptr;
            if (NX_GR_LIKELY(p != nullptr)) { std::memcpy(p + in, src, n); return; }
        }
        nx_guest_write(addr, src, n);
        return;
    }
    nx_guest_write(addr, src, n);
}
// Compare guest bytes directly against a host buffer (no staging copy): walks mapped 64 KiB chunks with one table load
// and one memcmp per chunk, falling back to guest_read_fast for lazily committed chunks. Used by the per-draw uniform
// dedupe and the small-storage-buffer shadow checks, which were re-reading every buffer into a scratch copy per draw.
inline bool guest_equals_mem(uint64_t addr, const void* mem, size_t n) {
    const uint8_t* mp = static_cast<const uint8_t*>(mem);
    size_t pos = 0;
    while (pos < n) {
        const uint64_t a = addr + pos;
        const uint64_t off = a - NX_GUEST_PAGE_BASE;
        if (NX_GR_LIKELY(off < (NX_GUEST_PAGE_LIMIT - NX_GUEST_PAGE_BASE) && nx_guest_page_table)) {
            const size_t in = static_cast<size_t>(off & 0xFFFFu);
            const uint8_t* p = nx_guest_page_table[off >> 16];
            if (NX_GR_LIKELY(p != nullptr)) {
                const size_t take = std::min(n - pos, static_cast<size_t>(0x10000u - in));
                if (!nx_bytes_eq(p + in, mp + pos, take)) return false;
                pos += take;
                continue;
            }
        }
        alignas(16) uint8_t tmp[256];
        const size_t c = std::min(n - pos, sizeof tmp);
        guest_read_fast(a, tmp, c);
        if (!nx_bytes_eq(tmp, mp + pos, c)) return false;
        pos += c;
    }
    return true;
}
#else
inline void guest_read_fast(uint64_t addr, void* dst, size_t n) { nx_guest_read(addr, dst, n); }
inline void guest_write_fast(uint64_t addr, const void* src, size_t n) { nx_guest_write(addr, src, n); }
inline bool guest_equals_mem(uint64_t addr, const void* mem, size_t n) {
    alignas(16) uint8_t tmp[256];
    const uint8_t* mp = static_cast<const uint8_t*>(mem);
    for (size_t pos = 0; pos < n;) {
        const size_t c = std::min(n - pos, sizeof tmp);
        nx_guest_read(addr + pos, tmp, c);
        if (std::memcmp(tmp, mp + pos, c) != 0) return false;
        pos += c;
    }
    return true;
}
#endif
void guest_read_logged(GpuState& g, int line, uint64_t addr, void* dst, size_t n) {
    if (addr < 0x100000000ull) {
        once_log(g, "badread:" + std::to_string(line) + ":" + std::to_string(addr),
                 "guest_read invalid addr=0x%llx len=%zu at line %d", static_cast<unsigned long long>(addr), n, line);
        if (n) std::memset(dst, 0, n);
        return;
    }
    guest_read_fast(addr, dst, n);
}
#define GREED(g, a, d, n) guest_read_logged(g, __LINE__, (a), (d), (n))
// Append n bytes copied straight from guest memory into the batch blob (one copy instead of guest->scratch->blob).
size_t add_guest_cat(GpuState& g, int cat, uint64_t addr, size_t n) {
    if (!n) return g.batch.blob.size();
    size_t off = 0;
    uint8_t* dst = g.batch.add_uninit(n, &off);
    guest_read_fast(addr, dst, n);
    g.batch.cat[cat] += n;
    return off;
}
size_t add_guest_cat_pad(GpuState& g, int cat, uint64_t addr, size_t want, size_t n) {
    size_t off = 0;
    uint8_t* dst = g.batch.add_uninit(n, &off);
    if (want) guest_read_fast(addr, dst, want);
    if (n > want) std::memset(dst + want, 0, n - want);
    g.batch.cat[cat] += n;
    return off;
}
// Compare guest memory with bytes already staged in the batch blob; if identical, the batch can reference the
// existing payload instead of appending another copy.  Guest bytes are re-read on every call, so a CPU update between
// draws is still observed (the cache entry is refreshed with a new blob offset).
bool guest_matches_blob(GpuState& g, uint64_t addr, size_t off, size_t n) {
    // Compare in place against the guest chunks (no scratch copy of the uniform range).
    return guest_equals_mem(addr, g.batch.blob.data() + off, n);
}
size_t add_guest_cat_cached(GpuState& g, int cat, uint64_t addr, size_t want, size_t n) {
    const bool cacheable = n > 0 && n <= 65536;
    g.dedupe_total += n;
    auto it = g.guest_dedupe.end();
    if (cacheable) {
        const BatchDedupeKey key{addr, want, n, 0};
        it = g.guest_dedupe.find(key);
        if (it != g.guest_dedupe.end() && it->second.second == n && guest_matches_blob(g, addr, it->second.first, want)) {
            g.dedupe_saved += n;
            return it->second.first;
        }
        const size_t off = add_guest_cat_pad(g, cat, addr, want, n);
        if (it != g.guest_dedupe.end()) it->second = {off, static_cast<uint32_t>(n)};
        else g.guest_dedupe.emplace(key, std::make_pair(off, static_cast<uint32_t>(n)));
        return off;
    }
    return add_guest_cat_pad(g, cat, addr, want, n);
}
size_t add_host_cat_cached(GpuState& g, int cat, const void* p, size_t n) {
    const bool cacheable = p && n > 0 && n <= 65536;
    g.dedupe_total += n;
    if (cacheable) {
        const BatchDedupeKey key{reinterpret_cast<uint64_t>(p), n, 0, 0};
        auto it = g.host_dedupe.find(key);
        if (it != g.host_dedupe.end() && it->second.second == n && nx_bytes_eq(g.batch.blob.data() + it->second.first, p, n)) {
            g.dedupe_saved += n;
            return it->second.first;
        }
        const size_t off = g.batch.add_cat(cat, p, n);
        if (it != g.host_dedupe.end()) it->second = {off, static_cast<uint32_t>(n)};
        else g.host_dedupe.emplace(key, std::make_pair(off, static_cast<uint32_t>(n)));
        return off;
    }
    return g.batch.add_cat(cat, p, n);
}
void guest_write_logged(GpuState& g, int line, uint64_t addr, const void* src, size_t n) {
    if (addr < 0x100000000ull) {
        once_log(g, "badwrite:" + std::to_string(line) + ":" + std::to_string(addr),
                 "guest_write invalid addr=0x%llx len=%zu at line %d", static_cast<unsigned long long>(addr), n, line);
        return;
    }
    guest_write_fast(addr, src, n);
}
#define GWRITE(g, a, s, n) guest_write_logged(g, __LINE__, (a), (s), (n))

// Apply small persistent storage-buffer readbacks published by the page into guest memory + shadow snapshots.
// NOTE: asynchronous GPU->guest writeback is disabled for now (see buf_use_shadow): the guest frame thread runs ahead of the
// page, so a late readback could clobber the CPU's own clear of a histogram buffer.  Records are still drained so the ring
// never stalls if a page publishes them.
void poll_gpu_sync(GpuState& g) {
    const uint32_t written = __atomic_load_n(&g_gpu_sync.written, __ATOMIC_ACQUIRE);
    int guard = 0;
    while (g.gpu_sync_seen != written && guard++ < kGpuSyncSlots * 2) {
        const uint32_t next = g.gpu_sync_seen + 1;
        GpuSyncRecord& r = g_gpu_sync.rec[(next - 1) % kGpuSyncSlots];
        const uint32_t s = __atomic_load_n(&r.seq, __ATOMIC_ACQUIRE);
        if (s == 0) break;
        if (s != next) { g.gpu_sync_seen = (s > next) ? (s - 1) : next; continue; }
        const uint32_t sz = r.size;
        if (sz && sz <= kGpuSyncMax) {
            const uint64_t addr = static_cast<uint64_t>(r.addrLo) | (static_cast<uint64_t>(r.addrHi) << 32);
            if (addr >= 0x100000000ull) {
                char kb[48];
                std::snprintf(kb, sizeof kb, "0x%llx/%u", static_cast<unsigned long long>(addr), sz);
                if (const char* wb = getenv("NX_GPU_SYNC_WB"); wb && wb[0] == '1') {
                    nx_guest_write(addr, r.data, sz);
                    g.small_shadow[BufKey{addr, sz}].assign(r.data, r.data + sz);
                    g.gsync_applied++;
                    once_log(g, "gpusync:" + std::string(kb), "gpu sync: wrote %u bytes to guest %s (first u32=%u)", sz, kb,
                             sz >= 4 ? *reinterpret_cast<const uint32_t*>(r.data) : 0u);
                } else {
                    g.gsync_discarded++;
                    once_log(g, "gpusyncskip:" + std::string(kb), "gpu sync: discarding %u-byte readback for %s (first u32=%u)", sz, kb,
                             sz >= 4 ? *reinterpret_cast<const uint32_t*>(r.data) : 0u);
                }
            }
        }
        __atomic_store_n(&r.seq, 0u, __ATOMIC_RELEASE);
        g.gpu_sync_seen = next;
    }
}

// Coherent small persistent storage buffers (<= 1 KiB, e.g. the auto-exposure histogram written by compute): the guest CPU
// shares these NVN buffers with the GPU.  On the web backend the GPU has its own copy, so make each batch start from the
// guest CPU's current bytes (one small upload per batch), then let the GPU work on that copy across all binds/dispatches in
// the batch.  This guarantees guest-side clears/updates are always observed by the very next frame.
bool detail_stats_on();
static std::string storage_buf_key(uint64_t addr, uint32_t nbytes);

bool buf_use_shadow(GpuState& g, const BufKey& key, uint64_t addr, uint32_t n, bool& usedShadow) {
    usedShadow = false;
    g.buf_last_use[key] = g.presents.load(std::memory_order_relaxed);
    if (n > kGpuSyncMax) {
        if (g.gpu_buf_dirty.count(key)) { usedShadow = true; return false; }
        return true;
    }
    const bool dbgOn = detail_stats_on();
    auto it = g.small_shadow.find(key);
    auto touchShadow = [&]() {
        // Make the shadow hold the current guest bytes (one direct copy; no intermediate GREED scratch buffer).
        if (it == g.small_shadow.end()) it = g.small_shadow.emplace(key, std::vector<uint8_t>(n)).first;
        else if (it->second.size() != n) it->second.resize(n);
        if (addr >= 0x100000000ull) guest_read_fast(addr, it->second.data(), n);
        else std::memset(it->second.data(), 0, n);
        g.gpu_buf_dirty.erase(key);
    };
    const bool firstInBatch = !g.buf_batch_used.count(key);
    if (firstInBatch) g.buf_batch_used.insert(key);
    const bool hadShadow = it != g.small_shadow.end() && it->second.size() == n;
    bool same = hadShadow;
    if (hadShadow) {
        if (addr >= 0x100000000ull) same = guest_equals_mem(addr, it->second.data(), n);
        else {
            alignas(16) uint8_t zeros[64] = {};
            for (uint32_t off = 0; same && off < n; off += static_cast<uint32_t>(sizeof zeros)) {
                const uint32_t c = std::min<uint32_t>(n - off, static_cast<uint32_t>(sizeof zeros));
                same = std::memcmp(zeros, it->second.data() + off, c) == 0;
            }
        }
    }
    if (firstInBatch) {
        const bool changedByGuest = hadShadow && !same;
        if (dbgOn) {
            const std::string ks = storage_buf_key(addr, n);
            GpuState::SmallDbg& dbg = g.small_dbg[ks];
            dbg.first++;
            if (changedByGuest) dbg.guestchg++;
            uint8_t cur0b[4] = {}, prev0b[4] = {};
            if (n >= 4 && addr >= 0x100000000ull) guest_read_fast(addr, cur0b, 4);
            if (hadShadow && n >= 4) std::memcpy(prev0b, it->second.data(), 4);
            const uint32_t cur0 = n >= 4 ? *reinterpret_cast<const uint32_t*>(cur0b) : 0u;
            const uint32_t prev0 = n >= 4 ? *reinterpret_cast<const uint32_t*>(prev0b) : 0u;
            if (dbg.first == 1) once_log(g, "syncnew:" + ks, "small storage buffer %s: initial upload (%u bytes, first u32=%u)", ks.c_str(), n, cur0);
            else if (changedByGuest) once_log(g, "syncchg:" + ks, "small storage buffer %s: guest bytes changed (%u -> %u) -> upload from guest", ks.c_str(), prev0, cur0);
            dbg.prev0 = prev0; dbg.cur0 = cur0;
        }
        touchShadow();
        return true;
    }
    if (dbgOn) g.small_dbg[storage_buf_key(addr, n)].reuse++;
    if (!same) {
        // The guest CPU changed the bytes again while this batch was still being recorded: the CPU wins.
        if (dbgOn) g.small_dbg[storage_buf_key(addr, n)].midchg++;
        touchShadow();
        return true;
    }
    usedShadow = true;
    return false;
}

// A CPU/GPU-DMA write into a guest buffer range invalidates any persistent GPU copy that overlaps it.
void invalidate_gpu_buf_range(GpuState& g, uint64_t addr, uint64_t size) {
    if (!size) return;
    const uint64_t end = addr + size;
    for (auto it = g.gpu_buf_dirty.begin(); it != g.gpu_buf_dirty.end();) {
        const uint64_t a = it->addr, n = it->n;
        if (a < end && addr < a + n) {
            it = g.gpu_buf_dirty.erase(it);
            continue;
        }
        ++it;
    }
}

bool parse_u32_prefix(const std::string& s, size_t& p, uint32_t& out) {
    size_t q = p;
    uint64_t v = 0;
    bool any = false;
    while (q < s.size() && s[q] >= '0' && s[q] <= '9') { v = v * 10 + (s[q] - '0'); ++q; any = true; }
    if (!any) return false;
    if (q < s.size() && (s[q] == 'u' || s[q] == 'U')) ++q;
    p = q;
    out = static_cast<uint32_t>(v);
    return true;
}

void parse_wgsl_vars(const std::string& code, std::vector<WgslVar>& out) {
    size_t pos = 0;
    while ((pos = code.find("@group(", pos)) != std::string::npos) {
        size_t p = pos + 7;
        uint32_t group = 0, binding = 0;
        if (!parse_u32_prefix(code, p, group)) { ++pos; continue; }
        auto skipws = [&] {
            while (p < code.size() && (code[p] == ' ' || code[p] == '\t' || code[p] == '\n' || code[p] == '\r')) ++p;
        };
        skipws();
        if (p >= code.size() || code[p] != ')') { ++pos; continue; }
        ++p;
        skipws();
        if (code.compare(p, 8, "@binding") != 0) { ++pos; continue; }
        p += 8;
        skipws();
        if (p >= code.size() || code[p] != '(') { ++pos; continue; }
        ++p;
        if (!parse_u32_prefix(code, p, binding)) { ++pos; continue; }
        skipws();
        if (p >= code.size() || code[p] != ')') { ++pos; continue; }
        ++p; skipws();
        if (code.compare(p, 3, "var") != 0) { ++pos; continue; }
        p += 3;
        WgslVar v;
        v.group = group;
        v.binding = binding;
        if (p < code.size() && code[p] == '<') {
            size_t e = code.find('>', p);
            if (e == std::string::npos) { ++pos; continue; }
            v.space = code.substr(p + 1, e - p - 1);
            p = e + 1;
        }
        skipws();
        size_t name_begin = p;
        while (p < code.size() && (std::isalnum(static_cast<unsigned char>(code[p])) || code[p] == '_')) ++p;
        v.name = code.substr(name_begin, p - name_begin);
        skipws();
        if (p >= code.size() || code[p] != ':') { ++pos; continue; }
        ++p; skipws();
        size_t type_begin = p;
        while (p < code.size() && code[p] != ';') ++p;
        v.type = code.substr(type_begin, p - type_begin);
        while (!v.type.empty() && (v.type.back() == ' ' || v.type.back() == '\t' || v.type.back() == '\n' || v.type.back() == '\r'))
            v.type.pop_back();
        if (!v.name.empty() && !v.type.empty()) out.push_back(v);
        pos = p;
    }
}

std::string strip_ws_str(const std::string& s);

struct ShaderWgslInfo {
    bool parsed = false;
    std::vector<WgslVar> vars;
    std::vector<const DescriptorBinding*> matched;
    std::vector<uint8_t> loggedFlags;   // per var: bit0 log emitted, bit1 secondary log emitted
    bool rtScanned = false, usesRT = false;
    bool hoistScanned = false, hasHoist = false;
};

void classify_wgsl_var(WgslVar& v);
static bool wgsl_call_uses_var(const std::string& code, const char* fn, const std::string& var);

std::unordered_map<const ShaderInfo*, ShaderWgslInfo> g_wgsl_info;

ShaderWgslInfo& wgsl_info(GpuState& g, const ShaderInfo* si) {
    auto it = g_wgsl_info.find(si);
    if (it != g_wgsl_info.end() && it->second.parsed) return it->second;
    ShaderWgslInfo& info = g_wgsl_info[si];
    info.parsed = true;
    parse_wgsl_vars(si->wgsl, info.vars);
    const bool naga = si->wgsl.compare(0, 15, "// nxrt-naga-rt") == 0;
    for (const WgslVar& v : info.vars) {
        const DescriptorBinding* hit = nullptr;
        if (naga) {
            // Naga WGSL: uniform/storage/fixed-texture variables keep the SPIR-V (set, binding); opaque names.
            for (const DescriptorBinding& b : si->refl.bindings) {
                if (b.set == v.group && b.binding == v.binding) { hit = &b; break; }
            }
            if (!hit && (v.type == "sampler" || v.type == "sampler_comparison") && v.binding >= 700) {
                const uint32_t tb = 128u + (v.binding - 700u);
                for (const DescriptorBinding& b : si->refl.bindings) {
                    if (b.set == v.group && b.binding == tb &&
                        (b.type == DescriptorType::CombinedImageSampler || b.type == DescriptorType::SampledImage)) { hit = &b; break; }
                }
            }
        }
        if (!hit) {
            for (const DescriptorBinding& b : si->refl.bindings) {
                if (b.name.empty()) continue;
                if (b.name == v.name) {
                    if (b.used) { hit = &b; break; }
                    if (!hit) hit = &b;
                }
            }
        }
        if (!hit) {
            auto try_suffix = [&](const char* suf) -> const DescriptorBinding* {
                const size_t n = std::strlen(suf);
                if (v.name.size() > n && v.name.compare(v.name.size() - n, n, suf) == 0) {
                    const std::string base = v.name.substr(0, v.name.size() - n);
                    for (const DescriptorBinding& b : si->refl.bindings)
                        if (b.name == base &&
                            (b.type == DescriptorType::CombinedImageSampler || b.type == DescriptorType::SampledImage ||
                             b.type == DescriptorType::StorageImage))
                            return &b;
                }
                return nullptr;
            };
            if (v.type.compare(0, 8, "texture_") == 0) {
                hit = try_suffix("_image");
                if (!hit) hit = try_suffix("_texture");
                if (!hit) hit = try_suffix("_tex");
            } else if (v.type == "sampler" || v.type == "sampler_comparison") {
                hit = try_suffix("_sampler");
                if (!hit) hit = try_suffix("_smp");
            }
        }
        info.matched.push_back(hit);
        if (!hit && v.name != "nxrt_sids")
            once_log(g, "wgsl-unmatched:" + si->hash + ":" + v.name,
                     "WGSL binding %u:%u %s (%s) of stage %s has no reflection match", v.group, v.binding, v.name.c_str(),
                     v.type.c_str(), si->hash.c_str());
    }
    info.loggedFlags.assign(info.vars.size(), 0);
    for (WgslVar& v : info.vars) {
        classify_wgsl_var(v);
        if (v.kind == 6) v.usesTextureSample = wgsl_call_uses_var(si->wgsl, "textureSample", v.name);
    }
    return info;
}

int nxrt_sids_count(const ShaderInfo* si) {
    static std::unordered_map<const ShaderInfo*, int> cache;
    auto it = cache.find(si);
    if (it != cache.end()) return it->second;
    int n = 0;
    const size_t p = si->wgsl.find("// nxrt-sampler-sids ");
    if (p != std::string::npos && p < 64) n = std::atoi(si->wgsl.c_str() + p + 21);
    cache[si] = n;
    return n;
}

std::string view_dim_of_texture_type(const std::string& rawType) {
    std::string type = rawType;
    if (type.compare(0, 16, "texture_storage_") == 0) type = "texture_" + type.substr(16);
    if (type.find("texture_cube_array") != std::string::npos) return "cube-array";
    if (type.find("texture_cube") != std::string::npos) return "cube";
    if (type.find("texture_3d") != std::string::npos) return "3d";
    if (type.find("texture_2d_array") != std::string::npos) return "2d-array";
    if (type.find("texture_1d_array") != std::string::npos) return "1d-array";
    if (type.find("texture_1d") != std::string::npos) return "1d";
    return "2d";
}

bool texture_type_is_depth(const std::string& type) { return type.compare(0, 14, "texture_depth_") == 0; }

std::string wgsl_texture_scalar(const std::string& type) {
    if (type.find("<i32>") != std::string::npos) return "sint";
    if (type.find("<u32>") != std::string::npos) return "uint";
    return "float";
}

void classify_wgsl_var(WgslVar& v) {
    const std::string& ty = v.type;
    if (v.space == "uniform") v.kind = 1;
    else if (v.space.compare(0, 7, "storage") == 0) { v.kind = 2; v.rw = v.space.find("read_write") != std::string::npos; }
    else if (ty == "sampler") v.kind = 3;
    else if (ty == "sampler_comparison") v.kind = 4;
    else if (ty.compare(0, 16, "texture_storage_") == 0) {
        v.kind = 5;
        const size_t lt = ty.find('<');
        if (lt != std::string::npos) {
            const size_t gt = ty.find('>', lt);
            const std::string inner = ty.substr(lt + 1, gt == std::string::npos ? std::string::npos : gt - lt - 1);
            const size_t comma = inner.find(',');
            if (comma != std::string::npos) {
                v.stxFmt = inner.substr(0, comma);
                v.stxAcc = inner.substr(comma + 1);
                while (!v.stxFmt.empty() && v.stxFmt.back() == ' ') v.stxFmt.pop_back();
                while (!v.stxAcc.empty() && v.stxAcc.front() == ' ') v.stxAcc.erase(v.stxAcc.begin());
            } else v.stxFmt = inner;
        }
        v.dim = view_dim_of_texture_type(ty);
    } else if (ty.compare(0, 8, "texture_") == 0) {
        v.kind = 6;
        v.dim = view_dim_of_texture_type(ty);
        v.isDepth = texture_type_is_depth(ty);
        v.scalar = ty.find("<i32>") != std::string::npos ? 1 : (ty.find("<u32>") != std::string::npos ? 2 : 0);
        v.tyn = strip_ws_str(ty);
        v.isFloat32Tex = v.tyn.size() > 8 && v.tyn.compare(0, 8, "texture_") == 0 && v.tyn.compare(v.tyn.size() - 5, 5, "<f32>") == 0;
    }
    v.base = v.name;
    if (v.kind == 3 || v.kind == 4) {
        if (v.base.size() > 8 && v.base.compare(v.base.size() - 8, 8, "_sampler") == 0) v.base.resize(v.base.size() - 8);
        else if (v.base.size() > 4 && v.base.compare(v.base.size() - 4, 4, "_smp") == 0) v.base.resize(v.base.size() - 4);
    } else if (v.kind == 5 || v.kind == 6) {
        if (v.base.size() > 6 && v.base.compare(v.base.size() - 6, 6, "_image") == 0) v.base.resize(v.base.size() - 6);
        else if (v.base.size() > 8 && v.base.compare(v.base.size() - 8, 8, "_texture") == 0) v.base.resize(v.base.size() - 8);
        else if (v.base.size() > 4 && v.base.compare(v.base.size() - 4, 4, "_tex") == 0) v.base.resize(v.base.size() - 4);
    }
}

// ---- remote texture management ------------------------------------------------------------------------------------
int wgpu_fmt_class(const std::string& f) {
    if (f.find("depth") != std::string::npos || f.find("stencil") != std::string::npos) return 3;
    if (f.size() >= 4 && f.compare(f.size() - 4, 4, "uint") == 0) return 2;
    if (f.size() >= 4 && f.compare(f.size() - 4, 4, "sint") == 0) return 1;
    return 0;
}

bool wgpu_fmt_compressed(const std::string& f) {
    return f.compare(0, 2, "bc") == 0 || f.compare(0, 3, "etc") == 0 || f.compare(0, 4, "astc") == 0;
}

void flush_batch(GpuState& g);
void emit_table_texture(GpuState& g, Texture* t, bool contentDirty);

bool ensure_remote_tex_shape(GpuState& g, Texture* t, const std::string& fmt, uint32_t w, uint32_t h, uint32_t depthOrLayers,
                             uint32_t mips, bool is3d, bool depth, bool filterable, bool fullWanted) {
    if (wgpu_fmt_compressed(fmt)) {
        if ((w & 3u) || (h & 3u)) {   // non-block-aligned base: pad and keep only mip 0
            w = (w + 3u) & ~3u;
            h = (h + 3u) & ~3u;
            mips = 1;
        } else {
            // keep the block-aligned mip levels (down to 4x4) so minified samples stay filtered
            uint32_t keep = 0;
            for (uint32_t l = 0; l < mips; ++l) {
                const uint32_t lw = std::max(1u, w >> l), lh = std::max(1u, h >> l);
                if ((lw & 3u) || (lh & 3u)) break;
                keep = l + 1;
            }
            mips = std::max(1u, keep);
        }
    }
    RTex& rt = g.rtex[t->id];
    rt.owner = t;
    const bool wantFull = rt.created ? (rt.full || fullWanted) : fullWanted;
    if (rt.created && rt.format == fmt && rt.w == w && rt.h == h && rt.layers == depthOrLayers && rt.mips == mips &&
        rt.full == wantFull)
        return true;
    g.texGen.fetch_add(1, std::memory_order_relaxed);
    if (rt.created) {
        char det[256];
        std::snprintf(det, sizeof det, "tex %u changed: old fmt=%s %ux%u layers=%u mips=%u full=%d depth=%d -> new fmt=%s %ux%u layers=%u mips=%u full=%d is3d=%d fullWanted=%d depthArg=%d",
                      t->id, rt.format.c_str(), rt.w, rt.h, rt.layers, rt.mips, rt.full ? 1 : 0, rt.depth ? 1 : 0,
                      fmt.c_str(), w, h, depthOrLayers, mips, wantFull ? 1 : 0, is3d ? 1 : 0, fullWanted ? 1 : 0, depth ? 1 : 0);
        once_log(g, "texchg:" + std::to_string(t->id), "%s", det);
    }
    Batch& b = g.batch;
    b.open("tex");
    b.keyu("id", t->id);
    b.keyu("w", w);
    b.keyu("h", h);
    b.key("d").u(is3d ? depthOrLayers : 1);
    b.key("layers").u(is3d ? 1 : depthOrLayers);
    b.key("mips").u(mips);
    b.keys("fmt", fmt);
    b.key("dim").s(is3d ? "3d" : "2d");
    b.key("full").b(wantFull);
    b.close();
    rt.created = true;
    rt.failed = false;
    rt.format = fmt;
    rt.w = w;
    rt.h = h;
    rt.layers = depthOrLayers;   // always the layer/slice count: a 3D texture's slice count is still part of its shape
    rt.mips = mips;
    rt.depth = depth;
    rt.filterable = filterable;
    rt.full = wantFull;
    rt.texClass = wgpu_fmt_class(fmt);
    rt.touched = false;
    rt.uploadedOnce = false;
    return true;
}

RTex* ensure_remote_texture(GpuState& g, Texture* t, bool fullWanted) {
    if (!t) return nullptr;
    auto it = g.rtex.find(t->id);
    if (it != g.rtex.end()) {
        RTex& rt = it->second;
        if (rt.failed) return nullptr;
        // Steady-state fast path: same NVN texture description and the GPU texture already has the requested usage.
        if (rt.created && rt.srcFormat == t->b.format && rt.srcW == t->b.width && rt.srcH == t->b.height &&
            rt.srcLayers == t->layers && rt.srcLevels == t->levels &&
            rt.srcIs3d == (t->b.target == NVN_TEXTURE_TARGET_3D) && (rt.full || !fullWanted)) {
            rt.lastUse = g.presents.load(std::memory_order_relaxed);
            if (g.pool_skipped.count(t->id)) emit_table_texture(g, t, false);
            return &rt;
        }
    }
    const FormatInfo* fi = format_info(t->b.format);
    if (!fi) {
        once_log(g, "texfmtunknown:" + std::to_string(t->b.format), "texture %u: unknown NVN format %d; skipped", t->id, t->b.format);
        return nullptr;
    }
    FmtInfo wi = vk_to_wgpu(fi->vk);
    if (!wi.name && fi->vk_fallback != VK_FORMAT_UNDEFINED) wi = vk_to_wgpu(fi->vk_fallback);
    if (!wi.name) {
        once_log(g, "texfmt:" + std::to_string(t->b.format),
                 "texture format %s (NVN %d, id %u) has no WebGPU format; texture skipped", fi->name, t->b.format, t->id);
        RTex& rt = g.rtex[t->id];
        rt.failed = true;
        g.texGen.fetch_add(1, std::memory_order_relaxed);
        return nullptr;
    }
    uint32_t w = static_cast<uint32_t>(t->b.width > 0 ? t->b.width : 1);
    uint32_t h = static_cast<uint32_t>(t->b.height > 0 ? t->b.height : 1);
    bool is3d = t->b.target == NVN_TEXTURE_TARGET_3D;
    uint32_t layers = is3d ? static_cast<uint32_t>(t->b.depth > 0 ? t->b.depth : 1)
                           : static_cast<uint32_t>(t->layers > 0 ? t->layers : 1);
    uint32_t mips = static_cast<uint32_t>(t->levels > 0 ? t->levels : 1);
    if (mips > 16) mips = 16;
    bool depth = fi->aspect == kAspectDepth || fi->aspect == kAspectDepthStencil;
    ensure_remote_tex_shape(g, t, wi.name, w, h, layers, mips, is3d, depth, wi.filterable, fullWanted);
    RTex& rt = g.rtex[t->id];
    rt.srcFormat = t->b.format;
    rt.srcW = t->b.width;
    rt.srcH = t->b.height;
    rt.srcLayers = t->layers;
    rt.srcLevels = t->levels;
    rt.srcIs3d = is3d;
    rt.lastUse = g.presents.load(std::memory_order_relaxed);
    if (g.pool_skipped.count(t->id)) emit_table_texture(g, t, false);
    return &rt;
}

void upload_remote_texture(GpuState& g, Texture* t, RTex& rt, bool fullWanted = false) {
    if (rt.depth || rt.failed) return;
    rt.lastUse = g.presents.load(std::memory_order_relaxed);
    if (!t->mem && !t->vpool) return;
    // Nothing for the CPU to upload (render target in a CPU_NO_ACCESS pool, host-backed texture, ...): the WebGPU texture is
    // already zero-initialised, so keep the GPU image rather than copying guest storage bytes over it on first sample.
    if (!t->cpu_dirty.load(std::memory_order_relaxed)) {
        rt.uploadedOnce = true;
        return;
    }
    if (rt.uploadedOnce && !t->cpu_dirty.load(std::memory_order_relaxed)) return;
    if (reinterpret_cast<uint64_t>(t->mem) < 0x100000000ull) {
        once_log(g, "badmem:" + std::to_string(t->id), "texture %u mem pointer 0x%llx outside guest window; skipped",
                 t->id, static_cast<unsigned long long>(reinterpret_cast<uint64_t>(t->mem)));
        rt.failed = true;
        g.texGen.fetch_add(1, std::memory_order_relaxed);
        return;
    }
    TexCaps caps;
    caps.bc = true;
    caps.astc = false;
    caps.bc7_transcode = true;   // ASTC textures are transcoded to BC7 (or decoded to RGBA8) by prepare_texture
    {
        // The web runtime has no persistent filesystem cache: decode/transcode ASTC once into the GPU texture without
        // writing MEMFS cache files, and use the fast BC7 encoder preset (the wasm encoder is the portable C++ one).
        static const bool cfg_once = [] {
            nxrt::config_set("nvn", "bc7_cache", "");
            // ASTC is not sampleable on desktop WebGPU: decode once to RGBA8 on the CPU (fast, low wasm-heap use) unless the
            // ini asks for "fast" (BC7 transcode) or "high".
            if (nxrt::config_get_str("gfx", "astc_quality", "").empty()) nxrt::config_set("gfx", "astc_quality", "uncompressed");
            return true;
        }();
        (void)cfg_once;
    }
    PreparedTexture prep;
    if (!prepare_texture(*t, caps, prep)) {
        rt.failed = true;
        g.texGen.fetch_add(1, std::memory_order_relaxed);
        rt.uploadedOnce = true;
        once_log(g, "texprep:" + std::to_string(t->id), "texture %u (NVN fmt %d): prepare_texture failed: %s", t->id, t->b.format,
                 prep.error.c_str());
        return;
    }
    FmtInfo wi = vk_to_wgpu(prep.format);
    if (!wi.name) {
        rt.failed = true;
        g.texGen.fetch_add(1, std::memory_order_relaxed);
        rt.uploadedOnce = true;
        once_log(g, "texfmt2:" + std::to_string(t->b.format), "texture %u: prepared VkFormat %d (NVN fmt %d) has no WebGPU format",
                 t->id, static_cast<int>(prep.format), t->b.format);
        return;
    }
    bool is3d = t->b.target == NVN_TEXTURE_TARGET_3D;
    uint32_t w = static_cast<uint32_t>(t->b.width);
    uint32_t h = static_cast<uint32_t>(t->b.height);
    uint32_t layers = is3d ? static_cast<uint32_t>(t->b.depth > 0 ? t->b.depth : 1)
                           : static_cast<uint32_t>(prep.layers > 0 ? prep.layers : 1);
    uint32_t mips = prep.levels > 0 ? prep.levels : 1;
    // ASTC textures decoded to RGBA8 are stored as BC1 when the decoded level 0 is fully opaque: 4x less VRAM than RGBA8
    // (the web build has no GPU ASTC decoder; the page encodes the decoded RGBA8 levels to BC1 in a compute shader).
    // Alpha-tested textures, non-2D/array textures and ones that may become render targets stay RGBA8.
    std::string fmt = wi.name;
    bool bc1 = false;
    if (prep.transcoded && (wi.name == "rgba8unorm" || wi.name == "rgba8unorm-srgb") &&
        t->b.target == NVN_TEXTURE_TARGET_2D && !is3d && layers == 1 && !prep.provisional && !prep.compact &&
        !rt.full && !fullWanted && prep.block_bytes == 4 && !prep.level.empty() &&
        t->b.width > 0 && t->b.height > 0 && (t->b.width & 3) == 0 && (t->b.height & 3) == 0 &&
        static_cast<uint64_t>(t->b.width) * static_cast<uint64_t>(t->b.height) >= 65536ull) {
        const PreparedLevel& l0 = prep.level[0];
        const uint64_t n = static_cast<uint64_t>(l0.width) * l0.height;
        if (l0.row_blocks == l0.width && l0.width > 0 && l0.height > 0 && n > 0 &&
            l0.offset + n * 4 <= prep.data.size() && l0.size >= n * 4) {
            bool opaque = true;
            const uint8_t* p = prep.data.data() + l0.offset;
            for (uint64_t i = 0; i < n; ++i) {
                if (p[i * 4 + 3] != 0xFF) { opaque = false; break; }
            }
            if (opaque) {
                bc1 = true;
                fmt = wi.name == "rgba8unorm-srgb" ? "bc1-rgba-unorm-srgb" : "bc1-rgba-unorm";
            }
        }
    }
    ensure_remote_tex_shape(g, t, fmt, w, h, layers, mips, is3d, false, wi.filterable, rt.full || fullWanted);
    rt.srcFormat = t->b.format;
    rt.srcW = t->b.width;
    rt.srcH = t->b.height;
    rt.srcLayers = t->layers;
    rt.srcLevels = t->levels;
    rt.srcIs3d = is3d;
    Batch& b = g.batch;
    size_t sent = 0;
    for (uint32_t i = 0; i < prep.levels && i < prep.level.size(); ++i) {
        if (i >= rt.mips) break;
        const PreparedLevel& lv = prep.level[i];
        if (lv.size == 0 || lv.offset > prep.data.size() || lv.offset + lv.size > prep.data.size()) continue;
        const uint32_t rows = static_cast<uint32_t>((lv.height + prep.block_h - 1) / prep.block_h);
        const uint64_t bpr = static_cast<uint64_t>(lv.row_blocks) * prep.block_bytes;
        if (g.blobSafeFlush && g.batch.cmds > 0 && g.batch.blob.size() + lv.size > kBatchFlushBytes) flush_batch(g);
        const size_t off = b.add_cat(0, prep.data.data() + lv.offset, static_cast<size_t>(lv.size));
        b.open("upload");
        b.keyu("id", t->id);
        b.keyu("mip", i);
        b.keyu("w", lv.width);
        b.keyu("h", lv.height);
        b.keyu("layers", prep.layers > 0 ? prep.layers : 1);
        b.keyu("d", lv.depth);
        b.key("bpr").u(static_cast<uint32_t>(bpr));
        b.keyu("rpi", rows);
        if (bc1) b.keyb("bc1", true);
        b.key("off").u(static_cast<uint32_t>(off));
        b.key("len").u(static_cast<uint32_t>(lv.size));
        b.close();
        sent += static_cast<size_t>(lv.size);
    }
    rt.uploadedOnce = true;
    rt.touched = true;
    ++g.st.uploads;
    g.st.uploadBytes += sent;
    once_log(g, "upl:" + std::to_string(t->id),
             "UPLOAD id=%u nvnfmt=%d wgslfmt=%s w=%u h=%u layers=%u mips=%u full=%d bytes=%zu",
             t->id, t->b.format, rt.format.c_str(), t->b.width, t->b.height, t->b.depth > 0 ? t->b.depth : t->layers, t->levels, rt.full ? 1 : 0, sent);
    t->cpu_dirty.store(false, std::memory_order_relaxed);
}

void emit_table_texture(GpuState& g, Texture* t, bool contentDirty);

RTex* remote_texture_for_use(GpuState& g, Texture* t, bool allowUpload, bool fullWanted = false) {
    if (!t) return nullptr;
    auto afterUse = [&](RTex* r) -> RTex* {
        if (r && g.pool_skipped.erase(t->id)) emit_table_texture(g, t, false);
        return r;
    };
    auto it = g.rtex.find(t->id);
    if (it != g.rtex.end()) {
        RTex& rt = it->second;
        if (rt.failed) return nullptr;
        if (rt.created && rt.srcFormat == t->b.format && rt.srcW == t->b.width && rt.srcH == t->b.height &&
            rt.srcLayers == t->layers && rt.srcLevels == t->levels &&
            rt.srcIs3d == (t->b.target == NVN_TEXTURE_TARGET_3D) && (rt.full || !fullWanted) &&
            !t->cpu_dirty.load(std::memory_order_relaxed)) {
            rt.lastUse = g.presents.load(std::memory_order_relaxed);
            return afterUse(&rt);
        }
    }
    if (const FormatInfo* fi = format_info(t->b.format)) {
        if (fi->astc) {
            // ASTC is not sampleable in desktop WebGPU: transcode to BC7 (or decode to RGBA8) in prepare_texture and create the
            // GPU texture from the prepared format in upload_remote_texture.
            if (!allowUpload) return nullptr;
            RTex& art = g.rtex[t->id];
            if (!art.created || (fullWanted && !art.full) || t->cpu_dirty.load(std::memory_order_relaxed))
                upload_remote_texture(g, t, art, fullWanted);
            else art.lastUse = g.presents.load(std::memory_order_relaxed);
            return afterUse(art.failed ? nullptr : &art);
        }
    }
    RTex* rt = ensure_remote_texture(g, t, fullWanted);
    if (!rt) return nullptr;
    if (allowUpload) upload_remote_texture(g, t, *rt);
    return afterUse(rt);
}

// ---- clear helpers -------------------------------------------------------------------------------------------------
template <class P>
void decode_clear_color(const P& p, ClearState& out) {
    out.has = true;
    out.mask = p.mask;
    out.kind = static_cast<int>(p.kind);
    if (p.kind == 0) {
        std::memcpy(out.color, p.value, sizeof out.color);
    } else if (p.kind == 1) {
        for (int i = 0; i < 4; ++i) {
            int32_t iv = 0;
            std::memcpy(&iv, &p.value[i], 4);
            out.color[i] = static_cast<float>(iv);
        }
    } else {
        for (int i = 0; i < 4; ++i) out.color[i] = static_cast<float>(p.value[i]);
    }
}

void note_clear(GpuState& g, Texture* t, ClearState cs, const char* why) {
    if (!t) return;
    g.clears.fetch_add(1, std::memory_order_relaxed);
    cs.serial = g.serial.load(std::memory_order_relaxed);
    g.clear_by_texture[t] = cs;
    static std::atomic<uint32_t> logged{0};
    if (logged.fetch_add(1, std::memory_order_relaxed) < 10) {
        const char* fn = t->fmt && t->fmt->name ? t->fmt->name : "?";
        NXLOG_I(kTag, "%s: clear %s (id %u, %dx%d, fmt %s[%d]) rgba(%.4f, %.4f, %.4f, %.4f) mask 0x%x kind %d", why,
                t->is_display ? "display texture" : "texture", t->id, t->b.width, t->b.height, fn, t->b.format, cs.color[0],
                cs.color[1], cs.color[2], cs.color[3], cs.mask, cs.kind);
    }
}

void emit_color_clear(GpuState& g, uint32_t id, uint32_t mip, uint32_t layer, uint32_t layers, const float rgba[4]) {
    Batch& b = g.batch;
    b.open("clearc");
    b.keyu("id", id);
    b.keyu("mip", mip);
    b.keyu("layer", layer);
    b.keyu("layers", layers);
    b.keyf("r", rgba[0]);
    b.keyf("g", rgba[1]);
    b.keyf("b", rgba[2]);
    b.keyf("a", rgba[3]);
    b.close();
    if (id) g.rtex[id].touched = true;
}

void emit_depth_clear(GpuState& g, uint32_t id, uint32_t mip, uint32_t layer, uint32_t layers, float depth, bool hasDepth,
                      uint32_t stencil, bool hasStencil) {
    Batch& b = g.batch;
    b.open("cleard");
    b.keyu("id", id);
    b.keyu("mip", mip);
    b.keyu("layer", layer);
    b.keyu("layers", layers);
    b.keyf("depth", depth);
    b.keyu("stencil", stencil);
    b.keyb("hd", hasDepth);
    b.keyb("hs", hasStencil);
    b.close();
    if (id) g.rtex[id].touched = true;
}

void emit_sampler(Batch& b, const SamplerInfo& s) {
    b.js += '[';
    const bool linear = s.min_filter == NVN_MIN_FILTER_LINEAR || s.min_filter == NVN_MIN_FILTER_LINEAR_MIPMAP_NEAREST ||
                        s.min_filter == NVN_MIN_FILTER_LINEAR_MIPMAP_LINEAR;
    b.s(linear ? "linear" : "nearest");
    b.raw(",");
    b.s(s.mag_filter == NVN_MAG_FILTER_LINEAR ? "linear" : "nearest");
    b.raw(",");
    const bool mipLinear = s.min_filter == NVN_MIN_FILTER_NEAREST_MIPMAP_LINEAR || s.min_filter == NVN_MIN_FILTER_LINEAR_MIPMAP_LINEAR;
    b.s(mipLinear ? "linear" : "nearest");
    b.raw(",");
    auto wrap = [](int w) -> const char* {
        switch (w) {
        case NVN_WRAP_MODE_REPEAT: return "repeat";
        case NVN_WRAP_MODE_MIRRORED_REPEAT: return "mirror-repeat";
        default: return "clamp-to-edge";
        }
    };
    b.s(wrap(s.wrap_s));
    b.raw(",");
    b.s(wrap(s.wrap_t));
    b.raw(",");
    b.s(wrap(s.wrap_r));
    b.raw(",");
    b.f(s.lod_min < 0 ? 0 : s.lod_min);
    b.raw(",");
    b.f(s.lod_max > 32 ? 32 : (s.lod_max < 0 ? 0 : s.lod_max));
    b.raw(",");
    double aniso = s.max_anisotropy;
    if (!(aniso >= 1.0)) aniso = 1.0;
    if (aniso > 16.0) aniso = 16.0;
    b.f(aniso);
    b.raw(",");
    const char* cmp = "none";
    if (s.compare_mode == NVN_COMPARE_MODE_COMPARE_R_TO_TEXTURE) {
        switch (s.compare_func) {
        case NVN_COMPARE_FUNC_NEVER: cmp = "never"; break;
        case NVN_COMPARE_FUNC_LESS: cmp = "less"; break;
        case NVN_COMPARE_FUNC_EQUAL: cmp = "equal"; break;
        case NVN_COMPARE_FUNC_LEQUAL: cmp = "less-equal"; break;
        case NVN_COMPARE_FUNC_GREATER: cmp = "greater"; break;
        case NVN_COMPARE_FUNC_NOTEQUAL: cmp = "not-equal"; break;
        case NVN_COMPARE_FUNC_GEQUAL: cmp = "greater-equal"; break;
        default: cmp = "always"; break;
        }
    }
    b.s(cmp);
    b.raw("]");
}

struct Frag {
    std::string s;
    bool first = true;
    Frag& key(const char* k) {
        if (!first) s += ',';
        first = false;
        s += '"';
        s += k;
        s += "\":";
        return *this;
    }
    Frag& str(const char* k, const std::string& v) { key(k); json_escape(s, v); return *this; }
    Frag& num(const char* k, long long v) { key(k); s += std::to_string(v); return *this; }
    Frag& fl(const char* k, double v) {
        key(k);
        if (!std::isfinite(v)) v = 0;
        char b[48];
        std::snprintf(b, sizeof b, "%.9g", v);
        s += b;
        return *this;
    }
    Frag& boolean(const char* k, bool v) { key(k); s += v ? "true" : "false"; return *this; }
    std::string done() const { return "{" + s + "}"; }
};

// Append one JSON object field at a time; fields are formatted into a small stack buffer and appended in one
// std::string::append (the previous version did 4-7 operator+= calls per field; JObj::num was 1.4% of the battle-map
// main worker wall on the compute-dispatch path).  Caller emits the enclosing braces.
struct JObj {
    std::string& s;
    bool first = true;
    char buf[1024];
    char* p = buf;
    explicit JObj(std::string& out) : s(out) {}
    JObj(const JObj&) = delete;
    JObj& operator=(const JObj&) = delete;
    ~JObj() { if (p != buf) s.append(buf, static_cast<size_t>(p - buf)); }
    void flushIfNeeded(size_t need) {
        if (static_cast<size_t>(p - buf) + need > sizeof buf) {
            s.append(buf, static_cast<size_t>(p - buf));
            p = buf;
        }
    }
    void key(const char* k, size_t kn) {
        if (!first) *p++ = ',';
        first = false;
        *p++ = '"';
        std::memcpy(p, k, kn); p += kn;
        *p++ = '"'; *p++ = ':';
    }
    JObj& num(const char* k, long long v) {
        const size_t kn = std::strlen(k);
        flushIfNeeded(kn + 32);
        key(k, kn);
        uint64_t u;
        if (v < 0) { *p++ = '-'; u = static_cast<uint64_t>(-(v + 1)) + 1ull; } else u = static_cast<uint64_t>(v);
        char t[24]; char* q = t + sizeof t;
        do { *--q = static_cast<char>('0' + (u % 10)); u /= 10; } while (u);
        const size_t l = static_cast<size_t>(t + sizeof t - q);
        std::memcpy(p, q, l); p += l;
        return *this;
    }
    JObj& str(const char* k, const char* v) {
        const size_t kn = std::strlen(k), vn = std::strlen(v);
        flushIfNeeded(kn + vn + 16);
        key(k, kn);
        *p++ = '"'; std::memcpy(p, v, vn); p += vn; *p++ = '"';
        return *this;
    }
    JObj& boolean(const char* k, bool v) {
        const size_t kn = std::strlen(k);
        flushIfNeeded(kn + 16);
        key(k, kn);
        if (v) { std::memcpy(p, "true", 4); p += 4; } else { std::memcpy(p, "false", 5); p += 5; }
        return *this;
    }
};
// Format the compact compute binding-layout records into the layout JSON array body (only called on a compute pipeline
// variant miss; hits skip this text entirely).
void emit_compute_layout_json(std::string& out, const std::vector<CompLayEnt>& ents) {
    out.clear();
    for (const CompLayEnt& e : ents) {
        if (!out.empty()) out += ',';
        out += '{';
        {
            JObj o(out);
            if (e.kind == 0) {
                const bool uniConv = (e.flags & 1) != 0;
                o.num("g", e.g).num("b", e.b).str("k", uniConv ? "s" : "u");
                if (uniConv) o.boolean("ro", true);
                o.num("vis", 4);
            } else if (e.kind == 1) {
                o.num("g", e.g).num("b", e.b).str("k", "s").boolean("ro", (e.flags & 1) != 0).num("vis", 4);
            } else if (e.kind == 2) {
                o.num("g", e.g).num("b", e.b).str("k", "sm").boolean("cmp", (e.flags & 1) != 0)
                    .boolean("nf", (e.flags & 2) != 0).num("vis", 4);
            } else if (e.kind == 3) {
                o.num("g", e.g).num("b", e.b).str("k", "stx").str("fmt", e.s1).str("acc", e.s2).str("dim", e.s3).num("vis", 4);
            } else {
                o.num("g", e.g).num("b", e.b).str("k", "t").str("st", e.s1).str("dim", e.s2).num("vis", 4);
            }
        }
        out += '}';
    }
}
void emit_sampler_str(std::string& out, const SamplerInfo& s) {
    out += '[';
    const bool linear = s.min_filter == NVN_MIN_FILTER_LINEAR || s.min_filter == NVN_MIN_FILTER_LINEAR_MIPMAP_NEAREST ||
                        s.min_filter == NVN_MIN_FILTER_LINEAR_MIPMAP_LINEAR;
    out += linear ? "\"linear\"" : "\"nearest\"";
    out += ',';
    out += s.mag_filter == NVN_MAG_FILTER_LINEAR ? "\"linear\"" : "\"nearest\"";
    out += ',';
    const bool mipLinear = s.min_filter == NVN_MIN_FILTER_NEAREST_MIPMAP_LINEAR || s.min_filter == NVN_MIN_FILTER_LINEAR_MIPMAP_LINEAR;
    out += mipLinear ? "\"linear\"" : "\"nearest\"";
    out += ',';
    auto wrap = [](int w) -> const char* {
        switch (w) {
        case NVN_WRAP_MODE_REPEAT: return "\"repeat\"";
        case NVN_WRAP_MODE_MIRRORED_REPEAT: return "\"mirror-repeat\"";
        default: return "\"clamp-to-edge\"";
        }
    };
    out += wrap(s.wrap_s); out += ',';
    out += wrap(s.wrap_t); out += ',';
    out += wrap(s.wrap_r); out += ',';
    {
        char b[48];
        const double lodMin = s.lod_min < 0 ? 0 : s.lod_min;
        const double lodMax = s.lod_max > 32 ? 32 : (s.lod_max < 0 ? 0 : s.lod_max);
        double aniso = s.max_anisotropy;
        if (!(aniso >= 1.0)) aniso = 1.0;
        if (aniso > 16.0) aniso = 16.0;
        std::snprintf(b, sizeof b, "%.9g,%.9g,%.9g,", lodMin, lodMax, aniso);
        out += b;
    }
    const char* cmp = "\"none\"";
    if (s.compare_mode == NVN_COMPARE_MODE_COMPARE_R_TO_TEXTURE) {
        switch (s.compare_func) {
        case NVN_COMPARE_FUNC_NEVER: cmp = "\"never\""; break;
        case NVN_COMPARE_FUNC_LESS: cmp = "\"less\""; break;
        case NVN_COMPARE_FUNC_EQUAL: cmp = "\"equal\""; break;
        case NVN_COMPARE_FUNC_LEQUAL: cmp = "\"less-equal\""; break;
        case NVN_COMPARE_FUNC_GREATER: cmp = "\"greater\""; break;
        case NVN_COMPARE_FUNC_NOTEQUAL: cmp = "\"not-equal\""; break;
        case NVN_COMPARE_FUNC_GEQUAL: cmp = "\"greater-equal\""; break;
        default: cmp = "\"always\""; break;
        }
    }
    out += cmp;
    out += ']';
}

// Interned sampler definitions: each unique sampler tuple is emitted once as a `samp` command in the batch stream
// (before the first draw/dispatch that uses it) and bindings carry a small numeric id instead of repeating the ~100-byte
// sampler JSON array on every binding of every draw (~1 MB of batch JSON per frame in the dense 3D scene).
uint32_t sampler_id_for(GpuState& g, const SamplerInfo& s) {
    uint64_t h = 1469598103934665603ull;
    auto mix = [&](uint64_t v) { h = (h ^ v) * 1099511628211ull; };
    mix(static_cast<uint64_t>(static_cast<uint32_t>(s.mag_filter)));
    mix(static_cast<uint64_t>(static_cast<uint32_t>(s.min_filter)));
    mix(static_cast<uint64_t>(static_cast<uint32_t>(s.wrap_s)));
    mix(static_cast<uint64_t>(static_cast<uint32_t>(s.wrap_t)));
    mix(static_cast<uint64_t>(static_cast<uint32_t>(s.wrap_r)));
    mix(static_cast<uint64_t>(static_cast<uint32_t>(s.compare_mode)));
    mix(static_cast<uint64_t>(static_cast<uint32_t>(s.compare_func)));
    { float f = s.lod_min; uint32_t u; std::memcpy(&u, &f, 4); mix(u); }
    { float f = s.lod_max; uint32_t u; std::memcpy(&u, &f, 4); mix(u); }
    { float f = s.max_anisotropy; uint32_t u; std::memcpy(&u, &f, 4); mix(u); }
    for (const auto& e : g.smp_json_cache) if (e.hash == h) return e.id;
    GpuState::SmpJsonEnt ent; ent.hash = h; ent.id = ++g.smp_next_id;
    emit_sampler_str(ent.json, s);
    if (g.smp_json_cache.size() >= 512) g.smp_json_cache.clear();
    g.smp_json_cache.push_back(std::move(ent));
    const GpuState::SmpJsonEnt& stored = g.smp_json_cache.back();
    Batch& b = g.batch;
    b.open("samp");
    b.keyu("id", stored.id);
    b.k("sm"); b.js += stored.json;
    b.close();
    return stored.id;
}

struct DrawInput {
    bool indexed = false;
    uint32_t mode = 0, count = 0, instances = 0, base_instance = 0, first = 0;
    uint32_t index_type = 0;
    uint64_t index_address = 0;
    int32_t base_vertex = 0;
};

struct TexHandleRes {
    Ref<Texture> hold;
    TextureViewInfo view;
    bool has_view = false;
    SamplerInfo smp;
    bool has_smp = false;
    uint32_t sid = 0;
    bool has_tex = false;
};

int stage_id_of(ShaderStage s) {
    switch (s) {
    case ShaderStage::Vertex: return 0;
    case ShaderStage::Fragment: return 1;
    case ShaderStage::Compute: return 5;
    default: return 0;
    }
}

const char* compare_name(int v) {
    switch (v) {
    case NVN_COMPARE_FUNC_NEVER: return "never";
    case NVN_COMPARE_FUNC_LESS: return "less";
    case NVN_COMPARE_FUNC_EQUAL: return "equal";
    case NVN_COMPARE_FUNC_LEQUAL: return "less-equal";
    case NVN_COMPARE_FUNC_GREATER: return "greater";
    case NVN_COMPARE_FUNC_NOTEQUAL: return "not-equal";
    case NVN_COMPARE_FUNC_GEQUAL: return "greater-equal";
    case NVN_COMPARE_FUNC_ALWAYS: return "always";
    default: return "always";
    }
}

const char* stencil_op_name(int v) {
    switch (v) {
    case NVN_STENCIL_OP_KEEP: return "keep";
    case NVN_STENCIL_OP_ZERO: return "zero";
    case NVN_STENCIL_OP_REPLACE: return "replace";
    case NVN_STENCIL_OP_INCR: return "increment-clamp";
    case NVN_STENCIL_OP_DECR: return "decrement-clamp";
    case NVN_STENCIL_OP_INVERT: return "invert";
    case NVN_STENCIL_OP_INCR_WRAP: return "increment-wrap";
    case NVN_STENCIL_OP_DECR_WRAP: return "decrement-wrap";
    default: return "keep";
    }
}

void resolve_tex_handle(GpuState& g, int stageId, const DescriptorBinding& rb, TexHandleRes& out) {
    uint64_t handle = 0;
    switch (rb.nvn.source) {
    case NvnSource::SamplerBinding: {
        const int idx = rb.nvn.index;
        if (stageId >= 0 && stageId < 6 && idx >= 0 && idx < 64) handle = g.tex[stageId][idx];
        break;
    }
    case NvnSource::HandleInUniform: {
        const int bank = rb.nvn.bank - 3;
        const int word = rb.nvn.word;
        if (stageId >= 0 && stageId < 6 && bank >= 0 && bank < 16 && word >= 0) {
            const BufRange& u = g.ubo[stageId][bank];
            if (u.addr && static_cast<uint64_t>(word + 1) * 4 <= u.size) {
                uint32_t w = 0;
                GREED(g, u.addr + static_cast<uint64_t>(word) * 4, &w, 4);
                handle = w;
            }
        }
        break;
    }
    case NvnSource::ImageBinding: {
        const int idx = rb.nvn.index;
        if (stageId >= 0 && stageId < 6 && idx >= 0 && idx < 16) handle = g.img[stageId][idx];
        break;
    }
    default: break;
    }
    const uint32_t tid = handle_texture_id(handle), sid = handle_sampler_id(handle);
    out.sid = sid;
    if (g.tpool) {
        std::shared_lock<std::shared_mutex> lk(g.tpool->lock);
        if (tid < static_cast<uint32_t>(g.tpool->count) && tid < g.tpool->entries.size()) {
            const TexturePool::Entry& e = g.tpool->entries[tid];
            if (e.used && e.tex) {
                out.hold = Ref<Texture>::share(e.tex.get());
                out.view = e.view;
                out.has_view = e.has_view;
                out.has_tex = true;
                // Mark the sampled texture as used by the current draw/dispatch: table-sampled textures are resolved here
                // (the nxrt_sids loop / bindable texture path), so idle eviction can tell live pool textures from old ones.
                auto rit = g.rtex.find(e.tex->id);
                if (rit != g.rtex.end()) rit->second.lastUse = g.presents.load(std::memory_order_relaxed);
            }
        }
    }
    if (sid != 0 && g.spool) {
        std::shared_lock<std::shared_mutex> lk(g.spool->lock);
        if (sid < static_cast<uint32_t>(g.spool->count) && sid < g.spool->entries.size() && sid < g.spool->used.size() &&
            g.spool->used[sid]) {
            out.smp = g.spool->entries[sid];
            out.has_smp = true;
        }
    }
}

// Raw handle only (same sources as resolve_tex_handle, without pool lookups): key of the per-binding bind caches.
bool raw_tex_handle(GpuState& g, int stageId, const DescriptorBinding& rb, uint64_t& handle) {
    handle = 0;
    switch (rb.nvn.source) {
    case NvnSource::SamplerBinding: {
        const int idx = rb.nvn.index;
        if (stageId >= 0 && stageId < 6 && idx >= 0 && idx < 64) handle = g.tex[stageId][idx];
        return true;
    }
    case NvnSource::HandleInUniform: {
        const int bank = rb.nvn.bank - 3;
        const int word = rb.nvn.word;
        if (stageId >= 0 && stageId < 6 && bank >= 0 && bank < 16 && word >= 0) {
            const BufRange& u = g.ubo[stageId][bank];
            if (u.addr && static_cast<uint64_t>(word + 1) * 4 <= u.size) {
                uint32_t w = 0;
                GREED(g, u.addr + static_cast<uint64_t>(word) * 4, &w, 4);
                handle = w;
            }
        }
        return true;
    }
    case NvnSource::ImageBinding: {
        const int idx = rb.nvn.index;
        if (stageId >= 0 && stageId < 6 && idx >= 0 && idx < 16) handle = g.img[stageId][idx];
        return true;
    }
    default: return false;
    }
}

std::vector<uint32_t> convert_prim_indices(int conv, const std::vector<uint32_t>& in) {
    std::vector<uint32_t> out;
    const size_t n = in.size();
    switch (conv) {
    case 1:   // TRIANGLE_FAN / POLYGON
        for (size_t i = 1; i + 1 < n; ++i) {
            out.push_back(in[0]);
            out.push_back(in[i]);
            out.push_back(in[i + 1]);
        }
        break;
    case 2:   // QUADS
        for (size_t i = 0; i + 3 < n; i += 4) {
            out.push_back(in[i]); out.push_back(in[i + 1]); out.push_back(in[i + 2]);
            out.push_back(in[i]); out.push_back(in[i + 2]); out.push_back(in[i + 3]);
        }
        break;
    case 3:   // QUAD_STRIP
        for (size_t i = 0; i + 3 < n; i += 2) {
            out.push_back(in[i]); out.push_back(in[i + 1]); out.push_back(in[i + 2]);
            out.push_back(in[i + 2]); out.push_back(in[i + 1]); out.push_back(in[i + 3]);
        }
        break;
    case 4:   // LINE_LOOP
        out = in;
        if (!in.empty()) out.push_back(in[0]);
        break;
    default:
        out = in;
        break;
    }
    return out;
}

bool uniform_type_storage_safe(const ShaderInfo* si, const std::string& type);
bool wgsl_uses_resource_table(ShaderWgslInfo& wi, const ShaderInfo* si) {
    if (!wi.rtScanned) {
        wi.rtScanned = true;
        bool u = si->wgsl.find("getResource<") != std::string::npos;
        if (!u)
            for (const DescriptorBinding& b : si->refl.bindings)
                if (b.nvn.source == NvnSource::TexturePoolArray || b.nvn.source == NvnSource::SamplerPoolArray) { u = true; break; }
        wi.usesRT = u;
    }
    return wi.usesRT;
}
void build_bind_plan(GpuState& g, const ShaderInfo* vs, const ShaderInfo* fs, BindPlan& bp) {
    bp = BindPlan{};
    bp.vs = vs; bp.fs = fs;
    bp.vsHash = vs ? vs->hash : std::string(); bp.fsHash = fs ? fs->hash : std::string();
    for (const ShaderInfo* sh : {vs, fs}) {
        if (!sh) continue;
        ShaderWgslInfo& wi = wgsl_info(g, sh);
        if (wgsl_uses_resource_table(wi, sh)) bp.usesRT = true;
        if (!wi.hoistScanned) {
            wi.hoistScanned = true;
            wi.hasHoist = sh->wgsl.find("getResource<sampler>") != std::string::npos;
        }
        if (wi.hasHoist) bp.hasHoist = true;
    }
    auto add = [&](const ShaderInfo* sh, int stageId, int visBit) {
        if (!sh) return;
        const ShaderWgslInfo& wi = wgsl_info(g, sh);
        for (size_t i = 0; i < wi.vars.size(); ++i) {
            const WgslVar& v = wi.vars[i];
            LBind lb;
            lb.g = v.group; lb.b = v.binding; lb.var = &v; lb.sh = sh; lb.stageId = stageId;
            lb.refl = wi.matched[i]; lb.vis = visBit; lb.loggedFlag = nullptr;
            bp.binds.push_back(lb);
        }
    };
    add(vs, 0, 1);
    add(fs, 1, 2);
    std::stable_sort(bp.binds.begin(), bp.binds.end(), [](const LBind& a, const LBind& b) {
        return a.g != b.g ? a.g < b.g : a.b < b.b;
    });
    size_t w = 0;
    for (size_t i = 0; i < bp.binds.size(); ++i) {
        if (w > 0 && bp.binds[w - 1].g == bp.binds[i].g && bp.binds[w - 1].b == bp.binds[i].b) {
            bp.binds[w - 1].vis |= bp.binds[i].vis;
            continue;
        }
        bp.binds[w++] = bp.binds[i];
    }
    bp.binds.resize(w);
    // Point each binding at its shader's logged flag vector (g_wgsl_info is stable after wgsl_info()).
    for (LBind& lb : bp.binds) {
        if (!lb.sh || !lb.var) continue;
        ShaderWgslInfo& si = g_wgsl_info[lb.sh];
        size_t idx = static_cast<size_t>(lb.var - si.vars.data());
        if (idx < si.loggedFlags.size()) lb.loggedFlag = &si.loggedFlags[idx];
    }
    // WebGPU allows 12 uniform buffers per shader stage: move overflowing ones to read-only storage.
    int cu[2] = {0, 0};
    for (const LBind& lb : bp.binds) {
        if (lb.var->kind != 1) continue;
        if (lb.vis & 1) ++cu[0];
        if (lb.vis & 2) ++cu[1];
    }
    auto converted = [&](const LBind& lb) {
        for (const BindUniConv& u : bp.uniConvs) if (u.g == lb.g && u.b == lb.b) return true;
        return false;
    };
    auto convert = [&](const LBind& lb, int bit) {
        if (!(lb.vis & bit) || lb.var->kind != 1 || converted(lb)) return false;
        bp.uniConvs.push_back({lb.g, lb.b});
        if (lb.vis & 1) --cu[0];
        if (lb.vis & 2) --cu[1];
        return true;
    };
    for (int st = 0; st < 2; ++st) {
        const int bit = 1 << st;
        for (const LBind& lb : bp.binds) {
            if (cu[st] <= 12) break;
            if ((lb.vis & bit) && lb.var->kind == 1 && lb.var->name == "nxrt_sids") convert(lb, bit);
        }
        for (int pass = 0; pass < 2 && cu[st] > 12; ++pass) {
            for (const LBind& lb : bp.binds) {
                if (cu[st] <= 12) break;
                if (!(lb.vis & bit) || lb.var->kind != 1) continue;
                if (pass == 0 && lb.vis != bit) continue;
                if (lb.refl && (lb.refl->nvn.source == NvnSource::SupportBuffer || lb.refl->nvn.source == NvnSource::DriverConstants)) continue;
                if (!uniform_type_storage_safe(lb.sh, lb.var->type)) continue;
                convert(lb, bit);
            }
        }
    }
    if (!bp.uniConvs.empty())
        once_log(g, "uconv:" + (vs ? vs->hash : std::string()) + ":" + (fs ? fs->hash : std::string()),
                 "uniform overflow: converted %zu binding(s) to storage-read for %s/%s (v=%d f=%d)",
                 bp.uniConvs.size(), vs ? vs->hash.c_str() : "", fs ? fs->hash.c_str() : "", cu[0], cu[1]);
    if (cu[0] > 12 || cu[1] > 12)
        once_log(g, "uconvfail:" + (vs ? vs->hash : std::string()) + ":" + (fs ? fs->hash : std::string()),
                 "uniform limit still exceeded for %s/%s (v=%d f=%d)", vs ? vs->hash.c_str() : "", fs ? fs->hash.c_str() : "", cu[0], cu[1]);
}

void skip_draw(GpuState& g, const std::string& reason) {
    ++g.st.skip_reasons[reason];
    static std::unordered_map<std::string, bool> logged;
    if (!logged[reason]) {
        logged[reason] = true;
        NXLOG_I(kTag, "draw skipped: %s (first time)", reason.c_str());
    }
}

const char* cull_name(int face) {
    switch (face) {
    case NVN_FACE_FRONT: return "front";
    case NVN_FACE_BACK: return "back";
    default: return "none";
    }
}

bool program_uses_resource_table(GpuState& g, const Program* prog) {
    if (!prog) return false;
    for (int k = 0; k < 2; ++k) {
        const ShaderInfo* si = prog->stage[k];
        if (!si) continue;
        ShaderWgslInfo& wi = g_wgsl_info[si];
        if (!wi.rtScanned) {
            wi.rtScanned = true;
            bool u = si->wgsl.find("getResource<") != std::string::npos;
            if (!u)
                for (const DescriptorBinding& b : si->refl.bindings)
                    if (b.nvn.source == NvnSource::TexturePoolArray || b.nvn.source == NvnSource::SamplerPoolArray) { u = true; break; }
            wi.usesRT = u;
        }
        if (wi.usesRT) return true;
    }
    return false;
}

void emit_table_texture(GpuState& g, Texture* t, bool contentDirty = false) {
    if (!t) return;
    g.pool_skipped.erase(t->id);
    RTex* rt = remote_texture_for_use(g, t, true, false);
    if (!rt) return;
    const char* dim = "2d";
    if (t->b.target == NVN_TEXTURE_TARGET_CUBEMAP || t->b.target == NVN_TEXTURE_TARGET_CUBEMAP_ARRAY) dim = "cube";
    else if (t->b.target == NVN_TEXTURE_TARGET_3D) dim = "3d";
    Batch& b = g.batch;
    b.open("tableTex");
    b.keyu("id", t->id);
    b.key("dim").s(dim);
    if (contentDirty) b.keyb("cp", true);   // render-target mirror needs a fresh copy; a plain pool re-registration does not
    b.close();
    ++g.prof_table_tex;
    g.table_textures[t->id] = t;
}

void emit_table_sampler(GpuState& g, uint32_t sid, const SamplerInfo& s) {
    Batch tmp;
    emit_sampler(tmp, s);
    Batch& b = g.batch;
    b.open("tableSmp");
    b.keyu("slot", 61440u + sid);
    b.key("smp").raw(tmp.js.c_str());
    b.close();
    ++g.prof_table_smp;
}

void sync_pools_for_table(GpuState& g) {
    const bool prevSafeFlush = g.blobSafeFlush;
    g.blobSafeFlush = true;   // called before a draw/dispatch records its own blob offsets: bulk table uploads may flush
    struct SafeFlushRestore { GpuState& g; bool v; ~SafeFlushRestore() { g.blobSafeFlush = v; } } safeRestore{g, prevSafeFlush};
    if (g.tpool) {
        TexturePool* tp = g.tpool.get();
        GpuState::PoolSyncState& ps = g.pool_sync[tp];
        ps.tp = tp;
        // Fast path: seq is bumped twice (odd/even) around every pool registration; an even unchanged seq means the
        // cached sync is current, so skip the shared_lock/unlock pair that was taken on every resource-table draw.
        const uint64_t seq = tp->seq.load(std::memory_order_acquire);
        const bool stable = ps.has_tpool && ps.t_uid == tp->uid && ps.t_seq == seq && (seq & 1u) == 0;
        if (!stable) {
        std::shared_lock<std::shared_mutex> lk(tp->lock);
        if (!ps.has_tpool || ps.t_uid != tp->uid) {
            ps.has_tpool = true;
            ps.t_uid = tp->uid;
            ps.t_ver = ~0ull;
        }
        if (ps.t_ver != tp->version) {
            auto full_scan = [&] {
                const int n = std::min<int>(tp->count, static_cast<int>(tp->entries.size()));
                int skipped = 0;
                for (int i = 0; i < n; ++i) {
                    const TexturePool::Entry& e = tp->entries[i];
                    if (!e.used || !e.tex) continue;
                    // A full pool rescan used to re-upload every texture ever registered in the pool, including ones
                    // evicted long ago (multi-GB load spikes). Textures with live GPU state are kept in sync; textures
                    // without it are uploaded on demand if the game binds or renders them again.
                    if (g.rtex.find(e.tex->id) == g.rtex.end()) { g.pool_skipped.insert(e.tex->id); ++skipped; continue; }
                    emit_table_texture(g, e.tex.get());
                }
                if (skipped > 64)
                    NXLOG_I(kTag, "pool full_scan: skipped %d textures without live GPU state", skipped);
            };
            if (ps.t_ver == ~0ull) {
                full_scan();
            } else {
                const uint64_t diff = tp->version - ps.t_ver;
                const uint64_t avail = tp->changes.size() >= ps.t_seen ? tp->changes.size() - ps.t_seen : 0;
                if (diff == avail && ps.t_seen <= tp->changes.size()) {
                    int emitted = 0, skipped = 0;
                    for (uint64_t k = ps.t_seen; k < tp->changes.size(); ++k) {
                        const uint32_t id = tp->changes[k];
                        if (id >= static_cast<uint32_t>(tp->count) || id >= tp->entries.size()) continue;
                        const TexturePool::Entry& e = tp->entries[id];
                        if (!e.used || !e.tex) continue;
                        // Do not upload a texture just because it sits in a pool registration burst: only keep entries that
                        // already have GPU state in the resource table; unused preloads stay out until something binds,
                        // renders or rewrites them.
                        if (g.rtex.find(e.tex->id) == g.rtex.end()) { g.pool_skipped.insert(e.tex->id); ++skipped; continue; }
                        emit_table_texture(g, e.tex.get()); ++emitted;
                    }
                    if (emitted > 128 || skipped > 128) NXLOG_I(kTag, "pool changes: emitted %d skipped %d textures", emitted, skipped);
                } else {
                    full_scan();
                }
            }
            ps.t_seen = tp->changes.size();
            ps.t_ver = tp->version;
        }
        ps.t_seq = tp->seq.load(std::memory_order_relaxed);
        }
    }
    if (g.spool) {
        SamplerPool* sp = g.spool.get();
        GpuState::PoolSyncState& ps = g.pool_sync[sp];
        const uint64_t seq = sp->seq.load(std::memory_order_acquire);
        const bool stable = ps.has_spool && ps.s_uid == sp->uid && ps.s_seq == seq && (seq & 1u) == 0;
        if (!stable) {
        std::shared_lock<std::shared_mutex> lk(sp->lock);
        if (!ps.has_spool || ps.s_uid != sp->uid) {
            ps.has_spool = true;
            ps.s_uid = sp->uid;
            ps.s_ver = ~0ull;
        }
        if (ps.s_ver != sp->version) {
            auto full_scan = [&] {
                const int n = std::min<int>(sp->count, static_cast<int>(sp->entries.size()));
                for (int i = 0; i < n; ++i)
                    if (i < static_cast<int>(sp->used.size()) && sp->used[i]) emit_table_sampler(g, static_cast<uint32_t>(i), sp->entries[i]);
            };
            if (ps.s_ver == ~0ull) {
                full_scan();
            } else {
                const uint64_t diff = sp->version - ps.s_ver;
                const uint64_t avail = sp->changes.size() >= ps.s_seen ? sp->changes.size() - ps.s_seen : 0;
                if (diff == avail && ps.s_seen <= sp->changes.size()) {
                    for (uint64_t k = ps.s_seen; k < sp->changes.size(); ++k) {
                        const uint32_t id = sp->changes[k];
                        if (id >= static_cast<uint32_t>(sp->count) || id >= sp->entries.size() || id >= sp->used.size()) continue;
                        if (sp->used[id]) emit_table_sampler(g, id, sp->entries[id]);
                    }
                } else {
                    full_scan();
                }
            }
            ps.s_seen = sp->changes.size();
            ps.s_ver = sp->version;
        }
        ps.s_seq = sp->seq.load(std::memory_order_relaxed);
        }
    }
    if (!g.table_rt_dirty.empty()) {
        std::vector<uint32_t> ids(g.table_rt_dirty.begin(), g.table_rt_dirty.end());
        g.table_rt_dirty.clear();
        for (uint32_t id : ids) {
            auto it = g.table_textures.find(id);
            if (it != g.table_textures.end() && it->second) {
                emit_table_texture(g, it->second, true);
            } else {
                Batch& b = g.batch;
                b.open("tableTex");
                b.keyu("id", id);
                b.keyb("cp", true);
                b.close();
                ++g.prof_table_tex;
            }
        }
    }
}

void drain_dirty_queue(GpuState& g) {
    std::vector<Texture*> q;
    {
        std::lock_guard<std::mutex> lk(g.dirty_mu);
        q.swap(g.dirty_queue);
    }
    for (Texture* t : q) {
        if (!t) continue;
        auto it = g.table_textures.find(t->id);
        if (it == g.table_textures.end() || it->second != t) continue;
        auto rit = g.rtex.find(t->id);
        if (rit != g.rtex.end()) upload_remote_texture(g, t, rit->second);
        emit_table_texture(g, t, true);
    }
    if (!q.empty()) g.texGen.fetch_add(1, std::memory_order_relaxed);
}


// ---- depth-as-float sampling specialization ------------------------------------------------------------------
// NVN lets a shader sample a DEPTH32F texture through an ordinary float texture binding (texture_2d<f32> + textureSample).
// WebGPU does not allow a depth format texture in a float binding, so such shaders get a per-binding variant that declares
// the variable as texture_depth_2d and replaces textureSample/Level with a manual textureLoad filter helper.
std::string trim_copy_str(const std::string& s) {
    size_t a = 0, b = s.size();
    while (a < b && (s[a] == ' ' || s[a] == '\t' || s[a] == '\r' || s[a] == '\n')) ++a;
    while (b > a && (s[b - 1] == ' ' || s[b - 1] == '\t' || s[b - 1] == '\r' || s[b - 1] == '\n')) --b;
    return s.substr(a, b - a);
}

std::string strip_ws_str(const std::string& s) {
    std::string o;
    o.reserve(s.size());
    for (unsigned char c : s)
        if (c != ' ' && c != '\t' && c != '\r' && c != '\n') o += static_cast<char>(c);
    return o;
}

uint64_t fnv1a64_str(const std::string& s) {
    uint64_t h = 1469598103934665603ull;
    for (unsigned char c : s) { h ^= c; h *= 1099511628211ull; }
    return h;
}

// WebGPU limits uniform buffers per shader stage to 12.  An nvn shader with many constant buffers can be moved to
// read-only storage buffers instead, but only when its WGSL struct has the same layout in both address spaces (a single
// array of vec4: uniform and storage both use a 16-byte stride).
bool uniform_type_storage_safe(const ShaderInfo* si, const std::string& type) {
    if (!si) return false;
    const std::string pat = "struct " + type;
    const size_t p = si->wgsl.find(pat);
    if (p == std::string::npos) return false;
    const size_t b = si->wgsl.find('{', p + pat.size());
    if (b == std::string::npos) return false;
    const size_t e = si->wgsl.find('}', b);
    if (e == std::string::npos) return false;
    std::string body = strip_ws_str(si->wgsl.substr(b + 1, e - b - 1));
    if (!body.empty() && body.back() == ',') body.pop_back();
    const size_t colon = body.find(':');
    if (colon == std::string::npos) return false;
    const std::string ty = body.substr(colon + 1);
    if (ty.compare(0, 11, "array<vec4<") != 0) return false;
    int depth = 0;
    for (size_t i = 0; i < ty.size(); ++i) {
        if (ty[i] == '<') ++depth;
        else if (ty[i] == '>') {
            --depth;
            if (depth == 0) return i + 1 == ty.size();
        }
    }
    return false;
}

// Rewrite "var<storage, read_write> name : T;" to "var<storage, read>" when the shader never writes through it.
bool rewrite_storage_readonly(std::string& code, const std::string& name) {
    const std::string needle = "var<storage, read_write>";
    size_t pos = 0;
    while ((pos = code.find(needle, pos)) != std::string::npos) {
        size_t p = pos + needle.size();
        while (p < code.size() && (code[p] == ' ' || code[p] == '\t' || code[p] == '\n' || code[p] == '\r')) ++p;
        if (code.compare(p, name.size(), name) == 0) {
            const size_t after = p + name.size();
            if (after >= code.size() || !(std::isalnum(static_cast<unsigned char>(code[after])) || code[after] == '_')) {
                code.replace(pos, needle.size(), "var<storage, read>");
                return true;
            }
        }
        pos = p;
    }
    return false;
}

// Rewrite "@group(g) @binding(b) var<uniform> name: T;" to "var<storage, read>".
bool rewrite_uniform_to_storage(std::string& code, uint32_t g, uint32_t b) {
    size_t pos = 0;
    while ((pos = code.find("@group(", pos)) != std::string::npos) {
        size_t p = pos + 7;
        uint32_t rg = 0, rb = 0;
        if (!parse_u32_prefix(code, p, rg)) { ++pos; continue; }
        auto skipws = [&] {
            while (p < code.size() && (code[p] == ' ' || code[p] == '\t' || code[p] == '\n' || code[p] == '\r')) ++p;
        };
        skipws();
        if (p >= code.size() || code[p] != ')') { ++pos; continue; }
        ++p; skipws();
        if (code.compare(p, 8, "@binding") != 0) { ++pos; continue; }
        p += 8; skipws();
        if (p >= code.size() || code[p] != '(') { ++pos; continue; }
        ++p;
        if (!parse_u32_prefix(code, p, rb)) { ++pos; continue; }
        skipws();
        if (p >= code.size() || code[p] != ')') { ++pos; continue; }
        ++p; skipws();
        if (rg == g && rb == b && code.compare(p, 12, "var<uniform>") == 0) {
            code.replace(p, 12, "var<storage, read>");
            return true;
        }
        pos = p;
    }
    return false;
}

std::string rewrite_depth_sample_calls(const std::string& code, const std::set<std::string>& names, int& count, bool& unsupported) {
    std::string out;
    out.reserve(code.size() + 4096);
    size_t i = 0;
    const size_t npos = std::string::npos;
    while (i < code.size()) {
        size_t p = code.find("textureSample", i);
        if (p == npos) { out.append(code, i, npos); break; }
        if (p > 0 && (std::isalnum(static_cast<unsigned char>(code[p - 1])) || code[p - 1] == '_')) {
            out.append(code, i, p + 1 - i); i = p + 1; continue;
        }
        size_t ne = 0;
        bool isLevel = false;
        if (code.compare(p, 18, "textureSampleLevel") == 0) { isLevel = true; ne = p + 18; }
        else if (code.compare(p, 13, "textureSample") == 0) { isLevel = false; ne = p + 13; }
        else { out.append(code, i, p + 1 - i); i = p + 1; continue; }
        if (ne >= code.size() || code[ne] != '(') { out.append(code, i, ne - i); i = ne; continue; }
        size_t j = ne + 1, astart = j;
        int depth = 0;
        std::vector<std::string> args;
        bool closed = false;
        for (; j < code.size(); ++j) {
            const char c = code[j];
            if (c == '(') ++depth;
            else if (c == ')') {
                if (depth == 0) { args.push_back(code.substr(astart, j - astart)); closed = true; break; }
                --depth;
            } else if (c == ',' && depth == 0) {
                args.push_back(code.substr(astart, j - astart));
                astart = j + 1;
            }
        }
        if (!closed) { out.append(code, i, npos); break; }
        const std::string a0 = trim_copy_str(args[0]);
        if (!names.count(a0)) { out.append(code, i, j + 1 - i); i = j + 1; continue; }
        const bool okArgs = (!isLevel && (args.size() == 3 || args.size() == 4)) || (isLevel && (args.size() == 4 || args.size() == 5));
        if (!okArgs) { unsupported = true; out.append(code, i, j + 1 - i); i = j + 1; continue; }
        const std::string coords = trim_copy_str(args[2]);
        std::string lod = "0";
        if (isLevel) lod = "i32(" + trim_copy_str(args[3]) + ")";
        out.append(code, i, p - i);
        out += "nxrt_depth_sample(" + a0 + ", " + coords + ", " + lod + ")";
        ++count;
        i = j + 1;
    }
    return out;
}

static bool wgsl_call_uses_var(const std::string& code, const char* fn, const std::string& var);
static void insert_wgsl_helpers(std::string& code, const std::string& helper);

static bool swz_identity(const std::array<int, 4>& s) {
    return s[0] == NVN_TEXTURE_SWIZZLE_R && s[1] == NVN_TEXTURE_SWIZZLE_G && s[2] == NVN_TEXTURE_SWIZZLE_B && s[3] == NVN_TEXTURE_SWIZZLE_A;
}

static std::array<int, 4> effective_tex_swizzle(const Texture* t, const TexHandleRes& res) {
    std::array<int, 4> s = {NVN_TEXTURE_SWIZZLE_R, NVN_TEXTURE_SWIZZLE_G, NVN_TEXTURE_SWIZZLE_B, NVN_TEXTURE_SWIZZLE_A};
    if (t) for (int k = 0; k < 4; ++k) s[k] = t->b.swizzle[k];
    if (res.has_view && res.view.has_swizzle) for (int k = 0; k < 4; ++k) s[k] = res.view.swizzle[k];
    return s;
}

static std::string swz_helper_name(const std::array<int, 4>& s) {
    std::string n = "nxrt_swz";
    for (int k = 0; k < 4; ++k) n += std::to_string(s[k]);
    return n;
}

static std::string swz_helper_src(const std::array<int, 4>& s) {
    const char* comp[6] = {"0.0", "1.0", "v.x", "v.y", "v.z", "v.w"};
    const std::string name = swz_helper_name(s);
    std::string src = "\nfn " + name + "(v: vec4<f32>) -> vec4<f32> { return vec4<f32>(";
    for (int k = 0; k < 4; ++k) {
        if (k) src += ", ";
        const int c = s[k];
        src += (c >= 0 && c < 6) ? comp[c] : (k == 3 ? "1.0" : "0.0");
    }
    src += "); }\n";
    return src;
}

// Apply the NVN texture/view component swizzle to every sample/gather/load of the mapped WGSL texture variables.
// WebGPU texture views have no component swizzle, so the shader variant materialises it on the sampled vector.
static std::string rewrite_swizzled_samples(const std::string& codeIn, const std::map<std::string, std::array<int, 4>>& swzNames) {
    if (swzNames.empty()) return codeIn;
    const size_t npos = std::string::npos;
    std::string out;
    out.reserve(codeIn.size() + 1024);
    size_t i = 0;
    const auto ident = [](char c) { return std::isalnum(static_cast<unsigned char>(c)) || c == '_'; };
    while (i < codeIn.size()) {
        size_t p = npos;
        for (const char* pat : {"textureSample", "textureGather", "textureLoad"}) {
            size_t q = codeIn.find(pat, i);
            if (q != npos && q < p) p = q;
        }
        if (p == npos) { out.append(codeIn, i, npos); break; }
        size_t e = p;
        while (e < codeIn.size() && ident(codeIn[e])) ++e;
        const std::string fn = codeIn.substr(p, e - p);
        if (fn.compare(0, 18, "textureSampleCompare") == 0 || fn == "textureSampleCompareLevel" ||
            (p > 0 && ident(codeIn[p - 1]))) {
            out.append(codeIn, i, e - i); i = e; continue;
        }
        size_t q = e;
        while (q < codeIn.size() && std::isspace(static_cast<unsigned char>(codeIn[q]))) ++q;
        if (q >= codeIn.size() || codeIn[q] != '(') { out.append(codeIn, i, e - i); i = e; continue; }
        size_t a = q + 1;
        while (a < codeIn.size() && std::isspace(static_cast<unsigned char>(codeIn[a]))) ++a;
        size_t ae = a;
        while (ae < codeIn.size() && ident(codeIn[ae])) ++ae;
        const std::string vname = codeIn.substr(a, ae - a);
        auto si = swzNames.find(vname);
        if (si == swzNames.end()) { out.append(codeIn, i, e - i); i = e; continue; }
        int depth = 0; size_t j = q + 1;
        for (; j < codeIn.size(); ++j) {
            if (codeIn[j] == '(') ++depth;
            else if (codeIn[j] == ')') { if (depth == 0) break; --depth; }
        }
        if (j >= codeIn.size()) { out.append(codeIn, i, npos); break; }
        out.append(codeIn, i, p - i);
        out += swz_helper_name(si->second) + "(";
        out.append(codeIn, p, j + 1 - p);
        out += ")";
        i = j + 1;
    }
    return out;
}

static bool var_is_integer_texture(const std::string& code, const std::string& name) {
    size_t vp = code.find("var " + name);
    if (vp == std::string::npos) return false;
    size_t semi = code.find(';', vp);
    if (semi == std::string::npos) return false;
    std::string decl = code.substr(vp, semi - vp);
    return decl.find("<u32>") != std::string::npos || decl.find("<i32>") != std::string::npos;
}

static std::string rewrite_swizzled_samples_u32(const std::string& codeIn, const std::map<std::string, std::array<int, 4>>& swzNames) {
    // (integer-backed texture variables use a u32-vector helper; not yet needed for the float-sampled font/UI cases)
    return rewrite_swizzled_samples(codeIn, swzNames);
}

// Chrome's Tint crashes in the GPU process when getResource<sampler>(...) is passed directly to textureSample or another
// function. Hoisting each call into a local `let v: sampler = ...;` statement right before the line compiles and runs.
static bool hoist_resource_samplers(std::string& code, int& count) {
    count = 0;
    if (code.find("getResource<sampler>") == std::string::npos) return false;
    static const char* kPat = "getResource<sampler>";
    const size_t kLen = std::strlen(kPat);
    std::string out;
    out.reserve(code.size() + code.size() / 8);
    size_t lineStart = 0;
    int idx = 0;
    while (lineStart < code.size()) {
        const size_t lineEnd = code.find('\n', lineStart);
        const std::string line = code.substr(lineStart, lineEnd == std::string::npos ? std::string::npos : lineEnd - lineStart);
        const bool hasPat = line.find(kPat) != std::string::npos;
        if (!hasPat) {
            out += line;
            if (lineEnd != std::string::npos) out += '\n';
            lineStart = lineEnd == std::string::npos ? code.size() : lineEnd + 1;
            continue;
        }
        std::string indent;
        for (char c : line) { if (c == ' ' || c == '\t') indent += c; else break; }
        std::string newLine, decls;
        size_t pos = 0;
        bool changed = false, bad = false;
        for (;;) {
            size_t i = line.find(kPat, pos);
            if (i == std::string::npos) break;
            size_t j = i + kLen;
            while (j < line.size() && (line[j] == ' ' || line[j] == '\t')) ++j;
            if (j >= line.size() || line[j] != '(') { newLine.append(line, pos, i + 1 - pos); pos = i + 1; continue; }
            int depth = 0;
            size_t k = j + 1;
            bool closed = false;
            for (; k < line.size(); ++k) {
                const char c = line[k];
                if (c == '(') ++depth;
                else if (c == ')') { if (depth == 0) { closed = true; break; } --depth; }
            }
            if (!closed) { bad = true; break; }
            const std::string call = line.substr(i, k + 1 - i);
            const std::string var = "nxrt_gs" + std::to_string(idx++);
            decls += indent + "let " + var + ": sampler = " + call + ";\n";
            newLine.append(line, pos, i - pos);
            newLine += var;
            pos = k + 1;
            changed = true;
            ++count;
        }
        if (!bad && changed) newLine.append(line, pos, std::string::npos);
        if (bad || !changed) {
            out += line;
        } else {
            out += decls;
            out += newLine;
        }
        if (lineEnd != std::string::npos) out += '\n';
        lineStart = lineEnd == std::string::npos ? code.size() : lineEnd + 1;
    }
    code.swap(out);
    return count > 0;
}

static std::string wgpu_storage_format(const std::string& actual);

// ---- WGSL fixed-function alpha test -------------------------------------------------------------------------------
// WebGPU has no alpha-test pipeline state, so a fragment shader that runs with NVN's alpha test enabled gets a wrapped
// return: every `return <color>` in the fragment entry first tests output location 0's alpha against the referenced value
// and executes `discard` when the test fails (the same semantics as the native backend's spirv_alpha_test patch).
// The reference value is embedded as a bitcast constant, so the pipeline key includes the alpha function + reference bits.
namespace wgsl_alpha {

inline bool identChar(char c) { return std::isalnum(static_cast<unsigned char>(c)) || c == '_'; }

std::string trimRange(const std::string& s, size_t a, size_t b) {
    while (a < b && std::isspace(static_cast<unsigned char>(s[a]))) ++a;
    while (b > a && std::isspace(static_cast<unsigned char>(s[b - 1]))) --b;
    return s.substr(a, b - a);
}
std::string trimStr(const std::string& s) { return trimRange(s, 0, s.size()); }

// Skip whitespace and comments starting at p.
size_t skipWsComments(const std::string& s, size_t p, size_t end) {
    while (p < end) {
        if (std::isspace(static_cast<unsigned char>(s[p]))) { ++p; continue; }
        if (p + 1 < end && s[p] == '/' && s[p + 1] == '/') {
            p = s.find('\n', p + 2);
            if (p == std::string::npos || p > end) return end;
            continue;
        }
        if (p + 1 < end && s[p] == '/' && s[p + 1] == '*') {
            const size_t e = s.find("*/", p + 2);
            if (e == std::string::npos || e + 2 > end) return end;
            p = e + 2;
            continue;
        }
        break;
    }
    return p;
}

size_t matchPair(const std::string& s, size_t open, char oc, char cc, size_t end) {
    int depth = 0;
    for (size_t i = open; i < end; ++i) {
        if (s[i] == '/' && i + 1 < end && s[i + 1] == '/') {
            const size_t e = s.find('\n', i + 2);
            if (e == std::string::npos || e >= end) return std::string::npos;
            i = e;
            continue;
        }
        if (s[i] == '/' && i + 1 < end && s[i + 1] == '*') {
            const size_t e = s.find("*/", i + 2);
            if (e == std::string::npos || e + 2 > end) return std::string::npos;
            i = e + 1;
            continue;
        }
        if (s[i] == oc) ++depth;
        else if (s[i] == cc) { if (--depth == 0) return i; }
    }
    return std::string::npos;
}

std::vector<std::string> splitTop(const std::string& s, char sep) {
    std::vector<std::string> out;
    int ang = 0, par = 0, brk = 0;
    size_t start = 0;
    for (size_t i = 0; i <= s.size(); ++i) {
        const char c = i < s.size() ? s[i] : sep;
        if (i < s.size()) {
            if (c == '<') ++ang; else if (c == '>') { if (ang) --ang; }
            else if (c == '(') ++par; else if (c == ')') { if (par) --par; }
            else if (c == '[') ++brk; else if (c == ']') { if (brk) --brk; }
        }
        if (c == sep && i < s.size() && (ang || par || brk)) continue;
        if (c == sep) {
            std::string p = trimRange(s, start, i);
            if (!p.empty()) out.push_back(std::move(p));
            start = i + 1;
        }
    }
    return out;
}

// Parse @location(N) value from an attribute list; returns true when N == 0.
bool hasLocationZero(const std::string& attrs) {
    size_t p = 0;
    while ((p = attrs.find("@location", p)) != std::string::npos) {
        size_t q = p + 9;
        while (q < attrs.size() && std::isspace(static_cast<unsigned char>(attrs[q]))) ++q;
        if (q >= attrs.size() || attrs[q] != '(') { p = q; continue; }
        const size_t e = attrs.find(')', q);
        if (e == std::string::npos) return false;
        std::string v = trimStr(attrs.substr(q + 1, e - q - 1));
        if (v == "0" || v == "0u" || v == "0i" || v == "0U") return true;
        p = e + 1;
    }
    return false;
}

struct EntryInfo {
    size_t fnPos = std::string::npos, lparen = std::string::npos, rparen = std::string::npos;
    size_t braceOpen = std::string::npos, braceClose = std::string::npos;
    std::string retType, alphaExpr;
};

// Build the alpha accessor expression for a value called `var` of return type `ret`.
bool alphaExprForType(const std::string& code, const std::string& ret, const std::string& var, std::string& expr) {
    const std::string r = trimStr(ret);
    if (r.empty()) return false;
    if (!r.empty() && r[0] == '@') {
        if (!hasLocationZero(r)) return false;
        if (r.find("vec4<f32>") == std::string::npos) return false;
        expr = var + ".a";
        return true;
    }
    if (r == "vec4<f32>") { expr = var + ".a"; return true; }
    // Named output struct (Naga's FragmentOutput / Tint's tint_symbol_N): pick the member at @location(0), or the
    // first vec4 member when the producer omitted the location attributes.
    if (r.empty() || !std::isalpha(static_cast<unsigned char>(r[0])) && r[0] != '_') return false;
    for (char c : r) if (!identChar(c)) return false;
    size_t p = 0;
    size_t structBrace = std::string::npos;
    while ((p = code.find("struct", p)) != std::string::npos) {
        const bool leftOk = p == 0 || !identChar(code[p - 1]);
        size_t q = p + 6;
        if (!leftOk || (q < code.size() && identChar(code[q]))) { p += 6; continue; }
        q = skipWsComments(code, q, code.size());
        if (code.compare(q, r.size(), r) == 0) {
            size_t e = q + r.size();
            if (e >= code.size() || !identChar(code[e])) {
                e = skipWsComments(code, e, code.size());
                if (e < code.size() && code[e] == '{') { structBrace = e; break; }
            }
        }
        p += 6;
    }
    if (structBrace == std::string::npos) return false;
    const size_t structEnd = matchPair(code, structBrace, '{', '}', code.size());
    if (structEnd == std::string::npos) return false;
    const std::string body = code.substr(structBrace + 1, structEnd - structBrace - 1);
    std::string fallback;
    for (const std::string& field : splitTop(body, ',')) {
        const size_t colon = field.find(':');
        if (colon == std::string::npos) continue;
        const std::string lhs = trimRange(field, 0, colon);
        const std::string rhs = trimStr(field.substr(colon + 1));
        if (rhs.find("vec4<f32>") == std::string::npos) continue;
        // The field name is the last identifier in the left-hand side after any attributes.
        size_t ne = lhs.size();
        while (ne > 0 && !identChar(lhs[ne - 1])) --ne;
        size_t ns = ne;
        while (ns > 0 && identChar(lhs[ns - 1])) --ns;
        if (ne == ns) continue;
        const std::string name = lhs.substr(ns, ne - ns);
        if (hasLocationZero(lhs)) { expr = var + "." + name + ".a"; return true; }
        if (fallback.empty()) fallback = var + "." + name + ".a";
    }
    if (!fallback.empty()) { expr = fallback; return true; }
    return false;
}

bool findEntry(const std::string& code, const char* entry, EntryInfo& info) {
    const std::string en = entry ? entry : "main";
    size_t pos = 0;
    while ((pos = code.find("fn", pos)) != std::string::npos) {
        bool leftOk = pos == 0 || !identChar(code[pos - 1]);
        size_t q = pos + 2;
        bool rightOk = q >= code.size() || !identChar(code[q]);
        if (!leftOk || !rightOk) { pos += 2; continue; }
        q = skipWsComments(code, q, code.size());
        if (code.compare(q, en.size(), en) != 0) { pos += 2; continue; }
        size_t e = q + en.size();
        if (e < code.size() && identChar(code[e])) { pos += 2; continue; }
        // Must be the @fragment entry point: @fragment precedes fn (possibly with whitespace/comments).
        size_t b = pos;
        while (b > 0) {
            const size_t prev = b - 1;
            if (std::isspace(static_cast<unsigned char>(code[prev]))) { b = prev; continue; }
            // allow a block comment right before fn
            if (prev >= 1 && code[prev] == '/' && code[prev - 1] == '*') {
                const size_t st = code.rfind("/*", prev >= 1 ? prev - 1 : 0);
                if (st == std::string::npos) break;
                b = st; continue;
            }
            break;
        }
        if (b < 9 || code.compare(b - 9, 9, "@fragment") != 0) { pos += 2; continue; }
        info.fnPos = pos;
        q = skipWsComments(code, e, code.size());
        if (q >= code.size() || code[q] != '(') { pos += 2; continue; }
        info.lparen = q;
        info.rparen = matchPair(code, q, '(', ')', code.size());
        if (info.rparen == std::string::npos) { pos += 2; continue; }
        q = skipWsComments(code, info.rparen + 1, code.size());
        if (q + 1 >= code.size() || code[q] != '-' || code[q + 1] != '>') { pos += 2; continue; }
        q = skipWsComments(code, q + 2, code.size());
        const size_t retStart = q;
        while (q < code.size() && code[q] != '{') {
            if (code[q] == '/' && q + 1 < code.size() && (code[q + 1] == '/' || code[q + 1] == '*')) break;
            ++q;
        }
        if (q >= code.size() || code[q] != '{') { pos += 2; continue; }
        info.braceOpen = q;
        info.braceClose = matchPair(code, q, '{', '}', code.size());
        if (info.braceClose == std::string::npos) { pos += 2; continue; }
        info.retType = trimRange(code, retStart, q);
        return true;
    }
    return false;
}

// Rewrite a fragment WGSL entry to discard outputs whose location-0 alpha fails func (NVNalphaFunc 1..7).
bool wrapFragmentAlphaTest(std::string& code, const char* entry, int func, float ref) {
    if (func < 1 || func > 7) return false;
    EntryInfo info;
    if (!findEntry(code, entry, info)) return false;
    if (!alphaExprForType(code, info.retType, "nxrt_at_r", info.alphaExpr)) return false;
    static const char* const kOps[] = {"", "", "<", "==", "<=", ">", "!=", ">="};
    uint32_t refBits = 0;
    std::memcpy(&refBits, &ref, 4);
    std::string out;
    out.reserve(code.size() + 768);
    out.append(code, 0, info.braceOpen + 1);
    const size_t end = info.braceClose;
    size_t i = info.braceOpen + 1;
    int wrapped = 0;
    while (i < end) {
        const char c = code[i];
        if (c == '/' && i + 1 < end && code[i + 1] == '/') {
            const size_t e = code.find('\n', i + 2);
            const size_t stop = (e == std::string::npos || e > end) ? end : e;
            out.append(code, i, stop - i);
            i = stop;
            continue;
        }
        if (c == '/' && i + 1 < end && code[i + 1] == '*') {
            const size_t e = code.find("*/", i + 2);
            const size_t stop = (e == std::string::npos || e + 2 > end) ? end : e + 2;
            out.append(code, i, stop - i);
            i = stop;
            continue;
        }
        if (identChar(c)) {
            size_t j = i;
            while (j < end && identChar(code[j])) ++j;
            if (j - i == 6 && code.compare(i, 6, "return") == 0) {
                // Find the terminating semicolon of the return expression at top level.
                size_t e = j;
                int depth = 0;
                while (e < end) {
                    const char d = code[e];
                    if (d == '/' && e + 1 < end && code[e + 1] == '/') {
                        const size_t le = code.find('\n', e + 2);
                        e = (le == std::string::npos || le > end) ? end : le;
                        continue;
                    }
                    if (d == '/' && e + 1 < end && code[e + 1] == '*') {
                        const size_t le = code.find("*/", e + 2);
                        e = (le == std::string::npos || le + 2 > end) ? end : le + 2;
                        continue;
                    }
                    if (d == '(' || d == '[' || d == '{') ++depth;
                    else if (d == ')' || d == ']' || d == '}') { if (depth == 0) break; --depth; }
                    else if (d == ';' && depth == 0) break;
                    ++e;
                }
                if (e < end && code[e] == ';') {
                    const std::string expr = trimRange(code, j, e);
                    if (!expr.empty()) {
                        out += "{\n    let nxrt_at_r = ";
                        out += expr;
                        out += ";\n";
                        if (func == 1) {
                            out += "    discard;\n";
                        } else {
                            char line[128];
                            std::snprintf(line, sizeof line, "    let nxrt_at_ref = bitcast<f32>(%uu);\n", refBits);
                            out += line;
                            out += "    let nxrt_at_a = ";
                            out += info.alphaExpr;
                            out += ";\n    if (!(nxrt_at_a ";
                            out += kOps[func];
                            out += " nxrt_at_ref)) { discard; }\n";
                        }
                        out += "    return nxrt_at_r;\n  }";
                        ++wrapped;
                        i = e + 1;
                        continue;
                    }
                }
            }
            out.append(code, i, j - i);
            i = j;
            continue;
        }
        out.push_back(c);
        ++i;
    }
    if (wrapped == 0) return false;
    out.append(code, end, code.size() - end);
    code.swap(out);
    return true;
}

}  // namespace wgsl_alpha

std::string specialize_shader_wgsl(const ShaderInfo* si, const std::set<std::pair<uint32_t, uint32_t>>& depthKeys,
                                   const std::vector<DrawIntFloatKey>& intKeys,
                                   const std::vector<DrawSwzKey>& swzKeys,
                                   bool& changed, int& callsOut) {
    changed = false;
    callsOut = 0;
    if (!si || (depthKeys.empty() && intKeys.empty() && swzKeys.empty()) || si->wgsl.empty()) return si ? si->wgsl : std::string();
    // Called only on a specialization-cache miss: materialize key maps for the WGSL declaration scan.
    std::map<std::pair<uint32_t, uint32_t>, std::string> intMap;
    for (const DrawIntFloatKey& k : intKeys) intMap.emplace(std::make_pair(k.g, k.b), k.fmt);
    std::map<std::pair<uint32_t, uint32_t>, std::array<int, 4>> swzMap;
    for (const DrawSwzKey& k : swzKeys) swzMap.emplace(std::make_pair(k.g, k.b), k.swz);
    std::vector<WgslVar> vars;
    parse_wgsl_vars(si->wgsl, vars);
    std::set<std::string> names, intNames;
    std::map<std::string, std::string> intScalar;
    std::map<std::string, std::array<int, 4>> swzNames;
    for (const WgslVar& v : vars) {
        if (depthKeys.count({v.group, v.binding}) && strip_ws_str(v.type) == "texture_2d<f32>") names.insert(v.name);
        auto ii = intMap.find({v.group, v.binding});
        if (ii != intMap.end()) {
            const std::string tyn = strip_ws_str(v.type);
            if (tyn.compare(0, 8, "texture_") == 0 && tyn.size() > 5 && tyn.compare(tyn.size() - 5, 5, "<f32>") == 0) {
                intNames.insert(v.name);
                intScalar[v.name] = ii->second;
            }
        }
        auto sii = swzMap.find({v.group, v.binding});
        if (sii != swzMap.end() && !swz_identity(sii->second)) swzNames[v.name] = sii->second;
    }
    if (names.empty() && intNames.empty() && swzNames.empty()) return si->wgsl;
    std::string code = si->wgsl;
    for (const std::string& n : intNames) {
        size_t vp = code.find("var " + n);
        if (vp == std::string::npos) continue;
        size_t q = vp + 4 + n.size();
        while (q < code.size() && (code[q] == ' ' || code[q] == '\t' || code[q] == '\r' || code[q] == '\n')) ++q;
        if (q >= code.size() || code[q] != ':') continue;
        size_t te = code.find(';', q);
        if (te == std::string::npos) continue;
        size_t lt = code.find("<f32>", q);
        if (lt == std::string::npos || lt >= te) continue;
        code.replace(lt, 5, "<" + intScalar[n] + ">");
        changed = true;
    }
    bool depthChanged = false;
    for (const std::string& n : names) {
        size_t vp = code.find("var " + n);
        if (vp == std::string::npos) continue;
        size_t q = vp + 4 + n.size();
        while (q < code.size() && (code[q] == ' ' || code[q] == '\t' || code[q] == '\r' || code[q] == '\n')) ++q;
        if (q >= code.size() || code[q] != ':') continue;
        size_t tb = q + 1;
        while (tb < code.size() && (code[tb] == ' ' || code[tb] == '\t' || code[tb] == '\r' || code[tb] == '\n')) ++tb;
        size_t te = code.find(';', tb);
        if (te == std::string::npos) continue;
        if (strip_ws_str(code.substr(tb, te - tb)) == "texture_2d<f32>") {
            code.replace(tb, te - tb, " texture_depth_2d");
            depthChanged = true;
            changed = true;
        }
    }
    if (depthChanged) {
        bool unsupported = false;
        code = rewrite_depth_sample_calls(code, names, callsOut, unsupported);
        static const char* helper = R"WGSL(
fn nxrt_depth_sample(t: texture_depth_2d, uv: vec2<f32>, lvl: i32) -> vec4<f32> {
  let lv = max(lvl, 0);
  let dims = vec2<i32>(textureDimensions(t, lv));
  let maxc = dims - vec2<i32>(1, 1);
  let p = uv * vec2<f32>(dims) - vec2<f32>(0.5, 0.5);
  let fl = floor(p);
  let f = p - fl;
  let i0 = vec2<i32>(fl);
  let a = textureLoad(t, clamp(i0, vec2<i32>(0, 0), maxc), lv);
  let b = textureLoad(t, clamp(i0 + vec2<i32>(1, 0), vec2<i32>(0, 0), maxc), lv);
  let c = textureLoad(t, clamp(i0 + vec2<i32>(0, 1), vec2<i32>(0, 0), maxc), lv);
  let d = textureLoad(t, clamp(i0 + vec2<i32>(1, 1), vec2<i32>(0, 0), maxc), lv);
  let v = mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
  return vec4<f32>(v, v, v, v);
}
)WGSL";
        insert_wgsl_helpers(code, helper);
        if (unsupported) callsOut = -callsOut - 1;
    }
    if (!swzNames.empty()) {
        code = rewrite_swizzled_samples(code, swzNames);
        std::set<std::string> emitted;
        std::string helpers;
        for (const auto& kv : swzNames) {
            const std::string hn = swz_helper_name(kv.second);
            if (emitted.insert(hn).second) helpers += swz_helper_src(kv.second);
        }
        if (!helpers.empty()) insert_wgsl_helpers(code, helpers);
    }
    changed = code != si->wgsl;
    return code;
}

static std::string storage_buf_key(uint64_t addr, uint32_t nbytes);

bool detail_stats_on() {
    static const bool v = nxrt::config_get_int("nvn", "stats_detail", 0) != 0;
    return v;
}

// Min/max of a newly seen uint16/uint32 index buffer. The scalar per-index loop showed up in the draw replay cost on
// heavy scenes; on wasm SIMD this reduces 8 uint16 / 4 uint32 lanes per vector operation.
inline void scan_index_minmax(const uint8_t* raw, uint32_t count, int isz, uint32_t& mn, uint32_t& mx) {
    uint32_t lmin = UINT32_MAX, lmax = 0, k = 0;
#if defined(__wasm_simd128__)
    if (isz == 2 && count >= 8) {
        v128_t vmin = wasm_u16x8_splat(0xFFFFu), vmax = wasm_u16x8_splat(0u);
        for (; k + 8 <= count; k += 8) {
            v128_t v = wasm_v128_load(raw + static_cast<size_t>(k) * 2);
            vmin = wasm_u16x8_min(vmin, v);
            vmax = wasm_u16x8_max(vmax, v);
        }
        alignas(16) uint16_t lo[8], hi[8];
        wasm_v128_store(lo, vmin); wasm_v128_store(hi, vmax);
        for (int q = 0; q < 8; ++q) { if (lo[q] < lmin) lmin = lo[q]; if (hi[q] > lmax) lmax = hi[q]; }
    } else if (isz == 4 && count >= 4) {
        v128_t vmin = wasm_u32x4_splat(0xFFFFFFFFu), vmax = wasm_u32x4_splat(0u);
        for (; k + 4 <= count; k += 4) {
            v128_t v = wasm_v128_load(raw + static_cast<size_t>(k) * 4);
            vmin = wasm_u32x4_min(vmin, v);
            vmax = wasm_u32x4_max(vmax, v);
        }
        alignas(16) uint32_t lo[4], hi[4];
        wasm_v128_store(lo, vmin); wasm_v128_store(hi, vmax);
        for (int q = 0; q < 4; ++q) { if (lo[q] < lmin) lmin = lo[q]; if (hi[q] > lmax) lmax = hi[q]; }
    }
#endif
    if (isz == 2) {
        for (; k < count; ++k) { uint16_t v; std::memcpy(&v, raw + static_cast<size_t>(k) * 2, 2); if (v < lmin) lmin = v; if (v > lmax) lmax = v; }
    } else {
        for (; k < count; ++k) { uint32_t v; std::memcpy(&v, raw + static_cast<size_t>(k) * 4, 4); if (v < lmin) lmin = v; if (v > lmax) lmax = v; }
    }
    mn = lmin; mx = lmax;
}

void replay_graphics_draw(GpuState& g, const DrawInput& di) {
    auto& st = g.st;
    ++st.draws;
    Program* prog = g.bound_program.get();
    if (!prog || !prog->linked) { skip_draw(g, "no-program"); return; }
    const ShaderInfo* vs = prog->stage[0];
    const ShaderInfo* fs = prog->stage[1];
    if (!vs || !fs) { skip_draw(g, vs ? "no-fs" : "no-vs"); return; }
    if (vs->wgsl.empty() || fs->wgsl.empty()) {
        skip_draw(g, vs->wgsl.empty() ? ("no-vs-wgsl:" + vs->hash) : ("no-fs-wgsl:" + fs->hash));
        return;
    }
#if NX_WEB_PROF
    const double d_t0 = prof_ms();
    double d_mark = d_t0;
#else
    (void)0;
#endif
    ++g.prof_d_n;
    if (detail_stats_on()) {
        const std::string pairKey = vs->hash + "/" + fs->hash;
        ++st.draws_by_shaders[pairKey];
    }
    // Merged binding plan depends only on the (vs, fs) pair; cache the last lookup since consecutive draws usually share
    // a program, and use the per-pair resource-table / hoisted-sampler flags instead of rescanning per draw.
    const BindPlan* bpPtr = nullptr;
    if (g.last_bp && g.last_bp_vs == vs && g.last_bp_fs == fs) {
        bpPtr = g.last_bp;
    } else {
        ShaderPairKey spk{vs, fs};
        auto bit = g.bind_plans.find(spk);
        if (bit != g.bind_plans.end() && bit->second.vsHash == vs->hash && bit->second.fsHash == fs->hash) {
            bpPtr = &bit->second;
        } else {
            BindPlan fresh;
            build_bind_plan(g, vs, fs, fresh);
            bpPtr = &(g.bind_plans[spk] = std::move(fresh));
        }
        g.last_bp = bpPtr;
        g.last_bp_vs = vs;
        g.last_bp_fs = fs;
    }
    const BindPlan& bp = *bpPtr;
    const bool usesRT = bp.usesRT;
    if (usesRT) {
        // Resource-table draws sync the texture/sampler pools before recording any blob offsets of this draw, so bulk
        // table texture uploads can flush the batch safely (keeps the staging blob inside its ring slot).
#if NX_WEB_PROF
        const double sync_t0 = prof_ms();
        sync_pools_for_table(g);
        g.prof_d_sync += prof_ms() - sync_t0;
#else
        sync_pools_for_table(g);
#endif
    }

    // topology
    const char* topo = nullptr;
    int conv = 0;
    switch (di.mode) {
    case NVN_DRAW_PRIMITIVE_POINTS: topo = "point-list"; break;
    case NVN_DRAW_PRIMITIVE_LINES: topo = "line-list"; break;
    case NVN_DRAW_PRIMITIVE_LINE_LOOP: topo = "line-list"; conv = 4; break;
    case NVN_DRAW_PRIMITIVE_LINE_STRIP: topo = "line-strip"; break;
    case NVN_DRAW_PRIMITIVE_TRIANGLES: topo = "triangle-list"; break;
    case NVN_DRAW_PRIMITIVE_TRIANGLE_STRIP: topo = "triangle-strip"; break;
    case NVN_DRAW_PRIMITIVE_TRIANGLE_FAN: topo = "triangle-list"; conv = 1; break;
    case NVN_DRAW_PRIMITIVE_QUADS: topo = "triangle-list"; conv = 2; break;
    case NVN_DRAW_PRIMITIVE_QUAD_STRIP: topo = "triangle-list"; conv = 3; break;
    case NVN_DRAW_PRIMITIVE_POLYGON: topo = "triangle-list"; conv = 1; break;
    default: skip_draw(g, "topo-unsupported"); return;
    }
    if (di.count == 0) { skip_draw(g, "zero-count"); return; }
    const uint32_t instances = di.instances ? di.instances : 1;
    const uint32_t firstInstance = di.base_instance;

    bool indexed = di.indexed || conv != 0;
    std::string indexFmt;
    size_t indexOff = 0;
    uint32_t indexLen = 0;
    uint32_t drawCount = di.count;
    int32_t baseVertex = 0;
    uint32_t firstVertex = 0;
    uint32_t maxIndexUsed = 0, minIndexUsed = UINT32_MAX;
    if (indexed) {
        const uint32_t isz = di.index_type == NVN_INDEX_TYPE_UNSIGNED_BYTE ? 1
                             : di.index_type == NVN_INDEX_TYPE_UNSIGNED_INT ? 4 : 2;
        if (di.indexed && conv == 0) {
            // Direct index copy (no primitive conversion): preserve uint16/uint32 buffers as-is and convert the rare
            // uint8 buffers to uint16 instead of widening everything to uint32.
            if (!di.index_address) { skip_draw(g, "zero-index-address"); return; }
            const BatchDedupeKey ikey{di.index_address, di.count, static_cast<uint64_t>(di.index_type), 0};
            const std::string fmt = isz == 4 ? "uint32" : "uint16";
            auto hit = g.ib_dedupe.find(ikey);
            if (hit != g.ib_dedupe.end()) {
                indexOff = hit->second.off; indexLen = hit->second.len; maxIndexUsed = hit->second.maxIdx; minIndexUsed = hit->second.minIdx;
                indexFmt = fmt; drawCount = di.count;
            } else {
                const uint64_t bytes = static_cast<uint64_t>(di.count) * isz;
                if (bytes > (64ull << 20)) { skip_draw(g, "ib-huge"); return; }
                uint32_t mx = 0, mn = UINT32_MAX;
                if (isz == 1) {
                    uint8_t* raw = g.scratch_bytes(static_cast<size_t>(bytes));
                    GREED(g, di.index_address, raw, static_cast<size_t>(bytes));
                    std::vector<uint16_t> out(di.count);
                    for (uint32_t k = 0; k < di.count; ++k) { out[k] = raw[k]; if (raw[k] > mx) mx = raw[k]; if (raw[k] < mn) mn = raw[k]; }
                    indexOff = g.batch.add_cat(1, out.data(), out.size() * 2);
                    indexLen = static_cast<uint32_t>(out.size() * 2);
                } else if (isz == 2) {
                    size_t ioff = 0;
                    uint8_t* raw = g.batch.add_uninit(static_cast<size_t>(bytes), &ioff);
                    guest_read_fast(di.index_address, raw, static_cast<size_t>(bytes));
                    g.batch.cat[1] += bytes;
                    scan_index_minmax(raw, di.count, 2, mn, mx);
                    indexOff = ioff;
                    indexLen = static_cast<uint32_t>(bytes);
                } else {
                    size_t ioff = 0;
                    uint8_t* raw = g.batch.add_uninit(static_cast<size_t>(bytes), &ioff);
                    guest_read_fast(di.index_address, raw, static_cast<size_t>(bytes));
                    g.batch.cat[1] += bytes;
                    scan_index_minmax(raw, di.count, 4, mn, mx);
                    indexOff = ioff;
                    indexLen = static_cast<uint32_t>(bytes);
                }
                maxIndexUsed = mx;
                minIndexUsed = mn;
                indexFmt = fmt; drawCount = di.count;
                g.ib_dedupe[ikey] = {indexOff, indexLen, mx, mn};
            }
        } else {
            const BatchDedupeKey ikey{di.indexed ? di.index_address : static_cast<uint64_t>(di.first), di.count,
                                      di.indexed ? static_cast<uint64_t>(di.index_type) : 0ull,
                                      static_cast<uint64_t>(conv) | (di.indexed ? 4ull : 0ull)};
            auto hit = g.ib_dedupe.find(ikey);
            if (hit != g.ib_dedupe.end()) {
                indexOff = hit->second.off; indexLen = hit->second.len; maxIndexUsed = hit->second.maxIdx; minIndexUsed = hit->second.minIdx;
                indexFmt = "uint32"; drawCount = hit->second.len / 4;
            } else {
                std::vector<uint32_t> idx;
                if (di.indexed) {
                    const uint64_t bytes = static_cast<uint64_t>(di.count) * isz;
                    if (!di.index_address) { skip_draw(g, "zero-index-address"); return; }
                    std::vector<uint8_t> raw(static_cast<size_t>(bytes));
                    GREED(g, di.index_address, raw.data(), static_cast<size_t>(bytes));
                    idx.resize(di.count);
                    for (uint32_t k = 0; k < di.count; ++k) {
                        if (isz == 1) idx[k] = raw[k];
                        else if (isz == 2) { uint16_t v; std::memcpy(&v, raw.data() + k * 2, 2); idx[k] = v; }
                        else { uint32_t v; std::memcpy(&v, raw.data() + k * 4, 4); idx[k] = v; }
                    }
                } else {
                    idx.resize(di.count);
                    for (uint32_t k = 0; k < di.count; ++k) idx[k] = di.first + k;
                }
                if (conv) {
                    idx = convert_prim_indices(conv, idx);
                    if (idx.empty()) { skip_draw(g, "empty-conv"); return; }
                }
                uint32_t mx = 0, mn = UINT32_MAX;
                for (uint32_t v : idx) { if (v > mx) mx = v; if (v < mn) mn = v; }
                indexOff = g.batch.add_cat(1, idx.data(), idx.size() * 4);
                indexLen = static_cast<uint32_t>(idx.size() * 4);
                maxIndexUsed = mx;
                minIndexUsed = mn;
                indexFmt = "uint32";
                drawCount = static_cast<uint32_t>(idx.size());
                g.ib_dedupe[ikey] = {indexOff, indexLen, mx, mn};
            }
        }
        baseVertex = di.indexed ? di.base_vertex : 0;
        firstVertex = 0;
    } else {
        firstVertex = di.first;
        baseVertex = 0;
    }

#if NX_WEB_PROF
    { const double t = prof_ms(); g.prof_d_ib += t - d_mark; d_mark = t; }
#endif
    // vertex streams / attributes of the shader
    using VBBComp = DrawVBBComp;
    using VBB = DrawVBB;
    using VBA = DrawVBA;
    std::vector<VBB>& vbs = g.sc_vbs;
    std::vector<VBA>& vattrs = g.sc_vattrs;
    vbs.clear();
    vattrs.clear();
    if (vbs.capacity() < 8) vbs.reserve(8);
    if (vattrs.capacity() < 16) vattrs.reserve(16);
    int streamSlot[16];
    for (int& s : streamSlot) s = -1;
    int convSlot[16];
    for (int& s : convSlot) s = -1;
    bool needDummy = false;
    uint32_t locSeenMask = 0;
    for (const ShaderIo& in : vs->refl.inputs) {
        const uint32_t elems = in.array ? in.array : 1;
        for (uint32_t e = 0; e < elems; ++e) {
            const uint32_t loc = in.location + e;
            if (loc >= 30) continue;
            if (locSeenMask & (1u << loc)) continue;
            locSeenMask |= (1u << loc);
            bool ok = false, convAdded = false;
            VFmt vf{};
            int stream = -1;
            uint32_t off = 0, stride = 0;
            bool inst = false;
            if (loc < g.attr_count && loc < 16) {
                const AttrState& a = g.attr[loc];
                const int convKind = vk_vertex_conv_kind(a.format);
                vf = vk_vertex_format(vertex_format(a.format));
                stream = a.stream & 15;
                off = static_cast<uint32_t>(a.offset);
                const int wantCls = in.type == ScalarType::Uint ? 2 : in.type == ScalarType::Sint ? 1 : 0;
                const bool streamOk = stream >= 0 && stream < 16 && g.vtx[stream].addr && g.vtx[stream].size &&
                                      static_cast<uint32_t>(stream) < g.stream_count && g.stream[stream].stride > 0;
                if (convKind && streamOk) {
                    stride = static_cast<uint32_t>(g.stream[stream].stride);
                    inst = g.stream[stream].divisor > 0;
                    int cs = convSlot[stream];
                    if (cs < 0) {
                        cs = static_cast<int>(vbs.size());
                        DrawVBB nb{};
                        nb.nvnSlot = stream;
                        nb.dummy = false;
                        nb.stride = 0;
                        nb.inst = inst;
                        nb.srcStride = stride;
                        vbs.push_back(nb);
                        convSlot[stream] = cs;
                    }
                    const uint32_t dstOff = vbs[cs].stride;
                    vbs[cs].stride += 16;
                    vbs[cs].conv.push_back({off, dstOff, static_cast<uint8_t>(convKind)});
                    vattrs.push_back({static_cast<int>(loc), cs, dstOff, "float32x4"});
                    convAdded = true;
                    ok = true;
                } else if (!convKind && vf.name && streamOk) {
                    stride = static_cast<uint32_t>(g.stream[stream].stride);
                    inst = g.stream[stream].divisor > 0;
                    if (vf.cls != wantCls) {
                        once_log(g, "attrclass:" + std::to_string(loc) + ":" + vs->hash,
                                 "vertex attr loc %u class mismatch for %s (shader type %d, attr class %d); treated missing", loc,
                                 vs->hash.c_str(), wantCls, vf.cls);
                    } else {
                        ok = true;
                    }
                }
            }
            if (ok) {
                if (!convAdded) {
                    if (streamSlot[stream] < 0) {
                        streamSlot[stream] = static_cast<int>(vbs.size());
                        vbs.push_back({stream, false, stride, inst});
                    }
                    vattrs.push_back({static_cast<int>(loc), streamSlot[stream], off, vf.name});
                }
            } else {
                {
                    const int dfmt = loc < g.attr_count ? g.attr[loc].format : -1;
                    const int dstream = loc < g.attr_count ? g.attr[loc].stream : -1;
                    once_log(g, "attrmiss:" + std::to_string(loc) + ":" + vs->hash,
                             "vertex attr loc %u unbound for %s (fmt=%d stream=%d); using zero default", loc, vs->hash.c_str(), dfmt, dstream);
                }
                needDummy = true;
                VBA a;
                a.loc = static_cast<int>(loc);
                a.slot = -1;
                a.off = 0;
                a.fmt = in.type == ScalarType::Uint ? "uint32x4" : in.type == ScalarType::Sint ? "sint32x4" : "float32x4";
                vattrs.push_back(a);
            }
        }
    }
    // WebGPU exposes at most 8 vertex buffer slots, but NVN shaders can consume more vertex streams (some FFW meshes
    // use 9).  Interleave two same-step streams into one wider stream and shift the second stream's attribute offsets.
    while (static_cast<int>(vbs.size()) + (needDummy ? 1 : 0) > 8) {
        int mi = -1, mj = -1;
        for (int i = 0; i < static_cast<int>(vbs.size()) && mi < 0; ++i) {
            if (vbs[i].dummy || !vbs[i].conv.empty()) continue;
            for (int j = i + 1; j < static_cast<int>(vbs.size()); ++j) {
                if (vbs[j].dummy || !vbs[j].conv.empty() || vbs[j].inst != vbs[i].inst) continue;
                if (static_cast<uint64_t>(vbs[i].stride) + vbs[j].stride > 2048) continue;
                mi = i; mj = j; break;
            }
        }
        if (mi < 0) break;
        const int slotA = vbs[mi].nvnSlot, slotB = vbs[mj].nvnSlot;
        const uint32_t oldStride = vbs[mi].stride;
        const uint32_t addStride = vbs[mj].stride;
        vbs[mi].extra.push_back({vbs[mj].nvnSlot, addStride, oldStride});
        for (const VBBComp& c : vbs[mj].extra) vbs[mi].extra.push_back({c.nvnSlot, c.stride, oldStride + c.off});
        vbs[mi].stride = oldStride + addStride;
        for (VBA& a : vattrs) {
            if (a.slot == mj) { a.slot = mi; a.off += oldStride; }
            else if (a.slot > mj) --a.slot;
        }
        vbs.erase(vbs.begin() + mj);
        once_log(g, "vbmerge:" + vs->hash, "merged NVN vertex streams %d+%d into one slot (stride %u+%u=%u) for %s",
                 slotA, slotB, oldStride, addStride, vbs[mi].stride, vs->hash.c_str());
    }
    int dummySlot = -1;
    if (needDummy) {
        if (vbs.size() >= 8) {
            skip_draw(g, "too-many-vbs");
            std::string det = "vs=" + vs->hash + " fs=" + fs->hash + " vbs=" + std::to_string(vbs.size()) + " needDummy=1 attr_count=" + std::to_string(g.attr_count) + " streams=" + std::to_string(g.stream_count) + " strides:";
            for (uint32_t k = 0; k < g.stream_count && k < 16; ++k) det += " s" + std::to_string(k) + "=" + std::to_string(g.stream[k].stride) + "/d" + std::to_string(g.stream[k].divisor);
            det += " vs_in:";
            for (const ShaderIo& in : vs->refl.inputs) det += " loc" + std::to_string(in.location) + "x" + std::to_string(in.components) + " ty" + std::to_string((int)in.type);
            det += " attrs:";
            for (uint32_t k = 0; k < g.attr_count && k < 16; ++k) det += " a" + std::to_string(k) + "=f" + std::to_string(g.attr[k].format) + "/s" + std::to_string(g.attr[k].stream);
            once_log(g, "vbs-many:" + vs->hash, "draw skipped too-many-vbs: %s", det.c_str());
            return;
        }
        dummySlot = static_cast<int>(vbs.size());
        vbs.push_back({-1, true, 32, false});
        for (VBA& a : vattrs)
            if (a.slot < 0) a.slot = dummySlot;
    }
    if (vbs.size() > 8) {
        skip_draw(g, "too-many-vbs");
        once_log(g, "vbs-many2:" + vs->hash, "draw skipped too-many-vbs: vs=%s fs=%s vbs=%zu", vs->hash.c_str(), fs->hash.c_str(), vbs.size());
        return;
    }

#if NX_WEB_PROF
    { const double t = prof_ms(); g.prof_d_vb += t - d_mark; d_mark = t; }
#endif
    // render targets
    using RTarget = DrawRTarget;
    std::vector<RTarget>& rts = g.sc_rts;
    rts.clear();
    if (rts.capacity() < 8) rts.reserve(8);
    const uint32_t ncolor = std::min<uint32_t>(g.color_targets, 8);
    uint32_t fbw = 0, fbh = 0;
    for (uint32_t i = 0; i < ncolor; ++i) {
        Texture* t = g.color_target[i].get();
        if (!t) { rts.push_back({}); continue; }
        RTex* rt = ensure_remote_texture(g, t, true);
        if (!rt || rt->depth) { rts.push_back({}); continue; }
        uint32_t mip = 0, layer = 0;
        if (g.color_has_view[i]) {
            const TextureViewInfo& v = g.color_view[i];
            if (v.has_levels) mip = static_cast<uint32_t>(std::max(0, std::min<int>(v.min_level, static_cast<int>(rt->mips) - 1)));
            if (v.has_layers) layer = static_cast<uint32_t>(std::max(0, v.min_layer));
        }
        rts.push_back({t->id, mip, layer, &rt->format});
        if (!fbw) { fbw = rt->w; fbh = rt->h; }
    }
    RTarget drt{};
    bool hasDepthTarget = false;
    if (g.depth_target) {
        Texture* dt = g.depth_target.get();
        RTex* rt = ensure_remote_texture(g, dt, true);
        if (rt && rt->depth) {
            g.depth_target_ids.insert(dt->id);
            uint32_t mip = 0, layer = 0;
            if (g.depth_has_view) {
                if (g.depth_view.has_levels) mip = static_cast<uint32_t>(std::max(0, std::min<int>(g.depth_view.min_level, static_cast<int>(rt->mips) - 1)));
                if (g.depth_view.has_layers) layer = static_cast<uint32_t>(std::max(0, g.depth_view.min_layer));
            }
            drt = {dt->id, mip, layer, &rt->format};
            hasDepthTarget = true;
            if (!fbw) { fbw = rt->w; fbh = rt->h; }
        }
    }
    bool anyColor = false;
    for (const RTarget& t : rts) if (t.id) anyColor = true;
    const bool zeroTarget = !anyColor && !hasDepthTarget;
    if (zeroTarget) {
        // NVN draws with no render targets: the fragment shader writes storage images/buffers only.  WebGPU needs at least
        // one attachment, so the presenter binds a throwaway rgba8unorm target sized to the viewport/scissor.
        const double vx0 = g.nvp > 0 ? g.vp[0][0] : 0.0, vy0 = g.nvp > 0 ? g.vp[0][1] : 0.0;
        const double vw0 = g.nvp > 0 ? g.vp[0][2] : (g.nsc > 0 ? g.sc[0][2] : 0.0);
        const double vh0 = g.nvp > 0 ? g.vp[0][3] : (g.nsc > 0 ? g.sc[0][3] : 0.0);
        if (vw0 > 0 && vh0 > 0) {
            fbw = static_cast<uint32_t>(std::ceil(std::max(vw0, vx0 + vw0)));
            fbh = static_cast<uint32_t>(std::ceil(std::max(vh0, vy0 + vh0)));
        }
        if (!fbw || !fbh) { skip_draw(g, "zero-fb"); return; }
        once_log(g, "zt:" + vs->hash + ":" + fs->hash, "zero-target draw vs=%s fs=%s fb=%ux%u nvp=%u nsc=%u", vs->hash.c_str(), fs->hash.c_str(), fbw, fbh, g.nvp, g.nsc);
    }
    if (!fbw || !fbh) { skip_draw(g, "zero-fb"); return; }
    if (!g.table_textures.empty()) {
        for (const RTarget& t : rts) if (t.id && g.table_textures.count(t.id)) g.table_rt_dirty.insert(t.id);
        if (hasDepthTarget && g.table_textures.count(drt.id)) g.table_rt_dirty.insert(drt.id);
    }

    // pipeline color target state
    uint32_t maxOut = 0;
    for (const ShaderIo& o : fs->refl.outputs) {
        const uint32_t e = o.array ? o.array : 1;
        if (o.location + e > maxOut) maxOut = o.location + e;
    }
    maxOut = std::min<uint32_t>(maxOut, 8);
    uint32_t nonNullColors = 0;
    for (uint32_t i = 0; i < rts.size(); ++i) if (rts[i].id) nonNullColors = i + 1;
    const uint32_t targetCount = std::min<uint32_t>(8, std::max(nonNullColors, maxOut));
    // NVN fixed-function alpha test (fragment output 0 alpha vs SetAlphaRef): WebGPU has no such pipeline state, so the
    // fragment WGSL gets a per-(function, ref) variant that discards failing fragments (see wgsl_alpha above).
    const bool alphaTest = fs && nonNullColors > 0 &&
                           g.color.alpha_test >= NVN_ALPHA_FUNC_NEVER && g.color.alpha_test <= NVN_ALPHA_FUNC_GEQUAL;
    const int alphaFunc = alphaTest ? g.color.alpha_test : 0;
    uint32_t alphaRefBits = 0;
    if (alphaTest && alphaFunc != NVN_ALPHA_FUNC_NEVER) {
        const float ref = g.alpha_ref;
        std::memcpy(&alphaRefBits, &ref, 4);
    }

#if NX_WEB_PROF
    { const double t = prof_ms(); g.prof_d_rt += t - d_mark; d_mark = t; }
#endif
    const std::vector<BindUniConv>& uniConvs = bp.uniConvs;
    std::vector<DrawIntFloatKey>& intFloatKeys = g.sc_int_float;
    std::vector<DrawSwzKey>& swizzleKeys = g.sc_swz;
    intFloatKeys.clear(); swizzleKeys.clear();
    if (intFloatKeys.capacity() < 8) intFloatKeys.reserve(8);
    if (swizzleKeys.capacity() < 8) swizzleKeys.reserve(8);
    struct StxVarRewrite { int stageId; std::string name, fmt; };
    std::vector<StxVarRewrite> stxVarRewrites;   // storage texture declarations whose WGSL format/access must change

    Batch& b = g.batch;
    std::string& layoutJson = g.sc_layout; std::string& bindsJson = g.sc_binds; std::string& pkey = g.sc_pkey;
    layoutJson.clear(); bindsJson.clear(); pkey.clear();
    if (bindsJson.capacity() < 512) bindsJson.reserve(512);
    // Pipeline structural hash: fed from compact per-binding records with the same information the serialized pkey +
    // layoutJson strings carried, so cache-hit draws never build those strings. They are rebuilt only on a miss.
    std::vector<DrawBindRec>& bindRecs = g.sc_bind_recs;
    bindRecs.clear();
    if (bindRecs.capacity() < 16) bindRecs.reserve(16);
    PipeHasher h;
    h.u32(0x7634u);
    g.pipe_str_cache.add(h, vs, vs->hash);
    g.pipe_str_cache.add(h, fs, fs->hash);
    h.str(topo);
    if (indexed && std::strcmp(topo, "triangle-strip") == 0) h.str(indexFmt.c_str());
    std::vector<std::pair<const std::string*, const char*>>& varSampleType = g.sc_varSampleType;
    varSampleType.clear();   // WGSL texture var base -> sample type name (for paired samplers)
    if (varSampleType.capacity() < 16) varSampleType.reserve(16);

    for (const LBind& lb : bp.binds) {
        const WgslVar& v = *lb.var;
        const std::string& ty = v.type;
        const DescriptorBinding* rb = lb.refl;
        if (v.kind == 1) {
            bool zero = false;
            int marker = 0;   // 1 support buffer, 2 driver constants
            size_t off = 0;
            uint32_t len = 0;
            if (v.name == "nxrt_sids") {
                const int N = nxrt_sids_count(lb.sh);
                if (N > 0) {
                    std::vector<uint32_t> sv(static_cast<size_t>(N) * 4, 0);
                    for (int k = 0; k < N; ++k) {
                        for (const DescriptorBinding& rbk : lb.sh->refl.bindings) {
                            if (rbk.set == 2 && rbk.binding == static_cast<uint32_t>(128 + k) &&
                                (rbk.type == DescriptorType::CombinedImageSampler || rbk.type == DescriptorType::SampledImage)) {
                                TexHandleRes tr;
                                resolve_tex_handle(g, lb.stageId, rbk, tr);
                                // A sampled texture evicted while idle (or skipped by a pool scan) is recreated and re-uploaded
                                // here, before the draw that needs it; its table registration is re-emitted too.
                                if (tr.hold && g.pool_skipped.find(tr.hold->id) != g.pool_skipped.end()) {
                                    remote_texture_for_use(g, tr.hold.get(), true, false);
                                }
                                sv[static_cast<size_t>(k) * 4] = tr.sid;
                                break;
                            }
                        }
                    }
                    off = b.add_cat(2, sv.data(), sv.size() * 4);
                    len = static_cast<uint32_t>(sv.size() * 4);
                } else zero = true;
            } else if (rb && rb->nvn.source == NvnSource::SupportBuffer) marker = 1;
            else if (rb && rb->nvn.source == NvnSource::DriverConstants) marker = 2;
            else if (rb && rb->nvn.source == NvnSource::ConstantData) {
                if (!lb.sh->constants.empty()) {
                    off = add_host_cat_cached(g, 2, lb.sh->constants.data(), lb.sh->constants.size());
                    len = static_cast<uint32_t>(lb.sh->constants.size());
                } else zero = true;
            } else if (rb && rb->nvn.source == NvnSource::UniformBlock) {
                const int idx = rb->nvn.index;
                if (idx >= 0 && idx < 16 && lb.stageId >= 0 && lb.stageId < 6 && g.ubo[lb.stageId][idx].addr &&
                    g.ubo[lb.stageId][idx].size) {
                    const uint32_t n = static_cast<uint32_t>(std::min<uint64_t>(g.ubo[lb.stageId][idx].size, 65536));
                    off = add_guest_cat_cached(g, 2, g.ubo[lb.stageId][idx].addr, n, n);
                    len = n;
                } else zero = true;
            } else if (rb && rb->nvn.source == NvnSource::PushConstants) {
                const int slot = rb->nvn.index;
                if (slot >= 0 && slot < 8) {
                    off = add_host_cat_cached(g, 2, g.push_gfx[slot], 256);
                    len = 256;
                } else zero = true;
            } else zero = true;
            const bool uniConv = [&] {
                for (const BindUniConv& u : uniConvs) if (u.g == lb.g && u.b == lb.b) return true;
                return false;
            }();
            {
                DrawBindRec rec;
                rec.kind = 0; rec.g = lb.g; rec.b = lb.b; rec.vis = lb.vis; rec.flags = uniConv ? 1 : 0;
                bindRecs.push_back(rec);
                h.u32(rec.kind); h.u32(rec.g); h.u32(rec.b); h.i32(rec.vis); h.u32(rec.flags);
            }
            {
                char jb[256];
                JLine j{jb};
                j.raw("{\"g\":"); j.u64(lb.g);
                j.raw(",\"b\":"); j.u64(lb.b);
                if (marker == 1) j.raw(",\"sup\":true");
                else if (marker == 2) j.raw(",\"drv\":true");
                else if (zero) j.raw(",\"z\":true");
                else { j.raw(",\"off\":"); j.u64(off); j.raw(",\"len\":"); j.u64(len); }
                if (uniConv && !zero) j.raw(",\"sread\":true");
                j.raw("}");
                if (!bindsJson.empty()) bindsJson += ',';
                bindsJson.append(jb, static_cast<size_t>(j.p - jb));
            }
            continue;
        }
        if (v.kind == 2) {
            const bool ro = !v.rw;
            bool zero = false;
            size_t off = 0;
            uint32_t len = 0;
            const int idx = rb ? rb->nvn.index : -1;
            std::string dirtyAddr;
            uint32_t dirtySize = 0;
            std::string uploadAddr;
            uint32_t uploadAddrSize = 0;
            auto resolveBuf = [&](uint64_t addr, uint64_t size) {
                const uint64_t want = std::min<uint64_t>(size, 64ull << 20);
                const uint32_t n = static_cast<uint32_t>((want + 3) & ~3ull);
                if (n == 0) { zero = true; return; }
                const BufKey bkey{addr, n};
                g.buf_last_use[bkey] = g.presents.load(std::memory_order_relaxed);
                if (g.gpu_buf_dirty.count(bkey) || (n <= kGpuSyncMax && g.small_shadow.count(bkey))) {
                    bool usedShadow = false;
                    buf_use_shadow(g, bkey, addr, n, usedShadow);
                    const std::string key = storage_buf_key(addr, n);
                    if (usedShadow) { dirtyAddr = key; dirtySize = n; return; }
                    off = add_guest_cat_cached(g, 3, addr, static_cast<size_t>(want), n); len = n;
                    uploadAddr = key; uploadAddrSize = n;
                    return;
                }
                off = add_guest_cat_cached(g, 3, addr, static_cast<size_t>(want), n); len = n;
            };
            if (rb && rb->nvn.source == NvnSource::UniformAsStorage && idx >= 0 && idx < 16 && lb.stageId >= 0 && lb.stageId < 6 &&
                g.ubo[lb.stageId][idx].addr && g.ubo[lb.stageId][idx].size) {
                resolveBuf(g.ubo[lb.stageId][idx].addr, g.ubo[lb.stageId][idx].size);
            } else if (idx >= 0 && idx < 16 && lb.stageId >= 0 && lb.stageId < 6 && g.ssbo[lb.stageId][idx].addr &&
                g.ssbo[lb.stageId][idx].size) {
                if (g.ssbo[lb.stageId][idx].size > (64ull << 20))
                    once_log(g, "ssbo-cap:" + lb.sh->hash, "storage buffer of %s larger than 64 MiB (%llu) truncated", lb.sh->hash.c_str(),
                             static_cast<unsigned long long>(g.ssbo[lb.stageId][idx].size));
                resolveBuf(g.ssbo[lb.stageId][idx].addr, g.ssbo[lb.stageId][idx].size);
            } else zero = true;
            {
                DrawBindRec rec;
                rec.kind = 1; rec.g = lb.g; rec.b = lb.b; rec.vis = lb.vis; rec.flags = ro ? 1 : 0;
                bindRecs.push_back(rec);
                h.u32(rec.kind); h.u32(rec.g); h.u32(rec.b); h.i32(rec.vis); h.u32(rec.flags);
            }
            {
                char jb[320];
                JLine j{jb};
                j.raw("{\"g\":"); j.u64(lb.g);
                j.raw(",\"b\":"); j.u64(lb.b);
                if (zero) j.raw(",\"z\":true");
                else if (!dirtyAddr.empty()) { j.raw(",\"addr\":"); j.qstr(dirtyAddr.c_str()); j.raw(",\"size\":"); j.u64(dirtySize); }
                else {
                    if (!uploadAddr.empty()) { j.raw(",\"addr\":"); j.qstr(uploadAddr.c_str()); j.raw(",\"size\":"); j.u64(uploadAddrSize); }
                    j.raw(",\"off\":"); j.u64(off); j.raw(",\"len\":"); j.u64(len);
                }
                j.raw("}");
                if (!bindsJson.empty()) bindsJson += ',';
                bindsJson.append(jb, static_cast<size_t>(j.p - jb));
            }
            continue;
        }
        const bool is_sampler = (v.kind == 3 || v.kind == 4);
        const bool is_stx = v.kind == 5;
        const bool is_tex = v.kind == 6;
        if (is_sampler) {
            const bool cmp = v.kind == 4;
            bool nonFiltering = false;
            for (const auto& kv : varSampleType) {
                if (*kv.first != v.base) continue;
                nonFiltering = kv.second[0] == 'u' || kv.second[0] == 's';   // "uint" / "unfilterable-float" / "sint"
                break;
            }
            SamplerPool* spoolPtr = g.spool.get();
            uint64_t shandle = 0;
            bool sCache = false;
            const uint64_t spVer = spoolPtr ? spoolPtr->version : 0, spUid = spoolPtr ? spoolPtr->uid : 0;
            if (rb && raw_tex_handle(g, lb.stageId, *rb, shandle)) {
                const SmpBindCache& c = lb.smc;
                if (c.valid && c.handle == shandle && c.spool == spoolPtr && c.spUid == spUid && c.spVer == spVer &&
                    c.cmp == cmp && c.nf == nonFiltering) {
                    DrawBindRec rec;
                    rec.kind = 2; rec.g = lb.g; rec.b = lb.b; rec.vis = lb.vis;
                    rec.flags = static_cast<uint8_t>((cmp ? 1 : 0) | (nonFiltering ? 2 : 0));
                    bindRecs.push_back(rec);
                    h.u32(rec.kind); h.u32(rec.g); h.u32(rec.b); h.i32(rec.vis); h.u32(rec.flags);
                    if (!bindsJson.empty()) bindsJson += ',';
                    bindsJson += c.bindFrag;
                    continue;
                }
                sCache = true;
            }
            const size_t bj0 = bindsJson.size();
            const bool bjHad = !bindsJson.empty();
            TexHandleRes res;
            if (rb) resolve_tex_handle(g, lb.stageId, *rb, res);
            SamplerInfo smp{};
            bool have = res.has_smp;
            if (!lb.loggedFlag || !(*lb.loggedFlag & 1))
            {
                if (lb.loggedFlag) *lb.loggedFlag |= 1;
                std::string key = "smpres:" + lb.sh->hash + ":" + std::to_string(lb.stageId) + ":" + std::to_string(lb.b);
                if (!once_known(g, key)) {
                    const RTex* srt = nullptr;
                    if (res.hold) { auto rit = g.rtex.find(res.hold->id); if (rit != g.rtex.end()) srt = &rit->second; }
                    std::string msg = std::string("SAMPLER ") + lb.sh->hash + " " + v.name + " b" + std::to_string(lb.b) +
                                      ": tex=" + std::to_string(res.hold ? res.hold->id : 0) + " " +
                                      std::to_string(res.hold ? res.hold->b.width : 0) + "x" + std::to_string(res.hold ? res.hold->b.height : 0) +
                                      " layers=" + std::to_string(res.has_view ? res.view.min_layer : -1) + "/" +
                                      std::to_string(res.has_view ? res.view.num_layers : -1) + " mip=" +
                                      std::to_string(res.has_view ? res.view.min_level : -1) + "/" +
                                      std::to_string(res.has_view ? res.view.num_levels : -1) + " sid=" + std::to_string(res.sid) +
                                      " wgslfmt=" + std::string(srt ? srt->format.c_str() : "none") + (srt ? (srt->full ? " full" : " ro") : "") +
                                      (srt ? (srt->uploadedOnce ? " upl" : " noupl") : "");
                    once_log(g, key, "%s", msg.c_str());
                }
            }
            if (have) smp = res.smp;
            else { smp.mag_filter = NVN_MAG_FILTER_LINEAR; smp.min_filter = NVN_MIN_FILTER_LINEAR; smp.wrap_s = smp.wrap_t = smp.wrap_r = NVN_WRAP_MODE_CLAMP_TO_EDGE; smp.lod_min = 0; smp.lod_max = 32; smp.max_anisotropy = 1; }
            if (cmp && smp.compare_mode != NVN_COMPARE_MODE_COMPARE_R_TO_TEXTURE) {
                smp.compare_mode = NVN_COMPARE_MODE_COMPARE_R_TO_TEXTURE;
                smp.compare_func = NVN_COMPARE_FUNC_LESS;
            } else if (!cmp) {
                smp.compare_mode = NVN_COMPARE_MODE_NONE;
            }
            if (nonFiltering) {
                smp.mag_filter = NVN_MAG_FILTER_NEAREST;
                smp.min_filter = NVN_MIN_FILTER_NEAREST;
                smp.max_anisotropy = 1;
            }
            {
                DrawBindRec rec;
                rec.kind = 2; rec.g = lb.g; rec.b = lb.b; rec.vis = lb.vis;
                rec.flags = static_cast<uint8_t>((cmp ? 1 : 0) | (nonFiltering ? 2 : 0));
                bindRecs.push_back(rec);
                h.u32(rec.kind); h.u32(rec.g); h.u32(rec.b); h.i32(rec.vis); h.u32(rec.flags);
            }
            {
                char jb[384];
                JLine j{jb};
                j.raw("{\"g\":"); j.u64(lb.g);
                j.raw(",\"b\":"); j.u64(lb.b);
                j.raw(",\"sm\":");
                j.u64(sampler_id_for(g, smp));
                j.raw("}");
                if (!bindsJson.empty()) bindsJson += ',';
                bindsJson.append(jb, static_cast<size_t>(j.p - jb));
            }
            if (sCache) {
                SmpBindCache& c = lb.smc;
                c.valid = true; c.handle = shandle; c.spool = spoolPtr; c.spUid = spUid; c.spVer = spVer; c.cmp = cmp; c.nf = nonFiltering;
                c.bindFrag.assign(bindsJson, bjHad ? bj0 + 1 : bj0, bindsJson.size() - (bjHad ? bj0 + 1 : bj0));
            }
            continue;
        }
        if (is_stx) {
            // texture_storage_2d<rgba8unorm, write>
            const std::string fmt = v.stxFmt;
            std::string acc = v.stxAcc.empty() ? "write" : v.stxAcc;
            const std::string& dim = v.dim;
            TexHandleRes res;
            if (rb) resolve_tex_handle(g, lb.stageId, *rb, res);
            RTex* rt = nullptr;
            uint32_t id = 0, mip = 0, layer = 0;
            std::string useFmt = fmt;
            bool useMirror = false;
            if (res.hold) {
                rt = remote_texture_for_use(g, res.hold.get(), true, true);
                if (rt) {
                    const std::string targetFmt = wgpu_storage_format(rt->format);
                    const bool srgbView = (targetFmt == "rgba8unorm") && (rt->format == "rgba8unorm-srgb" || rt->format == "bgra8unorm" || rt->format == "bgra8unorm-srgb");
                    once_log(g, "gstx:" + lb.sh->hash + ":" + v.name,
                             "graphics storage texture %s %s tex=%u actual=%s target=%s wgslfmt=%s acc=%s dim=%s", lb.sh->hash.c_str(), v.name.c_str(),
                             res.hold->id, rt->format.c_str(), targetFmt.c_str(), fmt.c_str(), acc.c_str(), dim.c_str());
                    if (targetFmt != rt->format && !srgbView) useMirror = true;   // non-storage format (e.g. rg16float): write a rgba16float mirror
                    useFmt = targetFmt;
                    id = res.hold->id;
                    if (res.has_view && res.view.has_levels) mip = static_cast<uint32_t>(std::max(0, res.view.min_level));
                    if (res.has_view && res.view.has_layers) layer = static_cast<uint32_t>(std::max(0, res.view.min_layer));
                }
            }
            bool stxRewrite = false;
            if (acc == "read_write") { acc = "write"; stxRewrite = true; }
            if (useFmt != fmt) {
                if (acc != "write") { skip_draw(g, "stx-format-mismatch"); return; }
                stxRewrite = true;
            }
            if (stxRewrite) stxVarRewrites.push_back({lb.stageId, v.name, useFmt});
            {
                DrawBindRec rec;
                rec.kind = 3; rec.g = lb.g; rec.b = lb.b; rec.vis = lb.vis; rec.flags = useMirror ? 1 : 0;
                std::snprintf(rec.sxFmt, sizeof rec.sxFmt, "%s", useFmt.c_str());
                std::snprintf(rec.sxAcc, sizeof rec.sxAcc, "%s", acc.c_str());
                rec.s1 = dim.c_str();
                bindRecs.push_back(rec);
                h.u32(rec.kind); h.u32(rec.g); h.u32(rec.b); h.i32(rec.vis); h.u32(rec.flags);
                h.str(rec.sxFmt); h.str(rec.sxAcc); h.str(rec.s1);
            }
            {
                char jb[256];
                JLine j{jb};
                j.raw("{\"g\":"); j.u64(lb.g);
                j.raw(",\"b\":"); j.u64(lb.b);
                j.raw(",\"id\":"); j.u64(id);
                j.raw(",\"mip\":"); j.u64(mip);
                j.raw(",\"layer\":"); j.u64(layer);
                j.raw(",\"dim\":"); j.qstr(dim.c_str());
                if (useMirror) j.raw(",\"mir\":true,\"wr\":true");
                j.raw("}");
                if (!bindsJson.empty()) bindsJson += ',';
                bindsJson.append(jb, static_cast<size_t>(j.p - jb));
            }
            continue;
        }
        if (is_tex) {
            const std::string dim = v.dim;
            const bool isDepth = v.isDepth;
            const std::string scalar = v.scalar == 1 ? "sint" : (v.scalar == 2 ? "uint" : "float");
            TexturePool* tpoolPtr = g.tpool.get();
            uint64_t thandle = 0;
            bool tCache = false;
            const uint64_t tpVer = tpoolPtr ? tpoolPtr->version : 0, tpUid = tpoolPtr ? tpoolPtr->uid : 0;
            const uint32_t curTexGen = g.texGen.load(std::memory_order_relaxed);
            if (rb && raw_tex_handle(g, lb.stageId, *rb, thandle)) {
                const TexBindCache& c = lb.txc;
                if (c.valid && c.handle == thandle && c.tpool == tpoolPtr && c.tpUid == tpUid && c.tpVer == tpVer &&
                    c.texGen == curTexGen) {
                    // A cached binding still samples this texture every frame: refresh its idle-eviction timestamp.
                    auto cit = g.rtex.find(c.id);
                    if (cit != g.rtex.end()) cit->second.lastUse = g.presents.load(std::memory_order_relaxed);
                    DrawBindRec rec;
                    rec.kind = 4; rec.g = lb.g; rec.b = lb.b; rec.vis = lb.vis;
                    rec.flags = static_cast<uint8_t>((c.depthAsFloat ? 1 : 0) | (c.hasSwz ? 2 : 0));
                    for (int q = 0; q < 4; ++q) rec.swz[q] = c.swz[q];
                    rec.s1 = c.sampleType; rec.s2 = v.dim.c_str();
                    bindRecs.push_back(rec);
                    h.u32(rec.kind); h.u32(rec.g); h.u32(rec.b); h.i32(rec.vis); h.u32(rec.flags);
                    h.str(rec.s1); h.str(rec.s2);
                    for (int q = 0; q < 4; ++q) h.i32(rec.swz[q]);
                    if (c.hasSwz) swizzleKeys.push_back({lb.g, lb.b, c.swz});
                    if (c.intAsFloat) intFloatKeys.push_back({lb.g, lb.b, c.intFmt});
                    varSampleType.push_back({&v.base, c.sampleType});
                    if (!bindsJson.empty()) bindsJson += ',';
                    bindsJson += c.bindFrag;
                    continue;
                }
                tCache = true;
            }
            const size_t bj0 = bindsJson.size();
            const bool bjHad = !bindsJson.empty();
            TexHandleRes res;
            if (rb) resolve_tex_handle(g, lb.stageId, *rb, res);
            RTex* rt = nullptr;
            uint32_t id = 0, mip = 0, mips = 1, layer = 0, layers = 1, texLayers = 1, texMips = 1;
            if (res.hold) {
                rt = remote_texture_for_use(g, res.hold.get(), true);
                if (rt) {
                    const bool hasView = res.has_view;
                    const TextureViewInfo& vw = res.view;
                    texMips = rt->mips > 0 ? rt->mips : 1;
                    texLayers = rt->layers > 0 ? rt->layers : 1;
                    mip = (hasView && vw.has_levels) ? static_cast<uint32_t>(std::max(0, std::min<int>(vw.min_level, static_cast<int>(texMips) - 1))) : 0;
                    mips = (hasView && vw.has_levels && vw.num_levels > 0)
                               ? static_cast<uint32_t>(std::min<int>(vw.num_levels, static_cast<int>(texMips) - static_cast<int>(mip)))
                               : (texMips - mip);
                    if (mips == 0) mips = 1;
                    if (dim == "2d-array") {
                        layer = (hasView && vw.has_layers) ? static_cast<uint32_t>(std::max(0, vw.min_layer)) : 0;
                        layers = (hasView && vw.has_layers && vw.num_layers > 0) ? static_cast<uint32_t>(vw.num_layers) : texLayers;
                    } else if (dim == "cube") {
                        layer = (hasView && vw.has_layers) ? static_cast<uint32_t>(std::max(0, vw.min_layer)) : 0;
                        layers = 6;
                    } else if (dim == "cube-array") {
                        layer = (hasView && vw.has_layers) ? static_cast<uint32_t>(std::max(0, vw.min_layer)) : 0;
                        layers = (hasView && vw.has_layers && vw.num_layers > 0) ? static_cast<uint32_t>(vw.num_layers) : texLayers;
                    } else {
                        layer = (hasView && vw.has_layers) ? static_cast<uint32_t>(std::max(0, vw.min_layer)) : 0;
                        layers = 1;
                    }
                    if (dim == "cube" && texLayers < 6) {
                        once_log(g, "cube-short:" + std::to_string(id), "texture %u used as cube has only %u layers; binding fallback", id, texLayers);
                        rt = nullptr;
                    } else {
                        id = res.hold->id;
                    }
                }
            }
            const std::array<int, 4> swz = effective_tex_swizzle(res.hold.get(), res);
            if (!lb.loggedFlag || !(*lb.loggedFlag & 1)) {
                if (lb.loggedFlag) *lb.loggedFlag |= 1;
                std::string key = "texres:" + lb.sh->hash + ":" + std::to_string(lb.stageId) + ":" + std::to_string(lb.b);
                if (!once_known(g, key)) {
                    std::string msg = std::string("TEX ") + lb.sh->hash + " " + v.name + " b" + std::to_string(lb.b) +
                                      ": tex=" + std::to_string(res.hold ? res.hold->id : 0) + " " +
                                      std::to_string(res.hold ? res.hold->b.width : 0) + "x" + std::to_string(res.hold ? res.hold->b.height : 0) +
                                      " dim=" + dim + " mip=" + std::to_string(mip) + "/" + std::to_string(mips) + " layer=" +
                                      std::to_string(layer) + "/" + std::to_string(layers) + " sid=" + std::to_string(res.sid) +
                                      " wgslfmt=" + std::string(rt ? rt->format.c_str() : "none") + (rt ? (rt->full ? " full" : " ro") : "") +
                                      (rt ? (rt->uploadedOnce ? " upl" : " noupl") : "");
                    if (!swz_identity(swz)) {
                        msg += " swz=" + std::to_string(swz[0]) + std::to_string(swz[1]) + std::to_string(swz[2]) + std::to_string(swz[3]);
                    }
                    once_log(g, key, "%s", msg.c_str());
                }
            }
            const std::string& tyn = v.tyn;
            const bool depthAsFloat = rt && rt->depth && !isDepth && tyn == "texture_2d<f32>";
            bool intAsFloat = false;
            const int texCls = rt ? rt->texClass : 0;
            if (rt && !isDepth && !depthAsFloat && scalar == "float" && (texCls == 1 || texCls == 2) &&
                v.isFloat32Tex && !v.usesTextureSample) {
                intAsFloat = true;
            }
            const bool hasSwz = !swz_identity(swz) && !intAsFloat;
            if (hasSwz) swizzleKeys.push_back({lb.g, lb.b, swz});
            if (rt) {
                if (depthAsFloat) {
                    once_log(g, "depthvar:" + lb.sh->hash + ":" + std::to_string(lb.b),
                             "depth-as-float binding: sh=%s stage=%d b=%u var=%s tex=%u %dx%d nvnfmt=%d wgsl=%s -> r32float depth mirror",
                             lb.sh->hash.c_str(), lb.stageId, lb.b, v.name.c_str(), res.hold->id, res.hold->b.width, res.hold->b.height,
                             res.hold->b.format, rt->format.c_str());
                } else if (intAsFloat) {
                    intFloatKeys.push_back({lb.g, lb.b, texCls == 2 ? "u32" : "i32"});
                    once_log(g, "intvar:" + lb.sh->hash + ":" + std::to_string(lb.b),
                             "int-as-float binding: sh=%s stage=%d b=%u var=%s tex=%u type=%s wgslfmt=%s -> integer texture variant",
                             lb.sh->hash.c_str(), lb.stageId, lb.b, v.name.c_str(), res.hold->id, ty.c_str(), rt->format.c_str());
                } else {
                    const int cls = rt->texClass;
                    bool okClass;
                    if (isDepth) okClass = (cls == 3);
                    else if (scalar == "sint") okClass = (cls == 1);
                    else if (scalar == "uint") okClass = (cls == 2);
                    else okClass = (cls == 0);
                    if (!okClass) {
                        skip_draw(g, isDepth ? "tex-class-depth" : (scalar == "float" ? ("tex-class-float-got" + std::to_string(cls))
                                                                                          : ("tex-class-" + scalar + "-got" + std::to_string(cls))));
                        const FormatInfo* tfi = format_info(res.hold->b.format);
                        once_log(g, "texcls:" + lb.sh->hash + ":" + std::to_string(lb.b) + ":" + std::to_string(cls),
                                 "tex-class skip: sh=%s stage=%d b=%u var=%s type=%s state=%s want=%s tex=%u %dx%d nvnf=%d nvn=%s wgsl=%s",
                                 lb.sh->hash.c_str(), lb.stageId, lb.b, v.name.c_str(), ty.c_str(), v.space.c_str(),
                                 scalar == "float" ? "float" : (isDepth ? "depth" : scalar.c_str()), res.hold->id, res.hold->b.width, res.hold->b.height,
                                 res.hold->b.format, tfi && tfi->name ? tfi->name : "?", rt->format.c_str());
                        return;
                    }
                }
            }
            const char* sampleType;
            if (isDepth) sampleType = "depth";
            else if (depthAsFloat) sampleType = "float";
            else if (intAsFloat) sampleType = texCls == 2 ? "uint" : "sint";
            else if (scalar == "sint") sampleType = "sint";
            else if (scalar == "uint") sampleType = "uint";
            else sampleType = (rt && rt->filterable) ? "float" : (rt ? "unfilterable-float" : "float");
            varSampleType.push_back({&v.base, sampleType});
            {
                DrawBindRec rec;
                rec.kind = 4; rec.g = lb.g; rec.b = lb.b; rec.vis = lb.vis;
                rec.flags = static_cast<uint8_t>((depthAsFloat ? 1 : 0) | (hasSwz ? 2 : 0));
                for (int q = 0; q < 4; ++q) rec.swz[q] = swz[q];
                rec.s1 = sampleType; rec.s2 = v.dim.c_str();
                bindRecs.push_back(rec);
                h.u32(rec.kind); h.u32(rec.g); h.u32(rec.b); h.i32(rec.vis); h.u32(rec.flags);
                h.str(rec.s1); h.str(rec.s2);
                for (int q = 0; q < 4; ++q) h.i32(rec.swz[q]);
            }
            {
                char jb[288];
                JLine j{jb};
                j.raw("{\"g\":"); j.u64(lb.g);
                j.raw(",\"b\":"); j.u64(lb.b);
                j.raw(",\"id\":"); j.u64(id);
                j.raw(",\"mip\":"); j.u64(mip);
                j.raw(",\"mips\":"); j.u64(mips);
                j.raw(",\"layer\":"); j.u64(layer);
                j.raw(",\"layers\":"); j.u64(layers);
                j.raw(",\"dim\":"); j.qstr(dim.c_str());
                if (depthAsFloat) j.raw(",\"dm\":true");
                j.raw("}");
                if (!bindsJson.empty()) bindsJson += ',';
                bindsJson.append(jb, static_cast<size_t>(j.p - jb));
            }
            if (tCache) {
                TexBindCache& c = lb.txc;
                c.valid = true; c.handle = thandle; c.tpool = tpoolPtr; c.tpUid = tpUid; c.tpVer = tpVer; c.texGen = curTexGen;
                c.id = id; c.mip = mip; c.mips = mips; c.layer = layer; c.layers = layers;
                c.depthAsFloat = depthAsFloat; c.intAsFloat = intAsFloat; c.hasSwz = hasSwz; c.swz = swz;
                c.intFmt = texCls == 2 ? "u32" : "i32"; c.sampleType = sampleType;
                c.bindFrag.assign(bindsJson, bjHad ? bj0 + 1 : bj0, bindsJson.size() - (bjHad ? bj0 + 1 : bj0));
            }
            continue;
        }
        // unknown WGSL binding kind (should not happen for Tint WGSL)
        once_log(g, "wvar:" + lb.sh->hash + ":" + v.name, "unclassified WGSL binding %s (%s, space %s) in %s; skipped draw", v.name.c_str(),
                 ty.c_str(), v.space.c_str(), lb.sh->hash.c_str());
        skip_draw(g, "unknown-binding-kind");
        return;
    }
#if NX_WEB_PROF
    { const double t = prof_ms(); g.prof_d_bind += t - d_mark; g.prof_t_bind += t - d_mark; d_mark = t; }
#endif
    bool fsWritesLoc[8] = {};
    for (const ShaderIo& o : fs->refl.outputs) {
        const uint32_t e = o.array ? o.array : 1;
        for (uint32_t k = 0; k < e && o.location + k < 8; ++k) fsWritesLoc[o.location + k] = true;
    }
    // Graphics pipeline cache: the structural hash h already covers the shader pair, topology, binding layout records and
    // specializations; add the shader variant keys, color-target blend/write-mask state, depth/stencil state, primitive
    // state and vertex layout. On a hit neither the pipeline JSON strings nor the pipeline string lookup are built.
    DrawPipeKey dpk;
    {
        for (const auto& rw : stxVarRewrites) { h.i32(rw.stageId); h.str(rw.name.c_str()); h.str(rw.fmt.c_str()); }
        for (const auto& kv : intFloatKeys) { h.u32(kv.g); h.u32(kv.b); h.str(kv.fmt); }
        for (const auto& kv : swizzleKeys) { h.u32(kv.g); h.u32(kv.b); for (int q = 0; q < 4; ++q) h.i32(kv.swz[q]); }
        for (const BindUniConv& u : uniConvs) { h.u32(u.g); h.u32(u.b); }
        h.u32(targetCount);
        if (targetCount == 0 && !hasDepthTarget) h.u32(0x5A444D59u);
        for (uint32_t i = 0; i < targetCount; ++i) {
            const bool has = (i < rts.size() && rts[i].id);
            h.u32(has ? 1u : 0u);
            if (!has) continue;
            h.str(rts[i].fmt->c_str());
            const bool be = (g.color.blend_enable_mask & (1u << i)) != 0;
            h.u32(be ? 1u : 0u);
            if (be) {
                const BlendInfo& bi = g.blend[i];
                h.i32(bi.src_rgb); h.i32(bi.dst_rgb); h.i32(bi.src_a); h.i32(bi.dst_a); h.i32(bi.eq_rgb); h.i32(bi.eq_a);
            }
            h.i32(fsWritesLoc[i] ? (g.chmask.mask[i] & 0xf) : 0);
        }
        if (hasDepthTarget) {
            h.str(drt.fmt->c_str());
            const bool dtest = g.ds.depth_test;
            const bool dwrite = g.ds.depth_test && g.ds.depth_write;
            const bool stest = g.ds.stencil_test;
            h.u32((dtest ? 1u : 0u) | (dwrite ? 2u : 0u) | (stest ? 4u : 0u));
            bool biasOn = false;
            if (g.poly.polygon_mode == NVN_POLYGON_MODE_FILL) biasOn = (g.poly.offset_enables & NVN_POLYGON_OFFSET_ENABLE_FILL) != 0;
            else if (g.poly.polygon_mode == NVN_POLYGON_MODE_LINE) biasOn = (g.poly.offset_enables & NVN_POLYGON_OFFSET_ENABLE_LINE) != 0;
            else if (g.poly.polygon_mode == NVN_POLYGON_MODE_POINT) biasOn = (g.poly.offset_enables & NVN_POLYGON_OFFSET_ENABLE_POINT) != 0;
            const int biasConst = biasOn ? static_cast<int>(std::lrint(g.bias_units)) : 0;
            h.str(compare_name(dtest ? (g.ds.depth_func ? g.ds.depth_func : NVN_DEPTH_FUNC_LESS) : NVN_COMPARE_FUNC_ALWAYS));
            h.str(compare_name(stest ? (g.ds.stencil_func[0] ? g.ds.stencil_func[0] : NVN_STENCIL_FUNC_ALWAYS) : NVN_STENCIL_FUNC_ALWAYS));
            h.str(stencil_op_name(stest ? g.ds.stencil_fail[0] : 0));
            h.str(stencil_op_name(stest ? g.ds.depth_pass[0] : 0));
            h.str(stencil_op_name(stest ? g.ds.depth_fail[0] : 0));
            h.str(compare_name(stest ? (g.ds.stencil_func[1] ? g.ds.stencil_func[1] : NVN_STENCIL_FUNC_ALWAYS) : NVN_STENCIL_FUNC_ALWAYS));
            h.str(stencil_op_name(stest ? g.ds.stencil_fail[1] : 0));
            h.str(stencil_op_name(stest ? g.ds.depth_pass[1] : 0));
            h.str(stencil_op_name(stest ? g.ds.depth_fail[1] : 0));
            h.i32(stest ? static_cast<int>(g.stencil_vmask[0] & 0xff) : 0);
            h.i32(stest ? static_cast<int>(g.stencil_wmask[0] & 0xff) : 0);
            h.i32(stest ? static_cast<int>(g.stencil_ref[0] & 0xff) : 0);
            h.i32(biasConst);
            h.f64(biasOn ? g.bias_factor : 0.0);
            h.f64(biasOn ? g.bias_clamp : 0.0);
        }
        h.str(cull_name(g.poly.cull_face));
        h.str(g.poly.front_face == NVN_FRONT_FACE_CCW ? "ccw" : "cw");
        h.u32(static_cast<uint32_t>(vbs.size()));
        for (const VBB& vb : vbs) { h.u32(vb.inst ? 1u : 0u); h.u32(vb.stride); }
        h.u32(static_cast<uint32_t>(vattrs.size()));
        for (const VBA& a : vattrs) { h.i32(a.loc); h.i32(a.slot); h.u32(a.off); h.str(a.fmt); }
        h.i32(dummySlot);
        h.u32(usesRT ? 1u : 0u);
        h.u32(static_cast<uint32_t>(alphaFunc));
        h.u32(alphaRefBits);
        dpk = {h.a, h.b};
    }
    auto phit = g.draw_pipes.find(dpk);
    const bool pipeCacheHit = phit != g.draw_pipes.end();
    uint32_t pid = 0;
    if (pipeCacheHit) {
        pid = phit->second;
    } else {
    // Pipeline cache miss: rebuild the layout JSON and structural pkey string from the compact binding records.
    layoutJson.clear(); pkey.clear();
    if (layoutJson.capacity() < 384) layoutJson.reserve(384);
    if (pkey.capacity() < 1024) pkey.reserve(1024);
    pkey = "v4|"; pkey += vs->hash; pkey += '|'; pkey += fs->hash; pkey += '|'; pkey += topo; pkey += '|';
    if (indexed && std::strcmp(topo, "triangle-strip") == 0) { pkey += 's'; pkey += indexFmt; }
    for (const DrawBindRec& rec : bindRecs) {
        if (!layoutJson.empty()) layoutJson += ',';
        layoutJson += '{';
        switch (rec.kind) {
        case 0: {
            const bool uniConv = (rec.flags & 1) != 0;
            { JObj o(layoutJson); o.num("g", rec.g).num("b", rec.b).str("k", uniConv ? "s" : "u"); if (uniConv) o.boolean("ro", true); o.num("vis", rec.vis); }
            pkey += uniConv ? "|us" : "|u";
            break;
        }
        case 1: {
            const bool ro = (rec.flags & 1) != 0;
            { JObj o(layoutJson); o.num("g", rec.g).num("b", rec.b).str("k", "s").boolean("ro", ro).num("vis", rec.vis); }
            pkey += ro ? "|sr" : "|sw";
            break;
        }
        case 2: {
            const bool cmp = (rec.flags & 1) != 0, nf = (rec.flags & 2) != 0;
            { JObj o(layoutJson); o.num("g", rec.g).num("b", rec.b).str("k", "sm").boolean("cmp", cmp).boolean("nf", nf).num("vis", rec.vis); }
            pkey += cmp ? "|mc" : "|m";
            break;
        }
        case 3: {
            { JObj o(layoutJson); o.num("g", rec.g).num("b", rec.b).str("k", "stx").str("fmt", rec.sxFmt).str("acc", rec.sxAcc).str("dim", rec.s1).num("vis", rec.vis); }
            pkey += "|x:"; pkey += rec.sxFmt; pkey += ':'; pkey += rec.sxAcc; pkey += ':'; pkey += rec.s1; pkey += (rec.flags & 1) ? "M" : "D";
            break;
        }
        default: {
            const bool dm = (rec.flags & 1) != 0, hsw = (rec.flags & 2) != 0;
            { JObj o(layoutJson); o.num("g", rec.g).num("b", rec.b).str("k", "t").str("st", rec.s1).str("dim", rec.s2).num("vis", rec.vis); }
            pkey += "|t:"; pkey += rec.s1; pkey += ':'; pkey += rec.s2;
            if (dm) pkey += ":dm";
            if (hsw) {
                pkey += "|sw";
                for (int q = 0; q < 4; ++q) append_u64(pkey, static_cast<uint64_t>(static_cast<uint32_t>(rec.swz[q])));
            }
            break;
        }
        }
        layoutJson += '}';
    }
    // pipeline color targets
    std::string targetsJson = "[";
    for (uint32_t i = 0; i < targetCount; ++i) {
        if (i) targetsJson += ',';
        if (i < rts.size() && rts[i].id) {
            BlendInfo bi{};
            if (g.color.blend_enable_mask & (1u << i)) bi = g.blend[i];
            std::string entry = "{\"fmt\":\"" + *rts[i].fmt + "\"";
            if (g.color.blend_enable_mask & (1u << i)) {
                char tmp[128];
                std::snprintf(tmp, sizeof tmp, ",\"blend\":[%d,%d,%d,%d,%d,%d]", bi.src_rgb, bi.dst_rgb, bi.src_a, bi.dst_a, bi.eq_rgb, bi.eq_a);
                entry += tmp;
                pkey += "|b" + std::string(tmp);
            } else {
                pkey += "|nb";
            }
            // WebGPU rejects a non-zero write mask on a color target the fragment stage has no output for (NVN/D3D simply
            // leave such a target unwritten).
            char wm[48];
            std::snprintf(wm, sizeof wm, ",\"wm\":%d}", fsWritesLoc[i] ? (g.chmask.mask[i] & 0xf) : 0);
            entry += wm;
            pkey += std::string("w") + wm;
            targetsJson += entry;
        } else {
            targetsJson += "null";
        }
    }
    targetsJson += "]";
    if (targetCount == 0 && !hasDepthTarget) {
        // zero-target draw: one write-masked-off dummy color target; the presenter supplies the throwaway attachment
        targetsJson = "[{\"fmt\":\"rgba8unorm\",\"wm\":0}]";
        pkey += "|zdummy";
    }

    // pipeline depth state
    std::string depthJson;
    if (hasDepthTarget) {
        const bool dtest = g.ds.depth_test;
        const bool dwrite = g.ds.depth_test && g.ds.depth_write;
        const bool stest = g.ds.stencil_test;
        pkey += "|df:"; pkey += *drt.fmt;
        {
            // WebGPU requires a depth-stencil state matching the render pass attachment even when depth/stencil tests are
            // disabled (depthWriteEnabled:false, compare always); omitting it rejects the pipeline inside any pass with depth.
            bool biasOn = false;
            if (g.poly.polygon_mode == NVN_POLYGON_MODE_FILL) biasOn = (g.poly.offset_enables & NVN_POLYGON_OFFSET_ENABLE_FILL) != 0;
            else if (g.poly.polygon_mode == NVN_POLYGON_MODE_LINE) biasOn = (g.poly.offset_enables & NVN_POLYGON_OFFSET_ENABLE_LINE) != 0;
            else if (g.poly.polygon_mode == NVN_POLYGON_MODE_POINT) biasOn = (g.poly.offset_enables & NVN_POLYGON_OFFSET_ENABLE_POINT) != 0;
            const int biasConst = biasOn ? static_cast<int>(std::lrint(g.bias_units)) : 0;
            const double biasSlope = biasOn ? g.bias_factor : 0.0;
            const double biasClamp = biasOn ? g.bias_clamp : 0.0;
            const char* dcomp = compare_name(dtest ? (g.ds.depth_func ? g.ds.depth_func : NVN_DEPTH_FUNC_LESS) : NVN_COMPARE_FUNC_ALWAYS);
            Frag df;
            df.str("fmt", *drt.fmt)
              .boolean("dw", dwrite)
              .str("dc", dcomp)
              .str("fc", compare_name(stest ? (g.ds.stencil_func[0] ? g.ds.stencil_func[0] : NVN_STENCIL_FUNC_ALWAYS) : NVN_STENCIL_FUNC_ALWAYS))
              .str("ff", stencil_op_name(stest ? g.ds.stencil_fail[0] : 0))
              .str("fp", stencil_op_name(stest ? g.ds.depth_pass[0] : 0))
              .str("fd", stencil_op_name(stest ? g.ds.depth_fail[0] : 0))
              .str("bc", compare_name(stest ? (g.ds.stencil_func[1] ? g.ds.stencil_func[1] : NVN_STENCIL_FUNC_ALWAYS) : NVN_STENCIL_FUNC_ALWAYS))
              .str("bf", stencil_op_name(stest ? g.ds.stencil_fail[1] : 0))
              .str("bp", stencil_op_name(stest ? g.ds.depth_pass[1] : 0))
              .str("bd", stencil_op_name(stest ? g.ds.depth_fail[1] : 0))
              .num("rm", stest ? static_cast<int>(g.stencil_vmask[0] & 0xff) : 0)
              .num("wm", stest ? static_cast<int>(g.stencil_wmask[0] & 0xff) : 0)
              .num("ref", stest ? static_cast<int>(g.stencil_ref[0] & 0xff) : 0)
              .num("bias", biasConst)
              .fl("slope", biasSlope)
              .fl("clamp", biasClamp);
            depthJson = df.done();
            char dt[256];
            std::snprintf(dt, sizeof dt, "|d:%d:%d:%s:%s%s%s%s%s%s:%d:%d:%d:%d:%g:%g", dwrite ? 1 : 0, dtest ? 1 : 0, dcomp,
                          compare_name(stest ? (g.ds.stencil_func[0] ? g.ds.stencil_func[0] : NVN_STENCIL_FUNC_ALWAYS) : NVN_STENCIL_FUNC_ALWAYS),
                          stencil_op_name(stest ? g.ds.stencil_fail[0] : 0), stencil_op_name(stest ? g.ds.depth_pass[0] : 0),
                          stencil_op_name(stest ? g.ds.depth_fail[0] : 0),
                          compare_name(stest ? (g.ds.stencil_func[1] ? g.ds.stencil_func[1] : NVN_STENCIL_FUNC_ALWAYS) : NVN_STENCIL_FUNC_ALWAYS),
                          stencil_op_name(stest ? g.ds.depth_fail[1] : 0), stest ? 1 : 0,
                          stest ? static_cast<int>(g.stencil_vmask[0] & 0xff) : 0, stest ? static_cast<int>(g.stencil_wmask[0] & 0xff) : 0,
                          stest ? static_cast<int>(g.stencil_ref[0] & 0xff) : 0, biasSlope, biasClamp);
            pkey += dt;
            pkey += std::to_string(biasConst) + "|";
        }
    }
    const char* cull = cull_name(g.poly.cull_face);
    const char* front = g.poly.front_face == NVN_FRONT_FACE_CCW ? "ccw" : "cw";
    pkey += "|p:" + std::string(topo) + ":" + cull + ":" + front;
    // vertex layout key
    std::string vbsJson = "[", attrsJson = "[";
    for (size_t i = 0; i < vbs.size(); ++i) {
        if (i) vbsJson += ',';
        char tmp[96];
        std::snprintf(tmp, sizeof tmp, "{\"step\":\"%s\",\"stride\":%u}", vbs[i].inst ? "instance" : "vertex", vbs[i].stride);
        vbsJson += tmp;
        pkey += vbs[i].inst ? "I" : "V";
        pkey += std::to_string(vbs[i].stride) + ",";
    }
    vbsJson += "]";
    for (size_t i = 0; i < vattrs.size(); ++i) {
        if (i) attrsJson += ',';
        char tmp[128];
        std::snprintf(tmp, sizeof tmp, "{\"loc\":%d,\"slot\":%d,\"off\":%u,\"fmt\":\"%s\"}", vattrs[i].loc, vattrs[i].slot, vattrs[i].off,
                      vattrs[i].fmt);
        attrsJson += tmp;
        pkey += std::to_string(vattrs[i].loc) + ":" + std::to_string(vattrs[i].slot) + ":" + std::to_string(vattrs[i].off) + ":" + vattrs[i].fmt + ";";
    }
    attrsJson += "]";

    const std::string vsEntry = vs->refl.entry.empty() ? "main" : vs->refl.entry;
    const std::string fsEntry = fs->refl.entry.empty() ? "main" : fs->refl.entry;
    // Shader variants (swizzle / int-as-float / storage-texture format / hoisted resource samplers / uniform->storage)
    // depend only on the program and the per-binding specialization keys, so cache the rewritten WGSL instead of copying
    // and rescanning the whole shader source on every draw.
    const std::string* vsSendHash = &vs->hash;
    const std::string* fsSendHash = &fs->hash;
    bool vsVarChanged = false, fsVarChanged = false;
    {
        const bool anySpec = !intFloatKeys.empty() || !swizzleKeys.empty() || !uniConvs.empty() || !stxVarRewrites.empty() ||
                             bp.hasHoist || alphaTest;
        if (anySpec) {
            auto resolveVariant = [&](const ShaderInfo* si, int stageId, bool& changedOut) -> const GpuState::SpecEntry* {
                std::string sk = si->hash;
                if (stageId == 1 && alphaTest) sk += "|at" + std::to_string(alphaFunc) + ":" + std::to_string(alphaRefBits);
                for (const auto& rw : stxVarRewrites)
                    if (rw.stageId == stageId) sk += "|x:" + rw.name + ":" + rw.fmt;
                for (const auto& kv : intFloatKeys) sk += "|i" + std::to_string(kv.g) + ":" + std::to_string(kv.b) + ":" + kv.fmt;
                for (const auto& kv : swizzleKeys)
                    sk += "|s" + std::to_string(kv.g) + ":" + std::to_string(kv.b) + ":" + std::to_string(kv.swz[0]) +
                          std::to_string(kv.swz[1]) + std::to_string(kv.swz[2]) + std::to_string(kv.swz[3]);
                for (const BindUniConv& u : uniConvs) sk += "|u" + std::to_string(u.g) + ":" + std::to_string(u.b);
                auto it = g.spec_cache.find(sk);
                if (it != g.spec_cache.end()) { changedOut = it->second.changed; return &it->second; }
                std::string code = si->wgsl;
                for (const auto& rw : stxVarRewrites) {
                    if (rw.stageId != stageId) continue;
                    const size_t vp = code.find("var " + rw.name);
                    if (vp == std::string::npos) continue;
                    const size_t semi = code.find(';', vp);
                    if (semi == std::string::npos) continue;
                    const size_t ts = code.find("texture_storage_", vp);
                    if (ts == std::string::npos || ts > semi) continue;
                    const size_t lt = code.find('<', ts), gt = code.find('>', lt);
                    if (lt == std::string::npos || gt == std::string::npos || gt > semi) continue;
                    code.replace(lt + 1, gt - lt - 1, rw.fmt + ", write");
                }
                if (!intFloatKeys.empty() || !swizzleKeys.empty()) {
                    static const std::set<std::pair<uint32_t, uint32_t>> noDepthKeys;
                    bool c2 = false;
                    int calls = 0;
                    std::string c = specialize_shader_wgsl(si, noDepthKeys, intFloatKeys, swizzleKeys, c2, calls);
                    if (c2) code = std::move(c);
                }
                int hc = 0;
                hoist_resource_samplers(code, hc);
                for (const BindUniConv& u : uniConvs) rewrite_uniform_to_storage(code, u.g, u.b);
                if (stageId == 1 && alphaTest) {
                    if (wgsl_alpha::wrapFragmentAlphaTest(code, fsEntry.c_str(), alphaFunc, g.alpha_ref)) {
                        once_log(g, "alpha:" + si->hash + ":" + std::to_string(alphaFunc) + ":" + std::to_string(alphaRefBits),
                                 "alpha test fragment %s func=%d ref=%.6g (wrapped WGSL)", si->hash.c_str(), alphaFunc,
                                 static_cast<double>(g.alpha_ref));
                    } else {
                        once_log(g, "alphafail:" + si->hash + ":" + std::to_string(alphaFunc),
                                 "alpha test wrapper failed for fragment %s (func=%d); draw runs without alpha test", si->hash.c_str(),
                                 alphaFunc);
                    }
                }
                GpuState::SpecEntry ent;
                const bool changed = code != si->wgsl;
                if (changed) {
                    char hx[32];
                    std::snprintf(hx, sizeof hx, "%016llx", static_cast<unsigned long long>(fnv1a64_str(code)));
                    ent.hash = si->hash + "-v" + hx;
                } else {
                    ent.hash = si->hash;
                }
                ent.changed = changed;
                ent.code = std::move(code);
                auto ins = g.spec_cache.emplace(std::move(sk), std::move(ent));
                changedOut = ins.first->second.changed;
                return &ins.first->second;
            };
            const GpuState::SpecEntry* ve = resolveVariant(vs, 0, vsVarChanged);
            const GpuState::SpecEntry* fe = resolveVariant(fs, 1, fsVarChanged);
            vsSendHash = &ve->hash;
            fsSendHash = &fe->hash;
            if (vsVarChanged) once_log(g, "dvar-vs:" + *vsSendHash, "shader variant vs %s -> %s", vs->hash.c_str(), vsSendHash->c_str());
            if (fsVarChanged) once_log(g, "dvar-fs:" + *fsSendHash, "shader variant fs %s -> %s", fs->hash.c_str(), fsSendHash->c_str());
        }
    }
    if (vsVarChanged || fsVarChanged) pkey += "|vd:" + *vsSendHash + "|fd:" + *fsSendHash;
    pkey += "|g" + layoutJson;
    pkey += "|t" + targetsJson;
    pkey += "|d" + depthJson;

    auto pit = g.pipelines.find(pkey);
    if (pit != g.pipelines.end()) pid = pit->second;
    else {
        pid = g.next_pipeline++;
        g.pipelines.emplace(pkey, pid);
        ++st.pipelines;
        auto variantCode = [&](const ShaderInfo* si, const std::string& vh) -> const std::string& {
            if (vh == si->hash) return si->wgsl;
            // spec_cache is keyed by signature; locate the entry whose hash matches (rare pipeline creation path)
            for (auto& kv : g.spec_cache) if (kv.second.hash == vh) return kv.second.code;
            return si->wgsl;
        };
        const std::string& vsSendCode = variantCode(vs, *vsSendHash);
        const std::string& fsSendCode = variantCode(fs, *fsSendHash);
        if (g.shaders_sent.insert(*vsSendHash).second) {
            Batch& sb = g.batch;
            sb.open("shader");
            sb.keys("hash", *vsSendHash);
            sb.keys("code", vsSendCode);
            sb.close();
        }
        if (g.shaders_sent.insert(*fsSendHash).second) {
            Batch& sb = g.batch;
            sb.open("shader");
            sb.keys("hash", *fsSendHash);
            sb.keys("code", fsSendCode);
            sb.close();
        }
        Batch& pb = g.batch;
        pb.open("pipe");
        pb.keyu("id", pid);
        pb.keys("vs", *vsSendHash);
        pb.keys("fs", *fsSendHash);
        pb.keys("ve", vsEntry);
        pb.keys("fe", fsEntry);
        pb.k("layout");
        pb.js += '[';
        pb.js += layoutJson;
        pb.js += ']';
        pb.keyb("rt", usesRT);
        pb.k("targets").raw(targetsJson.c_str());
        if (!depthJson.empty()) pb.k("depth").raw(depthJson.c_str());
        pb.keys("topo", topo);
        pb.keys("cull", cull);
        pb.keys("front", front);
        if (indexed && std::strcmp(topo, "triangle-strip") == 0) pb.keys("strip", indexFmt);
        pb.k("vbs").raw(vbsJson.c_str());
        pb.k("attrs").raw(attrsJson.c_str());
        pb.keyi("dummy", dummySlot);
        pb.close();
        if (st.pipelines <= 40) {
            NXLOG_I(kTag, "pipeline #%u: %s + %s, %zu bindings, %u color targets, depth=%s, topo=%s, cull=%s front=%s, %zu attrs layout=%s targets=%s",
                    pid, vsSendHash->c_str(), fsSendHash->c_str(), bp.binds.size(), targetCount, hasDepthTarget ? drt.fmt->c_str() : "-", topo,
                    cull, front, vattrs.size(), layoutJson.c_str(), targetsJson.c_str());
        }
    }
    g.draw_pipes.emplace(dpk, pid);
    }

    // viewport + scissor
    double vx = 0, vy = 0, vw = fbw, vh = fbh;
    if (g.nvp > 0) {
        vx = g.vp[0][0]; vy = g.vp[0][1]; vw = g.vp[0][2]; vh = g.vp[0][3];
    }
    if (!(vw > 0) || !(vh > 0)) { skip_draw(g, "bad-viewport"); return; }
    if (vx < 0) { vw += vx; vx = 0; }
    if (vy < 0) { vh += vy; vy = 0; }
    if (vx + vw > fbw) vw = fbw - vx;
    if (vy + vh > fbh) vh = fbh - vy;
    if (!(vw > 0) || !(vh > 0)) { skip_draw(g, "clipped-viewport"); return; }
    double minD = 0, maxD = 1;
    if (g.ndr > 0) {
        minD = g.dr[0][0]; maxD = (g.dr[0][0] == 0.0f && g.dr[0][1] == 0.0f) ? 1.0 : g.dr[0][1];
    }
    if (minD < 0) minD = 0;
    if (minD > 1) minD = 1;
    if (maxD < 0) maxD = 0;
    if (maxD > 1) maxD = 1;
    int sx = 0, sy = 0, sw = (int)fbw, sh = (int)fbh;
    if (g.nsc > 0) { sx = g.sc[0][0]; sy = g.sc[0][1]; sw = g.sc[0][2]; sh = g.sc[0][3]; }
    if (sx < 0) { sw += sx; sx = 0; }
    if (sy < 0) { sh += sy; sy = 0; }
    if (sx + sw > (int)fbw) sw = (int)fbw - sx;
    if (sy + sh > (int)fbh) sh = (int)fbh - sy;
    if (sw <= 0 || sh <= 0) { skip_draw(g, "empty-scissor"); return; }

#if NX_WEB_PROF
    { const double t = prof_ms(); g.prof_d_pipe += t - d_mark; g.prof_t_pipe += t - d_mark; d_mark = t; }
#endif
    // vertex buffer data: copy only the vertex range the draw actually references.  A vertex index fetched by the draw
    // is `index + baseVertex` (or `firstVertex + k`); when that range starts past 0 we upload just [start, end] and
    // shift baseVertex/firstVertex by -start so the copied slice (starting at vertex 0) addresses the same vertices.
    // (The old prefix [0, max] copy re-sent megabytes of a shared stream buffer for every mesh.)
    const uint64_t instUsed = static_cast<uint64_t>(firstInstance) + instances;
    int64_t vrangeLo = 0, vrangeHi = 0;
    if (indexed) {
        if (minIndexUsed == UINT32_MAX) { skip_draw(g, "no-indices"); return; }
        vrangeLo = static_cast<int64_t>(minIndexUsed) + baseVertex;
        vrangeHi = static_cast<int64_t>(maxIndexUsed) + baseVertex;
    } else {
        vrangeLo = static_cast<int64_t>(firstVertex);
        vrangeHi = vrangeLo + static_cast<int64_t>(drawCount) - 1;
    }
    if (vrangeLo < 0) vrangeLo = 0;
    if (vrangeHi < vrangeLo) vrangeHi = vrangeLo;
    uint64_t vtxStart = static_cast<uint64_t>(vrangeLo), vtxEnd = static_cast<uint64_t>(vrangeHi);
    const bool useBase = vtxStart > 0;
    if (useBase) {
        if (indexed) baseVertex -= static_cast<int32_t>(vtxStart); else firstVertex = 0;
    } else {
        vtxStart = 0;
    }
    using VBData = DrawVBData;
    std::vector<VBData>& vbdata = g.sc_vbdata;
    vbdata.clear();
    for (size_t i = 0; i < vbs.size(); ++i) {
        if (vbs[i].dummy) continue;
        const bool inst = vbs[i].inst;
        const uint64_t rangeStart = inst ? 0ull : vtxStart;
        const uint64_t rangeEnd = inst ? (instUsed > 0 ? instUsed - 1 : 0ull) : vtxEnd;
        if (!vbs[i].conv.empty()) {
            // Synthetic stream: read the source NVN stream and repack converted attributes into float32x4 fields.
            const BufRange& r = g.vtx[vbs[i].nvnSlot];
            if (!r.addr || !r.size) { skip_draw(g, "vb-unbound"); return; }
            const uint32_t srcStride = vbs[i].srcStride;
            const uint64_t elemCount = rangeEnd >= rangeStart ? rangeEnd - rangeStart + 1 : 0;
            const uint64_t maxElems = (64ull << 20) / vbs[i].stride;
            const uint64_t elems = std::min<uint64_t>(std::max<uint64_t>(elemCount, 1), std::max<uint64_t>(1, maxElems));
            const uint32_t newStride = vbs[i].stride;
            const uint32_t n = static_cast<uint32_t>((elems * newStride + 3) & ~3ull);
            if (n == 0) { skip_draw(g, "vb-empty"); return; }
            const uint64_t srcOff = rangeStart * srcStride;
            if (srcOff >= r.size) { skip_draw(g, "vb-empty"); return; }
            const uint64_t want64 = std::min<uint64_t>({r.size - srcOff, elems * srcStride, 64ull << 20});
            const size_t srcBytes = static_cast<size_t>(want64);
            uint8_t* src = g.vb_src_bytes(srcBytes);
            guest_read_fast(r.addr + srcOff, src, srcBytes);
            size_t off = 0;
            uint8_t* dst = g.batch.add_uninit(n, &off);
            // Convert one attribute at a time with the kind branch hoisted out of the per-vertex loop (the previous
            // nested loop re-tested the kind and spilled a stack float[4]/uint32[4] for every vertex of every converted
            // stream; the battle map converts ~250 streams / ~6.9 MB of synthetic vertex data per frame).
            const uint64_t doElems = srcStride ? std::min<uint64_t>(elems, srcBytes / srcStride) : 0;
            if (doElems < elems) std::memset(dst + doElems * newStride, 0, static_cast<size_t>(n - doElems * newStride));
            for (const DrawVBConv& c : vbs[i].conv) {
                const uint8_t* sp = src + c.srcOff;
                uint8_t* dp = dst + c.dstOff;
                if (c.kind == 1) {
                    uint64_t k = 0;
#if defined(__wasm_simd128__)
                    // RGB10A2SN -> float32x4, four vertices per vector iteration: sign-extend the 10/10/10/2 lanes with
                    // shifts, convert + divide by 511 exactly (f32x4.div), clamp with max, then transpose 4x4 so each
                    // vertex's four floats land contiguously at its strided destination.
                    const v128_t f511 = wasm_f32x4_splat(511.0f);
                    const v128_t fneg1 = wasm_f32x4_splat(-1.0f);
                    for (; k + 4 <= doElems; k += 4) {
                        uint32_t w0, w1, w2, w3;
                        std::memcpy(&w0, sp, 4); sp += srcStride;
                        std::memcpy(&w1, sp, 4); sp += srcStride;
                        std::memcpy(&w2, sp, 4); sp += srcStride;
                        std::memcpy(&w3, sp, 4); sp += srcStride;
                        const v128_t w = wasm_i32x4_make(static_cast<int32_t>(w0), static_cast<int32_t>(w1),
                                                         static_cast<int32_t>(w2), static_cast<int32_t>(w3));
                        v128_t cr = wasm_f32x4_convert_i32x4(wasm_i32x4_shr(wasm_i32x4_shl(w, 22), 22));
                        v128_t cg = wasm_f32x4_convert_i32x4(wasm_i32x4_shr(wasm_i32x4_shl(w, 12), 22));
                        v128_t cb = wasm_f32x4_convert_i32x4(wasm_i32x4_shr(wasm_i32x4_shl(w, 2), 22));
                        const v128_t ca = wasm_f32x4_max(wasm_f32x4_convert_i32x4(wasm_i32x4_shr(w, 30)), fneg1);
                        cr = wasm_f32x4_max(wasm_f32x4_div(cr, f511), fneg1);
                        cg = wasm_f32x4_max(wasm_f32x4_div(cg, f511), fneg1);
                        cb = wasm_f32x4_max(wasm_f32x4_div(cb, f511), fneg1);
                        const v128_t t0 = wasm_i32x4_shuffle(cr, cg, 0, 4, 1, 5);
                        const v128_t t1 = wasm_i32x4_shuffle(cr, cg, 2, 6, 3, 7);
                        const v128_t t2 = wasm_i32x4_shuffle(cb, ca, 0, 4, 1, 5);
                        const v128_t t3 = wasm_i32x4_shuffle(cb, ca, 2, 6, 3, 7);
                        wasm_v128_store(dp, wasm_i32x4_shuffle(t0, t2, 0, 1, 4, 5)); dp += newStride;
                        wasm_v128_store(dp, wasm_i32x4_shuffle(t0, t2, 2, 3, 6, 7)); dp += newStride;
                        wasm_v128_store(dp, wasm_i32x4_shuffle(t1, t3, 0, 1, 4, 5)); dp += newStride;
                        wasm_v128_store(dp, wasm_i32x4_shuffle(t1, t3, 2, 3, 6, 7)); dp += newStride;
                    }
#endif
                    for (; k < doElems; ++k) {
                        uint32_t w = 0;
                        std::memcpy(&w, sp, 4);
                        int cr = static_cast<int>(w & 0x3ffu); if (cr & 0x200) cr -= 1024;
                        int cg = static_cast<int>((w >> 10) & 0x3ffu); if (cg & 0x200) cg -= 1024;
                        int cb = static_cast<int>((w >> 20) & 0x3ffu); if (cb & 0x200) cb -= 1024;
                        int ca = static_cast<int>((w >> 30) & 3u); if (ca & 2) ca -= 4;
                        float outv[4] = {
                            std::max(-1.0f, cr / 511.0f), std::max(-1.0f, cg / 511.0f),
                            std::max(-1.0f, cb / 511.0f), std::max(-1.0f, static_cast<float>(ca))};
                        std::memcpy(dp, outv, 16);
                        sp += srcStride; dp += newStride;
                    }
                } else if (c.kind == 2) {
                    for (uint64_t k = 0; k < doElems; ++k) {
                        // Each source byte is one 32-bit lane (byte 0 of its word), exactly like the original
                        // `uint32_t bits[4] = {sp[0]}` form: bone indices/weights live at out-offsets 0, 4, 8, 12.
                        uint32_t bits[4] = {sp[0], 0, 0, 0};
                        std::memcpy(dp, bits, 16);
                        sp += srcStride; dp += newStride;
                    }
                } else if (c.kind == 3) {
                    for (uint64_t k = 0; k < doElems; ++k) {
                        uint32_t bits[4] = {sp[0], sp[1], 0, 0};
                        std::memcpy(dp, bits, 16);
                        sp += srcStride; dp += newStride;
                    }
                } else {
                    for (uint64_t k = 0; k < doElems; ++k) {
                        uint32_t bits[4] = {sp[0], sp[1], sp[2], sp[3]};
                        std::memcpy(dp, bits, 16);
                        sp += srcStride; dp += newStride;
                    }
                }
            }
            vbdata.push_back({static_cast<int>(i), off, n});
            st.drawBytes += n;
            g.vb_frame_total += n;
            ++g.dbg_vb_conv; g.dbg_vb_conv_bytes += n;
            continue;
        }
        if (vbs[i].extra.empty()) {
            const BufRange& r = g.vtx[vbs[i].nvnSlot];
            if (!r.addr || !r.size) { skip_draw(g, "vb-unbound"); return; }
            const uint64_t stride = vbs[i].stride;
            const uint64_t srcOff = rangeStart * stride;
            if (srcOff >= r.size) { skip_draw(g, "vb-empty"); return; }
            const uint64_t byteEnd = std::min<uint64_t>(r.size, (rangeEnd + 1) * stride);
            const uint64_t want = std::min<uint64_t>(64ull << 20, byteEnd > srcOff ? byteEnd - srcOff : 0);
            const uint32_t n = static_cast<uint32_t>((want + 3) & ~3ull);
            if (n == 0) { skip_draw(g, "vb-empty"); return; }
            g.vb_frame_total += n;
            g.prof_vb_want += n; g.prof_vb_size += r.size; if (want == r.size) g.prof_vb_full += n;
            if (indexed && useBase) ++g.prof_vb_base;
            if (!indexed && vtxStart > 0) ++g.prof_vb_first;
            const BatchDedupeKey vkey{r.addr + srcOff, want, stride, 0};
            auto vhit = g.vb_dedupe.find(vkey);
            if (vhit != g.vb_dedupe.end()) {
                ++g.prof_vb_hit_n;
                ++g.dbg_vb_hit;
                vbdata.push_back({static_cast<int>(i), vhit->second.first, vhit->second.second});
                continue;
            }
            ++g.prof_vb_copy_n;
            ++g.dbg_vb_plain;
            size_t off = 0;
            uint8_t* dst = g.batch.add_uninit(n, &off);
            guest_read_fast(r.addr + srcOff, dst, static_cast<size_t>(want));
            if (n > want) std::memset(dst + want, 0, n - want);
            g.batch.cat[4] += n;
            vbdata.push_back({static_cast<int>(i), off, n});
            g.vb_dedupe.emplace(vkey, std::make_pair(off, n));
            st.drawBytes += n;
            continue;
        }
        // Merged stream: interleave the component streams element by element into the packed stride layout.
        const uint32_t newStride = vbs[i].stride;
        const uint64_t elemCount = rangeEnd >= rangeStart ? rangeEnd - rangeStart + 1 : 0;
        const uint64_t maxElems = (64ull << 20) / newStride;
        const uint64_t elems = std::min<uint64_t>(std::max<uint64_t>(elemCount, 1), std::max<uint64_t>(1, maxElems));
        const uint64_t total = elems * newStride;
        const uint32_t n = static_cast<uint32_t>((total + 3) & ~3ull);
        if (n == 0) { skip_draw(g, "vb-empty"); return; }
        uint8_t* tmp = g.scratch_bytes(n);
        std::memset(tmp, 0, n);
        using VBSrc = DrawVBSrc;
        std::vector<VBSrc>& comps = g.sc_comps;
        comps.clear();
        uint32_t extraSum = 0;
        for (const VBBComp& c : vbs[i].extra) extraSum += c.stride;
        comps.push_back({vbs[i].nvnSlot, vbs[i].stride - extraSum, 0});
        for (const VBBComp& c : vbs[i].extra) comps.push_back({c.nvnSlot, c.stride, c.off});
        for (const VBSrc& c : comps) {
            const BufRange& r = g.vtx[c.nvnSlot];
            if (!r.addr || !r.size) { skip_draw(g, "vb-unbound"); return; }
            const uint64_t srcSkip = rangeStart * c.stride;
            if (srcSkip >= r.size) continue;
            const uint64_t srcBytes64 = std::min<uint64_t>({r.size - srcSkip, elems * c.stride, 64ull << 20});
            const size_t srcBytes = static_cast<size_t>(srcBytes64);
            if (!srcBytes) continue;
            uint8_t* src = g.vb_src_bytes(srcBytes);
            guest_read_fast(r.addr + srcSkip, src, srcBytes);
            for (uint64_t k = 0; k < elems; ++k) {
                const uint64_t so = k * c.stride;
                if (so >= srcBytes) break;
                const uint64_t doff = k * newStride + c.off;
                if (doff >= n) break;
                const size_t copy = static_cast<size_t>(std::min<uint64_t>({c.stride, srcBytes - so, n - doff}));
                std::memcpy(tmp + doff, src + so, copy);
            }
        }
        const size_t off = b.add_cat(4, tmp, n);
        vbdata.push_back({static_cast<int>(i), off, n});
        st.drawBytes += n;
        ++g.dbg_vb_merged; g.dbg_vb_merged_bytes += n;
    }

#if NX_WEB_PROF
    { const double t = prof_ms(); g.prof_d_emit += t - d_mark; d_mark = t; }
#endif
    // draw command: build the fixed fields in stack buffers and append them in three chunks (the binding fragment sits in
    // the middle), instead of 60-80 std::string appends/pushes per draw.
    Batch& db = g.batch;
    db.open("draw");
    {
        char jb[1024];
        JLine j{jb};
        j.raw(",\"pipe\":"); j.u64(pid);
        j.raw(",\"rt\":[");
        for (uint32_t i = 0; i < targetCount; ++i) {
            if (i) j.raw(",");
            if (i < rts.size() && rts[i].id) {
                j.raw("{\"id\":"); j.u64(rts[i].id);
                j.raw(",\"mip\":"); j.u64(rts[i].mip);
                j.raw(",\"layer\":"); j.u64(rts[i].layer);
                j.raw("}");
            } else j.raw("null");
        }
        j.raw("]");
        if (hasDepthTarget) {
            j.raw(",\"dp\":{\"id\":"); j.u64(drt.id);
            j.raw(",\"mip\":"); j.u64(drt.mip);
            j.raw(",\"layer\":"); j.u64(drt.layer);
            j.raw("}");
        }
        j.raw(",\"vp\":[");
        j.p = put_fixed(j.p, vx, 4); *j.p++ = ',';
        j.p = put_fixed(j.p, vy, 4); *j.p++ = ',';
        j.p = put_fixed(j.p, vw, 4); *j.p++ = ',';
        j.p = put_fixed(j.p, vh, 4); *j.p++ = ',';
        j.p = put_fixed(j.p, minD, 6); *j.p++ = ',';
        j.p = put_fixed(j.p, maxD, 6); *j.p++ = ']';
        j.raw(",\"sc\":[");
        j.i64(sx); j.raw(","); j.i64(sy); j.raw(","); j.i64(sw); j.raw(","); j.i64(sh);
        j.raw("],\"binds\":[");
        db.js.append(jb, static_cast<size_t>(j.p - jb));
    }
    db.js += bindsJson;
    {
        char jb[1536];
        JLine j{jb};
        j.raw("],\"vb\":[");
        for (size_t i = 0; i < vbdata.size(); ++i) {
            if (i) j.raw(",");
            j.raw("{\"slot\":"); j.i64(vbdata[i].slot);
            j.raw(",\"off\":"); j.u64(vbdata[i].off);
            j.raw(",\"len\":"); j.u64(vbdata[i].len);
            j.raw("}");
        }
        j.raw("]");
        if (indexed) {
            j.raw(",\"ib\":{\"off\":"); j.u64(static_cast<uint64_t>(indexOff));
            j.raw(",\"len\":"); j.u64(indexLen);
            j.raw(",\"fmt\":\""); j.mem(indexFmt.data(), indexFmt.size()); j.raw("\"}");
        }
        j.raw(",\"dr\":{\"count\":"); j.i64(drawCount);
        j.raw(",\"inst\":"); j.i64(instances);
        j.raw(",\"first\":"); j.i64(firstVertex);
        j.raw(",\"baseV\":"); j.i64(baseVertex);
        j.raw(",\"firstInst\":"); j.i64(firstInstance);
        j.raw("}}");
        db.js.append(jb, static_cast<size_t>(j.p - jb));
    }
    ++st.draws_sent;
#if NX_WEB_PROF
    { const double t = prof_ms(); g.prof_d_json += t - d_mark; g.prof_t_json += t - d_mark; }
#endif
}


static std::string wgpu_storage_format(const std::string& actual) {
    static const std::set<std::string> supported = {
        "rgba8unorm", "rgba8snorm", "rgba8uint", "rgba8sint", "rgba16uint", "rgba16sint", "rgba16float",
        "r32uint", "r32sint", "r32float", "rg32uint", "rg32sint", "rg32float",
        "rgba32uint", "rgba32sint", "rgba32float",
    };
    if (supported.count(actual)) return actual;
    if (actual == "rgba8unorm-srgb" || actual == "bgra8unorm" || actual == "bgra8unorm-srgb") return "rgba8unorm";
    if (actual == "r8unorm" || actual == "r8snorm" || actual == "rg8unorm" || actual == "rg8snorm") return "rgba8unorm";
    if (actual.size() >= 4 && actual.compare(actual.size() - 4, 4, "uint") == 0) return "rgba32uint";
    if (actual.size() >= 4 && actual.compare(actual.size() - 4, 4, "sint") == 0) return "rgba32sint";
    if (actual.find("float") != std::string::npos || actual == "rgb10a2unorm") return "rgba16float";
    return "rgba8unorm";
}

static std::string storage_buf_key(uint64_t addr, uint32_t nbytes) {
    char b[48];
    char* p = b;
    *p++ = '0'; *p++ = 'x';
    {
        char t[16]; int n = 0;
        do { t[n++] = "0123456789abcdef"[addr & 15u]; addr >>= 4; } while (addr);
        while (n) *p++ = t[--n];
    }
    *p++ = '/';
    {
        char t[12]; int n = 0;
        do { t[n++] = static_cast<char>('0' + nbytes % 10u); nbytes /= 10u; } while (nbytes);
        while (n) *p++ = t[--n];
    }
    return std::string(b, static_cast<size_t>(p - b));
}

// Compute dispatch replay: builds/caches a compute pipeline and emits a "dispatch" command with bind group descriptions.
// Storage buffers use persistent page-side buffers keyed by guest address so compute results stay visible to later dispatches
// and draws (C++ marks ranges written by a compute shader in gpu_buf_dirty to skip re-uploading stale guest bytes).
static bool wgsl_call_uses_var(const std::string& code, const char* fn, const std::string& var) {
    const size_t fl = std::strlen(fn);
    for (size_t pos = 0; (pos = code.find(fn, pos)) != std::string::npos; pos += fl) {
        size_t p = pos + fl;
        while (p < code.size() && std::isspace(static_cast<unsigned char>(code[p]))) ++p;
        if (p >= code.size() || code[p] != '(') continue;
        ++p;
        while (p < code.size() && std::isspace(static_cast<unsigned char>(code[p]))) ++p;
        if (code.compare(p, var.size(), var) == 0) {
            const size_t e = p + var.size();
            if (e >= code.size() || !(std::isalnum(static_cast<unsigned char>(code[e])) || code[e] == '_')) return true;
        }
    }
    return false;
}

static std::string rewrite_texload_add_level(const std::string& code, const std::string& var) {
    std::string out;
    out.reserve(code.size() + 256);
    const size_t npos = std::string::npos;
    size_t i = 0;
    while (i < code.size()) {
        size_t p = code.find("textureLoad", i);
        if (p == npos) { out.append(code, i, npos); break; }
        size_t q = p + 11;
        while (q < code.size() && std::isspace(static_cast<unsigned char>(code[q]))) ++q;
        if (q >= code.size() || code[q] != '(') { out.append(code, i, p + 11 - i); i = p + 11; continue; }
        size_t a = q + 1;
        while (a < code.size() && std::isspace(static_cast<unsigned char>(code[a]))) ++a;
        if (code.compare(a, var.size(), var) != 0) { out.append(code, i, p + 11 - i); i = p + 11; continue; }
        // find the matching close paren of the call (q is the opening paren)
        int depth = 0;
        size_t j = q + 1;
        for (; j < code.size(); ++j) {
            if (code[j] == '(') ++depth;
            else if (code[j] == ')') { if (depth == 0) break; --depth; }
        }
        if (j >= code.size()) { out.append(code, i, npos); break; }
        // count top-level args: storage textureLoad has two (texture, coords); sampled needs a level third argument
        out.append(code, i, j - i);
        out += ", 0";
        out += ')';
        i = j + 1;
    }
    return out;
}

// Read side of a read+write storage texture split: textureLoad(<var>, coords) -> textureLoad(<sampleVar>, coords, 0)
// on the sampled snapshot binding (texture_2d<f32>, one mip level).
static std::string rewrite_texload_sample(const std::string& code, const std::string& var, const std::string& sampleVar) {
    std::string out;
    out.reserve(code.size() + 256);
    const size_t npos = std::string::npos;
    const auto ident = [](char c) { return std::isalnum(static_cast<unsigned char>(c)) || c == '_'; };
    size_t i = 0;
    while (i < code.size()) {
        size_t p = code.find("textureLoad", i);
        if (p == npos) { out.append(code, i, npos); break; }
        size_t q = p + 11;
        while (q < code.size() && std::isspace(static_cast<unsigned char>(code[q]))) ++q;
        if (q >= code.size() || code[q] != '(') { out.append(code, i, p + 11 - i); i = p + 11; continue; }
        size_t a = q + 1;
        while (a < code.size() && std::isspace(static_cast<unsigned char>(code[a]))) ++a;
        if (code.compare(a, var.size(), var) != 0 || (a + var.size() < code.size() && ident(code[a + var.size()]))) {
            out.append(code, i, p + 11 - i);
            i = p + 11;
            continue;
        }
        int depth = 0;
        size_t j = q + 1;
        for (; j < code.size(); ++j) {
            if (code[j] == '(') ++depth;
            else if (code[j] == ')') { if (depth == 0) break; --depth; }
        }
        if (j >= code.size()) { out.append(code, i, npos); break; }
        out.append(code, i, a - i);
        out += sampleVar;
        out.append(code, a + var.size(), j - (a + var.size()));
        out += ", 0)";
        i = j + 1;
    }
    return out;
}

// Writes to an integer storage texture need an integer texel type. Tint emits a vec4<f32> value for unknown-format
// storage images (rewritten to rgba8unorm in the SPIR-V preprocess); when the actual NVN texture is an integer format
// (e.g. r32uint for the 3D lookup volume) the f32 bit pattern is the intended integer value, so bitcast the vector.
static std::string rewrite_texstore_value(const std::string& code, const std::string& var, const std::string& vecType) {
    std::string out;
    out.reserve(code.size() + 256);
    const size_t npos = std::string::npos;
    const auto ident = [](char c) { return std::isalnum(static_cast<unsigned char>(c)) || c == '_'; };
    size_t i = 0;
    while (i < code.size()) {
        size_t p = code.find("textureStore", i);
        if (p == npos) { out.append(code, i, npos); break; }
        size_t q = p + 12;
        while (q < code.size() && std::isspace(static_cast<unsigned char>(code[q]))) ++q;
        if (q >= code.size() || code[q] != '(') { out.append(code, i, p + 12 - i); i = p + 12; continue; }
        size_t a = q + 1;
        while (a < code.size() && std::isspace(static_cast<unsigned char>(code[a]))) ++a;
        if (code.compare(a, var.size(), var) != 0 || (a + var.size() < code.size() && ident(code[a + var.size()]))) {
            out.append(code, i, p + 12 - i);
            i = p + 12;
            continue;
        }
        int depth = 0;
        size_t j = q + 1;
        for (; j < code.size(); ++j) {
            if (code[j] == '(') ++depth;
            else if (code[j] == ')') { if (depth == 0) break; --depth; }
        }
        if (j >= code.size()) { out.append(code, i, npos); break; }
        std::vector<size_t> commas;
        depth = 0;
        for (size_t k = q + 1; k < j; ++k) {
            const char c = code[k];
            if (c == '(' || c == '[') ++depth;
            else if (c == ')' || c == ']') --depth;
            else if (c == ',' && depth == 0) commas.push_back(k);
        }
        if (commas.size() < 2) { out.append(code, i, j + 1 - i); i = j + 1; continue; }
        size_t vs = commas[1] + 1;
        while (vs < j && std::isspace(static_cast<unsigned char>(code[vs]))) ++vs;
        out.append(code, i, vs - i);
        out += "bitcast<" + vecType + ">(";
        out.append(code, vs, j - vs);
        out += "))";
        i = j + 1;
    }
    return out;
}

// A float-sampled WGSL binding that resolves to an integer-format texture (packed data sampled as raw component words on NVN):
// declare the texture with the integer element type and bitcast each sample result back to vec4<f32> so the rest of the
// shader (which bitcasts the float lanes to integers) keeps its original types and semantics.
static std::string rewrite_texsample_bitcast(const std::string& codeIn, const std::string& var, const std::string& scalar,
                                             bool cube2d = false) {
    std::string code = codeIn;
    const size_t npos = std::string::npos;
    const auto ident = [](char c) { return std::isalnum(static_cast<unsigned char>(c)) || c == '_'; };
    {
        size_t vp = code.find("var " + var);
        if (vp != npos) {
            size_t q = vp + 4 + var.size();
            while (q < code.size() && std::isspace(static_cast<unsigned char>(code[q]))) ++q;
            if (q < code.size() && code[q] == ':') {
                const size_t semi = code.find(';', q);
                if (semi != npos) {
                    if (cube2d) {
                        const size_t lt = code.find("texture_cube<f32>", q);
                        if (lt != npos && lt < semi) code.replace(lt, 17, "texture_2d_array<" + scalar + ">");
                    } else {
                        const size_t lt = code.find("<f32>", q);
                        if (lt != npos && lt < semi) code.replace(lt, 5, "<" + scalar + ">");
                    }
                }
            }
        }
    }
    std::string out;
    out.reserve(code.size() + 512);
    size_t i = 0;
    while (i < code.size()) {
        size_t p1 = code.find("textureSample", i);
        size_t p2 = code.find("textureGather", i);
        size_t p = std::min(p1, p2);
        if (p == npos) { out.append(code, i, npos); break; }
        size_t e = p;
        while (e < code.size() && ident(code[e])) ++e;
        const std::string fname = code.substr(p, e - p);
        size_t q = e;
        while (q < code.size() && std::isspace(static_cast<unsigned char>(code[q]))) ++q;
        if (q >= code.size() || code[q] != '(') { out.append(code, i, e - i); i = e; continue; }
        size_t a = q + 1;
        while (a < code.size() && std::isspace(static_cast<unsigned char>(code[a]))) ++a;
        bool match = code.compare(a, var.size(), var) == 0 &&
                     (a + var.size() >= code.size() || !ident(code[a + var.size()]));
        if (!match) { out.append(code, i, e - i); i = e; continue; }
        int depth = 0;
        size_t j = q + 1;
        for (; j < code.size(); ++j) {
            if (code[j] == '(') ++depth;
            else if (code[j] == ')') { if (depth == 0) break; --depth; }
        }
        if (j >= code.size()) { out.append(code, i, npos); break; }
        out.append(code, i, p - i);
        if (cube2d) {
            // Integer cube textures cannot use textureSample* in WGSL: route them through a manual nearest-neighbour
            // cube lookup over a 2d-array view (textureLoad) and hand the post-sample bitcast to the shader.
            std::vector<std::string> args;
            int d2 = 0; size_t astart = q + 1;
            for (size_t k = q + 1; k < j; ++k) {
                if (code[k] == '(') ++d2;
                else if (code[k] == ')') --d2;
                else if (code[k] == ',' && d2 == 0) { args.push_back(code.substr(astart, k - astart)); astart = k + 1; }
            }
            if (!args.empty()) args.push_back(code.substr(astart, j - astart));
            if (args.size() >= 4 && fname == "textureSampleLevel") {
                out += "nxrt_int_cube_" + scalar + "(" + args[0] + ", " + args[2] + ", i32(" + args[3] + "))";
            } else if (args.size() >= 3) {
                out += "nxrt_int_cube_" + scalar + "(" + args[0] + ", " + args[2] + ", 0)";
            } else {
                out += "bitcast<vec4<f32>>(";
                out.append(code, p, j + 1 - p);
                out += ")";
            }
        } else {
            out += "bitcast<vec4<f32>>(";
            out.append(code, p, j + 1 - p);
            out += ")";
        }
        i = j + 1;
    }
    return out;
}

static void insert_wgsl_helpers(std::string& code, const std::string& helper) {
    size_t ins = 0, pos = 0;
    while (pos < code.size()) {
        size_t eol = code.find('\n', pos);
        if (eol == std::string::npos) break;
        const std::string line = trim_copy_str(code.substr(pos, eol - pos));
        if (line.empty() || line.rfind("//", 0) == 0 || line.rfind("enable ", 0) == 0 || line.rfind("diagnostic(", 0) == 0 || line.rfind("requires ", 0) == 0) {
            pos = eol + 1; ins = pos; continue;
        }
        break;
    }
    code.insert(ins, helper);
}

static const char* kNxrtIntCubeHelperU32 = R"WGSL(
fn nxrt_int_cube_u32(t: texture_2d_array<u32>, dir: vec3<f32>, level: i32) -> vec4<f32> {
  let a = abs(dir);
  var face: i32 = 0;
  var sc: f32 = 0.0;
  var tc: f32 = 0.0;
  var ma: f32 = 1.0;
  if (a.x >= a.y && a.x >= a.z) {
    ma = max(a.x, 1e-30);
    if (dir.x > 0.0) { face = 0; sc = -dir.z; tc = -dir.y; }
    else { face = 1; sc = dir.z; tc = -dir.y; }
  } else if (a.y >= a.z) {
    ma = max(a.y, 1e-30);
    if (dir.y > 0.0) { face = 2; sc = dir.x; tc = dir.z; }
    else { face = 3; sc = dir.x; tc = -dir.z; }
  } else {
    ma = max(a.z, 1e-30);
    if (dir.z > 0.0) { face = 4; sc = dir.x; tc = -dir.y; }
    else { face = 5; sc = -dir.x; tc = -dir.y; }
  }
  let lv = clamp(level, 0, i32(textureNumLevels(t)) - 1);
  let dims = vec2<i32>(textureDimensions(t, lv));
  let uv = clamp(vec2<f32>(sc / ma * 0.5 + 0.5, tc / ma * 0.5 + 0.5), vec2<f32>(0.0), vec2<f32>(0.99999994));
  let px = clamp(vec2<i32>(floor(uv * vec2<f32>(dims))), vec2<i32>(0), dims - vec2<i32>(1));
  return bitcast<vec4<f32>>(textureLoad(t, px, face, lv));
}
)WGSL";

void replay_compute_dispatch(GpuState& g, const P_Dispatch& dp) {
    const ShaderInfo* cs = g.bound_program ? g.bound_program->stage[5] : nullptr;
    if (!cs) { skip_draw(g, "compute-no-program"); return; }
    if (cs->wgsl.empty()) { skip_draw(g, "compute-no-wgsl:" + cs->hash); return; }
#if NX_WEB_PROF
    const double c_t0 = prof_ms();
#endif
    ShaderWgslInfo& wi = wgsl_info(g, cs);
    if (wgsl_uses_resource_table(wi, cs)) {
#if NX_WEB_PROF
        const double sync_t0 = prof_ms();
        sync_pools_for_table(g);
        g.prof_c_sync += prof_ms() - sync_t0;
#else
        sync_pools_for_table(g);
#endif
    }
    const std::string& baseHash = cs->hash;
    const bool skyDbg = baseHash.compare(0, 8, "0fb27180") == 0 || baseHash.compare(0, 8, "37bc3ef1") == 0 ||
                        baseHash.compare(0, 8, "aa659ead") == 0 || baseHash.compare(0, 8, "dcdd352b") == 0;
    auto fmtFloats = [](const uint8_t* p, size_t bytes, int maxn) {
        std::string s;
        for (int i = 0; i < maxn && static_cast<size_t>(i * 4 + 4) <= bytes; ++i) {
            float f = 0; std::memcpy(&f, p + i * 4, 4);
            char buf[32]; std::snprintf(buf, sizeof buf, "%s%.5g", i ? "," : "", static_cast<double>(f)); s += buf;
        }
        return s;
    };
    Batch& b = g.batch;
    // Reuse the replay scratch strings/vector across dispatches (clear keeps capacity): compute passes run dozens of
    // dispatches per frame and the per-call reserve() allocations/frees were pure overhead.
    std::string& layoutJson = g.sc_layout;
    std::string& bindsJson = g.sc_binds;
    layoutJson.clear(); bindsJson.clear();
    if (layoutJson.capacity() < 512) layoutJson.reserve(512);
    if (bindsJson.capacity() < 1024) bindsJson.reserve(1024);
    std::vector<CompLayEnt>& lay = g.sc_lay;
    lay.clear();
    if (lay.capacity() < 16) lay.reserve(16);
    struct IntSampleVar { std::string name, scalar; bool cube; };
    std::vector<std::string> stxSampleVars;
    std::vector<std::pair<std::string, std::string>> stxRewrites;
    std::vector<std::string> roStorageVars;
    struct RwSplit { std::string name, sampleVar; uint32_t group, bind; };
    std::vector<RwSplit> rwSplits;
    std::vector<IntSampleVar> intSampleVars;
    auto& varSampleType = g.sc_varSampleType;
    varSampleType.clear();
    if (varSampleType.capacity() < 16) varSampleType.reserve(16);
    std::vector<BufKey> dirty_after;
    struct UniConv { uint32_t g, b; };
    std::vector<UniConv> uniConvs;
    {
        int cu = 0;
        for (const WgslVar& v : wi.vars) if (v.kind == 1) ++cu;
        auto converted = [&](const WgslVar& v) {
            for (const UniConv& u : uniConvs) if (u.g == v.group && u.b == v.binding) return true;
            return false;
        };
        auto convert = [&](size_t vi) {
            const WgslVar& v = wi.vars[vi];
            if (v.kind != 1 || converted(v)) return false;
            uniConvs.push_back({v.group, v.binding});
            --cu;
            return true;
        };
        for (size_t vi = 0; vi < wi.vars.size() && cu > 12; ++vi)
            if (wi.vars[vi].kind == 1 && wi.vars[vi].name == "nxrt_sids") convert(vi);
        for (size_t vi = 0; vi < wi.vars.size() && cu > 12; ++vi) {
            const WgslVar& v = wi.vars[vi];
            const DescriptorBinding* rb = wi.matched[vi];
            if (v.kind != 1) continue;
            if (rb && rb->nvn.source == NvnSource::SupportBuffer) continue;
            if (!uniform_type_storage_safe(cs, v.type)) continue;
            convert(vi);
        }
        if (!uniConvs.empty())
            once_log(g, "cuconv:" + cs->hash, "compute uniform overflow: converted %zu binding(s) to storage-read for %s",
                     uniConvs.size(), cs->hash.c_str());
        if (cu > 12)
            once_log(g, "cuconvfail:" + cs->hash, "compute uniform limit still exceeded for %s (%d)", cs->hash.c_str(), cu);
    }
    // Structural signature of this dispatch variant (what the WGSL specialization + pipeline layout depend on).
    uint64_t vsig = 1469598103934665603ull;
    auto mix_num = [&](uint64_t x) { vsig ^= x + 0x9E3779B97F4A7C15ull + (vsig << 6) + (vsig >> 2); };
    auto mix_str = [&](const char* s) {
        while (*s) { vsig ^= static_cast<unsigned char>(*s++); vsig *= 1099511628211ull; }
        vsig ^= 0xFF; vsig *= 1099511628211ull;
    };
    mix_str("c1"); mix_str(cs->hash.c_str());

    for (size_t vi = 0; vi < wi.vars.size(); ++vi) {
        const WgslVar& v = wi.vars[vi];
        WgslVar& mvar = wi.vars[vi];
        const DescriptorBinding* rb = wi.matched[vi];
        if (v.kind == 1) {
            bool zero = false, drvC0 = false;
            int marker = 0;   // 1 support buffer
            size_t off = 0; uint32_t len = 0;
            if (v.name == "nxrt_sids") {
                zero = true;
            } else if (rb && rb->nvn.source == NvnSource::SupportBuffer) {
                marker = 1;
            } else if (rb && rb->nvn.source == NvnSource::DriverConstants) {
                drvC0 = true;
                uint8_t* c0 = g.tmp_bytes(4096);
                std::memset(c0, 0, 4096);
                const uint32_t grp[3] = {dp.x, dp.y, dp.z};
                std::memcpy(c0 + 4, grp, sizeof grp);
                std::memcpy(c0 + 0x10, g.push_cmp, std::min<size_t>(sizeof g.push_cmp, 4096 - 0x10));
                off = add_host_cat_cached(g, 5, c0, 4096); len = 4096;
                if (skyDbg && !(mvar.logMask & 1)) {
                    mvar.logMask |= 1;
                    once_log(g, "cdrv:" + baseHash, "compute c0 %s grid=%ux%ux%u fl=[%s]", baseHash.c_str(), dp.x, dp.y, dp.z,
                             fmtFloats(c0, 160, 32).c_str());
                }
            } else if (rb && rb->nvn.source == NvnSource::ConstantData) {
                if (!cs->constants.empty()) {
                    off = add_host_cat_cached(g, 5, cs->constants.data(), cs->constants.size());
                    len = static_cast<uint32_t>(cs->constants.size());
                } else zero = true;
            } else if (rb && rb->nvn.source == NvnSource::UniformBlock) {
                const int idx = rb->nvn.index;
                if (idx >= 0 && idx < 16 && g.ubo[5][idx].addr && g.ubo[5][idx].size) {
                    const uint32_t n = static_cast<uint32_t>(std::min<uint64_t>(g.ubo[5][idx].size, 65536));
                    off = add_guest_cat_cached(g, 5, g.ubo[5][idx].addr, n, n); len = n;
                    if (!(mvar.logMask & 1)) {
                        mvar.logMask |= 1;
                        once_log(g, "cubo:" + baseHash + ":" + v.name,
                                 "compute UBO %s %s ub%d addr=0x%llx size=%llu fl=[%s]", baseHash.c_str(), v.name.c_str(), idx,
                                 static_cast<unsigned long long>(g.ubo[5][idx].addr), static_cast<unsigned long long>(g.ubo[5][idx].size),
                                 skyDbg ? fmtFloats(g.batch.blob.data() + off, n, 16).c_str() : "");
                    }
                } else zero = true;
            } else if (rb && rb->nvn.source == NvnSource::PushConstants) {
                const int slot = rb->nvn.index;
                if (slot >= 0 && slot < 8) { off = add_host_cat_cached(g, 5, g.push_cmp + slot * 256, 256); len = 256; }
                else zero = true;
            } else zero = true;
            bool uniConv = false;
            for (const UniConv& u : uniConvs) if (u.g == v.group && u.b == v.binding) { uniConv = true; break; }
            lay.push_back(mkLay(0, uniConv ? 1u : 0u, v.group, v.binding));
            if (!bindsJson.empty()) bindsJson += ',';
            bindsJson += '{';
            {
                JObj o(bindsJson);
                o.num("g", v.group).num("b", v.binding);
                if (marker == 1) o.boolean("sup", true);
                else if (drvC0) o.num("off", static_cast<long long>(off)).num("len", len);
                else if (zero) o.boolean("z", true);
                else o.num("off", static_cast<long long>(off)).num("len", len);
                if (uniConv && !zero) o.boolean("sread", true);
            }
            bindsJson += '}';
            mix_num(1); mix_num(v.group); mix_num(v.binding); mix_num(uniConv ? 1 : 0);
            continue;
        }
        if (v.kind == 2) {
            // A read_write declaration the shader never stores through can be bound read-only.  Besides matching NVN's
            // actual access, this lets two bindings alias the same buffer in one dispatch without WebGPU's writable
            // storage aliasing error.
            const bool declaredRw = v.rw;
            const bool ro = !declaredRw || (rb && !rb->written);
            if (ro && declaredRw) roStorageVars.push_back(v.name);
            const int idx = rb ? rb->nvn.index : -1;
            uint64_t addr = 0, bsz = 0;
            if (rb && rb->nvn.source == NvnSource::UniformAsStorage) {
                if (idx >= 0 && idx < 16 && g.ubo[5][idx].addr && g.ubo[5][idx].size) { addr = g.ubo[5][idx].addr; bsz = g.ubo[5][idx].size; }
            } else if (rb && rb->nvn.source == NvnSource::StorageBuffer) {
                if (idx >= 0 && idx < 16 && g.ssbo[5][idx].addr && g.ssbo[5][idx].size) { addr = g.ssbo[5][idx].addr; bsz = g.ssbo[5][idx].size; }
            } else if (idx >= 0 && idx < 16 && g.ssbo[5][idx].addr && g.ssbo[5][idx].size) {
                addr = g.ssbo[5][idx].addr; bsz = g.ssbo[5][idx].size;
            }
            lay.push_back(mkLay(1, ro ? 1u : 0u, v.group, v.binding));
            if (!bindsJson.empty()) bindsJson += ',';
            bindsJson += '{';
            {
                JObj bf(bindsJson);
                bf.num("g", v.group).num("b", v.binding);
                if (!addr || !bsz) {
                    bf.boolean("z", true);
                } else {
                    const uint64_t want64 = std::min<uint64_t>(bsz, 64ull << 20);
                    const uint32_t n = static_cast<uint32_t>((want64 + 3) & ~3ull);
                    const BufKey bkey{addr, n};
                    const std::string key = storage_buf_key(addr, n);
                    bf.str("addr", key.c_str()).num("size", n);
                    g.buf_last_use[bkey] = g.presents.load(std::memory_order_relaxed);
                    bool usedShadow = false;
                    const bool needUpload = buf_use_shadow(g, bkey, addr, n, usedShadow);
                    if (needUpload) {
                        const size_t off = add_guest_cat_cached(g, 5, addr, static_cast<size_t>(want64), n);
                        bf.num("off", static_cast<long long>(off)).num("len", n);
                    }
                    if (rb && rb->written) dirty_after.push_back(bkey);
                    if (!(mvar.logMask & 2)) {
                        mvar.logMask |= 2;
                        once_log(g, "csbuf:" + cs->hash + ":" + v.name + ":" + key,
                                 "compute storage binding %s %s src%d idx%d addr=0x%llx size=%llu ro=%d written=%d dirty=%d", cs->hash.c_str(),
                                 v.name.c_str(), rb ? static_cast<int>(rb->nvn.source) : -1, idx, static_cast<unsigned long long>(addr),
                                 static_cast<unsigned long long>(bsz), ro ? 1 : 0, rb && rb->written ? 1 : 0, g.gpu_buf_dirty.count(bkey) ? 1 : 0);
                    }
                }
            }
            bindsJson += '}';
            mix_num(2); mix_num(v.group); mix_num(v.binding); mix_num((ro ? 1 : 0) | (declaredRw ? 2 : 0));
            continue;
        }
        if (v.kind == 3 || v.kind == 4) {
            TexHandleRes res;
            if (rb) resolve_tex_handle(g, 5, *rb, res);
            SamplerInfo smp{};
            if (res.has_smp) smp = res.smp;
            else {
                smp.mag_filter = NVN_MAG_FILTER_LINEAR; smp.min_filter = NVN_MIN_FILTER_LINEAR;
                smp.wrap_s = smp.wrap_t = smp.wrap_r = NVN_WRAP_MODE_CLAMP_TO_EDGE; smp.lod_min = 0; smp.lod_max = 32; smp.max_anisotropy = 1;
            }
            const bool cmp = v.kind == 4;
            bool nonFiltering = false;
            for (const auto& kv : varSampleType) {
                if (*kv.first != v.base) continue;
                const char* st = kv.second;
                if (std::strcmp(st, "unfilterable-float") == 0 || std::strcmp(st, "sint") == 0 || std::strcmp(st, "uint") == 0) nonFiltering = true;
                break;
            }
            if (cmp && smp.compare_mode != NVN_COMPARE_MODE_COMPARE_R_TO_TEXTURE) {
                smp.compare_mode = NVN_COMPARE_MODE_COMPARE_R_TO_TEXTURE; smp.compare_func = NVN_COMPARE_FUNC_LESS;
            } else if (!cmp) smp.compare_mode = NVN_COMPARE_MODE_NONE;
            if (nonFiltering) { smp.mag_filter = NVN_MAG_FILTER_NEAREST; smp.min_filter = NVN_MIN_FILTER_NEAREST; smp.max_anisotropy = 1; }
            lay.push_back(mkLay(2, (cmp ? 1u : 0u) | (nonFiltering ? 2u : 0u), v.group, v.binding));
            if (!bindsJson.empty()) bindsJson += ',';
            {
                bindsJson += "{\"g\":"; append_u64(bindsJson, v.group);
                bindsJson += ",\"b\":"; append_u64(bindsJson, v.binding);
                bindsJson += ",\"sm\":";
                append_u64(bindsJson, sampler_id_for(g, smp));
                bindsJson += '}';
            }
            mix_num(3); mix_num(v.group); mix_num(v.binding); mix_num((cmp ? 1 : 0) | (nonFiltering ? 2 : 0));
            continue;
        }
        if (v.kind == 5) {
            const std::string fmt = v.stxFmt;
            std::string acc = v.stxAcc.empty() ? "write" : v.stxAcc;
            if (acc == "read_write") acc = "write";
            const std::string& dim = v.dim;
            TexHandleRes res;
            if (rb) resolve_tex_handle(g, 5, *rb, res);
            RTex* rt = nullptr; uint32_t id = 0, mip = 0, layer = 0;
            if (res.hold) {
                rt = remote_texture_for_use(g, res.hold.get(), true, true);
                if (rt) {
                    id = res.hold->id;
                    if (res.has_view && res.view.has_levels) mip = static_cast<uint32_t>(std::max(0, res.view.min_level));
                    if (res.has_view && res.view.has_layers) layer = static_cast<uint32_t>(std::max(0, res.view.min_layer));
                }
            }
            const std::string actualFmt = rt ? rt->format : fmt;
            const std::string targetFmt = rt ? wgpu_storage_format(rt->format) : fmt;
            const bool useMirror = rt && targetFmt != rt->format;
            if (!(mvar.stxUses & 1)) {
                mvar.stxUses = 1;
                if (wgsl_call_uses_var(cs->wgsl, "textureLoad", v.name)) mvar.stxUses |= 2;
                if (wgsl_call_uses_var(cs->wgsl, "textureStore", v.name)) mvar.stxUses |= 4;
            }
            const bool readsVar = (mvar.stxUses & 2) != 0;
            const bool writesVar = (mvar.stxUses & 4) != 0;
            if (readsVar && writesVar) {
                const bool floatFmt = actualFmt.find("uint") == std::string::npos && actualFmt.find("sint") == std::string::npos &&
                                      actualFmt.find("32float") == std::string::npos && actualFmt.find("32uint") == std::string::npos &&
                                      actualFmt.find("32sint") == std::string::npos;
                if (dim != "2d" || !rt || !floatFmt) {
                    once_log(g, "csrw:" + cs->hash + ":" + v.name,
                             "compute storage texture %s %s is both read and written; no snapshot split for dim=%s actual=%s; dispatch skipped",
                             cs->hash.c_str(), v.name.c_str(), dim.c_str(), actualFmt.c_str());
                    skip_draw(g, "compute-rw-storage-texture:" + cs->hash);
                    return;
                }
                uint32_t b2 = 1;
                auto bindingTaken = [&](uint32_t bb) {
                    for (const auto& x : wi.vars)
                        if (x.group == v.group && x.binding == bb) return true;
                    for (const auto& r : rwSplits)
                        if (r.group == v.group && r.bind == bb) return true;
                    return false;
                };
                while (bindingTaken(b2)) ++b2;
                RwSplit sp;
                sp.name = v.name;
                sp.sampleVar = v.name + "_rd";
                sp.group = v.group;
                sp.bind = b2;
                rwSplits.push_back(sp);
                if (targetFmt != fmt) stxRewrites.push_back({v.name, targetFmt});
                lay.push_back(mkLay(3, 0, v.group, v.binding, targetFmt.c_str(), "write", dim.c_str()));
                lay.push_back(mkLay(4, 0, v.group, b2, "float", dim.c_str()));
                if (!bindsJson.empty()) bindsJson += ',';
                bindsJson += '{';
                {
                    JObj o(bindsJson);
                    o.num("g", v.group).num("b", v.binding).num("id", id).num("mip", mip).num("layer", layer).str("dim", dim.c_str());
                    if (useMirror) o.boolean("mir", true);
                    o.boolean("wr", true);
                }
                bindsJson += '}';
                bindsJson += ',';
                bindsJson += '{';
                {
                    JObj o(bindsJson);
                    o.num("g", v.group).num("b", b2).num("id", id).num("mip", mip).num("mips", 1).num("layer", layer).num("layers", 1).str("dim", dim.c_str());
                    o.boolean("rd", true);
                }
                bindsJson += '}';
                if (!(mvar.logMask & 4)) {
                    mvar.logMask |= 4;
                    once_log(g, "cstxrw:" + cs->hash + ":" + v.name,
                             "compute storage texture %s %s read+write -> write storage @%u:%u + snapshot sampled @%u:%u wgslfmt=%s actual=%s target=%s mir=%d dim=%s tex=%u mip=%u layer=%u",
                             cs->hash.c_str(), v.name.c_str(), v.group, v.binding, v.group, b2, fmt.c_str(), actualFmt.c_str(), targetFmt.c_str(),
                             useMirror ? 1 : 0, dim.c_str(), id, mip, layer);
                }
                mix_num(4); mix_num(v.group); mix_num(v.binding); mix_num(b2); mix_str(targetFmt.c_str()); mix_str(actualFmt.c_str()); mix_str(dim.c_str());
                continue;
            }
            if (readsVar && !writesVar) {
                lay.push_back(mkLay(4, 0, v.group, v.binding, "float", dim.c_str()));
                if (!bindsJson.empty()) bindsJson += ',';
                bindsJson += '{';
                {
                    JObj o(bindsJson);
                    o.num("g", v.group).num("b", v.binding).num("id", id).num("mip", mip).num("mips", 1).num("layer", layer).num("layers", 1).str("dim", dim.c_str());
                    if (useMirror) { o.boolean("mir", true); o.str("mfmt", targetFmt.c_str()); }
                }
                bindsJson += '}';
                stxSampleVars.push_back(v.name);
                if (!(mvar.logMask & 8)) {
                    mvar.logMask |= 8;
                    once_log(g, "cstxr:" + cs->hash + ":" + v.name,
                             "compute storage texture %s %s read-only -> sampled binding wgslfmt=%s actual=%s target=%s mir=%d tex=%u mip=%u layer=%u",
                             cs->hash.c_str(), v.name.c_str(), fmt.c_str(), actualFmt.c_str(), targetFmt.c_str(), useMirror ? 1 : 0, id, mip, layer);
                }
                mix_num(5); mix_num(v.group); mix_num(v.binding); mix_str(targetFmt.c_str()); mix_str(dim.c_str()); mix_num(useMirror ? 1 : 0);
                continue;
            }
            if (targetFmt != fmt) stxRewrites.push_back({v.name, targetFmt});
            lay.push_back(mkLay(3, 0, v.group, v.binding, targetFmt.c_str(), acc.c_str(), dim.c_str()));
            if (!bindsJson.empty()) bindsJson += ',';
            bindsJson += '{';
            {
                JObj o(bindsJson);
                o.num("g", v.group).num("b", v.binding).num("id", id).num("mip", mip).num("layer", layer).str("dim", dim.c_str());
                if (useMirror) o.boolean("mir", true);
                o.boolean("wr", true);
            }
            bindsJson += '}';
            if (!(mvar.logMask & 16)) {
                mvar.logMask |= 16;
                once_log(g, "cstx:" + cs->hash + ":" + v.name,
                         "compute storage texture %s %s wgslfmt=%s actual=%s target=%s mir=%d acc=%s dim=%s tex=%u mip=%u layer=%u",
                         cs->hash.c_str(), v.name.c_str(), fmt.c_str(), actualFmt.c_str(), targetFmt.c_str(), useMirror ? 1 : 0,
                         acc.c_str(), dim.c_str(), id, mip, layer);
            }
            if (skyDbg)
                once_log(g, "cstxl:" + baseHash + ":" + v.name + ":" + std::to_string(id) + ":" + std::to_string(mip) + ":" + std::to_string(layer),
                         "compute storage %s %s dst tex=%u mip=%u layer=%u (src%d idx%d)", baseHash.c_str(), v.name.c_str(), id, mip, layer,
                         rb ? static_cast<int>(rb->nvn.source) : -1, rb ? rb->nvn.index : -1);
            mix_num(6); mix_num(v.group); mix_num(v.binding); mix_str(targetFmt.c_str()); mix_str(acc.c_str()); mix_str(dim.c_str()); mix_num(useMirror ? 1 : 0);
            continue;
        }
        if (v.kind == 6) {
            std::string dim = v.dim;
            const bool isDepth = v.isDepth;
            const char* scalar = v.scalar == 1 ? "sint" : (v.scalar == 2 ? "uint" : "float");
            TexHandleRes res;
            if (rb) resolve_tex_handle(g, 5, *rb, res);
            RTex* rt = nullptr; uint32_t id = 0, mip = 0, mips = 1, layer = 0, layers = 1, texLayers = 1, texMips = 1;
            if (res.hold) {
                rt = remote_texture_for_use(g, res.hold.get(), true);
                if (rt) {
                    const bool hasView = res.has_view;
                    const TextureViewInfo& vw = res.view;
                    texMips = rt->mips > 0 ? rt->mips : 1;
                    texLayers = rt->layers > 0 ? rt->layers : 1;
                    mip = (hasView && vw.has_levels) ? static_cast<uint32_t>(std::max(0, std::min<int>(vw.min_level, static_cast<int>(texMips) - 1))) : 0;
                    mips = (hasView && vw.has_levels && vw.num_levels > 0)
                               ? static_cast<uint32_t>(std::min<int>(vw.num_levels, static_cast<int>(texMips) - static_cast<int>(mip)))
                               : (texMips - mip);
                    if (mips == 0) mips = 1;
                    if (dim == "2d-array" || dim == "cube" || dim == "cube-array") {
                        layer = (hasView && vw.has_layers) ? static_cast<uint32_t>(std::max(0, vw.min_layer)) : 0;
                        layers = dim == "cube" ? 6 : ((hasView && vw.has_layers && vw.num_layers > 0) ? static_cast<uint32_t>(vw.num_layers) : texLayers);
                    } else { layer = (hasView && vw.has_layers) ? static_cast<uint32_t>(std::max(0, vw.min_layer)) : 0; layers = 1; }
                    if ((dim == "cube" || dim == "cube-array") && (texLayers < 6 || rt->w != rt->h)) {
                        once_log(g, "ccube-short:" + std::to_string(res.hold->id),
                                 "compute texture %u %s b%u (%dx%dx%u fmt=%s) used as %s is not cube-compatible; binding fallback",
                                 res.hold->id, v.name.c_str(), v.binding, rt->w, rt->h, texLayers, rt->format.c_str(), dim.c_str());
                        if (skyDbg)
                            once_log(g, "ccubevar:" + baseHash + ":" + v.name + ":" + std::to_string(res.hold->id),
                                     "compute tex %s %s compat=0 src%d idx%d tex=%u %dx%dx%u fmt=%s dim=%s", baseHash.c_str(), v.name.c_str(),
                                     rb ? static_cast<int>(rb->nvn.source) : -1, rb ? rb->nvn.index : -1, res.hold->id, rt->w, rt->h,
                                     texLayers, rt->format.c_str(), dim.c_str());
                        rt = nullptr;
                    } else {
                        id = res.hold->id;
                        if (skyDbg)
                            once_log(g, "ctex:" + baseHash + ":" + v.name + ":" + std::to_string(id),
                                     "compute tex %s %s compat=1 src%d idx%d tex=%u %dx%dx%u fmt=%s dim=%s mip=%u/%u layer=%u/%u", baseHash.c_str(),
                                     v.name.c_str(), rb ? static_cast<int>(rb->nvn.source) : -1, rb ? rb->nvn.index : -1, id, rt->w, rt->h,
                                     texLayers, rt->format.c_str(), dim.c_str(), mip, texMips, layer, texLayers);
                    }
                }
            }
            const int cls = rt ? rt->texClass : 0;
            bool okClass;
            if (isDepth) okClass = (cls == 3);
            else if (v.scalar == 1) okClass = (cls == 1);
            else if (v.scalar == 2) okClass = (cls == 2);
            else okClass = (cls == 0 || (!isDepth && rt && rt->depth));
            int intClass = 0;
            if (rt && !okClass) {
                if (!isDepth && v.scalar == 0 && (cls == 1 || cls == 2) && rt->depth == false) {
                    intClass = cls;
                    const bool intCube = dim == "cube";
                    intSampleVars.push_back({v.name, cls == 2 ? "u32" : "i32", intCube});
                    if (intCube) dim = "2d-array";   // integer cube sampled via manual 2d-array textureLoad lookup
                    if (!(mvar.logMask & 32)) {
                        mvar.logMask |= 32;
                        once_log(g, "csintvar:" + cs->hash + ":" + v.name,
                                 "compute int-as-float binding: %s %s type=%s tex=%u wgslfmt=%s -> integer texture variant%s",
                                 cs->hash.c_str(), v.name.c_str(), v.type.c_str(), id, rt->format.c_str(), intCube ? " (cube->2d-array lookup)" : "");
                    }
                } else {
                    skip_draw(g, "compute-tex-class:" + std::to_string(cls));
                    once_log(g, "cstexcls:" + cs->hash + ":" + std::to_string(v.binding),
                             "compute sampled texture class mismatch: %s %s type=%s tex=%u wgslfmt=%s; dispatch skipped",
                             cs->hash.c_str(), v.name.c_str(), v.type.c_str(), id, rt->format.c_str());
                    return;
                }
            }
            const bool cDepthAsFloat = rt && rt->depth && !isDepth;
            const char* sampleType;
            if (intClass == 1) sampleType = "sint";
            else if (intClass == 2) sampleType = "uint";
            else if (isDepth) sampleType = "depth";
            else if (cDepthAsFloat) sampleType = "float";
            else if (v.scalar == 1) sampleType = "sint";
            else if (v.scalar == 2) sampleType = "uint";
            else sampleType = (rt && rt->filterable) ? "float" : (rt ? "unfilterable-float" : "float");
            if (intClass) {
                // The paired sampler layout entry was emitted earlier in WGSL order: make it non-filtering in place.
                for (const WgslVar& sv : wi.vars) {
                    if (sv.kind != 3 && sv.kind != 4) continue;
                    if (sv.base != v.base) continue;
                    for (CompLayEnt& le : lay) {
                        if (le.kind == 2 && le.g == sv.group && le.b == sv.binding) {
                            if ((le.flags & 3) == 0) le.flags |= 2;
                            break;
                        }
                    }
                    break;
                }
            }
            varSampleType.push_back({&v.base, sampleType});
            varSampleType.push_back({&v.name, sampleType});
            lay.push_back(mkLay(4, 0, v.group, v.binding, sampleType, dim.c_str()));
            if (!bindsJson.empty()) bindsJson += ',';
            bindsJson += '{';
            {
                JObj o(bindsJson);
                o.num("g", v.group).num("b", v.binding).num("id", id).num("mip", mip).num("mips", mips).num("layer", layer).num("layers", layers).str("dim", dim.c_str());
                if (cDepthAsFloat) o.boolean("dm", true);
            }
            bindsJson += '}';
            mix_num(7); mix_num(v.group); mix_num(v.binding); mix_str(sampleType); mix_str(dim.c_str()); mix_num(cDepthAsFloat ? 1 : 0); mix_num(intClass);
            continue;
        }
        once_log(g, "cswvar:" + cs->hash + ":" + v.name, "unclassified compute WGSL binding %s (%s, space %s) in %s; dispatch skipped",
                 v.name.c_str(), v.type.c_str(), v.space.c_str(), cs->hash.c_str());
        skip_draw(g, "compute-unknown-binding");
        return;
    }
#if NX_WEB_PROF
    g.prof_c_loop += prof_ms() - c_t0;
#endif
    auto& cvars = g.compute_variants[cs];
    uint32_t pid = 0;
    bool hasRT = false, variantHit = false;
    for (const GpuState::ComputeVariant& cv : cvars) {
        if (cv.sig == vsig) { pid = cv.pid; hasRT = cv.hasRT; variantHit = true; break; }
    }
    if (variantHit) {
        ++g.prof_c_hit;
    } else {
        ++g.prof_c_miss;
        const double t_slow0 = prof_ms();
        std::string csCode = cs->wgsl;
        std::string csHash = cs->hash;
        // WGSL specialization for storage textures: target format substitution and read_write -> write (no RW storage texture feature).
        for (const std::string& vn : stxSampleVars) {
            size_t vp = csCode.find("var " + vn);
            if (vp == std::string::npos) continue;
            size_t ts = csCode.find("texture_storage_", vp);
            if (ts == std::string::npos) continue;
            size_t gt = csCode.find('>', ts);
            if (gt == std::string::npos) continue;
            csCode.replace(ts, gt + 1 - ts, "texture_2d<f32>");
            csCode = rewrite_texload_add_level(csCode, vn);
        }
        for (const auto& rw : stxRewrites) {
            const std::string& vn = rw.first;
            const std::string& mf = rw.second;
            size_t vp = csCode.find("var " + vn);
            if (vp == std::string::npos) continue;
            size_t ts = csCode.find("texture_storage_", vp);
            if (ts == std::string::npos) continue;
            size_t lt = csCode.find('<', ts), comma = lt == std::string::npos ? std::string::npos : csCode.find(',', lt);
            if (lt == std::string::npos || comma == std::string::npos) continue;
            const std::string origFmt = csCode.substr(lt + 1, comma - lt - 1);
            const bool intTarget = mf.find("uint") != std::string::npos || mf.find("sint") != std::string::npos;
            const bool intOrig = origFmt.find("uint") != std::string::npos || origFmt.find("sint") != std::string::npos;
            csCode.replace(lt + 1, comma - lt - 1, mf);
            if (intTarget && !intOrig) {
                const std::string vt = mf.find("sint") != std::string::npos ? "vec4<i32>" : "vec4<u32>";
                csCode = rewrite_texstore_value(csCode, vn, vt);
            }
        }
        for (const auto& sp : rwSplits) {
            csCode = rewrite_texload_sample(csCode, sp.name, sp.sampleVar);
            const size_t vp = csCode.find("var " + sp.name);
            if (vp == std::string::npos) continue;
            const size_t semi = csCode.find(';', vp);
            if (semi == std::string::npos) continue;
            char decl[160];
            std::snprintf(decl, sizeof decl, "\n@group(%u) @binding(%u) var %s: texture_2d<f32>;", sp.group, sp.bind, sp.sampleVar.c_str());
            csCode.insert(semi + 1, decl);
        }
        for (size_t pos = 0; (pos = csCode.find("texture_storage_", pos)) != std::string::npos;) {
            size_t lt = csCode.find('<', pos), gt = lt == std::string::npos ? std::string::npos : csCode.find('>', lt);
            if (lt == std::string::npos || gt == std::string::npos) break;
            size_t rw = csCode.find("read_write", lt);
            if (rw != std::string::npos && rw < gt) csCode.replace(rw, 10, "write     ");
            pos = gt + 1;
        }
        bool anyIntCube = false;
        for (const auto& iv : intSampleVars) {
            csCode = rewrite_texsample_bitcast(csCode, iv.name, iv.scalar, iv.cube);
            if (iv.cube) anyIntCube = true;
        }
        if (anyIntCube) insert_wgsl_helpers(csCode, kNxrtIntCubeHelperU32);
        {
            int cHoist = 0;
            if (hoist_resource_samplers(csCode, cHoist)) once_log(g, "choist:" + cs->hash, "compute hoisted resource-table samplers=%d", cHoist);
        }
        for (const std::string& rn : roStorageVars) rewrite_storage_readonly(csCode, rn);
        for (const UniConv& u : uniConvs) rewrite_uniform_to_storage(csCode, u.g, u.b);
        if (csCode != cs->wgsl) {
            char hx[32]; std::snprintf(hx, sizeof hx, "%016llx", static_cast<unsigned long long>(fnv1a64_str(csCode)));
            csHash = cs->hash + "-cw" + hx;
            once_log(g, "csw:" + csHash, "compute WGSL variant %s -> %s", cs->hash.c_str(), csHash.c_str());
        }
        emit_compute_layout_json(layoutJson, lay);
        std::string pkey;
        pkey.reserve(1024 + layoutJson.size());
        pkey = "c1|"; pkey += cs->hash; pkey += "|w"; pkey += csHash; pkey += "|g"; pkey += layoutJson;
        {
            char hx[32]; std::snprintf(hx, sizeof hx, "|s%016llx", static_cast<unsigned long long>(vsig));
            pkey += hx;
        }
        auto pit = g.pipelines.find(pkey);
        if (pit != g.pipelines.end()) {
            pid = pit->second;
        } else {
            pid = g.next_pipeline++;
            g.pipelines.emplace(pkey, pid);
            ++g.st.pipelines;
            if (g.shaders_sent.insert(csHash).second) {
                Batch& sb = g.batch;
                sb.open("shader");
                sb.keys("hash", csHash);
                sb.keys("code", csCode);
                sb.close();
            }
            Batch& pb = g.batch;
            pb.open("pipe");
            pb.keyu("id", pid);
            pb.keys("kind", "compute");
            pb.keys("cs", csHash);
            pb.keys("ce", cs->refl.entry.empty() ? "main" : cs->refl.entry);
            pb.k("layout");
            pb.js += '[';
            pb.js += layoutJson;
            pb.js += ']';
            pb.keyb("rt", csCode.find("getResource<") != std::string::npos);
            pb.close();
            if (g.st.pipelines <= 12 || (g.st.pipelines % 20) == 0)
                NXLOG_I(kTag, "compute pipeline #%u: %s, %zu bindings", pid, cs->hash.c_str(), wi.vars.size());
        }
        hasRT = csCode.find("getResource<") != std::string::npos;
        cvars.push_back({vsig, pid, hasRT});
        g.prof_c_slow += prof_ms() - t_slow0;
    }
    for (const BufKey& k : dirty_after) g.gpu_buf_dirty.insert(k);
    Batch& db = g.batch;
    db.open("dispatch");
    db.keyu("pipe", pid);
    char grp[80]; std::snprintf(grp, sizeof grp, "[%u,%u,%u]", dp.x, dp.y, dp.z);
    db.k("g").raw(grp);
    db.k("binds");
    db.js += '[';
    db.js += bindsJson;
    db.js += ']';
    db.close();
    static const bool detailStats = nxrt::config_get_int("nvn", "stats_detail", 0) != 0;
    if (detailStats) {
        char dk[200];
        std::snprintf(dk, sizeof dk, "#%u %s g=%ux%ux%u local=%ux%ux%u", pid, cs->hash.c_str(), dp.x, dp.y, dp.z,
                      cs->refl.local_size[0], cs->refl.local_size[1], cs->refl.local_size[2]);
        const std::string dkey(dk);
        once_log(g, "cdisp:" + dkey, "compute dispatch pipe %s bindings=%zu", dkey.c_str(), wi.vars.size());
        ++g.st.disp_by_pipe[dkey];
    }
}

void walk_blob_handles(GpuState& g, const uint8_t* blob, uint32_t count, int depth);


// CopyBufferToTexture: NVN copies linear rows from a guest buffer into the texture (a GPU DMA that knows the NVN tiling).
// Our WebGPU texture is already in plain texel layout, so read the linear rows from guest memory and writeTexture the region.
void web_copy_buffer_texture(GpuState& g, const P_CopyBufTex& p, bool toTexture) {
    Texture* t = p.tex;
    if (!t) return;
    if (!toTexture) {
        skip_draw(g, "copytexbuf-unsupported");
        return;
    }
    const FormatInfo* fi = format_info(t->b.format);
    if (!fi) return;
    if (fi->compressed) { skip_draw(g, "copybuftex-compressed"); return; }
    FmtInfo wi = vk_to_wgpu(fi->vk);
    if (!wi.name) {
        skip_draw(g, "copybuftex-fmt");
        once_log(g, "copybuftex-fmt:" + std::to_string(t->b.format),
                 "CopyBufferToTexture: format %s (NVN %d) has no direct WebGPU format; copy skipped", fi->name, t->b.format);
        return;
    }
    RTex* rt = ensure_remote_texture(g, t, false);
    if (!rt || rt->failed || rt->depth) return;
    // If the CPU wrote the texture's storage before this copy, emit that upload first so untouched regions keep it; the GPU copy
    // below then lands after it in batch order and its regions win.
    if (!rt->uploadedOnce || t->cpu_dirty.load(std::memory_order_relaxed)) upload_remote_texture(g, t, *rt);
    if (rt->failed) return;
    const bool is3d = t->b.target == NVN_TEXTURE_TARGET_3D;
    const uint32_t level = (p.has_view && p.view.has_levels) ? static_cast<uint32_t>(std::max(0, p.view.min_level)) : 0u;
    const uint32_t baseLayer = (p.has_view && p.view.has_layers) ? static_cast<uint32_t>(std::max(0, p.view.min_layer)) : 0u;
    if (level >= rt->mips) return;
    const uint32_t lw = std::max(1u, static_cast<uint32_t>(t->b.width) >> level);
    const uint32_t lh = std::max(1u, static_cast<uint32_t>(t->b.height) >> level);
    const int layers = std::max(1, t->layers > 0 ? static_cast<int>(t->layers) : 1);
    P_CopyRegion rg = p.has_region ? p.region : P_CopyRegion{0, 0, 0, static_cast<int32_t>(lw), static_cast<int32_t>(lh), 1};
    if (rg.w <= 0 || rg.h <= 0 || rg.d <= 0) return;
    const uint32_t bw = fi->block_w ? fi->block_w : 1, bh = fi->block_h ? fi->block_h : 1;
    const uint32_t bpb = fi->bytes ? fi->bytes : 4;
    const uint64_t rowBytes = ((static_cast<uint64_t>(rg.w) + bw - 1) / bw) * bpb;
    const uint64_t stride = p.row_stride > 0 ? static_cast<uint64_t>(p.row_stride) : rowBytes;
    const uint64_t rows = (static_cast<uint64_t>(rg.h) + bh - 1) / bh;
    const uint64_t imgStride = p.image_stride > 0 ? static_cast<uint64_t>(p.image_stride) : stride * rows;
    if (!rowBytes || !rows || !p.address) return;
    uint32_t slices = 1, firstZ = 0;
    if (is3d) {
        slices = static_cast<uint32_t>(rg.d);
        firstZ = static_cast<uint32_t>(std::max(0, rg.z));
    } else if (rg.d > 1) {
        slices = static_cast<uint32_t>(rg.d);
        firstZ = baseLayer + static_cast<uint32_t>(std::max(0, rg.z));
    } else if (!p.has_region && !p.has_view && layers > 1) {
        slices = static_cast<uint32_t>(layers);
        firstZ = baseLayer;
    } else {
        firstZ = baseLayer + static_cast<uint32_t>(std::max(0, rg.z));
    }
    for (uint32_t s = 0; s < slices; ++s) {
        const size_t sliceBytes = static_cast<size_t>(rows * rowBytes);
        if (sliceBytes > (64u << 20)) continue;
        std::vector<uint8_t> data(sliceBytes);
        const uint64_t base = p.address + static_cast<uint64_t>(s) * imgStride;
        for (uint64_t r = 0; r < rows; ++r)
            GREED(g, base + r * stride, data.data() + r * rowBytes, static_cast<size_t>(rowBytes));
        Batch& b = g.batch;
        const size_t off = b.add_cat(6, data.data(), data.size());
        b.open("writetex");
        b.keyu("id", t->id); b.keyu("mip", level);
        b.keyi("x", rg.x); b.keyi("y", rg.y); b.keyu("z", firstZ + s);
        b.keyu("w", static_cast<uint32_t>(rg.w)); b.keyu("h", static_cast<uint32_t>(rg.h)); b.keyu("layers", 1u);
        b.keyu("bpr", static_cast<uint32_t>(rowBytes)); b.keyu("rpi", static_cast<uint32_t>(rows));
        b.keyu("off", static_cast<uint32_t>(off)); b.keyu("len", static_cast<uint32_t>(data.size()));
        b.close();
    }
    t->cpu_dirty.store(false, std::memory_order_relaxed);
    rt->uploadedOnce = true;
    rt->touched = true;
    if (g.table_textures.count(t->id)) g.table_rt_dirty.insert(t->id);
    once_log(g, "copybuftex:" + std::to_string(t->id),
             "CopyBufferToTexture tex=%u fmt=%s %dx%d region %d,%d %dx%d slices=%u rowBytes=%llu stride=%llu",
             t->id, rt->format.c_str(), lw, lh, rg.x, rg.y, rg.w, rg.h, slices,
             static_cast<unsigned long long>(rowBytes), static_cast<unsigned long long>(stride));
}

void flush_batch(GpuState& g);
void walk_list(GpuState& g, const CmdList& list, int depth) {
    if (depth > 8) return;
    for (RecordReader r(list); r.next();) {
        // Split very large loading command lists (dozens of texture uploads in one submit) into bounded batches so the
        // presenter can consume them while the worker keeps walking and no single 100+ MB blob is retained forever.
        if (g.batch.blob.size() >= kBatchFlushBytes || g.batch.js.size() >= kBatchFlushJson) flush_batch(g);
        const Op op = r.op();
        const int opi = static_cast<int>(op);
        g.ops.fetch_add(1, std::memory_order_relaxed);
        if (opi < static_cast<int>(Op::Count)) ++g.st.op_counts[opi];
        switch (op) {
        case Op::SetRenderTargets: {
            const auto& p = r.payload<P_RenderTargets>();
            g.color_targets = p.count < 8 ? p.count : 8;
            for (uint32_t i = 0; i < 8; ++i) {
                if (i < g.color_targets) {
                    g.color_target[i] = Ref<Texture>::share(p.color[i].tex);
                    g.color_view[i] = p.color[i].view;
                    g.color_has_view[i] = p.color[i].has_view != 0;
                } else {
                    g.color_target[i] = Ref<Texture>();
                    g.color_has_view[i] = false;
                }
            }
            g.depth_target = Ref<Texture>::share(p.depth.tex);
            g.depth_view = p.depth.view;
            g.depth_has_view = p.depth.has_view != 0;
            break;
        }
        case Op::BindProgram: {
            const auto& p = r.payload<P_BindProgram>();
            if (p.program && p.program->linked) {
                g.bound_program = Ref<Program>::share(p.program);
                for (const ShaderInfo* st : p.program->stage)
                    if (st && !st->hash.empty()) g.st.stages.emplace(st->hash, st);
                if (p.stages & (1u << 5)) {
                    const ShaderInfo* cs = p.program->stage[5];
                    if (cs) {
                        std::string det = "hash=" + cs->hash + " wgsl=" + std::to_string(cs->wgsl.size()) + " entry=" + cs->refl.entry +
                                          " local=" + std::to_string(cs->local_size[0]) + "x" + std::to_string(cs->local_size[1]) + "x" + std::to_string(cs->local_size[2]) +
                                          " bindings=" + std::to_string(cs->refl.bindings.size()) + ":";
                        for (const DescriptorBinding& b : cs->refl.bindings) {
                            if (!b.used) continue;
                            det += " [set" + std::to_string(b.set) + " b" + std::to_string(b.binding) + " " + b.name + " type" + std::to_string((int)b.type) +
                                   " src" + std::to_string((int)b.nvn.source) + " idx" + std::to_string(b.nvn.index) + " bank" + std::to_string(b.nvn.bank) + "]";
                        }
                        once_log(g, "csbind:" + cs->hash, "compute program bound: %s", det.c_str());
                    }
                }
            } else {
                g.bound_program = Ref<Program>();
            }
            break;
        }
        case Op::Dispatch: {
            const auto& p = r.payload<P_Dispatch>();
            replay_compute_dispatch(g, p);
            break;
        }
        case Op::BindBuffers: {
            const auto& p = r.payload<P_BindBuffers>();
            const uint8_t* blob = r.blob<P_BindBuffers>();
            if (!blob) break;
            for (uint32_t i = 0; i < p.count; ++i) {
                uint64_t addr = 0, size = 0;
                std::memcpy(&addr, blob + i * 16, 8);
                std::memcpy(&size, blob + i * 16 + 8, 8);
                const uint32_t k = p.first + i;
                if (p.kind == kBufVertex && k < 16) g.vtx[k] = {addr, size};
                else if (p.kind == kBufUniform && p.stage < 6 && k < 16) g.ubo[p.stage][k] = {addr, size};
                else if (p.kind == kBufStorage && p.stage < 6 && k < 16) g.ssbo[p.stage][k] = {addr, size};
            }
            break;
        }
        case Op::BindTextures: {
            const auto& p = r.payload<P_BindTextures>();
            const uint8_t* blob = r.blob<P_BindTextures>();
            if (!blob) break;
            for (uint32_t i = 0; i < p.count; ++i) {
                uint64_t hv = 0;
                std::memcpy(&hv, blob + i * 8, 8);
                if (p.stage < 6 && p.first + i < 64) g.tex[p.stage][p.first + i] = hv;
            }
            break;
        }
        case Op::BindImages: {
            const auto& p = r.payload<P_BindTextures>();
            const uint8_t* blob = r.blob<P_BindTextures>();
            if (!blob) break;
            for (uint32_t i = 0; i < p.count; ++i) {
                uint64_t hv = 0;
                std::memcpy(&hv, blob + i * 8, 8);
                if (p.stage < 6 && p.first + i < 16) g.img[p.stage][p.first + i] = hv;
            }
            break;
        }
        case Op::BindVertexAttribs: {
            const auto& p = r.payload<P_BindVertexAttribs>();
            const uint8_t* blob = r.blob<P_BindVertexAttribs>();
            if (!blob) break;
            g.attr_count = std::min<uint32_t>(p.count, 16);
            for (uint32_t i = 0; i < g.attr_count; ++i) {
                uint32_t w = 0;
                std::memcpy(&w, blob + i * 4, 4);
                g.attr[i].format = static_cast<int>(w & 0xffu);
                g.attr[i].stream = static_cast<int>((w >> 8) & 31u);
                g.attr[i].offset = static_cast<ptrdiff_t>(w >> 14);
            }
            break;
        }
        case Op::BindVertexStreams: {
            const auto& p = r.payload<P_BindVertexStreams>();
            const uint8_t* blob = r.blob<P_BindVertexStreams>();
            if (!blob) break;
            g.stream_count = std::min<uint32_t>(p.count, 16);
            for (uint32_t i = 0; i < g.stream_count; ++i) {
                uint32_t stride = 0, divisor = 0;
                std::memcpy(&stride, blob + i * 8, 4);
                std::memcpy(&divisor, blob + i * 8 + 4, 4);
                g.stream[i].stride = static_cast<ptrdiff_t>(stride);
                g.stream[i].divisor = static_cast<int>(divisor);
            }
            break;
        }
        case Op::BindBlend: {
            uint8_t raw[64] = {};
            const auto& p = r.payload<P_RawState>();
            std::memcpy(raw, p.bytes, std::min<size_t>(p.size, sizeof raw));
            const BlendInfo bi = decode(reinterpret_cast<const NVNblendState*>(raw));
            if (bi.target >= 0 && bi.target < 8) g.blend[bi.target] = bi;
            break;
        }
        case Op::BindColor: {
            uint8_t raw[64] = {};
            const auto& p = r.payload<P_RawState>();
            std::memcpy(raw, p.bytes, std::min<size_t>(p.size, sizeof raw));
            g.color = decode(reinterpret_cast<const NVNcolorState*>(raw));
            break;
        }
        case Op::BindChannelMask: {
            uint8_t raw[64] = {};
            const auto& p = r.payload<P_RawState>();
            std::memcpy(raw, p.bytes, std::min<size_t>(p.size, sizeof raw));
            g.chmask = decode(reinterpret_cast<const NVNchannelMaskState*>(raw));
            break;
        }
        case Op::BindDepthStencil: {
            uint8_t raw[64] = {};
            const auto& p = r.payload<P_RawState>();
            std::memcpy(raw, p.bytes, std::min<size_t>(p.size, sizeof raw));
            g.ds = decode(reinterpret_cast<const NVNdepthStencilState*>(raw));
            break;
        }
        case Op::BindPolygon: {
            uint8_t raw[64] = {};
            const auto& p = r.payload<P_RawState>();
            std::memcpy(raw, p.bytes, std::min<size_t>(p.size, sizeof raw));
            g.poly = decode(reinterpret_cast<const NVNpolygonState*>(raw));
            break;
        }
        case Op::BindMultisample: {
            uint8_t raw[64] = {};
            const auto& p = r.payload<P_RawState>();
            std::memcpy(raw, p.bytes, std::min<size_t>(p.size, sizeof raw));
            g.ms = decode(reinterpret_cast<const NVNmultisampleState*>(raw));
            break;
        }
        case Op::SetTexturePool: {
            const auto& p = r.payload<P_Pool>();
            TexturePool* tp = static_cast<TexturePool*>(p.pool);
            g.tpool = tp ? Ref<TexturePool>::share(tp) : Ref<TexturePool>();
            break;
        }
        case Op::SetSamplerPool: {
            const auto& p = r.payload<P_Pool>();
            SamplerPool* sp = static_cast<SamplerPool*>(p.pool);
            g.spool = sp ? Ref<SamplerPool>::share(sp) : Ref<SamplerPool>();
            break;
        }
        case Op::SetViewports: {
            const auto& p = r.payload<P_Rects>();
            const uint8_t* blob = r.blob<P_Rects>();
            if (!blob) break;
            for (uint32_t i = 0; i < p.count && p.first + i < 16; ++i) {
                std::memcpy(g.vp[p.first + i], blob + i * 16, 16);
                if (p.first + i + 1 > g.nvp) g.nvp = p.first + i + 1;
            }
            break;
        }
        case Op::SetScissors: {
            const auto& p = r.payload<P_Rects>();
            const uint8_t* blob = r.blob<P_Rects>();
            if (!blob) break;
            for (uint32_t i = 0; i < p.count && p.first + i < 16; ++i) {
                std::memcpy(g.sc[p.first + i], blob + i * 16, 16);
                if (p.first + i + 1 > g.nsc) g.nsc = p.first + i + 1;
            }
            break;
        }
        case Op::SetDepthRanges: {
            const auto& p = r.payload<P_DepthRanges>();
            const uint8_t* blob = r.blob<P_DepthRanges>();
            if (!blob) break;
            for (uint32_t i = 0; i < p.count && p.first + i < 16; ++i) {
                std::memcpy(g.dr[p.first + i], blob + i * 8, 8);
                if (p.first + i + 1 > g.ndr) g.ndr = p.first + i + 1;
            }
            break;
        }
        case Op::SetStencil: {
            const auto& p = r.payload<P_Stencil>();
            const int face = p.face == NVN_FACE_FRONT ? 0 : p.face == NVN_FACE_BACK ? 1 : -1;
            auto set = [&](int f) {
                if (p.what == 0) g.stencil_ref[f] = p.value;
                else if (p.what == 1) g.stencil_vmask[f] = p.value;
                else if (p.what == 2) g.stencil_wmask[f] = p.value;
            };
            if (face >= 0) set(face); else { set(0); set(1); }
            break;
        }
        case Op::SetBlendColor: {
            const auto& p = r.payload<P_BlendColor>();
            std::memcpy(g.blend_color, p.c, sizeof g.blend_color);
            break;
        }
        case Op::SetPointSize: g.point_size = r.payload<P_Float>().v; break;
        case Op::SetLineWidth: g.line_width = r.payload<P_Float>().v; break;
        case Op::SetAlphaRef: g.alpha_ref = r.payload<P_Float>().v; break;
        case Op::SetPolygonOffsetClamp: {
            const auto& p = r.payload<P_PolygonOffsetClamp>();
            g.bias_factor = p.factor; g.bias_units = p.units; g.bias_clamp = p.clamp;
            break;
        }
        case Op::SetSampleMask: g.sample_mask = r.payload<P_U32>().v; break;
        case Op::SetRasterizerDiscard: g.rasterizer_discard = r.payload<P_U32>().v != 0; break;
        case Op::SetDepthClamp: g.depth_clamp = r.payload<P_U32>().v != 0; break;
        case Op::SetPrimitiveRestart: {
            const auto& p = r.payload<P_PrimitiveRestart>();
            g.prim_restart = p.enable != 0; g.restart_index = p.index;
            break;
        }
        case Op::PushConstants: {
            const auto& p = r.payload<P_PushConstants>();
            const uint8_t* blob = r.blob<P_PushConstants>();
            if (p.size == 0 || p.offset >= 256 || p.size > 256 - p.offset) break;
            uint8_t tmp[256];
            if (p.address) GREED(g, p.address, tmp, p.size);
            else if (blob) std::memcpy(tmp, blob, p.size);
            else break;
            if (p.compute == 0) {
                if (p.slot < 8) std::memcpy(g.push_gfx[p.slot] + p.offset, tmp, p.size);
            } else {
                if (p.slot < 8) std::memcpy(g.push_cmp + p.slot * 256 + p.offset, tmp, p.size);
            }
            break;
        }
        case Op::ClearColor: {
            const auto& p = r.payload<P_ClearColor>();
            if (!p.mask) break;
            Texture* t = (p.target < g.color_targets && p.target < 8) ? g.color_target[p.target].get() : nullptr;
            if (!t) break;
            ClearState cs;
            cs.has = true;
            cs.mask = p.mask;
            cs.kind = static_cast<int>(p.kind);
            if (p.kind == 0) std::memcpy(cs.color, p.value, sizeof cs.color);
            else if (p.kind == 1) for (int i = 0; i < 4; ++i) { int32_t iv = 0; std::memcpy(&iv, &p.value[i], 4); cs.color[i] = static_cast<float>(iv); }
            else for (int i = 0; i < 4; ++i) cs.color[i] = static_cast<float>(p.value[i]);
            note_clear(g, t, cs, "ClearColor");
            RTex* rt = ensure_remote_texture(g, t, true);
            if (rt && !rt->depth) {
                uint32_t mip = 0, layer = 0, layers = 1;
                if (g.color_has_view[p.target]) {
                    const TextureViewInfo& v = g.color_view[p.target];
                    if (v.has_levels) mip = static_cast<uint32_t>(std::max(0, v.min_level));
                    if (v.has_layers) { layer = static_cast<uint32_t>(std::max(0, v.min_layer)); layers = static_cast<uint32_t>(v.num_layers > 0 ? v.num_layers : 1); }
                }
                emit_color_clear(g, t->id, mip, layer, layers, cs.color);
                if (g.table_textures.count(t->id)) g.table_rt_dirty.insert(t->id);
            }
            break;
        }
        case Op::ClearTexture: {
            const auto& p = r.payload<P_ClearTexture>();
            if (!p.mask || !p.tex) break;
            ClearState cs;
            cs.has = true;
            cs.mask = p.mask;
            cs.kind = static_cast<int>(p.kind);
            if (p.kind == 0) std::memcpy(cs.color, p.value, sizeof cs.color);
            else if (p.kind == 1) for (int i = 0; i < 4; ++i) { int32_t iv = 0; std::memcpy(&iv, &p.value[i], 4); cs.color[i] = static_cast<float>(iv); }
            else for (int i = 0; i < 4; ++i) cs.color[i] = static_cast<float>(p.value[i]);
            note_clear(g, p.tex, cs, "ClearTexture");
            RTex* rt = ensure_remote_texture(g, p.tex, true);
            if (rt && !rt->depth) {
                uint32_t mip = 0, layer = 0, layers = 1;
                if (p.has_view) {
                    if (p.view.has_levels) mip = static_cast<uint32_t>(std::max(0, p.view.min_level));
                    if (p.view.has_layers) { layer = static_cast<uint32_t>(std::max(0, p.view.min_layer)); layers = static_cast<uint32_t>(p.view.num_layers > 0 ? p.view.num_layers : 1); }
                }
                emit_color_clear(g, p.tex->id, mip, layer, layers, cs.color);
                if (g.table_textures.count(p.tex->id)) g.table_rt_dirty.insert(p.tex->id);
            }
            break;
        }
        case Op::ClearDepthStencil: {
            const auto& p = r.payload<P_ClearDepthStencil>();
            g.clears.fetch_add(1, std::memory_order_relaxed);
            Texture* t = g.depth_target.get();
            if (!t) break;
            RTex* rt = ensure_remote_texture(g, t, true);
            if (rt && rt->depth) {
                uint32_t mip = 0, layer = 0;
                if (g.depth_has_view) {
                    if (g.depth_view.has_levels) mip = static_cast<uint32_t>(std::max(0, g.depth_view.min_level));
                    if (g.depth_view.has_layers) layer = static_cast<uint32_t>(std::max(0, g.depth_view.min_layer));
                }
                float dv = p.depth;
                if (dv < 0) dv = 0;
                if (dv > 1) dv = 1;
                emit_depth_clear(g, t->id, mip, layer, 1, dv, p.depth_mask != 0, p.stencil, p.stencil_mask != 0);
                if (g.table_textures.count(t->id)) g.table_rt_dirty.insert(t->id);
            }
            break;
        }
        case Op::CallCommands: {
            const auto& p = r.payload<P_CallCommands>();
            walk_blob_handles(g, r.blob<P_CallCommands>(), p.count, depth);
            break;
        }
        case Op::DrawArrays: {
            const auto& p = r.payload<P_DrawArrays>();
            g.draws.fetch_add(1, std::memory_order_relaxed);
            DrawInput di;
            di.indexed = false;
            di.mode = p.mode; di.count = p.count; di.instances = p.instance_count; di.base_instance = p.base_instance; di.first = p.first;
            replay_graphics_draw(g, di);
            break;
        }
        case Op::DrawElements: {
            const auto& p = r.payload<P_DrawElements>();
            g.draws.fetch_add(1, std::memory_order_relaxed);
            DrawInput di;
            di.indexed = true;
            di.mode = p.mode; di.count = p.count; di.instances = p.instance_count; di.base_instance = p.base_instance;
            di.index_type = p.type; di.index_address = p.index_address; di.base_vertex = p.base_vertex;
            replay_graphics_draw(g, di);
            break;
        }
        case Op::UpdateUniformBuffer: {
            const auto& p = r.payload<P_UpdateUniformBuffer>();
            const uint8_t* blob = r.blob<P_UpdateUniformBuffer>();
            if (blob && p.size && p.address) GWRITE(g, p.address + static_cast<uint64_t>(p.offset), blob, static_cast<size_t>(p.size));
            break;
        }
        case Op::ClearBuffer: {
            const auto& p = r.payload<P_ClearBuffer>();
            const uint64_t words = p.size >> 2;
            const uint32_t maxWords = 1024;
            std::vector<uint32_t> tmp(static_cast<size_t>(std::min<uint64_t>(words, maxWords)));
            uint64_t done = 0;
            while (done < words) {
                const size_t n = static_cast<size_t>(std::min<uint64_t>(words - done, maxWords));
                if (tmp.size() != n) tmp.resize(n);
                for (size_t i = 0; i < n; ++i) tmp[i] = p.value;
                GWRITE(g, p.address + done * 4, tmp.data(), n * 4);
                done += n;
            }
            invalidate_gpu_buf_range(g, p.address, p.size & ~3ull);
            once_log(g, "clearbuf:" + std::to_string(p.address) + ":" + std::to_string(p.size),
                     "ClearBuffer addr=0x%llx size=%llu value=0x%x", static_cast<unsigned long long>(p.address),
                     static_cast<unsigned long long>(p.size), p.value);
            break;
        }
        case Op::CopyBufferToBuffer: {
            const auto& p = r.payload<P_CopyBufferToBuffer>();
            uint64_t left = p.size, src = p.src, dst = p.dst;
            const uint64_t kChunk = 1ull << 20;
            std::vector<uint8_t> tmp;
            while (left) {
                const size_t n = static_cast<size_t>(std::min<uint64_t>(left, kChunk));
                tmp.resize(n);
                GREED(g, src, tmp.data(), n);
                GWRITE(g, dst, tmp.data(), n);
                src += n; dst += n; left -= n;
            }
            invalidate_gpu_buf_range(g, p.dst, p.size);
            once_log(g, "copybuf:" + std::to_string(p.src) + ":" + std::to_string(p.dst) + ":" + std::to_string(p.size),
                     "CopyBufferToBuffer src=0x%llx dst=0x%llx size=%llu", static_cast<unsigned long long>(p.src),
                     static_cast<unsigned long long>(p.dst), static_cast<unsigned long long>(p.size));
            break;
        }
        case Op::CopyBufferToTexture: {
            web_copy_buffer_texture(g, r.payload<P_CopyBufTex>(), true);
            break;
        }
        case Op::CopyTextureToBuffer: {
            web_copy_buffer_texture(g, r.payload<P_CopyBufTex>(), false);
            break;
        }
        case Op::CopyTextureToTexture: {
            const auto& p = r.payload<P_CopyTexTex>();
            Texture* st = p.src; Texture* dt = p.dst;
            if (!st || !dt) break;
            RTex* srt = ensure_remote_texture(g, st, true);
            RTex* drt = ensure_remote_texture(g, dt, true);
            if (!srt || !drt) break;
            // a sample-only texture upgraded to full usage loses its upload; re-upload it
            if (st->mem || st->vpool) upload_remote_texture(g, st, *srt);
            if (dt->mem || dt->vpool) upload_remote_texture(g, dt, *drt);
            const uint32_t smip = (p.has_src_view && p.src_view.has_levels) ? static_cast<uint32_t>(std::max(0, p.src_view.min_level)) : 0;
            const uint32_t dmip = (p.has_dst_view && p.dst_view.has_levels) ? static_cast<uint32_t>(std::max(0, p.dst_view.min_level)) : 0;
            const uint32_t slayer = (p.has_src_view && p.src_view.has_layers) ? static_cast<uint32_t>(std::max(0, p.src_view.min_layer)) : 0;
            const uint32_t dlayer = (p.has_dst_view && p.dst_view.has_layers) ? static_cast<uint32_t>(std::max(0, p.dst_view.min_layer)) : 0;
            const uint32_t sw = std::max(1u, static_cast<uint32_t>(st->b.width) >> smip), sh = std::max(1u, static_cast<uint32_t>(st->b.height) >> smip);
            const uint32_t dw = std::max(1u, static_cast<uint32_t>(dt->b.width) >> dmip), dh = std::max(1u, static_cast<uint32_t>(dt->b.height) >> dmip);
            P_CopyRegion sr = p.has_src_region ? p.src_region : P_CopyRegion{0, 0, 0, static_cast<int32_t>(sw), static_cast<int32_t>(sh), 1};
            P_CopyRegion dr = p.has_dst_region ? p.dst_region : P_CopyRegion{0, 0, 0, static_cast<int32_t>(dw), static_cast<int32_t>(dh), 1};
            if (sr.w <= 0 || sr.h <= 0 || dr.w <= 0 || dr.h <= 0) break;
            const bool sameDims = sr.w == dr.w && sr.h == dr.h;
            const bool sameFmt = srt->format == drt->format;
            const uint32_t mirror = p.flags & (NVN_COPY_FLAGS_MIRROR_X_BIT | NVN_COPY_FLAGS_MIRROR_Y_BIT | NVN_COPY_FLAGS_MIRROR_Z_BIT);
            if (!sameDims && !mirror) {
                const bool depthCopy = srt->depth && drt->depth;
                if (!depthCopy && !sameFmt) { skip_draw(g, "copy-tex-unsupported:resize-fmt"); break; }
                const uint32_t layers = static_cast<uint32_t>(std::max(1, std::min(sr.d, dr.d)));
                Batch& b = g.batch;
                b.open("copytexrs");
                b.keyu("src", st->id).keyu("smip", smip).keyu("slayer", slayer);
                b.keyi("sx", sr.x).keyi("sy", sr.y).keyi("sw", sr.w).keyi("sh", sr.h);
                b.keyu("dst", dt->id).keyu("dmip", dmip).keyu("dlayer", dlayer);
                b.keyi("dx", dr.x).keyi("dy", dr.y).keyi("dw", dr.w).keyi("dh", dr.h);
                b.keyu("layers", layers);
                b.keyb("linear", (p.flags & NVN_COPY_FLAGS_LINEAR_FILTER_BIT) != 0);
                b.key("mx").u((p.flags & NVN_COPY_FLAGS_MIRROR_X_BIT) ? 1u : 0u);
                b.key("my").u((p.flags & NVN_COPY_FLAGS_MIRROR_Y_BIT) ? 1u : 0u);
                b.keyb("sdepth", srt->depth);
                b.close();
                if (g.table_textures.count(dt->id)) g.table_rt_dirty.insert(dt->id);
                once_log(g, "copyrs:" + std::to_string(st->b.format) + ":" + std::to_string(dt->b.format) + ":" + (depthCopy ? "d" : "c"),
                         "copy resize: src %u %dx%d fmt=%s depth=%d -> dst %u %dx%d fmt=%s depth=%d regions %d,%d %dx%d -> %d,%d %dx%d flags=0x%x",
                         st->id, st->b.width, st->b.height, srt->format.c_str(), srt->depth ? 1 : 0, dt->id, dt->b.width, dt->b.height,
                         drt->format.c_str(), drt->depth ? 1 : 0, sr.x, sr.y, sr.w, sr.h, dr.x, dr.y, dr.w, dr.h, p.flags);
                break;
            }
            if (!sameFmt || mirror) {
                std::string why = !sameFmt ? "fmt" : "mirror";
                skip_draw(g, "copy-tex-unsupported:" + why);
                const FormatInfo* sfi = format_info(st->b.format);
                const FormatInfo* dfi = format_info(dt->b.format);
                once_log(g, "copytex:" + std::to_string(st->b.format) + ":" + std::to_string(dt->b.format) + ":" + why,
                         "copy tex unsupported (%s): src %u %dx%d nvnfmt %d(%s) wgsl %s -> dst %u %dx%d nvnfmt %d(%s) wgsl %s; regions %dx%d -> %dx%d (%d,%d->%d,%d) flags=0x%x mirror=0x%x",
                         why.c_str(), st->id, st->b.width, st->b.height, st->b.format, sfi && sfi->name ? sfi->name : "?", srt->format.c_str(),
                         dt->id, dt->b.width, dt->b.height, dt->b.format, dfi && dfi->name ? dfi->name : "?", drt->format.c_str(),
                         sr.w, sr.h, dr.w, dr.h, sr.x, sr.y, dr.x, dr.y, p.flags, mirror);
                break;
            }
            if (dt->b.format == st->b.format || srt->format == drt->format) {
                const bool is3d = st->b.target == NVN_TEXTURE_TARGET_3D && dt->b.target == NVN_TEXTURE_TARGET_3D;
                const uint32_t depth = is3d ? static_cast<uint32_t>(std::max(1, sr.d)) : 1;
                const uint32_t layers = is3d ? 1u : static_cast<uint32_t>(std::max(1, std::min(sr.d, dr.d)));
                Batch& b = g.batch;
                b.open("copytex");
                b.keyu("src", st->id).keyu("smip", smip).keyu("slayer", slayer);
                b.keyi("sx", sr.x).keyi("sy", sr.y).keyi("sz", is3d ? sr.z : 0);
                b.keyu("dst", dt->id).keyu("dmip", dmip).keyu("dlayer", dlayer);
                b.keyi("dx", dr.x).keyi("dy", dr.y).keyi("dz", is3d ? dr.z : 0);
                b.keyi("w", sr.w).keyi("h", sr.h).keyu("d", depth).keyu("layers", layers);
                b.close();
                if (g.table_textures.count(dt->id)) g.table_rt_dirty.insert(dt->id);
            }
            break;
        }
        case Op::Downsample: {
            const auto& p = r.payload<P_Downsample>();
            Texture* st = p.src; Texture* dt = p.dst;
            if (!st || !dt) break;
            RTex* srt = ensure_remote_texture(g, st, true);
            RTex* drt = ensure_remote_texture(g, dt, true);
            if (!srt || !drt) break;
            if (st->mem || st->vpool) upload_remote_texture(g, st, *srt);
            if (dt->mem || dt->vpool) upload_remote_texture(g, dt, *drt);
            const uint32_t smip = (p.has_views && p.src_view.has_levels) ? static_cast<uint32_t>(std::max(0, p.src_view.min_level)) : 0u;
            const uint32_t dmip = (p.has_views && p.dst_view.has_levels) ? static_cast<uint32_t>(std::max(0, p.dst_view.min_level)) : 0u;
            const uint32_t slayer = (p.has_views && p.src_view.has_layers) ? static_cast<uint32_t>(std::max(0, p.src_view.min_layer)) : 0u;
            const uint32_t dlayer = (p.has_views && p.dst_view.has_layers) ? static_cast<uint32_t>(std::max(0, p.dst_view.min_layer)) : 0u;
            Batch& b = g.batch;
            b.open("downsample");
            b.keyu("src", st->id).keyu("smip", smip).keyu("slayer", slayer);
            b.keyu("dst", dt->id).keyu("dmip", dmip).keyu("dlayer", dlayer);
            b.close();
            once_log(g, "downsample:" + std::to_string(st->id) + ":" + std::to_string(dt->id) + ":" + std::to_string(smip) + ":" + std::to_string(dmip),
                     "downsample src %u %dx%d fmt=%s mip=%u layer=%u -> dst %u %dx%d fmt=%s mip=%u layer=%u",
                     st->id, st->b.width, st->b.height, srt->format.c_str(), smip, slayer,
                     dt->id, dt->b.width, dt->b.height, drt->format.c_str(), dmip, dlayer);
            if (g.table_textures.count(dt->id)) g.table_rt_dirty.insert(dt->id);
            break;
        }
        case Op::EvaluateDlss: {
            DlssEval* e = static_cast<DlssEval*>(r.payload<P_EvaluateDlss>().eval);
            if (!e || !e->color || !e->output) break;
            Texture* col = e->color.get();
            Texture* out = e->output.get();
            RTex* crt = ensure_remote_texture(g, col, true);
            RTex* ort = ensure_remote_texture(g, out, true);
            if (!crt || !ort || ort->depth || crt->depth) break;
            if (col->mem || col->vpool) upload_remote_texture(g, col, *crt);
            const DlssParamsData& p = e->p;
            auto dlss_region = [](Texture* t, const TextureViewInfo& v, bool hv, int bx, int by, int w, int h, uint32_t& mip,
                                  uint32_t& layer, int& x, int& y, int& rw, int& rh) {
                mip = (hv && v.has_levels) ? static_cast<uint32_t>(std::max(0, v.min_level)) : 0;
                layer = (hv && v.has_layers) ? static_cast<uint32_t>(std::max(0, v.min_layer)) : 0;
                const int ew = std::max(1, static_cast<int>(t->b.width) >> mip);
                const int eh = std::max(1, static_cast<int>(t->b.height) >> mip);
                x = std::clamp(bx, 0, ew);
                y = std::clamp(by, 0, eh);
                rw = std::min(w > 0 ? w : ew - x, ew - x);
                rh = std::min(h > 0 ? h : eh - y, eh - y);
            };
            uint32_t cmip = 0, clayer = 0, dmip = 0, dlayer = 0;
            int sx = 0, sy = 0, sw = 0, sh = 0, dx = 0, dy = 0, dw = 0, dh = 0;
            dlss_region(col, e->color_view, e->has_color_view, p.color_base[0], p.color_base[1], p.in_size[0], p.in_size[1], cmip, clayer, sx, sy, sw, sh);
            dlss_region(out, e->output_view, e->has_output_view, p.out_base[0], p.out_base[1], e->out_w, e->out_h, dmip, dlayer, dx, dy, dw, dh);
            if (sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0) break;
            // Auxiliary TAAU inputs (depth, motion vectors, bias mask) and their regions. The region semantics match
            // api_dlss_replay.cpp: region_of() clamps the requested base/size to the (mip) texture extent, and the
            // page computes aux_map() ratios from the actual texture sizes.
            const int nf = e->net ? e->net->flags : 0;
            const bool mv_low = (nf & kDlssFlagMvLowRes) != 0;
            struct AuxRegion { bool ok = false; uint32_t id = 0, mip = 0, lay = 0; int x = 0, y = 0, w = 0, h = 0; };
            auto aux_region = [&](const Ref<Texture>& tex, const TextureViewInfo& view, bool has_view, int bx, int by, int defw, int defh) {
                AuxRegion ar;
                Texture* t = tex.get();
                if (!t) return ar;
                if (!remote_texture_for_use(g, t, true, false)) return ar;
                dlss_region(t, view, has_view, bx, by, defw, defh, ar.mip, ar.lay, ar.x, ar.y, ar.w, ar.h);
                if (ar.w > 0 && ar.h > 0) { ar.ok = true; ar.id = t->id; }
                return ar;
            };
            AuxRegion dep = aux_region(e->depth, e->depth_view, e->has_depth_view, p.depth_base[0], p.depth_base[1], sw, sh);
            AuxRegion mot = aux_region(e->motion, e->motion_view, e->has_motion_view, p.mv_base[0], p.mv_base[1],
                                       mv_low ? sw : dw, mv_low ? sh : dh);
            AuxRegion msk = aux_region(e->mask, e->mask_view, e->has_mask_view, p.mask_base[0], p.mask_base[1], sw, sh);
            Batch& b = g.batch;
            b.open("dlss");
            b.keyu("net", e->net ? e->net->id : 0u);
            b.keyu("src", col->id).keyu("smip", cmip).keyu("slayer", clayer);
            b.keyi("sx", sx).keyi("sy", sy).keyi("sw", sw).keyi("sh", sh);
            b.keyu("dst", out->id).keyu("dmip", dmip).keyu("dlayer", dlayer);
            b.keyi("dx", dx).keyi("dy", dy).keyi("dw", dw).keyi("dh", dh);
            b.keyf("jx", p.jitter[0]).keyf("jy", p.jitter[1]);
            b.keyi("nf", nf);
            b.keyf("mvsx", p.mv_scale[0]).keyf("mvsy", p.mv_scale[1]);
            b.keyb("reset", p.reset != 0);
            if (dep.ok) {
                b.keyu("did", dep.id).keyu("dm", dep.mip).keyu("dl", dep.lay);
                b.keyi("dbx", dep.x).keyi("dby", dep.y).keyi("dbw", dep.w).keyi("dbh", dep.h);
            }
            if (mot.ok) {
                b.keyu("mid", mot.id).keyu("mm", mot.mip).keyu("ml", mot.lay);
                b.keyi("mbx", mot.x).keyi("mby", mot.y).keyi("mbw", mot.w).keyi("mbh", mot.h);
            }
            if (msk.ok) {
                b.keyu("kid", msk.id).keyu("km", msk.mip).keyu("kl", msk.lay);
                b.keyi("kbx", msk.x).keyi("kby", msk.y).keyi("kbw", msk.w).keyi("kbh", msk.h);
            }
            b.close();
            if (g.table_textures.count(out->id)) g.table_rt_dirty.insert(out->id);
            once_log(g, "dlss:" + std::to_string(col->id) + ":" + std::to_string(out->id),
                     "dlss eval: color %u %dx%d fmt=%s mip=%u layer=%u region %d,%d %dx%d -> output %u %dx%d fmt=%s mip=%u layer=%u region %d,%d %dx%d outsz=%dx%d reset=%u jitter=%.2f,%.2f",
                     col->id, col->b.width, col->b.height, crt->format.c_str(), cmip, clayer, sx, sy, sw, sh,
                     out->id, out->b.width, out->b.height, ort->format.c_str(), dmip, dlayer, dx, dy, dw, dh,
                     e->out_w, e->out_h, static_cast<unsigned>(p.reset), static_cast<double>(p.jitter[0]), static_cast<double>(p.jitter[1]));
            break;
        }
        default: {
            const Op op = r.op();
            if (op != Op::Nop) {
                const char* nm = op_name(op);
                once_log(g, std::string("unhandled:") + (nm ? nm : "?"), "webgpu replay: unhandled command %s (%u)", nm ? nm : "?", static_cast<unsigned>(op));
            }
            break;
        }
        }
    }
}

void walk_blob_handles(GpuState& g, const uint8_t* blob, uint32_t count, int depth) {
    if (!blob) return;
    for (uint32_t i = 0; i < count; ++i) {
        uint64_t h = 0;
        std::memcpy(&h, blob + i * 8, sizeof h);
        Ref<CmdList> sub = handle_lookup(h);
        if (sub) walk_list(g, *sub, depth + 1);
    }
}

void flush_batch(GpuState& g) {
    if (g.batch.cmds == 0) return;
    const size_t jsonSize = g.batch.js.size();
    const size_t textSize = jsonSize + 2;
    const uint32_t seq = ++g_batch_post_seq;
    const uint64_t bytes = textSize + g.batch.blob.size();
    g.prof_blob_bytes += static_cast<double>(bytes);
    ++g.prof_batches;
    for (int ci = 0; ci < 8; ++ci) { g.prof_cat[ci] += g.batch.cat[ci]; g.batch.cat[ci] = 0; }
    g.prof_cat[7] += textSize;
    const double flush_t0 = prof_ms();
    double wait_t0 = 0;
    auto drain_acks = [&]() -> uint32_t {
        uint32_t acked = __atomic_load_n(&g_batch_ack_word, __ATOMIC_ACQUIRE);
        if (acked > g_batch_post_seq) acked = g_batch_post_seq;
        while (g_batch_ack_seen < acked) {
            ++g_batch_ack_seen;
            const uint64_t done = g_batch_pending_bytes[g_batch_ack_seen & 255u];
            g_batch_out_bytes = g_batch_out_bytes > done ? g_batch_out_bytes - done : 0;
            g_batch_pending_bytes[g_batch_ack_seen & 255u] = 0;
        }
        return acked;
    };
    for (;;) {
        drain_acks();
        const uint32_t inflight = g_batch_post_seq - g_batch_ack_seen - 1;   // earlier batches still unacknowledged
        // A single oversized batch may always go out once the queue is empty; otherwise keep posting while both the
        // batch count and byte budget allow it (previously a batch that did not fit the remaining byte budget waited for
        // *all* earlier batches to be acknowledged, serialising CPU and GPU every frame).
        if (inflight == 0 || (inflight < kMaxInflightBatches && g_batch_out_bytes + bytes <= kMaxInflightBytes)) break;
        if (wait_t0 == 0) wait_t0 = prof_ms();
        wait_batch_ack_slice();
    }
    if (wait_t0 != 0) { const double w = prof_ms() - wait_t0; g.prof_flush_wait += w; g.prof_fw_inflight += w; }
    const double fl_ser0 = prof_ms();
    g_batch_pending_bytes[seq & 255u] = bytes;
    g_batch_out_bytes += bytes;
    const bool ringBlob = g_batch_ring_base != nullptr && !g.batch.blob.owns;
    // Stage the JSON text in this slot's text area so the JS boundary only passes offsets instead of cloning a ~MB string.
    // Write "[" + js + "]" straight into the ring slot: avoids allocating and copying a ~0.8 MB std::string every frame.
    const void* ringTextPtr = nullptr;
    std::string fallbackText;
    const char* textPtr = nullptr;
    if (g_batch_ring_base && textSize <= kBatchTextCap) {
        uint8_t* slotBase = g_batch_ring_base + (seq % kBatchRingSlots) * kBatchRingSlotStride;
        uint8_t* tp = slotBase + kBatchRingSlotCap;
        tp[0] = '[';
        if (jsonSize) std::memcpy(tp + 1, g.batch.js.data(), jsonSize);
        tp[jsonSize + 1] = ']';
        ringTextPtr = tp;
    } else {
        fallbackText.reserve(textSize);
        fallbackText.push_back('[');
        fallbackText += g.batch.js;
        fallbackText.push_back(']');
        textPtr = fallbackText.data();
    }
    const double fl_post0 = prof_ms();
    nx_wgpu_post_batch(ringTextPtr ? nullptr : textPtr, static_cast<int>(textSize), ringTextPtr,
                       g.batch.blob.empty() ? nullptr : g.batch.blob.data(),
                       static_cast<int>(g.batch.blob.size()), seq, &g_batch_ack_word, ringBlob ? 1 : 0);
    g.prof_flush_post += prof_ms() - fl_post0;
    g.prof_flush_serial += fl_ser0 - flush_t0;   // includes wait; subtract later via prof_flush_wait
    g.batch.js.clear();
    g.batch.blob.clear();
    if (g_batch_ring_base) {
        // The next batch writes into the ring slot of seq+1; wait until the batch that previously owned that slot has
        // been acknowledged (the page acks once it has decoded/copied the ring text and blob into its submission).
        const uint32_t nextSeq = g_batch_post_seq + 1;
        const uint32_t needAck = nextSeq > static_cast<uint32_t>(kBatchRingSlots) ? nextSeq - static_cast<uint32_t>(kBatchRingSlots) : 0;
        double w2t0 = 0;
        for (;;) {
            if (drain_acks() >= needAck) break;
            if (w2t0 == 0) w2t0 = prof_ms();
            wait_batch_ack_slice();
        }
        if (w2t0 != 0) { const double w = prof_ms() - w2t0; g.prof_flush_wait += w; g.prof_fw_ring += w; }
        g.batch.blob.use_external(g_batch_ring_base + (nextSeq % kBatchRingSlots) * kBatchRingSlotStride, kBatchRingSlotCap);
    } else {
        g.batch.blob.shrink(28ull << 20);
    }
    g.batch.cmds = 0;
    g.vb_dedupe.clear();
    g.ib_dedupe.clear();
    g.guest_dedupe.clear();
    g.host_dedupe.clear();
    g.buf_batch_used.clear();
    g.last_flush_ms = mono_ms();
    g.prof_flush += prof_ms() - flush_t0;
}

void dump_stats(GpuState& g, const char* why) {
    auto& s = g.st;
    const uint64_t now = mono_ms();
    if (!s.start_ms) s.start_ms = now;
    double sbrk_mb = 0.0;
#if defined(__EMSCRIPTEN__)
    if (uintptr_t* sp = emscripten_get_sbrk_ptr()) sbrk_mb = static_cast<double>(*sp) / 1048576.0;
#endif
    size_t specB = 0;
    for (const auto& kv : g.spec_cache) specB += kv.second.code.size() + kv.second.hash.size();
    {
        std::vector<std::pair<double, int>> top;
        double total = 0.0;
        for (int i = 0; i < static_cast<int>(Op::Count); ++i) {
            const double v = g.prof_op_ms[i];
            if (v <= 0.0) continue;
            total += v;
            top.push_back({v, i});
        }
        std::sort(top.begin(), top.end(), [](auto& a, auto& b) { return a.first > b.first; });
        std::string line;
        for (size_t i = 0; i < top.size() && i < 10; ++i) {
            char b[64];
            std::snprintf(b, sizeof b, "%s=%.0f(%llu)", op_name(static_cast<Op>(top[i].second)), top[i].first,
                          static_cast<unsigned long long>(s.op_counts[top[i].second]));
            if (i) line += ' ';
            line += b;
        }
        NXLOG_I(kTag, "STATS[%s] t=%.0fs sub=%llu pr=%llu draw=%llu up=%lluMB pipe=%llu | ms submit=%.0f walk=%.0f drain=%.0f dump=%.0f flush=%.0f fwait=%.0f fpost=%.0f present=%.0f pace=%.0f ppost=%.0f fwi=%.0f fwr=%.0f abi=%.0f abiN=%llu app=%.0f appN=%llu blob=%.0fMB | drawms n=%llu ib=%.0f vb=%.0f rt=%.0f bind=%.0f pipe=%.0f data=%.0f sync=%.0f json=%.0f | ops=%.0f %s",
                why, (now - s.start_ms) / 1000.0, static_cast<unsigned long long>(g.submits.load()),
                static_cast<unsigned long long>(g.presents.load()), static_cast<unsigned long long>(s.draws),
                static_cast<unsigned long long>(s.uploads), static_cast<unsigned long long>(s.pipelines),
                g.prof_submit, g.prof_walk, g.prof_drain, g.prof_dump, g.prof_flush, g.prof_flush_wait, g.prof_flush_post,
                g.prof_present, g.prof_pace, g.prof_ppost, g.prof_fw_inflight, g.prof_fw_ring,
                nxrt::nvn::abi::t_thunk_ms, nxrt::nvn::abi::t_thunk_calls, t_append_ms, t_append_calls, g.prof_blob_bytes / 1048576.0, static_cast<unsigned long long>(g.prof_d_n), g.prof_d_ib,
                g.prof_d_vb, g.prof_d_rt, g.prof_d_bind, g.prof_d_pipe, g.prof_d_emit, g.prof_d_sync, g.prof_d_json, total,
                line.c_str());
    }
    NXLOG_I(kTag, "STATS[%s] mem heap=%.0fMB sbrk=%.0fMB guest=%.0fMB blobCap=%.0fMB jsCap=%.0fMB scratch=%.1fMB tmp=%.1fMB spec=%.1fMB | vb want=%lluMB size=%lluMB copy=%llu hit=%llu base=%llu",
            why, emscripten_get_heap_size() / 1048576.0, sbrk_mb, nx_guest_chunk_bytes() / 1048576.0,
            g.batch.blob.capacity() / 1048576.0, g.batch.js.capacity() / 1048576.0, g.scratch_cap / 1048576.0,
            g.tmpcap / 1048576.0, specB / 1048576.0, static_cast<unsigned long long>(g.prof_vb_want >> 20),
            static_cast<unsigned long long>(g.prof_vb_size >> 20), static_cast<unsigned long long>(g.prof_vb_copy_n),
            static_cast<unsigned long long>(g.prof_vb_hit_n), static_cast<unsigned long long>(g.prof_vb_base));
    NXLOG_I(kTag, "STATS[%s] disp hit=%llu miss=%llu loop=%.0f slow=%.0f sync=%.0f | ttex=%llu tsmp=%llu | d: bind=%.0f pipe=%.0f json=%.0f | bytes up=%.0f ib=%.0f uni=%.0f stg=%.0f vb=%.0f cmp=%.0f wtex=%.0f json=%.0f | b2 pre=%.0f uni=%.0f stg=%.0f smp=%.0f stx=%.0f tex=%.0f | c2 uni=%.0f stg=%.0f smp=%.0f stx=%.0f tex=%.0f",
            why, static_cast<unsigned long long>(g.prof_c_hit), static_cast<unsigned long long>(g.prof_c_miss), g.prof_c_loop,
            g.prof_c_slow, g.prof_c_sync, static_cast<unsigned long long>(g.prof_table_tex), static_cast<unsigned long long>(g.prof_table_smp),
            g.prof_t_bind, g.prof_t_pipe, g.prof_t_json,
            g.prof_cat[0] / 1048576.0, g.prof_cat[1] / 1048576.0, g.prof_cat[2] / 1048576.0, g.prof_cat[3] / 1048576.0,
            g.prof_cat[4] / 1048576.0, g.prof_cat[5] / 1048576.0, g.prof_cat[6] / 1048576.0, g.prof_cat[7] / 1048576.0,
            g.prof_b_pre, g.prof_b_uni, g.prof_b_stg, g.prof_b_smp, g.prof_b_stx, g.prof_b_tex,
            g.prof_c_uni, g.prof_c_stg, g.prof_c_smp, g.prof_c_stx, g.prof_c_tex);
    NXLOG_I(kTag, "STATS[%s] vbpath plain=%llu hit=%llu conv=%llu/%lluMB merged=%llu/%lluMB",
            why, static_cast<unsigned long long>(g.dbg_vb_plain), static_cast<unsigned long long>(g.dbg_vb_hit),
            static_cast<unsigned long long>(g.dbg_vb_conv), static_cast<unsigned long long>(g.dbg_vb_conv_bytes >> 20),
            static_cast<unsigned long long>(g.dbg_vb_merged), static_cast<unsigned long long>(g.dbg_vb_merged_bytes >> 20));
    static const bool detail = nxrt::config_get_int("nvn", "stats_detail", 0) != 0;
    if (!detail) return;
    std::string ops;
    for (int i = 0; i < static_cast<int>(Op::Count); ++i) {
        if (!s.op_counts[i]) continue;
        char buf[64];
        std::snprintf(buf, sizeof buf, "%s %llu; ", op_name(static_cast<Op>(i)), static_cast<unsigned long long>(s.op_counts[i]));
        ops += buf;
    }
    NXLOG_I(kTag, "STATS[%s] ops: %s", why, ops.c_str());
    NXLOG_I(kTag, "STATS[%s] prof ms: submit=%.0f walk=%.0f drain=%.0f dump=%.0f flush=%.0f fwait=%.0f fpost=%.0f present=%.0f blob=%.0fMB vb=%.0fMB batches=%llu",
            why, g.prof_submit, g.prof_walk, g.prof_drain, g.prof_dump, g.prof_flush, g.prof_flush_wait, g.prof_flush_post, g.prof_present,
            g.prof_blob_bytes / 1048576.0, s.drawBytes / 1048576.0, static_cast<unsigned long long>(g.prof_batches));
    {
        std::string line;
        for (int i = 0; i < static_cast<int>(Op::Count); ++i) {
            if (!(g.prof_op_ms[i] > 0.0)) continue;
            char b[72];
            std::snprintf(b, sizeof b, "%s=%.0f(%llu)", op_name(static_cast<Op>(i)), g.prof_op_ms[i],
                          static_cast<unsigned long long>(s.op_counts[i]));
            if (!line.empty()) line += ' ';
            line += b;
        }
        NXLOG_I(kTag, "STATS[%s] prof op ms: %s", why, line.c_str());
    }
    NXLOG_I(kTag, "STATS[%s] prof vb: want=%lluMB size=%lluMB full=%lluMB copy=%llu hits=%llu base>0=%llu first>0=%llu",
            why, static_cast<unsigned long long>(g.prof_vb_want >> 20), static_cast<unsigned long long>(g.prof_vb_size >> 20),
            static_cast<unsigned long long>(g.prof_vb_full >> 20), static_cast<unsigned long long>(g.prof_vb_copy_n),
            static_cast<unsigned long long>(g.prof_vb_hit_n), static_cast<unsigned long long>(g.prof_vb_base),
            static_cast<unsigned long long>(g.prof_vb_first));
    size_t logB = 0;
    for (const auto& kv : g.logged_once) logB += kv.first.size();
    NXLOG_I(kTag, "STATS[%s] mem2 logged=%.1fMB(%zu) scratch=%.1fMB tmp=%.1fMB spec=%.1fMB(%zu) batchCap=%.1fMB blobCap=%.1fMB",
            why, logB / 1048576.0, g.logged_once.size(), g.scratch_cap / 1048576.0, g.tmpcap / 1048576.0, specB / 1048576.0,
            g.spec_cache.size(), g.batch.js.capacity() / 1048576.0, g.batch.blob.capacity() / 1048576.0);
    NXLOG_I(kTag, "STATS[%s] prof bytes MB: upload=%.0f ib=%.0f uni=%.0f stg=%.0f vb=%.0f cmp=%.0f wtex=%.0f json=%.0f", why,
            g.prof_cat[0] / 1048576.0, g.prof_cat[1] / 1048576.0, g.prof_cat[2] / 1048576.0, g.prof_cat[3] / 1048576.0,
            g.prof_cat[4] / 1048576.0, g.prof_cat[5] / 1048576.0, g.prof_cat[6] / 1048576.0, g.prof_cat[7] / 1048576.0);
    NXLOG_I(kTag, "STATS[%s] prof bind dedupe: total=%.0fMB saved=%.0fMB", why,
            g.dedupe_total / 1048576.0, g.dedupe_saved / 1048576.0);
    NXLOG_I(kTag, "STATS[%s] prof vb uniq: total=%.0fMB unique=%.0fMB frames=%llu", why,
            g.vb_total / 1048576.0, g.vb_unique / 1048576.0, static_cast<unsigned long long>(g.vb_frames));
    NXLOG_I(kTag, "STATS[%s] prof draw ms: n=%llu ib=%.0f vb=%.0f rt=%.0f bind=%.0f pipe=%.0f data=%.0f sync=%.0f json=%.0f", why,
            static_cast<unsigned long long>(g.prof_d_n), g.prof_d_ib, g.prof_d_vb, g.prof_d_rt, g.prof_d_bind, g.prof_d_pipe,
            g.prof_d_emit, g.prof_d_sync, g.prof_d_json);
    std::vector<std::pair<uint64_t, std::string>> top;
    for (auto& [k, n] : s.draws_by_shaders) top.push_back({n, k});
    std::sort(top.begin(), top.end(), [](auto& a, auto& b) { return a.first > b.first; });
    for (size_t i = 0; i < top.size() && i < 10; ++i)
        NXLOG_I(kTag, "STATS[%s]   draw %llu  %s (vs/fs)", why, static_cast<unsigned long long>(top[i].first), top[i].second.c_str());
    std::vector<std::pair<uint64_t, std::string>> ctop;
    for (auto& [k, n] : s.disp_by_pipe) ctop.push_back({n, k});
    std::sort(ctop.begin(), ctop.end(), [](auto& a, auto& b) { return a.first > b.first; });
    for (size_t i = 0; i < ctop.size(); ++i)
        NXLOG_I(kTag, "STATS[%s]   dispatch %llu  %s", why, static_cast<unsigned long long>(ctop[i].first), ctop[i].second.c_str());
    std::vector<std::pair<uint64_t, std::string>> skips;
    for (auto& [k, n] : s.skip_reasons) skips.push_back({n, k});
    std::sort(skips.begin(), skips.end(), [](auto& a, auto& b) { return a.first > b.first; });
    std::string skipLine;
    for (size_t i = 0; i < skips.size() && i < 12; ++i) {
        skipLine += skips[i].second + "=" + std::to_string(skips[i].first) + "; ";
    }
    NXLOG_I(kTag, "STATS[%s] skipped: %s", why, skipLine.c_str());
    {
        int shown = 0;
        for (auto& kv : g.small_dbg) {
            if (kv.second.first == 0) continue;
            if (shown++ >= 16) break;
            const GpuState::SmallDbg& d = kv.second;
            NXLOG_I(kTag, "STATS[%s] syncbuf %s first=%llu reuse=%llu midchg=%llu guestchg=%llu cur0=%u prev0=%u gsync(r=%llu,a=%llu,d=%llu)",
                    why, kv.first.c_str(), static_cast<unsigned long long>(d.first), static_cast<unsigned long long>(d.reuse),
                    static_cast<unsigned long long>(d.midchg), static_cast<unsigned long long>(d.guestchg), d.cur0, d.prev0,
                    static_cast<unsigned long long>(g.gsync_records), static_cast<unsigned long long>(g.gsync_applied),
                    static_cast<unsigned long long>(g.gsync_discarded));
        }
    }
}

}  // namespace

// Sticky idle eviction for sampled textures: free page-side GPU textures that have not been touched for a while.
// Texels stay in guest memory; when the game registers or binds the texture again, remote_texture_for_use re-emits
// tex + upload (cpu_dirty=true). Pool sync caches are left intact so a pool rescan does not immediately reload every
// evicted texture; only textures the game actively re-registers or binds come back.
// Page-side GPU texture reclamation.  A texture's rt.lastUse is refreshed whenever it is rendered/cleared/copied,
// directly bound (including cached bindings) or resolved as a sampled pool texture by a draw/dispatch, so textures that
// are no longer referenced by the game can be evicted safely: sampled textures idle for ~6 s are released (their guest
// texels are re-uploaded when they are registered or bound again) and full render targets/depth pools untouched for
// ~10 s are reclaimed.  Evicted ids are re-emitted (tex/upload/tableTex) on their next use; the texGen bump invalidates
// the cached texture bindings so that happens on the very next bind/render.
void maybe_evict_idle_textures(GpuState& g) {
    const uint64_t frame = g.presents.load(std::memory_order_relaxed);
    if (frame < 120 || frame < g.nextEvictFrame) return;
    g.nextEvictFrame = frame + 30;
    std::vector<uint32_t> evict;
    std::vector<Texture*> owners;
    std::vector<bool> wasTable;
    // Sampled textures (in the resource table or only directly bound): release once idle for ~6 s.  Their guest texels
    // are re-uploaded when the game binds/registers them again.
    for (auto& kv : g.rtex) {
        const uint32_t id = kv.first;
        const RTex& rt = kv.second;
        if (rt.full || !rt.created || rt.failed || !rt.uploadedOnce || !rt.owner) continue;
        if (rt.owner->destroyed.load(std::memory_order_relaxed)) continue;
        if (rt.lastUse + 180 > frame) continue;
        if (!rt.owner->mem || rt.owner->cpu_no_access) continue;
        evict.push_back(id);
        owners.push_back(rt.owner);
        wasTable.push_back(g.table_textures.find(id) != g.table_textures.end());
    }
    // Full render targets/depth pools: reclaim allocations that have not been referenced for ~10 s.
    for (auto& kv : g.rtex) {
        const uint32_t id = kv.first;
        const RTex& rt = kv.second;
        if (!rt.full || !rt.created || rt.failed || !rt.owner) continue;
        if (rt.owner->destroyed.load(std::memory_order_relaxed)) continue;
        if (rt.lastUse + 300 > frame) continue;
        if (std::find(evict.begin(), evict.end(), id) != evict.end()) continue;
        evict.push_back(id);
        owners.push_back(rt.owner);
        wasTable.push_back(g.table_textures.find(id) != g.table_textures.end());
    }
    if (evict.empty()) return;
    for (size_t i = 0; i < evict.size(); ++i) {
        const uint32_t id = evict[i];
        Texture* t = owners[i];
        if (!t) continue;
        // Mark the guest texels dirty so a later re-registration re-uploads them (CPU-visible textures only; render
        // targets are re-rendered by the game when used again).  Only textures that were registered in the page resource
        // table need their table entry re-emitted on the next use.
        t->cpu_dirty.store(true, std::memory_order_relaxed);
        if (wasTable[i]) g.pool_skipped.insert(id);
        g.table_textures.erase(id);
        g.table_rt_dirty.erase(id);
        g.rtex.erase(id);
        Batch& b = g.batch;
        b.open("deltex"); b.keyu("id", id); b.close();
    }
    g.texGen.fetch_add(1, std::memory_order_relaxed);
    NXLOG_I(kTag, "evicted %zu idle textures (frame %llu)", evict.size(), static_cast<unsigned long long>(frame));
}

// Idle persistent storage-buffer reclamation: the page keeps one GPU buffer per (guest address, byte size) range it
// has seen bound; over a long session the guest allocator hands out thousands of transient ranges, so buffers that
// have not been referenced for a while are released on the page and forgotten here.  The guest bytes stay authoritative
// for the next use: small coherent shadows are re-uploaded on first bind, large buffers are uploaded from guest memory
// unless they were GPU-dirty (a dirty buffer idle this long is stale).
void maybe_evict_idle_buffers(GpuState& g) {
    const uint64_t frame = g.presents.load(std::memory_order_relaxed);
    if (frame < 120 || frame < g.buf_evict_frame) return;
    g.buf_evict_frame = frame + 30;
    const uint64_t idleFrames = 600;   // ~20 s at 30 fps
    std::vector<BufKey> stale;
    for (const auto& kv : g.buf_last_use) {
        if (kv.second + idleFrames <= frame) stale.push_back(kv.first);
    }
    if (stale.empty()) return;
    Batch& b = g.batch;
    for (const BufKey& k : stale) {
        g.buf_last_use.erase(k);
        g.small_shadow.erase(k);
        g.gpu_buf_dirty.erase(k);
        g.buf_batch_used.erase(k);
        const std::string key = storage_buf_key(k.addr, k.n);
        b.open("delbuf");
        b.keys("key", key.c_str());
        b.close();
    }
    NXLOG_I(kTag, "released %zu idle storage buffers (frame %llu)", stale.size(), static_cast<unsigned long long>(frame));
}

// ---- boundary implementation -------------------------------------------------------------------------------------
extern std::mutex g_deltex_mu;
extern std::vector<uint32_t> g_deltex_ids;
bool active() { return true; }
bool debug_labels() { return false; }

uint64_t submit(const std::vector<Ref<CmdList>>& lists) {
    GpuState& g = S();
    std::lock_guard<std::mutex> lk(g.mu);
    poll_gpu_sync(g);
    const double t_sub0 = prof_ms();
    const uint64_t serial = g.serial.fetch_add(1) + 1;
    g.submits.fetch_add(1, std::memory_order_relaxed);
    const uint64_t now = mono_ms();
    if (!g.st.start_ms) { g.st.start_ms = now; g.st.next_dump_ms = now + 2500; }
    // Finalized textures: drop the C++ side table/metadata entries before the dirty queue runs (its raw pointers must not
    // resolve to a freed texture), and tell the page to free the GPU texture + resource-table mirror right away. Without
    // this, stale texture-pool entries keep the host Texture alive forever and the page never sees the texture die.
    {
        std::vector<uint32_t> del;
        { std::lock_guard<std::mutex> dl(g_deltex_mu); del.swap(g_deltex_ids); }
        for (uint32_t id : del) {
            g.table_textures.erase(id);
            g.pool_skipped.erase(id);
            g.table_rt_dirty.erase(id);
            g.rtex.erase(id);
            Batch& b = g.batch;
            b.open("deltex"); b.keyu("id", id); b.close();
        }
    }
    maybe_evict_idle_textures(g);
    maybe_evict_idle_buffers(g);
    { const double t_dr0 = prof_ms(); drain_dirty_queue(g); g.prof_drain += prof_ms() - t_dr0; }
    const double t_walk0 = prof_ms();
    for (const Ref<CmdList>& l : lists)
        if (l) walk_list(g, *l, 0);
    g.prof_walk += prof_ms() - t_walk0;
    // Batch once per presented frame (present() flushes); only force a flush during long no-present bursts when the
    // pending blob gets large, so intra-frame VB/index duplicates can be deduplicated within one batch.
    if (g.batch.blob.size() >= kBatchFlushBytes || g.batch.js.size() >= kBatchFlushJson) flush_batch(g);
    static const int statsMs = static_cast<int>(nxrt::config_get_int("nvn", "stats_ms", 3000));
    if (statsMs > 0 && now >= g.st.next_dump_ms) {
        const double t_dump0 = prof_ms();
        dump_stats(g, "timer");
        g.prof_dump += prof_ms() - t_dump0;
        g.st.next_dump_ms = mono_ms() + static_cast<uint64_t>(statsMs);
    }
    g.prof_submit += prof_ms() - t_sub0;
    return serial;
}

uint64_t flush() { return last_serial(); }
void finish() {}

#if !defined(NX_GUEST_PAGED)
uint64_t last_serial() { return S().serial.load(std::memory_order_acquire); }
bool serial_done(uint64_t serial) { return serial <= S().serial.load(std::memory_order_acquire); }
#endif

bool wait_serial(uint64_t serial, uint64_t) { return serial <= S().serial.load(std::memory_order_acquire); }

void present(Window* window, int index) {
    GpuState& g = S();
    const double prof_pres0 = prof_ms();
    const double pace0 = prof_ms();
    // Console-like vsync pacing: nvnWindowSetPresentInterval(n) shows each game frame for at least n refreshes of the 60 Hz
    // display (the PC host does this in nvn_present.cpp with the frame limiter; on web the game thread must be held here or
    // it spins at 100+ fps, starving the movie player's handler thread of its guest mutexes and of CPU).
    {
        int interval = 1;
        if (window) {
            std::lock_guard<std::mutex> lk(window->lock);
            interval = window->present_interval;
        }
        static const double hz = nxrt::config_get_double("nvn", "present_interval_hz", 60.0);
        {
            static int loggedIv = -999; static double loggedHz = -1.0;
            if (interval != loggedIv || hz != loggedHz) {
                loggedIv = interval; loggedHz = hz;
                NXLOG_I(kTag, "present pacing: interval=%d hz=%.2f period=%.2fms", interval, hz,
                        (interval > 0 && hz > 0.0) ? 1000.0 * static_cast<double>(interval) / hz : 0.0);
            }
        }
        if (interval > 0 && hz > 0.0) {
            static std::mutex pace_mu;
            static std::chrono::steady_clock::time_point next{};
            std::lock_guard<std::mutex> lk(pace_mu);
            const auto period = std::chrono::duration_cast<std::chrono::steady_clock::duration>(
                std::chrono::duration<double>(static_cast<double>(interval) / hz));
            auto now = std::chrono::steady_clock::now();
            if (next.time_since_epoch().count() == 0 || now - next > std::chrono::milliseconds(250)) next = now;
            if (next > now) std::this_thread::sleep_until(next);
            next += period;
            now = std::chrono::steady_clock::now();
            if (next < now) next = now;   // do not accumulate credit after a long hitch
        }
    }
    g.prof_pace += prof_ms() - pace0;
    Ref<Texture> tex;
    if (window) {
        std::lock_guard<std::mutex> lk(window->lock);
        if (index >= 0 && index < static_cast<int>(window->textures.size())) tex = window->textures[index];
    }
    const uint64_t pn = g.presents.fetch_add(1, std::memory_order_relaxed) + 1;
    {
        std::lock_guard<std::mutex> lk(g.mu);
        poll_gpu_sync(g);
        uint32_t id = 0, tw = 0, th = 0;
        int fmt = 0;
        if (tex) {
            tw = static_cast<uint32_t>(tex->b.width > 0 ? tex->b.width : 0);
            th = static_cast<uint32_t>(tex->b.height > 0 ? tex->b.height : 0);
            fmt = tex->b.format;
            RTex* rt = ensure_remote_texture(g, tex.get(), true);
            if (rt) {
                id = tex->id;
                if (!rt->touched) {
                    // never cleared or drawn: present the last clear colour (or black)
                    float rgba[4] = {0, 0, 0, 1};
                    auto it = g.clear_by_texture.find(tex.get());
                    if (it != g.clear_by_texture.end() && it->second.has) std::memcpy(rgba, it->second.color, sizeof rgba);
                    emit_color_clear(g, tex->id, 0, 0, 1, rgba);
                    rt->touched = true;
                }
            }
        }
        int cx = 0, cy = 0, cw = 0, ch = 0;
        if (window) {
            std::lock_guard<std::mutex> wl(window->lock);
            cx = window->crop[0]; cy = window->crop[1]; cw = window->crop[2]; ch = window->crop[3];
        }
        if (cw <= 0 || ch <= 0) { cx = 0; cy = 0; cw = static_cast<int>(tw); ch = static_cast<int>(th); }
        flush_batch(g);
        const double pp0 = prof_ms();
        nx_wgpu_post_present(static_cast<int>(id), static_cast<int>(tw ? tw : 1920), static_cast<int>(th ? th : 1080),
                             cx, cy, cw, ch,
#if defined(__EMSCRIPTEN__)
                             const_cast<uint32_t*>(&g_web_input_state[0]),
                             const_cast<uint32_t*>(&g_web_movie_ctrl[0]),
                             &g_web_movie_cfg[0],
                             &g_web_movie_pkt[0],
                             &g_web_movie_slots[0][0],
                             &g_gpu_sync
#else
                             nullptr, nullptr, nullptr, nullptr, nullptr, nullptr
#endif
        );
        g.prof_ppost += prof_ms() - pp0;
        if (pn <= 8 || pn % 120 == 0)
            NXLOG_I(kTag, "present #%llu window=%p index=%d tex=%p id=%u display=%d %ux%u fmt=%d remote=%u crop=%d,%d %dx%d", static_cast<unsigned long long>(pn),
                    static_cast<void*>(window), index, static_cast<void*>(tex.get()), tex ? tex->id : 0u,
                    tex && tex->is_display ? 1 : 0, tw, th, fmt, id, cx, cy, cw, ch);
    }
    g.prof_present += prof_ms() - prof_pres0;
    if (g.vb_frame_total) {
        g.vb_total += g.vb_frame_total; g.vb_unique += g.vb_frame_unique; ++g.vb_frames;
        g.vb_frame_total = g.vb_frame_unique = 0;
    }
}

std::mutex g_deltex_mu;
std::vector<uint32_t> g_deltex_ids;
void note_remote_texture_destroyed(uint32_t id) {
    std::lock_guard<std::mutex> lk(g_deltex_mu);
    if (g_deltex_ids.size() < 262144) g_deltex_ids.push_back(id);
}
void destroy_texture_gpu(TexGpu* t) {
    if (!t) return;
    delete t;
}
void destroy_pool_gpu(PoolGpu*) {}
void release_texture_gpu(Texture* t) {
    // NVN texture-pool entries are descriptors that do not own the texture; the host Texture can stay alive in a pool
    // entry after the game finalized it. Release the page-side allocation (and table mirror) at finalization rather than
    // waiting for the host object's destructor, which may never run while a stale pool entry points at it.
    if (t && t->id) note_remote_texture_destroyed(t->id);
}
void prefetch_pool(MemoryPool*) {}
void prewarm_program_shaders(const ShaderInfo* const*) {}
void program_bound(const ShaderInfo* const*) {}
void mark_texture_cpu_dirty(Texture* t) {
    if (!t) return;
    GpuState& g = S();
    g.texGen.fetch_add(1, std::memory_order_relaxed);
    std::lock_guard<std::mutex> lk(g.dirty_mu);
    if (g.dirty_queue.size() < 4096) g.dirty_queue.push_back(t);
}
void texture_bound(Texture*) {}
void texture_registered(Texture*) {}
bool download_texture(Texture*) { return false; }
void cpu_will_read(uint64_t, uint64_t) {}

void set_window_modes(int origin_mode, int depth_mode) {
    GpuState& g = S();
    g.window_origin = origin_mode;
    g.depth_mode = depth_mode;
}

uint64_t timestamp_ns() {
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::nanoseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}
double game_frame_gpu_ms() { return 0.0; }

}  // namespace nxrt::nvn::be::gpu

namespace nxrt::nvn {
double game_frame_gpu_ms() { return 0.0; }
}

namespace nxrt::nvn::be {
bool astc_bc1_active() { return false; }
}
