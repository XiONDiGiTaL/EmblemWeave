// SPDX-License-Identifier: GPL-3.0-or-later
// In-process sampling profiler for Linux (the POSIX counterpart of sampler.cpp).
// `[prof] sample_hz` (env NXRT_PROF_SAMPLE_HZ, default 0 = off): every registered thread (or those named in `[prof]
// sample_threads`, comma-separated) is sampled with SIGPROF sent by tgkill. The signal handler captures the interrupted
// instruction pointer and calls glibc backtrace(), which unwinds across the signal frame; the resulting host stack is
// written as folded stacks, equal stacks added up, to `[prof] sample_out` (default "prof_samples.folded"):
//   <label>;<thread>;<outermost frame>;...;<leaf frame> <count>
// A thread whose instruction pointer sits right after a `syscall` instruction is blocked in the kernel and gets the leaf
// frame `[wait]`. Frames are symbolized from the ELF .symtab/.dynsym of the module that owns the address (demangled with
// __cxa_demangle), falling back to guest_function_of() for unmarked lifted game code and module!+0x<offset> otherwise.
// `[prof] sample_offsets`, `hitch_ms`, `sample_exact` and `prof_sampler_label()` behave as in the Windows sampler.
// Linux wall runs have no script scene labels, so `[prof] sample_wall_start` and `sample_wall_end` (seconds since the
// sampler starts) limit samples to a wall window; the samples in that window are flushed when it ends even if the game
// exits with _Exit() at a deadline. `[prof] sample_label` sets the initial label (NXRT_PROF_SAMPLE_LABEL).
#ifndef _WIN32

#if defined(__linux__) && !defined(__ANDROID__)

#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif

#include <dlfcn.h>
#include <elf.h>
#include <execinfo.h>
#include <fcntl.h>
#include <signal.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <ucontext.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <functional>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>

#if defined(__has_include)
#if __has_include(<cxxabi.h>)
#include <cxxabi.h>
#define NXRT_POSIX_HAVE_CXXABI 1
#endif
#endif

#include "nxrt/config.h"
#include "nxrt/diag.h"
#include "nxrt/dispatch.h"
#include "nxrt/gauge.h"
#include "nxrt/log.h"
#include "nxrt/platform.h"

namespace nxrt {
namespace {

constexpr size_t kDepth = 32;
constexpr size_t kMaxSlots = 512;
constexpr int kSigProf = SIGPROF;

struct Sample {
    uint32_t thread = 0;
    uint32_t label = 0;
    uint8_t waiting = 0;
    uint8_t n = 0;
    uint64_t frames[kDepth];
};

struct ElfSymbol {
    uint64_t addr;
    std::string name;
};

struct State {
    std::mutex ctl;
    std::thread th;
    std::atomic<bool> stop{false};
    std::mutex lm;
    std::vector<std::string> labels{std::string()};
    std::atomic<uint32_t> label{0};
    std::vector<std::string> names;
    std::unordered_map<std::string, uint32_t> agg;
    std::string out;
    std::vector<std::string> only;
    std::vector<std::string> offsets;
    double hz = 0;
    double hitch_ms = 0;
    bool exact = false;
    double wall_start = 0;
    double wall_end = 0;
    bool wall_enabled = false;
    bool window_flushed = false;
    std::chrono::steady_clock::time_point t0;
    uint64_t total = 0, waiting = 0;
    FILE* f = nullptr;
    std::unordered_map<uint64_t, std::string> cache;
    std::unordered_map<std::string, std::vector<ElfSymbol>> modules;
    std::string exe_path;
    std::string exe_name;
};

State& st() {
    static State* s = new State;
    return *s;
}

uint32_t linux_tid() {
    return static_cast<uint32_t>(::syscall(SYS_gettid));
}

// The SIGPROF handler runs on the sampled thread. 0 = idle, 1 = request written by the sampler thread, 3 = handler is
// capturing (1 -> 3 by CAS), 2 = captured stack ready for the sampler thread.
struct Slot {
    std::atomic<uint32_t> tid{0};
    std::atomic<uint32_t> state{0};
    uint64_t frames[kDepth] = {};
    uint32_t n = 0;
    uint8_t waiting = 0;
    uint8_t missing = 0;   // sampler thread only
};

Slot g_slots[kMaxSlots];
std::mutex g_handler_mu;

uint64_t interrupted_ip(const ucontext_t* uc) {
#if defined(__x86_64__)
    return static_cast<uint64_t>(uc->uc_mcontext.gregs[REG_RIP]);
#elif defined(__aarch64__)
    return static_cast<uint64_t>(uc->uc_mcontext.pc);
#else
    (void)uc;
    return 0;
#endif
}

// True when the two bytes before `ip` are a `syscall` instruction (0F 05): the thread is inside a system call.
bool after_syscall(uint64_t ip) {
#if defined(__x86_64__)
    if (ip < 2) return false;
    const uint8_t* p = reinterpret_cast<const uint8_t*>(ip - 2);
    return p[0] == 0x0F && p[1] == 0x05;
#else
    (void)ip;
    return false;
#endif
}

void on_sigprof(int, siginfo_t*, void* ucontext) {
    const uint32_t tid = linux_tid();
    for (Slot& slot : g_slots) {
        if (slot.tid.load(std::memory_order_acquire) != tid) continue;
        uint32_t expected = 1;
        if (!slot.state.compare_exchange_strong(expected, 3, std::memory_order_acq_rel, std::memory_order_relaxed)) return;
        const ucontext_t* uc = static_cast<const ucontext_t*>(ucontext);
        const uint64_t rip = uc != nullptr ? interrupted_ip(uc) : 0;
        void* bt[64];
        int nb = ::backtrace(bt, 64);
        int start = -1;
        for (int i = 0; i < nb; ++i) {
            if (static_cast<uint64_t>(reinterpret_cast<uintptr_t>(bt[i])) == rip) {
                start = i;
                break;
            }
        }
        uint32_t n = 0;
        if (start >= 0) {
            for (int i = start; i < nb && n < kDepth; ++i) {
                slot.frames[n++] = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(bt[i]));
            }
        } else if (rip != 0) {
            slot.frames[n++] = rip;
        }
        slot.n = n;
        slot.waiting = after_syscall(rip) ? 1 : 0;
        slot.state.store(2, std::memory_order_release);
        return;
    }
}

void install_handler() {
    std::lock_guard<std::mutex> lk(g_handler_mu);
    static bool installed = false;
    if (installed) return;
    struct sigaction sa {};
    sa.sa_sigaction = on_sigprof;
    sa.sa_flags = SA_SIGINFO | SA_RESTART;
    sigemptyset(&sa.sa_mask);
    ::sigaction(kSigProf, &sa, nullptr);
    installed = true;
}

Slot* claim_slot(uint32_t tid) {
    for (Slot& slot : g_slots) {
        if (slot.tid.load(std::memory_order_acquire) != tid) continue;
        if (slot.state.load(std::memory_order_acquire) == 2) slot.state.store(0, std::memory_order_release);
        slot.missing = 0;
        return &slot;
    }
    for (Slot& slot : g_slots) {
        if (slot.tid.load(std::memory_order_acquire) != 0) continue;
        slot.state.store(0, std::memory_order_release);
        slot.n = 0;
        slot.waiting = 0;
        slot.missing = 0;
        slot.tid.store(tid, std::memory_order_release);
        return &slot;
    }
    return nullptr;
}

uint32_t name_index(State& s, const std::string& n) {
    for (size_t i = 0; i < s.names.size(); ++i)
        if (s.names[i] == n) return static_cast<uint32_t>(i);
    s.names.push_back(n);
    return static_cast<uint32_t>(s.names.size() - 1);
}

// One entry matches a full demangled symbol name exactly, or a plain function name.
bool offset_matches(const std::string& symbol, const std::string& entry) {
    return symbol == entry || symbol.find("::" + entry + "(") != std::string::npos || symbol.find(" " + entry + "(") != std::string::npos;
}

std::vector<std::string> split_offsets(const std::string& text) {
    std::vector<std::string> out;
    std::string cur;
    for (size_t i = 0; i < text.size(); ++i) {
        const char c = text[i];
        if (c == '\\' && i + 1 < text.size() && (text[i + 1] == ',' || text[i + 1] == '\\')) cur += text[++i];
        else if (c == ',') {
            if (!cur.empty()) out.push_back(cur);
            cur.clear();
        } else cur += c;
    }
    if (!cur.empty()) out.push_back(cur);
    return out;
}

std::string module_name(const std::string& path) {
    const size_t slash = path.find_last_of('/');
    const std::string base = slash == std::string::npos ? path : path.substr(slash + 1);
    return base.empty() ? "?" : base;
}

std::string demangle(const std::string& raw) {
#ifdef NXRT_POSIX_HAVE_CXXABI
    if (raw.size() > 1 && raw[0] == '_' && raw[1] == 'Z') {
        int status = 0;
        char* d = abi::__cxa_demangle(raw.c_str(), nullptr, nullptr, &status);
        if (status == 0 && d != nullptr) {
            std::string out(d);
            std::free(d);
            return out;
        }
        std::free(d);
    }
#endif
    return raw;
}

std::vector<ElfSymbol> load_elf_symbols(const std::string& path, uint64_t base) {
    std::vector<ElfSymbol> out;
    std::ifstream in(path, std::ios::binary);
    if (!in) return out;
    Elf64_Ehdr eh{};
    in.read(reinterpret_cast<char*>(&eh), sizeof eh);
    if (!in || std::memcmp(eh.e_ident, ELFMAG, SELFMAG) != 0 || eh.e_ident[EI_CLASS] != ELFCLASS64) return out;
    uint64_t min_vaddr = UINT64_MAX;
    if (eh.e_phoff != 0 && eh.e_phnum != 0 && eh.e_phnum < 4096 && eh.e_phentsize >= sizeof(Elf64_Phdr)) {
        for (uint16_t i = 0; i < eh.e_phnum; ++i) {
            Elf64_Phdr ph{};
            in.seekg(static_cast<std::streamoff>(eh.e_phoff + static_cast<uint64_t>(i) * eh.e_phentsize));
            in.read(reinterpret_cast<char*>(&ph), sizeof ph);
            if (!in) break;
            if (ph.p_type == PT_LOAD && ph.p_vaddr < min_vaddr) min_vaddr = ph.p_vaddr;
        }
        in.clear();
    }
    if (min_vaddr == UINT64_MAX) min_vaddr = 0;
    if (eh.e_shoff == 0 || eh.e_shnum == 0 || static_cast<unsigned>(eh.e_shnum) > 60000u || eh.e_shentsize < sizeof(Elf64_Shdr)) return out;
    std::vector<Elf64_Shdr> shdrs(eh.e_shnum);
    for (uint16_t i = 0; i < eh.e_shnum; ++i) {
        in.seekg(static_cast<std::streamoff>(eh.e_shoff + static_cast<uint64_t>(i) * eh.e_shentsize));
        in.read(reinterpret_cast<char*>(&shdrs[i]), sizeof(Elf64_Shdr));
        if (!in) return out;
    }
    const Elf64_Shdr* chosen = nullptr;
    for (const Elf64_Shdr& sh : shdrs) {
        if (sh.sh_type == SHT_SYMTAB) {
            chosen = &sh;
            break;
        }
    }
    if (chosen == nullptr) {
        for (const Elf64_Shdr& sh : shdrs) {
            if (sh.sh_type == SHT_DYNSYM) {
                chosen = &sh;
                break;
            }
        }
    }
    if (chosen == nullptr || chosen->sh_link >= shdrs.size() || chosen->sh_entsize < sizeof(Elf64_Sym) || chosen->sh_size == 0) return out;
    const Elf64_Shdr& strsh = shdrs[chosen->sh_link];
    if (strsh.sh_size == 0 || strsh.sh_size > (512ull << 20) || chosen->sh_size > (512ull << 20)) return out;
    std::vector<char> strs(static_cast<size_t>(strsh.sh_size));
    in.seekg(static_cast<std::streamoff>(strsh.sh_offset));
    in.read(strs.data(), static_cast<std::streamsize>(strs.size()));
    if (!in) return out;
    const size_t count = static_cast<size_t>(chosen->sh_size / sizeof(Elf64_Sym));
    std::vector<Elf64_Sym> syms(count);
    in.seekg(static_cast<std::streamoff>(chosen->sh_offset));
    in.read(reinterpret_cast<char*>(syms.data()), static_cast<std::streamsize>(count * sizeof(Elf64_Sym)));
    if (!in) return out;
    out.reserve(count / 2);
    for (const Elf64_Sym& sym : syms) {
        if (sym.st_shndx == SHN_UNDEF || sym.st_shndx >= shdrs.size() || sym.st_value == 0 || sym.st_name >= strs.size()) continue;
        if ((shdrs[sym.st_shndx].sh_flags & SHF_EXECINSTR) == 0) continue;
        const unsigned type = ELF64_ST_TYPE(sym.st_info);
        if (type != STT_FUNC && type != STT_NOTYPE
#ifdef STT_GNU_IFUNC
            && type != STT_GNU_IFUNC
#endif
        )
            continue;
        const char* raw = strs.data() + sym.st_name;
        const size_t len = strnlen(raw, strs.size() - sym.st_name);
        if (len == 0 || sym.st_value < min_vaddr) continue;
        out.push_back({base + (sym.st_value - min_vaddr), std::string(raw, len)});
    }
    std::sort(out.begin(), out.end(), [](const ElfSymbol& a, const ElfSymbol& b) { return a.addr < b.addr; });
    return out;
}

const std::vector<ElfSymbol>& module_symbols(State& s, const std::string& path, uint64_t base) {
    char b[32];
    std::snprintf(b, sizeof b, "@%llx", static_cast<unsigned long long>(base));
    const std::string key = path + b;
    auto it = s.modules.find(key);
    if (it != s.modules.end()) return it->second;
    std::vector<ElfSymbol> loaded = load_elf_symbols(path, base);
    auto res = s.modules.emplace(key, std::move(loaded));
    return res.first->second;
}

bool lookup_elf_symbol(State& s, const Dl_info& info, uint64_t addr, std::string* name, uint64_t* sym_offset) {
    if (info.dli_fname == nullptr || *info.dli_fname == '\0') return false;
    const std::string fname(info.dli_fname);
    const std::string& path = (!s.exe_path.empty() && module_name(fname) == s.exe_name && fname[0] != '/') ? s.exe_path : fname;
    const std::vector<ElfSymbol>& syms = module_symbols(s, path, static_cast<uint64_t>(reinterpret_cast<uintptr_t>(info.dli_fbase)));
    if (syms.empty()) return false;
    auto it = std::upper_bound(syms.begin(), syms.end(), addr,
                               [](uint64_t a, const ElfSymbol& sym) { return a < sym.addr; });
    if (it == syms.begin()) return false;
    --it;
    if (addr < it->addr || addr - it->addr > (4ull << 20)) return false;
    *name = it->name;
    *sym_offset = addr - it->addr;
    return true;
}

std::string frame_name(State& s, uint64_t addr) {
    auto cached = s.cache.find(addr);
    if (cached != s.cache.end()) return cached->second;
    Dl_info info{};
    const bool has = ::dladdr(reinterpret_cast<void*>(static_cast<uintptr_t>(addr)), &info) != 0;
    const std::string module = has ? module_name(info.dli_fname != nullptr ? info.dli_fname : "") : "?";
    std::string n;
    std::string sym;
    uint64_t sym_off = 0;
    const bool from_elf = has && lookup_elf_symbol(s, info, addr, &sym, &sym_off);
    if (!from_elf && has && info.dli_sname != nullptr && *info.dli_sname != '\0') {
        sym = info.dli_sname;
        sym_off = addr - static_cast<uint64_t>(reinterpret_cast<uintptr_t>(info.dli_saddr));
    } else if (!from_elf) {
        sym.clear();
    }
    if (!sym.empty()) {
        n = demangle(sym);
        const bool want = std::any_of(s.offsets.begin(), s.offsets.end(), [&](const std::string& o) { return offset_matches(n, o); });
        if (want) {
            char b[24];
            std::snprintf(b, sizeof b, "+0x%llx", static_cast<unsigned long long>(sym_off));
            n += b;
        }
    } else if (module == s.exe_name || s.exe_name.empty()) {
        const uint64_t g = guest_function_of(addr);
        if (g != 0) {
            char b[32];
            std::snprintf(b, sizeof b, "f_%llx", static_cast<unsigned long long>(g));
            n = b;
        }
    }
    if (n.empty()) {
        if (has && module != "?" && !module.empty()) {
            const uint64_t base = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(info.dli_fbase));
            const uint64_t off = addr >= base ? addr - base : addr;
            char b[48];
            std::snprintf(b, sizeof b, "!+0x%llx", static_cast<unsigned long long>(s.exact ? off : off & ~0xfffull));
            n = module + b;
        } else {
            n = "unknown";
        }
    }
    for (char& c : n)
        if (c == ';' || c == ' ' || c == '\n') c = '_';
    s.cache.emplace(addr, n);
    return n;
}

void flush_samples(State& s) {
    if (s.agg.empty()) return;
    if (s.f == nullptr) {
        s.f = std::fopen(s.out.c_str(), "wb");
        if (s.f == nullptr) {
            NXLOG_W("prof", "cannot write %s", s.out.c_str());
            s.agg.clear();
            return;
        }
        std::fprintf(s.f, "# sampling profiler, %.0f Hz (Linux SIGPROF)\n", s.hz);
    }
    for (const auto& kv : s.agg) {
        Sample x{};
        std::memcpy(&x, kv.first.data(), kv.first.size());
        std::string line;
        {
            std::lock_guard<std::mutex> lk(s.lm);
            line = s.labels[x.label];
        }
        line += ';';
        line += s.names[x.thread];
        for (int i = static_cast<int>(x.n) - 1; i >= 0; --i) {
            line += ';';
            line += frame_name(s, x.frames[i]);
        }
        if (x.waiting) line += ";[wait]";
        std::fprintf(s.f, "%s %u\n", line.c_str(), kv.second);
    }
    s.agg.clear();
    std::fprintf(s.f, "# samples %llu, waiting %llu\n", static_cast<unsigned long long>(s.total), static_cast<unsigned long long>(s.waiting));
    std::fflush(s.f);
}

void loop(State& s) {
    const auto period = std::chrono::duration_cast<std::chrono::steady_clock::duration>(std::chrono::duration<double>(1.0 / s.hz));
    auto next = std::chrono::steady_clock::now() + period;
    auto last_flush = std::chrono::steady_clock::now();
    const uint32_t self = linux_tid();
    struct Target {
        Slot* slot;
        size_t rec;
    };
    while (!s.stop.load()) {
        std::this_thread::sleep_until(next);
        next += period;
        if (next < std::chrono::steady_clock::now()) next = std::chrono::steady_clock::now() + period;
        const double elapsed = std::chrono::duration<double>(std::chrono::steady_clock::now() - s.t0).count();
        if (s.wall_enabled) {
            if (elapsed < s.wall_start) continue;
            if (elapsed >= s.wall_end) {
                if (!s.window_flushed) {
                    flush_samples(s);
                    last_flush = std::chrono::steady_clock::now();
                    s.window_flushed = true;
                    NXLOG_I("prof", "sampling profiler: wall window ended (%.1f s), samples flushed to %s", s.wall_end, s.out.c_str());
                }
                continue;
            }
        }
        uint32_t label = s.label.load(std::memory_order_relaxed);
        if (s.hitch_ms > 0) {
            uint64_t frames = 0;
            double age = 0;
            if (!hitch_frame_age(&frames, &age) || age < s.hitch_ms) {
                if (!s.agg.empty() && std::chrono::steady_clock::now() - last_flush > std::chrono::seconds(1)) {
                    flush_samples(s);
                    last_flush = std::chrono::steady_clock::now();
                }
                continue;
            }
            char nm[32];
            std::snprintf(nm, sizeof nm, "f%llu", static_cast<unsigned long long>(frames + 1));
            std::lock_guard<std::mutex> lk(s.lm);
            if (s.labels.back() != nm) s.labels.push_back(nm);
            label = static_cast<uint32_t>(s.labels.size() - 1);
        }
        const std::vector<ThreadRecord> recs = diag_threads();
        std::vector<Target> targets;
        std::vector<uint32_t> live;
        for (size_t i = 0; i < recs.size(); ++i) {
            const uint32_t tid = static_cast<uint32_t>(recs[i].host_tid);
            if (tid == 0 || tid == self) continue;
            live.push_back(tid);
            if (!s.only.empty() && std::find(s.only.begin(), s.only.end(), recs[i].name) == s.only.end()) continue;
            Slot* slot = claim_slot(tid);
            if (slot == nullptr) continue;
            if (slot->state.load(std::memory_order_acquire) != 0) continue;
            slot->n = 0;
            slot->waiting = 0;
            slot->state.store(1, std::memory_order_release);
            if (::syscall(SYS_tgkill, ::getpid(), tid, kSigProf) == 0) {
                targets.push_back({slot, i});
            } else {
                slot->state.store(0, std::memory_order_release);
            }
        }
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(5);
        for (;;) {
            bool pending = false;
            for (const Target& t : targets) {
                const uint32_t state = t.slot->state.load(std::memory_order_acquire);
                if (state == 1 || state == 3) pending = true;
            }
            if (!pending || std::chrono::steady_clock::now() >= deadline) break;
            std::this_thread::sleep_for(std::chrono::microseconds(50));
        }
        for (const Target& t : targets) {
            Slot* slot = t.slot;
            if (slot->state.load(std::memory_order_acquire) != 2) continue;
            Sample x{};
            x.thread = name_index(s, recs[t.rec].name);
            x.label = label;
            x.waiting = slot->waiting;
            x.n = static_cast<uint8_t>(std::min<uint32_t>(slot->n, kDepth));
            for (uint32_t i = 0; i < x.n; ++i) x.frames[i] = slot->frames[i];
            slot->state.store(0, std::memory_order_release);
            if (x.n == 0) continue;
            const std::string key(reinterpret_cast<const char*>(&x), offsetof(Sample, frames) + x.n * sizeof(uint64_t));
            s.agg[key]++;
            s.total++;
            s.waiting += x.waiting;
        }
        // Remove slots for threads that left the registry. A request the thread never handled is kept for a few ticks.
        for (Slot& slot : g_slots) {
            const uint32_t tid = slot.tid.load(std::memory_order_acquire);
            if (tid == 0) continue;
            if (std::find(live.begin(), live.end(), tid) != live.end()) continue;
            const uint32_t state = slot.state.load(std::memory_order_acquire);
            if (state == 2 || ++slot.missing >= 20) {
                slot.state.store(0, std::memory_order_release);
                slot.tid.store(0, std::memory_order_release);
                slot.missing = 0;
            }
        }
        if (std::chrono::steady_clock::now() - last_flush > std::chrono::seconds(3)) {
            flush_samples(s);
            last_flush = std::chrono::steady_clock::now();
        }
    }
}

void set_label(State& s, const char* label) {
    std::lock_guard<std::mutex> lk(s.lm);
    uint32_t idx = 0;
    if (label != nullptr && *label != '\0') {
        for (size_t i = 0; i < s.labels.size(); ++i)
            if (s.labels[i] == label) idx = static_cast<uint32_t>(i);
        if (idx == 0) {
            s.labels.push_back(label);
            idx = static_cast<uint32_t>(s.labels.size() - 1);
        }
    }
    s.label.store(idx);
}

}  // namespace

void prof_sampler_label(const char* label) {
    State& s = st();
    set_label(s, label);
}

void prof_sampler_start() {
    const double hitch_ms = config_get_double("prof", "hitch_ms", 0.0);
    const double hz = config_get_double("prof", "sample_hz", hitch_ms > 0 ? 500.0 : 0.0);
    if (hz <= 0) return;
    State& s = st();
    std::lock_guard<std::mutex> g(s.ctl);
    if (s.th.joinable()) return;
    s.hz = std::min(hz, 2000.0);
    s.hitch_ms = std::max(0.0, hitch_ms);
    s.out = config_get_str("prof", "sample_out", "prof_samples.folded");
    s.only.clear();
    s.offsets.clear();
    s.offsets = split_offsets(config_get_str("prof", "sample_offsets", ""));
    const std::string only = config_get_str("prof", "sample_threads", "");
    for (size_t a = 0; a < only.size();) {
        size_t b = only.find(',', a);
        if (b == std::string::npos) b = only.size();
        if (b > a) s.only.push_back(only.substr(a, b - a));
        a = b + 1;
    }
    s.exact = config_get_bool("prof", "sample_exact", s.hitch_ms > 0);
    s.wall_start = config_get_double("prof", "sample_wall_start", -1.0);
    s.wall_end = config_get_double("prof", "sample_wall_end", -1.0);
    s.wall_enabled = s.wall_start >= 0.0 && s.wall_end > s.wall_start;
    s.window_flushed = false;
    const std::string auto_label = config_get_str("prof", "sample_label", "");
    if (!auto_label.empty()) set_label(s, auto_label.c_str());
    s.exe_path = platform::module_path();
    s.exe_name = module_name(s.exe_path);
    s.t0 = std::chrono::steady_clock::now();
    install_handler();
    {   // warm up the unwinder before it is called from a signal handler
        void* warm[2];
        (void)::backtrace(warm, 2);
    }
    s.stop = false;
    s.th = std::thread(loop, std::ref(s));
    if (s.wall_enabled)
        NXLOG_I("prof", "sampling profiler: %.0f Hz, window %.1f-%.1f s, output %s", s.hz, s.wall_start, s.wall_end, s.out.c_str());
    else if (s.hitch_ms > 0)
        NXLOG_I("prof", "sampling profiler: %.0f Hz while a frame is over %.0f ms old (slow frames only, labelled f<frame>), output %s", s.hz, s.hitch_ms, s.out.c_str());
    else
        NXLOG_I("prof", "sampling profiler: %.0f Hz, output %s", s.hz, s.out.c_str());
}

void prof_sampler_stop() {
    State& s = st();
    std::lock_guard<std::mutex> g(s.ctl);
    if (!s.th.joinable()) return;
    s.stop = true;
    s.th.join();
    flush_samples(s);
    if (s.f != nullptr) {
        std::fclose(s.f);
        s.f = nullptr;
    }
    for (Slot& slot : g_slots) {
        slot.state.store(0, std::memory_order_release);
        slot.tid.store(0, std::memory_order_release);
        slot.missing = 0;
    }
    NXLOG_I("prof", "sampling profiler: samples written to %s", s.out.c_str());
}

bool prof_sampler_running() {
    State& s = st();
    std::lock_guard<std::mutex> g(s.ctl);
    return s.th.joinable();
}

}  // namespace nxrt

#else   // not Linux

namespace nxrt {
void prof_sampler_label(const char*) {}
void prof_sampler_start() {}
void prof_sampler_stop() {}
bool prof_sampler_running() { return false; }
}  // namespace nxrt

#endif

#endif  // _WIN32
