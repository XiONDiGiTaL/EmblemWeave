// SPDX-License-Identifier: GPL-3.0-or-later
// Local performance-session history (see include/nxrt/perf_history.h).
#include "nxrt/perf_history.h"

#include <algorithm>
#include <cerrno>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <limits>
#include <string_view>
#include <type_traits>

#include "nxrt/platform.h"

namespace nxrt::perf::history {
namespace {

constexpr const char* kHeaderPrefix = "weavecore-perf-history=";
constexpr const char* kChecksumPrefix = "checksum=";
constexpr std::size_t kChecksumChars = 16;
constexpr std::size_t kMaxFileBytes = 2 * 1024 * 1024;
constexpr std::size_t kMaxConfigBytes = 1024 * 1024;
constexpr std::size_t kMaxSessionsAtLoad = 256;   // bound parser work before pruning to kMaxSessions

std::filesystem::path path_from_utf8(const std::string& text) {
    return std::filesystem::path(std::u8string(reinterpret_cast<const char8_t*>(text.data()), text.size()));
}

bool parse_i64(const std::string_view text, std::int64_t& out) {
    if (text.empty()) return false;
    std::string s(text);
    char* end = nullptr;
    errno = 0;
    const long long v = std::strtoll(s.c_str(), &end, 10);
    if (errno || end != s.c_str() + s.size()) return false;
    out = static_cast<std::int64_t>(v);
    return true;
}

bool parse_u64(const std::string_view text, std::uint64_t& out) {
    if (text.empty() || text[0] == '-' || text[0] == '+') return false;
    std::string s(text);
    char* end = nullptr;
    errno = 0;
    const unsigned long long v = std::strtoull(s.c_str(), &end, 10);
    if (errno || end != s.c_str() + s.size()) return false;
    out = static_cast<std::uint64_t>(v);
    return true;
}

bool parse_int(const std::string_view text, int& out) {
    std::int64_t v = 0;
    if (!parse_i64(text, v) || v < std::numeric_limits<int>::min() || v > std::numeric_limits<int>::max()) return false;
    out = static_cast<int>(v);
    return true;
}

bool parse_bool(const std::string_view text, bool& out) {
    if (text == "0") { out = false; return true; }
    if (text == "1") { out = true; return true; }
    return false;
}

bool parse_double(const std::string_view text, double& out) {
    if (text.empty()) return false;
    std::string s(text);
    char* end = nullptr;
    errno = 0;
    const double v = std::strtod(s.c_str(), &end);
    if (errno || end != s.c_str() + s.size() || !std::isfinite(v)) return false;
    out = v;
    return true;
}

bool text_ok(const std::string& value, std::size_t max_len = 256) {
    if (value.size() > max_len) return false;
    for (const unsigned char c : value) {
        if (c < 0x20 || c == 0x7f) return false;
    }
    return true;
}

std::string safe_text(const std::string& value) {
    std::string out;
    out.reserve(std::min<std::size_t>(value.size(), 256));
    for (const unsigned char c : value) {
        if (out.size() >= 256) break;
        out.push_back(c < 0x20 || c == 0x7f ? ' ' : static_cast<char>(c));
    }
    return out;
}

bool finite_nonneg(double v) { return std::isfinite(v) && v >= 0.0; }
bool finite_any(double v) { return std::isfinite(v); }

int hex_digit(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

std::uint64_t parse_hex16(std::string_view text) {
    if (text.size() != kChecksumChars) return 0;
    std::uint64_t v = 0;
    for (const char c : text) {
        const int d = hex_digit(c);
        if (d < 0) return 0;
        v = (v << 4) | static_cast<std::uint64_t>(d);
    }
    return v;
}

double median_of(std::vector<double>& values) {
    std::sort(values.begin(), values.end());
    const std::size_t n = values.size();
    if (!n) return 0.0;
    return n % 2 ? values[n / 2] : (values[n / 2 - 1] + values[n / 2]) * 0.5;
}

void append_field(std::string& out, const char* key, const std::string& value) {
    out += key;
    out += '=';
    out += safe_text(value);
    out += '\n';
}

template <class T>
void append_number(std::string& out, const char* key, T value) {
    char buf[64];
    if constexpr (std::is_same_v<T, double>) {
        std::snprintf(buf, sizeof buf, "%.6f", value);
    } else if constexpr (std::is_same_v<T, bool>) {
        std::snprintf(buf, sizeof buf, "%d", value ? 1 : 0);
    } else if constexpr (std::is_signed_v<T>) {
        std::snprintf(buf, sizeof buf, "%lld", static_cast<long long>(value));
    } else {
        std::snprintf(buf, sizeof buf, "%llu", static_cast<unsigned long long>(value));
    }
    out += key;
    out += '=';
    out += buf;
    out += '\n';
}

void serialize_record(std::string& out, const Record& r) {
    out += "[session]\n";
    append_number(out, "completed", r.completed);
    append_field(out, "session_id", r.session_id);
    append_number(out, "started_unix", r.started_unix);
    append_number(out, "updated_unix", r.updated_unix);
    append_field(out, "engine_build", r.engine_build);
    append_field(out, "config_hash", r.config_hash);
    append_field(out, "gpu_name", r.gpu_name);
    append_number(out, "gpu_vendor_id", r.gpu_vendor_id);
    append_number(out, "gpu_device_id", r.gpu_device_id);
    append_number(out, "gpu_driver_version", r.gpu_driver_version);
    append_field(out, "gpu_driver", r.gpu_driver);
    append_field(out, "mode", r.mode);
    append_number(out, "target_fps", r.target_fps);
    append_field(out, "upscaler_configured", r.upscaler_configured);
    append_field(out, "upscaler", r.upscaler);
    append_number(out, "upscaler_fallback", r.upscaler_fallback);
    append_field(out, "framegen", r.framegen);
    append_number(out, "render_width", r.render_w);
    append_number(out, "render_height", r.render_h);
    append_number(out, "output_width", r.output_w);
    append_number(out, "output_height", r.output_h);
    append_number(out, "screen_width", r.screen_w);
    append_number(out, "screen_height", r.screen_h);
    append_number(out, "upscale_percent", r.upscale_percent);
    append_number(out, "frames", r.frames);
    append_number(out, "duration_ms", r.duration_ms);
    append_number(out, "spikes", r.spikes);
    append_number(out, "adjustments", r.adjustments);
    append_number(out, "avg_fps", r.avg_fps);
    append_number(out, "low1_fps", r.low1_fps);
    append_number(out, "low01_fps", r.low01_fps);
    append_number(out, "p50_ms", r.p50_ms);
    append_number(out, "p95_ms", r.p95_ms);
    append_number(out, "p99_ms", r.p99_ms);
    append_number(out, "worst_ms", r.worst_ms);
    append_number(out, "cpu_ms", r.cpu_ms);
    append_number(out, "gpu_ms", r.gpu_ms);
    append_number(out, "pacing_wait_ms", r.pacing_wait_ms);
    append_number(out, "vram_percent_peak", r.vram_percent_peak);
    append_number(out, "shader_backlog_peak", r.shader_backlog_peak);
    append_field(out, "comparison", r.comparison);
    append_number(out, "baseline_count", r.baseline_count);
    append_number(out, "baseline_avg_fps", r.baseline_avg_fps);
    append_number(out, "baseline_low1_fps", r.baseline_low1_fps);
    append_number(out, "baseline_p99_ms", r.baseline_p99_ms);
    append_number(out, "avg_fps_change_pct", r.avg_fps_change_pct);
    append_number(out, "low1_fps_change_pct", r.low1_fps_change_pct);
    append_number(out, "p99_change_pct", r.p99_change_pct);
}

bool set_field(Record& r, const std::string_view key, const std::string_view value) {
    auto number = [&](auto& target) {
        using T = std::remove_reference_t<decltype(target)>;
        if constexpr (std::is_same_v<T, bool>) return parse_bool(value, target);
        else if constexpr (std::is_same_v<T, std::string>) return false;
        else if constexpr (std::is_same_v<T, double>) return parse_double(value, target);
        else if constexpr (std::is_same_v<T, int>) return parse_int(value, target);
        else if constexpr (std::is_same_v<T, std::int64_t>) return parse_i64(value, target);
        else return parse_u64(value, target);
    };
    if (key == "completed") return number(r.completed);
    if (key == "session_id") { r.session_id = std::string(value); return true; }
    if (key == "started_unix") return number(r.started_unix);
    if (key == "updated_unix") return number(r.updated_unix);
    if (key == "engine_build") { r.engine_build = std::string(value); return true; }
    if (key == "config_hash") { r.config_hash = std::string(value); return true; }
    auto u32 = [&](std::uint32_t& target) {
        std::uint64_t v = 0;
        if (!parse_u64(value, v) || v > 0xffffffffull) return false;
        target = static_cast<std::uint32_t>(v);
        return true;
    };
    if (key == "gpu_name") { r.gpu_name = std::string(value); return true; }
    if (key == "gpu_vendor_id") return u32(r.gpu_vendor_id);
    if (key == "gpu_device_id") return u32(r.gpu_device_id);
    if (key == "gpu_driver_version") return u32(r.gpu_driver_version);
    if (key == "gpu_driver") { r.gpu_driver = std::string(value); return true; }
    if (key == "mode") { r.mode = std::string(value); return true; }
    if (key == "target_fps") return number(r.target_fps);
    if (key == "upscaler_configured") { r.upscaler_configured = std::string(value); return true; }
    if (key == "upscaler") { r.upscaler = std::string(value); return true; }
    if (key == "upscaler_fallback") return number(r.upscaler_fallback);
    if (key == "framegen") { r.framegen = std::string(value); return true; }
    if (key == "render_width") return number(r.render_w);
    if (key == "render_height") return number(r.render_h);
    if (key == "output_width") return number(r.output_w);
    if (key == "output_height") return number(r.output_h);
    if (key == "screen_width") return number(r.screen_w);
    if (key == "screen_height") return number(r.screen_h);
    if (key == "upscale_percent") return number(r.upscale_percent);
    if (key == "frames") return number(r.frames);
    if (key == "duration_ms") return number(r.duration_ms);
    if (key == "spikes") return number(r.spikes);
    if (key == "adjustments") return number(r.adjustments);
    if (key == "avg_fps") return number(r.avg_fps);
    if (key == "low1_fps") return number(r.low1_fps);
    if (key == "low01_fps") return number(r.low01_fps);
    if (key == "p50_ms") return number(r.p50_ms);
    if (key == "p95_ms") return number(r.p95_ms);
    if (key == "p99_ms") return number(r.p99_ms);
    if (key == "worst_ms") return number(r.worst_ms);
    if (key == "cpu_ms") return number(r.cpu_ms);
    if (key == "gpu_ms") return number(r.gpu_ms);
    if (key == "pacing_wait_ms") return number(r.pacing_wait_ms);
    if (key == "vram_percent_peak") return number(r.vram_percent_peak);
    if (key == "shader_backlog_peak") return number(r.shader_backlog_peak);
    if (key == "comparison") { r.comparison = std::string(value); return true; }
    if (key == "baseline_count") return number(r.baseline_count);
    if (key == "baseline_avg_fps") return number(r.baseline_avg_fps);
    if (key == "baseline_low1_fps") return number(r.baseline_low1_fps);
    if (key == "baseline_p99_ms") return number(r.baseline_p99_ms);
    if (key == "avg_fps_change_pct") return number(r.avg_fps_change_pct);
    if (key == "low1_fps_change_pct") return number(r.low1_fps_change_pct);
    if (key == "p99_change_pct") return number(r.p99_change_pct);
    // Unknown keys are ignored so a schema-1 writer can add fields without invalidating older readers.
    return true;
}

bool valid_kind_word(const std::string& word) {
    return word == "none" || word == "stable" || word == "improvement" || word == "regression";
}

bool is_known_checksum_line(const std::string_view text) {
    if (text.size() != 9 + kChecksumChars) return false;
    if (text.substr(0, 9) != kChecksumPrefix) return false;
    for (std::size_t i = 9; i < text.size(); ++i) {
        if (hex_digit(text[i]) < 0) return false;
    }
    return true;
}

}  // namespace

const char* load_status_name(LoadStatus status) {
    switch (status) {
        case LoadStatus::Loaded: return "loaded";
        case LoadStatus::Corrupt: return "corrupt";
        case LoadStatus::Unsupported: return "unsupported";
        default: return "missing";
    }
}

const char* kind_name(Kind kind) {
    switch (kind) {
        case Kind::Stable: return "stable";
        case Kind::Improvement: return "improvement";
        case Kind::Regression: return "regression";
        default: return "none";
    }
}

Kind kind_from_word(const char* word) {
    if (!word) return Kind::None;
    if (!std::strcmp(word, "stable")) return Kind::Stable;
    if (!std::strcmp(word, "improvement")) return Kind::Improvement;
    if (!std::strcmp(word, "regression")) return Kind::Regression;
    return Kind::None;
}

std::uint64_t fnv1a64(const void* data, std::size_t size) {
    std::uint64_t h = 14695981039346656037ull;
    const auto* p = static_cast<const unsigned char*>(data);
    for (std::size_t i = 0; i < size; ++i) {
        h ^= p[i];
        h *= 1099511628211ull;
    }
    return h;
}

std::string checksum_hex(const std::string& payload) {
    char buf[kChecksumChars + 1];
    std::snprintf(buf, sizeof buf, "%016llx", static_cast<unsigned long long>(fnv1a64(payload.data(), payload.size())));
    return std::string(buf);
}

std::string config_fingerprint(const std::string& path) {
    if (path.empty() || !platform::file_exists(path.c_str())) return "missing";
    platform::File* f = platform::file_open(path.c_str(), false);
    if (!f) return "unreadable";
    const std::int64_t size = platform::file_size(f);
    if (size < 0) {
        platform::file_close(f);
        return "unreadable";
    }
    if (static_cast<std::uint64_t>(size) > kMaxConfigBytes) {
        platform::file_close(f);
        return "too-large";
    }
    std::string bytes(static_cast<std::size_t>(size), '\0');
    const std::size_t got = bytes.empty() ? 0 : platform::file_read(f, bytes.data(), bytes.size());
    platform::file_close(f);
    if (got != bytes.size()) return "unreadable";
    return checksum_hex(bytes);
}

LoadResult load_file(const std::string& path, Store& out) {
    out = Store{};
    LoadResult result;
    if (path.empty() || !platform::file_exists(path.c_str())) {
        result.status = LoadStatus::Missing;
        result.detail = "no history file";
        return result;
    }
    platform::File* f = platform::file_open(path.c_str(), false);
    if (!f) {
        result.status = LoadStatus::Corrupt;
        result.detail = "cannot open history file";
        return result;
    }
    const std::int64_t size = platform::file_size(f);
    if (size < 0 || static_cast<std::uint64_t>(size) > kMaxFileBytes) {
        platform::file_close(f);
        result.status = LoadStatus::Corrupt;
        result.detail = size < 0 ? "cannot read history size" : "history file is too large";
        return result;
    }
    std::string text(static_cast<std::size_t>(size), '\0');
    const std::size_t got = text.empty() ? 0 : platform::file_read(f, text.data(), text.size());
    platform::file_close(f);
    if (got != text.size()) {
        result.status = LoadStatus::Corrupt;
        result.detail = "short read of history file";
        return result;
    }

    const auto corrupt = [&](const char* why) {
        result.status = LoadStatus::Corrupt;
        result.detail = why;
        return result;
    };

    const std::size_t header_end = text.find('\n');
    if (header_end == std::string::npos) return corrupt("missing format header");
    const std::string_view header(text.data(), header_end);
    const std::string_view prefix(kHeaderPrefix);
    if (header.size() <= prefix.size() || header.substr(0, prefix.size()) != prefix) return corrupt("bad format header");
    std::int64_t version = 0;
    if (!parse_i64(header.substr(prefix.size()), version)) return corrupt("bad format version");
    if (version != kFormatVersion) {
        if (version > kFormatVersion) {
            result.status = LoadStatus::Unsupported;
            result.detail = "history file uses a newer format version";
        } else {
            return corrupt("unsupported format version");
        }
        return result;
    }

    const std::string_view remainder(text.data() + header_end + 1, text.size() - header_end - 1);
    if (remainder.empty()) return corrupt("missing checksum");
    const std::size_t checksum_pos = remainder.rfind(kChecksumPrefix);
    if (checksum_pos == std::string_view::npos || (checksum_pos > 0 && remainder[checksum_pos - 1] != '\n'))
        return corrupt("missing checksum line");
    const std::string_view payload = remainder.substr(0, checksum_pos);
    std::string_view checksum_line = remainder.substr(checksum_pos);
    if (checksum_line.size() > 9 + kChecksumChars + 1) return corrupt("bad checksum line");
    if (!checksum_line.empty() && checksum_line.back() == '\n') checksum_line.remove_suffix(1);
    if (!is_known_checksum_line(checksum_line)) return corrupt("bad checksum line");
    const std::uint64_t expected = parse_hex16(checksum_line.substr(9));
    if (fnv1a64(payload.data(), payload.size()) != expected) return corrupt("checksum mismatch");

    std::vector<Record> records;
    Record current;
    bool in_session = false;
    const auto finish_record = [&]() -> bool {
        if (!valid_record(current)) return false;
        records.push_back(current);
        if (records.size() > kMaxSessionsAtLoad) return false;
        current = Record{};
        return true;
    };
    std::size_t pos = 0;
    while (pos < payload.size()) {
        const std::size_t nl = payload.find('\n', pos);
        const std::size_t end = nl == std::string_view::npos ? payload.size() : nl;
        const std::string_view line = payload.substr(pos, end - pos);
        pos = nl == std::string_view::npos ? payload.size() : nl + 1;
        if (line.empty() || line[0] == '#') continue;
        if (line == "[session]") {
            if (in_session && !finish_record()) return corrupt("invalid session record");
            in_session = true;
            current = Record{};
            continue;
        }
        if (!in_session) return corrupt("field outside a session record");
        const std::size_t eq = line.find('=');
        if (eq == std::string_view::npos || eq == 0) return corrupt("malformed field");
        if (!set_field(current, line.substr(0, eq), line.substr(eq + 1))) return corrupt("malformed field value");
    }
    if (in_session && !finish_record()) return corrupt("invalid session record");
    if (records.empty() && payload.find("[session]") != std::string_view::npos) return corrupt("invalid session record");

    std::size_t dropped = 0;
    if (records.size() > kMaxSessions) {
        dropped = records.size() - kMaxSessions;
        records.erase(records.begin(), records.begin() + static_cast<std::ptrdiff_t>(dropped));
    }
    out.records = std::move(records);
    out.current = static_cast<std::size_t>(-1);
    result.status = LoadStatus::Loaded;
    result.dropped = dropped;
    result.detail = "loaded " + std::to_string(out.records.size()) + " session(s)";
    return result;
}

bool save_file(const std::string& path, const Store& store, std::string* error) {
    const auto fail = [&](const std::string& why) {
        if (error) *error = why;
        return false;
    };
    if (path.empty()) return fail("history path is empty");
    std::string payload;
    payload.reserve(4096);
    payload += "# WeaveCore local performance session history. Local data; no personal information.\n";
    const std::size_t first = store.records.size() > kMaxSessions ? store.records.size() - kMaxSessions : 0;
    for (std::size_t i = first; i < store.records.size(); ++i) {
        if (!valid_record(store.records[i])) return fail("refusing to save an invalid session record");
        serialize_record(payload, store.records[i]);
    }
    const std::string full = std::string(kHeaderPrefix) + std::to_string(kFormatVersion) + "\n" + payload +
                             kChecksumPrefix + checksum_hex(payload) + "\n";
    // A per-process temporary name prevents two runtimes sharing the folder from writing the same temp file.
    const std::string tmp = path + ".tmp." + std::to_string(platform::process_id());
    platform::File* f = platform::file_open(tmp.c_str(), true);
    if (!f) return fail("cannot create temporary history file");
    std::size_t off = 0;
    while (off < full.size()) {
        const std::size_t wrote = platform::file_write(f, full.data() + off, full.size() - off);
        if (!wrote) break;
        off += wrote;
    }
    const bool flushed = off == full.size() && platform::file_flush(f);
    platform::file_close(f);
    if (!flushed) {
        std::error_code ec;
        std::filesystem::remove(path_from_utf8(tmp), ec);
        return fail("cannot write temporary history file");
    }
    if (!platform::file_rename(tmp.c_str(), path.c_str(), true)) {
        std::error_code ec;
        std::filesystem::remove(path_from_utf8(tmp), ec);
        return fail("cannot replace history file");
    }
    return true;
}

bool quarantine_file(const std::string& path, std::string* preserved_as) {
    if (preserved_as) preserved_as->clear();
    if (path.empty() || !platform::file_exists(path.c_str())) return false;
    for (int i = 0; i <= 9; ++i) {
        const std::string candidate = path + ".corrupt" + (i == 0 ? std::string() : "." + std::to_string(i));
        if (platform::file_exists(candidate.c_str())) continue;
        if (platform::file_rename(path.c_str(), candidate.c_str(), false)) {
            if (preserved_as) *preserved_as = candidate;
            return true;
        }
        return false;
    }
    return false;
}

bool valid_record(const Record& r) {
    if (r.session_id.empty() || !text_ok(r.session_id, 128)) return false;
    if (!text_ok(r.engine_build) || !text_ok(r.config_hash) || !text_ok(r.gpu_name) || !text_ok(r.gpu_driver) || !text_ok(r.mode) ||
        !text_ok(r.upscaler_configured) || !text_ok(r.upscaler) || !text_ok(r.framegen))
        return false;
    if (!valid_kind_word(r.comparison)) return false;
    if (r.target_fps < 0 || r.render_w < 0 || r.render_h < 0 || r.output_w < 0 || r.output_h < 0 || r.screen_w < 0 ||
        r.screen_h < 0 || r.upscale_percent < 0 || r.baseline_count < 0 || r.vram_percent_peak < -1 ||
        r.shader_backlog_peak < 0)
        return false;
    const double values[] = {r.avg_fps, r.low1_fps, r.low01_fps, r.p50_ms, r.p95_ms, r.p99_ms, r.worst_ms,
                             r.cpu_ms, r.gpu_ms, r.pacing_wait_ms, r.baseline_avg_fps, r.baseline_low1_fps,
                             r.baseline_p99_ms};
    for (const double v : values) {
        if (!finite_nonneg(v)) return false;
    }
    const double pct_values[] = {r.avg_fps_change_pct, r.low1_fps_change_pct, r.p99_change_pct};
    for (const double v : pct_values) {
        if (!finite_any(v) || std::fabs(v) > 100000.0) return false;
    }
    return true;
}

bool eligible(const Record& r) {
    return r.frames >= kMinFrames && r.duration_ms >= kMinDurationMs && r.avg_fps > 0.0 && r.low1_fps > 0.0 &&
           r.p99_ms > 0.0 && finite_nonneg(r.avg_fps) && finite_nonneg(r.low1_fps) && finite_nonneg(r.p99_ms);
}

std::string comparison_key(const Record& r) {
    std::string key;
    key.reserve(160);
    key += r.config_hash;
    key += '|';
    key += r.gpu_name;
    key += '|';
    key += std::to_string(r.gpu_vendor_id);
    key += '|';
    key += std::to_string(r.gpu_device_id);
    key += '|';
    key += std::to_string(r.gpu_driver_version);
    key += '|';
    key += r.mode;
    key += '|';
    key += std::to_string(r.target_fps);
    key += '|';
    key += r.upscaler_configured;
    key += '|';
    key += r.upscaler;
    key += '|';
    key += r.upscaler_fallback ? "fallback" : "direct";
    key += '|';
    key += r.framegen;
    key += '|';
    key += std::to_string(r.render_w) + "x" + std::to_string(r.render_h);
    key += '|';
    key += std::to_string(r.output_w) + "x" + std::to_string(r.output_h);
    key += '|';
    key += std::to_string(r.upscale_percent);
    return key;
}

std::size_t append_session(Store& store, const Record& record) {
    if (!valid_record(record)) return static_cast<std::size_t>(-1);
    if (store.records.size() >= kMaxSessions) {
        const std::size_t drop = store.records.size() - kMaxSessions + 1;
        store.records.erase(store.records.begin(), store.records.begin() + static_cast<std::ptrdiff_t>(drop));
        if (store.current != static_cast<std::size_t>(-1)) {
            store.current = store.current >= drop ? store.current - drop : static_cast<std::size_t>(-1);
        }
    }
    store.records.push_back(record);
    store.current = store.records.size() - 1;
    return store.current;
}

void prune(Store& store, std::size_t keep) {
    if (store.records.size() <= keep) return;
    const std::size_t drop = store.records.size() - keep;
    store.records.erase(store.records.begin(), store.records.begin() + static_cast<std::ptrdiff_t>(drop));
    if (store.current != static_cast<std::size_t>(-1)) {
        store.current = store.current >= drop ? store.current - drop : static_cast<std::size_t>(-1);
    }
}

Comparison compare(const Store& store, const Record& current) {
    Comparison c;
    if (!eligible(current)) {
        c.note = "needs at least 300 measured frames and 5.0 s of active frame time";
        return c;
    }
    const std::string key = comparison_key(current);
    std::vector<const Record*> matches;
    for (std::size_t i = store.records.size(); i-- > 0;) {
        if (i == store.current) continue;
        const Record& r = store.records[i];
        if (!eligible(r) || comparison_key(r) != key) continue;
        matches.push_back(&r);
        if (matches.size() >= kBaselineWindow) break;
    }
    if (matches.empty()) {
        c.note = "no comparable prior session yet";
        return c;
    }
    std::vector<double> avgs, lows, p99s;
    avgs.reserve(matches.size());
    lows.reserve(matches.size());
    p99s.reserve(matches.size());
    for (const Record* r : matches) {
        avgs.push_back(r->avg_fps);
        lows.push_back(r->low1_fps);
        p99s.push_back(r->p99_ms);
    }
    c.available = true;
    c.baseline_count = static_cast<int>(matches.size());
    c.baseline_avg_fps = median_of(avgs);
    c.baseline_low1_fps = median_of(lows);
    c.baseline_p99_ms = median_of(p99s);
    const auto pct = [](double now, double baseline) {
        return baseline > 0.0 ? (now - baseline) / baseline * 100.0 : 0.0;
    };
    c.avg_fps_change_pct = pct(current.avg_fps, c.baseline_avg_fps);
    c.low1_fps_change_pct = pct(current.low1_fps, c.baseline_low1_fps);
    c.p99_change_pct = pct(current.p99_ms, c.baseline_p99_ms);
    const bool regression = c.avg_fps_change_pct <= -5.0 || c.p99_change_pct >= 10.0 || c.low1_fps_change_pct <= -15.0;
    const bool improvement = c.avg_fps_change_pct >= 5.0 && c.p99_change_pct < 10.0 && c.low1_fps_change_pct > -15.0;
    c.kind = regression ? Kind::Regression : (improvement ? Kind::Improvement : Kind::Stable);
    char note[224];
    std::snprintf(note, sizeof note, "%s vs median of %d prior session%s: average %+.1f%%, 1%% low %+.1f%%, P99 %+.1f%%",
                  kind_name(c.kind), c.baseline_count, c.baseline_count == 1 ? "" : "s", c.avg_fps_change_pct,
                  c.low1_fps_change_pct, c.p99_change_pct);
    c.note = note;
    return c;
}

void apply_comparison(Record& record, const Comparison& comparison) {
    record.comparison = kind_name(comparison.kind);
    record.baseline_count = comparison.baseline_count;
    record.baseline_avg_fps = comparison.baseline_avg_fps;
    record.baseline_low1_fps = comparison.baseline_low1_fps;
    record.baseline_p99_ms = comparison.baseline_p99_ms;
    record.avg_fps_change_pct = comparison.avg_fps_change_pct;
    record.low1_fps_change_pct = comparison.low1_fps_change_pct;
    record.p99_change_pct = comparison.p99_change_pct;
}

}  // namespace nxrt::perf::history
