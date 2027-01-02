// SPDX-License-Identifier: GPL-3.0-or-later
#include "nxrt/hardening.h"

#include <algorithm>
#include <chrono>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <set>
#include <sstream>
#include <system_error>
#include <unordered_set>

namespace nxrt::hardening {
namespace {

std::string lower_ascii(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

bool is_hex_16(const std::string& s) {
    if (s.size() != 16) return false;
    for (unsigned char c : s)
        if (!std::isxdigit(c)) return false;
    return true;
}

std::string u8str(const std::filesystem::path& p) {
    const std::u8string u = p.u8string();
    return std::string(reinterpret_cast<const char*>(u.data()), u.size());
}

bool directory_empty(const std::filesystem::path& dir) {
    std::error_code ec;
    std::filesystem::directory_iterator it(dir, ec), end;
    return !ec && it == end;
}

std::string json_escape(const std::string& s) {
    std::string out;
    for (unsigned char c : s) {
        switch (c) {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (c < 0x20) {
                char esc[8];
                std::snprintf(esc, sizeof esc, "\\u%04x", static_cast<unsigned>(c));
                out += esc;
            } else {
                out += static_cast<char>(c);
            }
        }
    }
    return out;
}

std::mutex& submissions_mu() {
    static std::mutex* m = new std::mutex();
    return *m;
}
std::vector<SubmissionRecord>& submissions() {
    static std::vector<SubmissionRecord>* v = new std::vector<SubmissionRecord>();
    return *v;
}
std::string& scene_storage() {
    static std::string* s = new std::string();
    return *s;
}

std::mutex& breadcrumb_mu() {
    static std::mutex* m = new std::mutex();
    return *m;
}
struct BreadcrumbState {
    bool requested = false;
    bool available = false;
    std::string last_stage;
    uint64_t count = 0;
};
BreadcrumbState& breadcrumbs() {
    static BreadcrumbState* s = new BreadcrumbState();
    return *s;
}

constexpr size_t kMaxRecentSubmissions = 16;

}  // namespace

// ---- Priority 1 ------------------------------------------------------------------------------

void ResidencyTelemetry::reset() {
    above_since_ms = 0;
    last_demotions = 0;
    above = false;
    warned = false;
}

bool ResidencyTelemetry::update(uint64_t now_ms, int vram_percent, uint64_t total_demotions, std::string* warning) {
    if (vram_percent < threshold_percent) {
        above = false;
        warned = false;
        above_since_ms = 0;
        last_demotions = total_demotions;
        return false;
    }
    if (!above) {
        above = true;
        above_since_ms = now_ms;
        last_demotions = total_demotions;
        warned = false;
        return false;
    }
    if (total_demotions != last_demotions) {
        last_demotions = total_demotions;
        above_since_ms = now_ms;
        warned = false;
        return false;
    }
    if (warned || now_ms < above_since_ms || now_ms - above_since_ms < warn_after_ms) return false;
    warned = true;
    if (warning) {
        char buf[256];
        const double secs = static_cast<double>(now_ms - above_since_ms) / 1000.0;
        std::snprintf(buf, sizeof buf,
                      "residency telemetry: video memory stayed at %d%% (threshold %d%%) for %.1f s with no demotion"
                      " (total demotions %llu); check [gfx] residency and residency_percent",
                      vram_percent, threshold_percent, secs, static_cast<unsigned long long>(total_demotions));
        *warning = buf;
    }
    return true;
}

std::string soak_json_line(uint64_t t_ms, uint64_t rss_bytes, uint64_t vram_bytes, uint64_t vram_budget_bytes,
                           int vram_percent, uint64_t demotions, const char* scene, uint64_t audio_batches) {
    char buf[512];
    std::snprintf(buf, sizeof buf,
                  "{\"t_ms\":%llu,\"rss_bytes\":%llu,\"vram_bytes\":%llu,\"vram_budget_bytes\":%llu,"
                  "\"vram_percent\":%d,\"demotions\":%llu,\"scene\":\"%s\",\"audio_batches\":%llu}",
                  static_cast<unsigned long long>(t_ms), static_cast<unsigned long long>(rss_bytes),
                  static_cast<unsigned long long>(vram_bytes), static_cast<unsigned long long>(vram_budget_bytes),
                  vram_percent, static_cast<unsigned long long>(demotions), json_escape(scene ? scene : "").c_str(),
                  static_cast<unsigned long long>(audio_batches));
    return buf;
}

// ---- Priority 2 ------------------------------------------------------------------------------

int64_t save_header_timestamp(int64_t wall_unix_seconds, int64_t upptime_seconds) {
    (void)upptime_seconds;   // uptime must never enter a save header timestamp
    return wall_unix_seconds;
}

SaveTimestampAudit audit_save_timestamp(int64_t header_unix, int64_t wall_unix_seconds, int64_t uptime_seconds) {
    SaveTimestampAudit a;
    a.header_unix = header_unix;
    a.wall_unix = wall_unix_seconds;
    a.delta_seconds = header_unix - wall_unix_seconds;
    if (std::llabs(a.delta_seconds) <= 5) {
        a.wall_clock = true;
        a.reason = "save header matches wall-clock time";
    } else {
        a.wall_clock = false;
        char buf[256];
        std::snprintf(buf, sizeof buf,
                      "save header is %lld s from wall-clock time (uptime %lld s): a save header must use the wall clock,"
                      " not uptime or a steady clock",
                      static_cast<long long>(a.delta_seconds), static_cast<long long>(uptime_seconds));
        a.reason = buf;
    }
    return a;
}

// ---- Priority 3 ------------------------------------------------------------------------------

const char* dlc_status_name(DlcLayoutStatus status) {
    switch (status) {
    case DlcLayoutStatus::Ok: return "ok";
    case DlcLayoutStatus::MissingRomfs: return "missing_romfs";
    case DlcLayoutStatus::EmptyRomfs: return "empty_romfs";
    case DlcLayoutStatus::PartialRomfs: return "partial_romfs";
    case DlcLayoutStatus::UnsupportedNup: return "nup_embedded_dlc_unsupported";
    case DlcLayoutStatus::InvalidId: return "invalid_dlc_id";
    }
    return "unknown";
}

DlcScan scan_dlc_layout(const std::string& root, uint64_t base_app_id) {
    namespace fs = std::filesystem;
    DlcScan out;
    std::error_code ec;
    const fs::path base = fs::u8path(root);
    auto is_dir = [](const fs::path& p) {
        std::error_code e;
        return fs::is_directory(p, e);
    };
    auto is_file = [](const fs::path& p) {
        std::error_code e;
        return fs::is_regular_file(p, e);
    };
    if (root.empty() || !is_dir(base)) return out;

    // A .nup file is not a folder tree. NUP-embedded DLC is not extracted by WeaveCore; report
    // it loudly instead of skipping it and mounting nothing.
    std::error_code loop_ec;
    {
        std::error_code iter_ec;
        for (fs::directory_iterator it(base, iter_ec), end; !iter_ec && it != end; it.increment(iter_ec)) {
            const fs::directory_entry& e = *it;
            if (is_file(e.path()) && lower_ascii(u8str(e.path().extension())) == ".nup") {
                DlcDiagnostic d;
                d.path = u8str(e.path());
                d.status = DlcLayoutStatus::UnsupportedNup;
                d.reason = "NUP-embedded DLC is not supported; provide dlc/<16-hex add-on id>/romfs or"
                           " dlc/<16-hex add-on id>/<number>/romfs from your own dump";
                out.diagnostics.push_back(std::move(d));
            }
        }
        if (iter_ec) loop_ec = iter_ec;
    }

    const uint64_t aoc_base = base_app_id + 0x1000ull;
    {
        std::vector<fs::path> dirs;
        std::error_code iter_ec;
        for (fs::directory_iterator it(base, iter_ec), end; !iter_ec && it != end; it.increment(iter_ec)) {
            if (is_dir(it->path())) dirs.push_back(it->path());
        }
        if (iter_ec) loop_ec = iter_ec;
        std::sort(dirs.begin(), dirs.end());
        for (const fs::path& dir : dirs) {
            const std::string name = u8str(dir.filename());
            if (!is_hex_16(name)) {
                if (lower_ascii(dir.extension().string()) == ".nup") continue;
                DlcDiagnostic d;
                d.path = u8str(dir);
                d.status = DlcLayoutStatus::InvalidId;
                d.reason = "add-on content folder name must be a 16-digit hex add-on id; got '" + name + "'";
                out.diagnostics.push_back(std::move(d));
                continue;
            }
            const uint64_t id = std::strtoull(name.c_str(), nullptr, 16);
            if ((id & ~0xFFFull) != aoc_base || (id & 0xFFFull) == 0) {
                DlcDiagnostic d;
                d.path = u8str(dir);
                d.status = DlcLayoutStatus::InvalidId;
                char why[200];
                std::snprintf(why, sizeof why,
                              "folder %s is not an add-on content id for base %016llX (expected %016llX..%016llX)",
                              name.c_str(), static_cast<unsigned long long>(base_app_id),
                              static_cast<unsigned long long>(aoc_base + 1),
                              static_cast<unsigned long long>(aoc_base + 0xFFF));
                d.reason = why;
                out.diagnostics.push_back(std::move(d));
                continue;
            }

            fs::path rom = dir / "romfs";
            bool found = is_dir(rom);
            if (!found) {
                long best = -1;
                fs::path best_rom;
                bool saw_numeric_without_romfs = false;
                std::error_code iter_ec;
                for (fs::directory_iterator sit(dir, iter_ec), send; !iter_ec && sit != send; sit.increment(iter_ec)) {
                    if (!is_dir(sit->path())) continue;
                    const std::string sn = u8str(sit->path().filename());
                    if (sn.empty() || !std::all_of(sn.begin(), sn.end(), [](unsigned char c) { return std::isdigit(c) != 0; }))
                        continue;
                    const long n = std::strtol(sn.c_str(), nullptr, 10);
                    if (is_dir(sit->path() / "romfs")) {
                        if (n > best) {
                            best = n;
                            best_rom = sit->path() / "romfs";
                        }
                    } else {
                        saw_numeric_without_romfs = true;
                    }
                }
                if (iter_ec) loop_ec = iter_ec;
                if (best >= 0) {
                    rom = best_rom;
                    found = true;
                } else if (saw_numeric_without_romfs) {
                    DlcDiagnostic d;
                    d.path = u8str(dir);
                    d.status = DlcLayoutStatus::PartialRomfs;
                    d.reason = "add-on content has a numbered folder but no romfs subfolder; expected"
                               " dlc/<titleid>/0/romfs";
                    out.diagnostics.push_back(std::move(d));
                    continue;
                }
            }
            if (!found) {
                DlcDiagnostic d;
                d.path = u8str(dir);
                d.status = DlcLayoutStatus::MissingRomfs;
                d.reason = "add-on content folder has no romfs folder; expected dlc/<titleid>/romfs or"
                           " dlc/<titleid>/<number>/romfs";
                out.diagnostics.push_back(std::move(d));
                continue;
            }
            if (directory_empty(rom)) {
                DlcDiagnostic d;
                d.path = u8str(rom);
                d.status = DlcLayoutStatus::EmptyRomfs;
                d.reason = "romfs folder is empty (partial RomFS); refusing to mount it";
                out.diagnostics.push_back(std::move(d));
                continue;
            }
            out.entries.push_back({id, static_cast<uint32_t>(id & 0xFFFull), u8str(rom)});
        }
    }
    if (loop_ec) {
        DlcDiagnostic d;
        d.path = root;
        d.status = DlcLayoutStatus::MissingRomfs;
        d.reason = "cannot scan add-on content folder: " + loop_ec.message();
        out.diagnostics.push_back(std::move(d));
    }
    std::sort(out.entries.begin(), out.entries.end(), [](const DlcEntry& a, const DlcEntry& b) { return a.index < b.index; });
    return out;
}

// ---- Priority 4 ------------------------------------------------------------------------------

void note_submission(const char* where, uint64_t frame, const char* detail) {
    std::lock_guard<std::mutex> lk(submissions_mu());
    SubmissionRecord r;
    r.where = where ? where : "(unknown)";
    r.frame = frame;
    r.detail = detail ? detail : "";
    auto& v = submissions();
    v.push_back(std::move(r));
    if (v.size() > kMaxRecentSubmissions) v.erase(v.begin(), v.begin() + static_cast<long>(v.size() - kMaxRecentSubmissions));
}

std::vector<SubmissionRecord> recent_submissions() {
    std::lock_guard<std::mutex> lk(submissions_mu());
    return submissions();
}

void clear_submissions_for_tests() {
    std::lock_guard<std::mutex> lk(submissions_mu());
    submissions().clear();
}

void set_scene_label(const char* scene) {
    std::lock_guard<std::mutex> lk(submissions_mu());
    scene_storage() = scene ? scene : "";
}

std::string scene_label() {
    std::lock_guard<std::mutex> lk(submissions_mu());
    return scene_storage();
}

std::string format_device_lost_bundle(const DeviceLostBundle& bundle) {
    std::ostringstream o;
    o << "--- Device-lost bundle ---\n";
    o << "  where: " << (bundle.where.empty() ? "(unknown)" : bundle.where) << "\n";
    o << "  result: " << bundle.result << ", frames: " << bundle.frames << "\n";
    o << "  scene: " << (bundle.scene.empty() ? "(unknown)" : bundle.scene) << "\n";
    o << "  GPU: " << (bundle.gpu.empty() ? "(unknown)" : bundle.gpu) << "\n";
    o << "  driver: " << (bundle.driver.empty() ? "(unknown)" : bundle.driver) << "\n";
    o << "  breadcrumbs: " << (bundle.breadcrumbs.empty() ? "(none)" : bundle.breadcrumbs) << "\n";
    o << "  recent submissions (" << bundle.last_submissions.size() << "):\n";
    if (bundle.last_submissions.empty()) {
        o << "    (none)\n";
    } else {
        for (const auto& s : bundle.last_submissions) {
            o << "    frame " << s.frame << ": " << s.where;
            if (!s.detail.empty()) o << " [" << s.detail << "]";
            o << "\n";
        }
    }
    for (const auto& n : bundle.notes) o << "  note: " << n << "\n";
    return o.str();
}

void set_breadcrumb_backend(bool requested, bool available) {
    std::lock_guard<std::mutex> lk(breadcrumb_mu());
    BreadcrumbState& b = breadcrumbs();
    b.requested = requested;
    b.available = available && requested;
}

bool breadcrumb_requested() {
    std::lock_guard<std::mutex> lk(breadcrumb_mu());
    return breadcrumbs().requested;
}

bool breadcrumb_available() {
    std::lock_guard<std::mutex> lk(breadcrumb_mu());
    return breadcrumbs().available;
}

void breadcrumb_marker(const char* stage) {
    std::lock_guard<std::mutex> lk(breadcrumb_mu());
    BreadcrumbState& b = breadcrumbs();
    b.last_stage = stage ? stage : "";
    ++b.count;
}

std::string breadcrumb_text() {
    std::lock_guard<std::mutex> lk(breadcrumb_mu());
    const BreadcrumbState& b = breadcrumbs();
    std::ostringstream o;
    o << (b.requested ? "requested" : "off") << ", " << (b.available ? "VK_AMD_buffer_marker available" : "VK_AMD_buffer_marker unavailable");
    if (!b.last_stage.empty()) o << ", last stage: " << b.last_stage << " (markers " << b.count << ")";
    return o.str();
}

// ---- Priority 5 ------------------------------------------------------------------------------

ShaderCompleteness check_shader_completeness(const std::vector<std::string>& expected,
                                             const std::vector<std::string>& present) {
    ShaderCompleteness c;
    std::unordered_set<std::string> have;
    have.reserve(present.size());
    for (const auto& p : present) have.insert(p);
    std::unordered_set<std::string> seen;
    for (const auto& e : expected) {
        if (!seen.insert(e).second) continue;
        ++c.expected;
        if (have.count(e)) {
            ++c.present;
        } else {
            c.missing_hashes.push_back(e);
        }
    }
    c.missing = c.missing_hashes.size();
    std::sort(c.missing_hashes.begin(), c.missing_hashes.end());
    return c;
}

std::string shader_cache_rebuild_hint() {
    return "rebuild the shader cache with EmblemWeave's Rebuild or shader preparation action, or point [nvn] shader_cache at a complete cache";
}

std::string shader_completeness_log(const ShaderCompleteness& completeness, const std::string& cache_dir) {
    std::ostringstream o;
    if (completeness.missing == 0) {
        o << "shader cache self-check: complete (" << completeness.present << "/" << completeness.expected << " modules present)";
        if (!cache_dir.empty()) o << " in " << cache_dir;
        return o.str();
    }
    o << "shader cache self-check: INCOMPLETE: " << completeness.missing << " of " << completeness.expected
      << " modules missing";
    if (!cache_dir.empty()) o << " in " << cache_dir;
    o << " (";
    for (size_t i = 0; i < completeness.missing_hashes.size() && i < 4; ++i) {
        if (i) o << ", ";
        o << completeness.missing_hashes[i];
    }
    if (completeness.missing_hashes.size() > 4) o << ", ...";
    o << "); " << shader_cache_rebuild_hint();
    return o.str();
}

// ---- Later guards ----------------------------------------------------------------------------

void PrepCounter::reset() {
    calls = 0;
    unchanged_repeats = 0;
    bc5_fallbacks = 0;
    last_valid = false;
    last_hash.clear();
}

bool PrepCounter::record(const std::string& content_hash, bool bc5_fallback) {
    ++calls;
    if (bc5_fallback) ++bc5_fallbacks;
    const bool repeat = last_valid && !content_hash.empty() && content_hash == last_hash;
    if (repeat) ++unchanged_repeats;
    last_valid = !content_hash.empty();
    last_hash = content_hash;
    return repeat;
}

PresentTraceSummary summarize_present_trace(const std::vector<PresentSample>& samples, double cap_fps) {
    PresentTraceSummary out;
    if (samples.empty()) return out;
    out.samples = samples.size();
    const double cap_interval = cap_fps > 0 ? 1000.0 / cap_fps : 0.0;
    double sum = 0.0;
    std::vector<double> intervals;
    intervals.reserve(samples.size());
    for (const auto& s : samples) {
        intervals.push_back(s.interval_ms);
        sum += s.interval_ms;
        if (cap_interval > 0 && s.interval_ms > cap_interval * 1.20) ++out.dropped_above_cap;
    }
    out.mean_interval_ms = sum / static_cast<double>(samples.size());
    std::sort(intervals.begin(), intervals.end());
    const size_t p99 = intervals.size() > 1 ? (intervals.size() * 99 - 1) / 100 : 0;
    out.p99_interval_ms = intervals[std::min(p99, intervals.size() - 1)];
    out.implied_fps = out.mean_interval_ms > 0 ? 1000.0 / out.mean_interval_ms : 0.0;
    return out;
}

int present_cap_fps(bool loading_or_movie) { return loading_or_movie ? 30 : 0; }

std::string upscaler_fallback_log(const char* requested, const char* actual, const char* reason) {
    std::ostringstream o;
    o << "upscaler fallback: requested " << (requested && *requested ? requested : "off") << ", running "
      << (actual && *actual ? actual : "off");
    if (reason && *reason) o << " (" << reason << ")";
    return o.str();
}

LowVramPlan low_vram_plan(uint64_t usage_bytes, uint64_t budget_bytes, int threshold_percent) {
    LowVramPlan p;
    if (!budget_bytes || threshold_percent <= 0) return p;
    const uint64_t threshold = budget_bytes / 100ull * static_cast<uint64_t>(std::clamp(threshold_percent, 1, 100));
    if (usage_bytes < threshold) return p;
    p.demote = true;
    const uint64_t over = usage_bytes - threshold + budget_bytes / 100ull * 5ull;
    p.max_pass_bytes = 512ull << 20;
    p.target_bytes = std::min(over, p.max_pass_bytes);
    return p;
}

PatchPlacement validate_patch_placement(uint64_t offset, uint64_t size, const std::vector<BufferRange>& segments) {
    PatchPlacement p;
    if (size == 0) {
        p.ok = true;
        p.status = PatchPlacementStatus::Ok;
        p.reason = "empty patch";
        return p;
    }
    bool inside = false;
    bool executable = false;
    bool after_segment = false;
    bool before_segment = false;
    for (const auto& s : segments) {
        if (offset >= s.offset && offset + size <= s.offset + s.size) {
            inside = true;
            executable = s.executable;
            break;
        }
        // A patch that starts in the padding between two loadable segments lands in bytes the
        // loader does not map as code and crashes on save load.
        if (s.offset + s.size <= offset && offset < s.offset + s.size + 0x10000ull) after_segment = true;
        if (offset + size <= s.offset && s.offset < offset + size + 0x10000ull) before_segment = true;
    }
    if (inside) {
        p.ok = executable;
        p.status = executable ? PatchPlacementStatus::Ok : PatchPlacementStatus::NotExecutable;
        p.reason = executable ? "patch lies inside an executable segment" : "patch target segment is not executable";
        return p;
    }
    if (after_segment && before_segment) {
        p.status = PatchPlacementStatus::AlignmentGap;
        p.reason = "patch target lies in a segment alignment gap";
        return p;
    }
    p.status = PatchPlacementStatus::OutsideSegments;
    p.reason = "patch target lies outside every mapped segment";
    return p;
}

std::vector<std::string> menu_entry_collisions(const std::vector<MenuEntry>& entries) {
    std::vector<std::string> out;
    std::unordered_set<std::string> ids;
    for (const auto& e : entries) {
        if (e.id.empty()) {
            out.push_back("menu entry has an empty id (label '" + e.label + "')");
            continue;
        }
        if (!ids.insert(e.id).second) out.push_back("duplicate menu entry id '" + e.id + "'");
        if (e.label.find_first_not_of(" \t\r\n") == std::string::npos)
            out.push_back("menu entry '" + e.id + "' has a blank label");
    }
    return out;
}

UltrawideLayout ultrawide_layout(int window_w, int window_h) {
    UltrawideLayout l;
    if (window_w <= 0 || window_h <= 0) return l;
    const double w = window_w, h = window_h;
    const double aspect = w / h;
    l.picture = {0, 0, w, h};
    constexpr double kUi = 16.0 / 9.0;
    if (aspect > kUi) {
        const double ui_w = h * kUi;
        l.ui_16_9 = {(w - ui_w) * 0.5, 0, ui_w, h};
        l.hud_scale = 1.0;
    } else if (aspect < kUi) {
        const double ui_h = w / kUi;
        l.ui_16_9 = {0, (h - ui_h) * 0.5, w, ui_h};
        l.hud_scale = 1.0;
    } else {
        l.ui_16_9 = l.picture;
    }
    return l;
}

void FocusAfterLoad::on_focus(bool has_focus) {
    focused = has_focus;
    input_allowed = false;
}

void FocusAfterLoad::on_controller(bool connected) {
    controller_connected = connected;
    input_allowed = false;
}

void FocusAfterLoad::on_load_start() {
    loaded = false;
    input_allowed = false;
}

void FocusAfterLoad::on_load_end() {
    loaded = true;
    input_allowed = false;
}

bool FocusAfterLoad::update() {
    const bool allowed = loaded && focused && controller_connected;
    input_allowed = allowed;
    return allowed;
}

uint64_t AudioFocusClock::update(bool has_focus, uint64_t current_queue_ms, uint64_t base_target_ms, uint64_t channels) {
    if (channels == 0) return 0;   // no sink layout to feed (1/2/6 channels use the same rebase)
    if (!has_focus) {
        if (focused) ++underruns;   // focus left while audio was running: the sink drains
        focused = false;
        rebase_needed = true;
        queue_ms = 0;
        return 0;
    }
    if (!focused) {
        focused = true;
        rebase_needed = false;
        queue_ms = base_target_ms;   // returning from Alt-Tab: start at the target, not the stale queue
    } else {
        queue_ms = current_queue_ms;
    }
    if (rebase_needed) {
        queue_ms = base_target_ms;
        rebase_needed = false;
    } else if (queue_ms > base_target_ms * 2) {
        queue_ms = base_target_ms;   // overgrown queue is rebased; this is not a starvation underrun
    }
    return queue_ms;
}

HdrTargetPlan hdr_target_plan(const std::vector<bool>& monitor_hdr_capable, int preferred_index, bool game_hdr_on,
                              bool intel_mesa_gpu) {
    HdrTargetPlan p;
    p.multiple_monitors = monitor_hdr_capable.size() > 1;
    p.target_index = 0;
    if (!monitor_hdr_capable.empty()) {
        if (preferred_index >= 0 && preferred_index < static_cast<int>(monitor_hdr_capable.size()))
            p.target_index = preferred_index;
        p.enable_os_hdr = game_hdr_on && monitor_hdr_capable[static_cast<size_t>(p.target_index)];
    }
    // Intel/Mesa escape hatch: keep the float16 scene promotion off on those drivers.
    p.use_float16_scene = game_hdr_on && !intel_mesa_gpu;
    std::ostringstream o;
    o << "target monitor " << p.target_index << " of " << monitor_hdr_capable.size();
    if (p.multiple_monitors) o << " (multi-monitor selection checked per target device path)";
    if (intel_mesa_gpu) o << "; set [gfx] float16_scene = off on Intel/Mesa if HDR banding or a format error appears";
    p.note = o.str();
    return p;
}

std::string old_cpu_refusal(bool sse42, bool popcnt, bool cx16) {
    std::vector<std::string> missing;
    if (!sse42) missing.push_back("SSE4.2");
    if (!popcnt) missing.push_back("POPCNT");
    if (!cx16) missing.push_back("CMPXCHG16B");
    if (missing.empty()) return "";
    std::ostringstream o;
    o << "This CPU is not supported: missing ";
    for (size_t i = 0; i < missing.size(); ++i) {
        if (i) o << ", ";
        o << missing[i];
    }
    o << ". WeaveCore needs a 64-bit x86-64 CPU with SSE4.2, POPCNT and CMPXCHG16B (Intel Core i3/i5/i7 2008+ or AMD FX/Ryzen+).";
    return o.str();
}

}  // namespace nxrt::hardening
