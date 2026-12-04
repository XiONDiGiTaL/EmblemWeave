// SPDX-License-Identifier: GPL-3.0-or-later
// nxp.input v1: exclusive, idempotent, recoverable ownership of player input.
// The ABI and host rules are in nxrt/mod_nxp.h and Trinity's docs/NXP.md.
#include "nxrt/mod_nxp.h"

#include <atomic>
#include <mutex>

#include "nxrt/log.h"

namespace nxrt::nxmod::nxp {
namespace {

constexpr const char* kTag = "nxmod";
constexpr std::size_t kMaxIdLength = 96;

std::mutex g_mu;
std::string g_owner;
// Mirrors g_owner for the input path: blocks_game() is read for every event, so
// the common case must not take the mutex.
std::atomic<bool> g_captured{false};

bool valid_id_locked_free(const char* plugin_id) {
    if (!plugin_id || !*plugin_id) return false;
    std::size_t length = 0;
    for (const unsigned char* p = reinterpret_cast<const unsigned char*>(plugin_id); *p; ++p) {
        if (++length > kMaxIdLength) return false;
        const bool ok = (*p >= 'a' && *p <= 'z') || (*p >= 'A' && *p <= 'Z') || (*p >= '0' && *p <= '9') ||
                        *p == '.' || *p == '_' || *p == '-';
        if (!ok) return false;
    }
    return true;
}

int table_hold(const char* plugin_id) { return input_hold(plugin_id) ? 1 : 0; }
void table_release(const char* plugin_id) { input_release(plugin_id); }

// The optional readers are not advertised: this runtime has no per-frame plugin
// input snapshot to serve, and returning zeros would look like "no input" rather
// than "unsupported".
InputTable g_table{};

}  // namespace

bool input_valid_id(const char* plugin_id) { return valid_id_locked_free(plugin_id); }

bool input_hold(const char* plugin_id) {
    if (!valid_id_locked_free(plugin_id)) {
        NXLOG_W(kTag, "nxp.input: hold refused, invalid plugin id");
        return false;
    }
    std::lock_guard<std::mutex> lk(g_mu);
    if (g_owner.empty()) {
        g_owner = plugin_id;
        g_captured.store(true, std::memory_order_release);
        NXLOG_I(kTag, "nxp.input: %s now owns player input; the game gets none until it releases", plugin_id);
        return true;
    }
    if (g_owner == plugin_id) return true;   // idempotent: one release still ends it
    NXLOG_W(kTag, "nxp.input: %s asked for input while %s holds it; refused", plugin_id, g_owner.c_str());
    return false;
}

void input_release(const char* plugin_id) {
    if (!valid_id_locked_free(plugin_id)) return;
    std::lock_guard<std::mutex> lk(g_mu);
    if (g_owner != plugin_id) return;        // never release another plugin's hold
    g_owner.clear();
    g_captured.store(false, std::memory_order_release);
    NXLOG_I(kTag, "nxp.input: %s released player input", plugin_id);
}

void input_release_all() {
    std::lock_guard<std::mutex> lk(g_mu);
    if (!g_owner.empty()) NXLOG_W(kTag, "nxp.input: releasing %s's hold at shutdown", g_owner.c_str());
    g_owner.clear();
    g_captured.store(false, std::memory_order_release);
}

bool input_captured() { return g_captured.load(std::memory_order_acquire); }

std::string input_owner() {
    std::lock_guard<std::mutex> lk(g_mu);
    return g_owner;
}

const InputTable* input_table() {
    static const bool ready = [] {
        g_table.size = kInputSize;
        g_table.version = kVersion;
        g_table.hold = &table_hold;
        g_table.release = &table_release;
        g_table.mouse_delta = nullptr;
        g_table.pad = nullptr;
        g_table.key_down = nullptr;
        return true;
    }();
    (void)ready;
    return &g_table;
}

}  // namespace nxrt::nxmod::nxp
