// SPDX-License-Identifier: GPL-3.0-or-later
// Adaptive performance controller. See include/nxrt/perf.h for the contract.
#include "nxrt/perf.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <ostream>
#include <sstream>
#include <string>
#include <vector>

#include "nxrt/audio_sink.h"
#include "nxrt/config.h"
#include "nxrt/gfx_tuning.h"
#include "nxrt/log.h"
#include "nxrt/platform.h"

namespace nxrt::perf {
namespace {

constexpr const char* kTag = "perf";
constexpr std::size_t kWindow = 300;   // five seconds at 60 fps
constexpr int kRefreshFrames = 30;

struct Point {
    double cpu = 0, cpu_active = 0, gpu = 0, game_gpu = 0, present_gpu = 0, pacing = 0, upload = 0, replay = 0, present = 0;
    int backlog = 0, vram = -1;
};

struct Policy {
    bool enabled = true;
    Mode mode = Mode::Automatic;
    bool stability = true;
    bool scene_profiles = true;
    Scene scene_override = Scene::Exploration;
    bool scene_manual = false;
    bool adaptive_mip = false;
    float max_mip_bias = 0.75f;
    int target_fps = 60;
    int adjust_interval_ms = 500;    // minimum wall time between two mip-bias changes (hysteresis)
    int release_hold_ms = 2000;      // calm time before the mip bias starts to come back down
};

struct State {
    std::mutex mu;
    bool loaded = false;
    Policy p;
    Status st;
    std::array<Point, kWindow> ring{};
    std::size_t head = 0, count = 0;
    int since_refresh = 0;
    double since_adjust_ms = 0.0;    // wall time since the last mip-bias change
    double calm_ms = 0.0;            // wall time without GPU/VRAM pressure (release hold)
    double frame_ms = 0.0;           // wall time of the frame passed to act()
    float fg_ratio = 0.0f;           // last frame-generation shown ratio
    double upload_total = -1, replay_total = -1, present_total = -1;
    double p50 = 0, p95 = 0, p99 = 0;
    double avg = 0, cpu_avg = 0, gpu_avg = 0, game_gpu_avg = 0, present_gpu_avg = 0, pacing_avg = 0, upload_avg = 0, replay_avg = 0, present_avg = 0;
    float bias = 0.0f;
    std::chrono::steady_clock::time_point last_log{};
    std::chrono::steady_clock::time_point last_status{};
    Bottleneck last_bottleneck = Bottleneck::None;
    Scene last_scene = Scene::Exploration;
    bool announced_policy = false;
};

State& state() {
    static State s;
    return s;
}

int target_ms(const Policy& p) { return p.target_fps > 0 ? p.target_fps : 60; }

double target_ms_value(const Policy& p) { return 1000.0 / static_cast<double>(target_ms(p)); }

void push_event(Status& st, const std::string& text) {
    if (text.empty()) return;
    for (int i = 5; i > 0; --i) std::memcpy(st.events[i], st.events[i - 1], sizeof st.events[i]);
    std::snprintf(st.events[0], sizeof st.events[0], "%s", text.c_str());
    st.event_count = std::min(st.event_count + 1, 6);
}

void refresh(State& s) {
    if (!s.count) return;
    // Fixed windows: this runs on the presenting thread every 30 frames, so it does not allocate a new set of vectors each time. The
    // means are accumulated in the same pass that copies the frame times; only the frame-time window is sorted, for the percentiles.
    double ft[kWindow];
    double sum = 0, cpu_sum = 0, gpu_sum = 0, game_gpu_sum = 0, present_gpu_sum = 0, pacing_sum = 0, upload_sum = 0, replay_sum = 0, present_sum = 0;
    const std::size_t n = s.count;
    for (std::size_t i = 0; i < n; ++i) {
        const Point& p = s.ring[(s.head + kWindow - n + i) % kWindow];
        ft[i] = p.cpu;
        sum += p.cpu;
        cpu_sum += p.cpu_active;
        gpu_sum += p.gpu;
        game_gpu_sum += p.game_gpu;
        present_gpu_sum += p.present_gpu;
        pacing_sum += p.pacing;
        upload_sum += p.upload;
        replay_sum += p.replay;
        present_sum += p.present;
    }
    std::sort(ft, ft + n);
    const auto at = [&](double q) {
        const std::size_t i = std::min(n - 1, static_cast<std::size_t>(std::ceil(q * static_cast<double>(n))) - 1);
        return ft[i];
    };
    s.avg = sum / static_cast<double>(n);
    s.cpu_avg = cpu_sum / static_cast<double>(n);
    s.gpu_avg = gpu_sum / static_cast<double>(n);
    s.game_gpu_avg = game_gpu_sum / static_cast<double>(n);
    s.present_gpu_avg = present_gpu_sum / static_cast<double>(n);
    s.pacing_avg = pacing_sum / static_cast<double>(n);
    s.upload_avg = upload_sum / static_cast<double>(n);
    s.replay_avg = replay_sum / static_cast<double>(n);
    s.present_avg = present_sum / static_cast<double>(n);
    s.p50 = at(0.50);
    s.p95 = at(0.95);
    s.p99 = at(0.99);
    s.st.p50_ms = s.p50;
    s.st.p95_ms = s.p95;
    s.st.p99_ms = s.p99;
    s.st.worst_ms = ft[n - 1];
    const std::size_t hn = std::min<std::size_t>(n, kFrameHistory);
    s.st.frame_history_count = static_cast<int>(hn);
    for (std::size_t i = 0; i < hn; ++i) {   // oldest first, as presented (the percentile copy above is sorted)
        const Point& p = s.ring[(s.head + kWindow - hn + i) % kWindow];
        s.st.frame_history_ms[i] = static_cast<float>(p.cpu);
    }
    s.st.avg_fps = s.avg > 0 ? 1000.0 / s.avg : 0.0;
    s.st.frame_gen_ratio = s.fg_ratio;
    s.st.displayed_fps = s.st.avg_fps * static_cast<double>(std::max(1.0f, s.fg_ratio));
    s.st.low1_fps = s.p99 > 0 ? 1000.0 / s.p99 : 0.0;
    s.st.low01_fps = s.st.worst_ms > 0 ? 1000.0 / s.st.worst_ms : 0.0;
    s.st.cpu_ms = s.cpu_avg;
    s.st.gpu_ms = s.gpu_avg;
    s.st.game_gpu_ms = s.game_gpu_avg;
    s.st.present_gpu_ms = s.present_gpu_avg;
    s.st.pacing_wait_ms = s.pacing_avg;
    s.st.upload_ms = s.upload_avg;
    s.st.replay_ms = s.replay_avg;
}

Bottleneck classify(const State& s) {
    const double target = target_ms_value(s.p);
    if (s.st.vram_percent >= 92) return Bottleneck::Vram;
    if (s.st.shader_backlog >= 16) return Bottleneck::Shader;
    if (s.upload_avg > std::max(2.0, target * 0.18)) return Bottleneck::Streaming;
    if (s.gpu_avg > target * 0.92 && s.gpu_avg >= s.cpu_avg * 0.95) return Bottleneck::Gpu;
    if (s.cpu_avg > target * 0.92 && s.cpu_avg > s.gpu_avg * 1.08) return Bottleneck::Cpu;
    if (s.p50 > 0 && s.p99 > s.p50 * 2.2 && s.cpu_avg < target * 0.75 && s.gpu_avg < target * 0.75) return Bottleneck::Sync;
    if (s.cpu_avg > s.gpu_avg * 1.18 && s.p50 > 0 && s.p99 > s.p50 * 1.55) return Bottleneck::Scheduling;
    return Bottleneck::None;
}

Scene classify_scene(const State& s) {
    if (s.p.scene_manual) return s.p.scene_override;
    if (!s.p.scene_profiles) return Scene::Exploration;
    const double target = target_ms_value(s.p);
    if (s.avg > 80.0 && s.gpu_avg < target * 1.4 && s.upload_avg < 2.0) return Scene::Loading;
    if (s.replay_avg > std::max(4.0, target * 0.28) || (s.cpu_avg > target * 0.90 && s.gpu_avg < target * 0.95)) return Scene::Crowded;
    if (s.p50 > 0 && s.p99 > s.p50 * 1.8 && s.gpu_avg > target * 0.75) return Scene::Combat;
    if (s.p50 > 0 && s.p99 < s.p50 * 1.25 && s.gpu_avg < target * 0.65 && s.cpu_avg < target * 0.60) return Scene::Cinematic;
    return Scene::Exploration;
}

const char* scene_why(const State& s, Scene scene) {
    if (s.p.scene_manual) return "manual override";
    if (!s.p.scene_profiles) return "scene profiles are off";
    switch (scene) {
        case Scene::Loading: return "long frames with idle CPU and GPU";
        case Scene::Crowded: return "CPU submission / replay pressure";
        case Scene::Combat: return "frame-time spread with a loaded GPU";
        case Scene::Cinematic: return "steady, GPU-light frame delivery";
        case Scene::Menu: return "the F1 menu is open";
        default: return "no stronger workload signature";
    }
}

float mode_factor(Mode m) {
    switch (m) {
        case Mode::Conservative: return 0.25f;
        case Mode::Aggressive: return 1.0f;
        case Mode::Balanced: return 0.55f;
        default: return 0.55f;
    }
}

float effective_factor(const State& s, float severity) {
    if (s.p.mode != Mode::Automatic) return mode_factor(s.p.mode);
    if (severity >= 0.72f) return 1.0f;
    if (severity >= 0.32f) return 0.55f;
    return 0.25f;
}

float scene_factor(Scene scene) {
    switch (scene) {
        case Scene::Combat: return 0.45f;   // preserve character/combat readability
        case Scene::Cinematic: return 0.0f; // never trade picture detail during a cutscene
        case Scene::Menu: return 0.0f;
        case Scene::Loading: return 0.0f;
        default: return 1.0f;
    }
}

void set_bias(State& s, float v) {
    v = std::clamp(v, -2.0f, 2.0f);
    if (std::fabs(v - s.bias) < 0.0005f) return;
    s.bias = v;
    gfx::tuning().lod_bias_auto.store(v, std::memory_order_relaxed);
}

void act(State& s) {
    if (!s.p.enabled || !s.p.adaptive_mip || s.p.mode == Mode::Manual) {
        s.since_adjust_ms = 0.0;
        s.calm_ms = 0.0;
        if (s.bias != 0.0f) {
            set_bias(s, 0.0f);
            s.st.adjustments++;
            std::snprintf(s.st.action, sizeof s.st.action, "Restored the user's texture detail (automatic bias off)");
            push_event(s.st, s.st.action);
        } else {
            std::snprintf(s.st.action, sizeof s.st.action, "Monitoring only; no automatic texture change");
        }
        return;
    }
    if (s.st.scene == Scene::Menu || s.st.scene == Scene::Loading) {
        std::snprintf(s.st.action, sizeof s.st.action, "%s: adaptive changes paused", scene_name(s.st.scene));
        return;
    }
    s.since_adjust_ms += std::max(0.0, s.frame_ms);
    const bool pressure = s.st.bottleneck == Bottleneck::Gpu || s.st.bottleneck == Bottleneck::Vram;
    const double target = target_ms_value(s.p);
    float severity = 0.0f;
    if (s.st.bottleneck == Bottleneck::Vram && s.st.vram_percent > 0) {
        severity = std::clamp((static_cast<float>(s.st.vram_percent) - 88.0f) / 12.0f, 0.0f, 1.0f);
    } else if (s.st.bottleneck == Bottleneck::Gpu && target > 0) {
        severity = std::clamp(static_cast<float>((s.gpu_avg - target * 0.88) / (target * 0.55)), 0.0f, 1.0f);
    }
    float wanted = pressure ? std::clamp(s.p.max_mip_bias * severity * effective_factor(s, severity) * scene_factor(s.st.scene), 0.0f,
                                         s.p.max_mip_bias)
                            : 0.0f;
    // A long frame should not trigger another adjustment while it settles.
    const bool spiking = s.p.stability && s.p50 > 0 && s.p99 > s.p50 * 2.5;
    if (spiking && wanted > s.bias) {
        std::snprintf(s.st.action, sizeof s.st.action, "Frame-time spike: holding texture detail for stability");
        return;
    }
    // Time-based hysteresis: raise after adjust_interval_ms of pressure; release only after release_hold_ms
    // without pressure, and then at most one step per adjust_interval_ms, so the image does not pump.
    if (pressure) s.calm_ms = 0.0;
    else s.calm_ms += std::max(0.0, s.frame_ms);
    const double interval = static_cast<double>(s.p.adjust_interval_ms);
    if (s.since_adjust_ms < interval) return;
    if (wanted > s.bias + 0.02f) {
        s.since_adjust_ms = 0.0;
        const float before = s.bias;
        set_bias(s, std::min(wanted, s.bias + 0.05f));
        if (std::fabs(s.bias - before) >= 0.005f) {
            s.st.adjustments++;
            std::snprintf(s.st.action, sizeof s.st.action, "%s: texture mip bias %+.2f (target %.1f ms)", bottleneck_name(s.st.bottleneck),
                          static_cast<double>(s.bias), target);
            push_event(s.st, s.st.action);
        }
        return;
    }
    if (wanted < s.bias - 0.02f) {
        if (s.calm_ms < static_cast<double>(s.p.release_hold_ms)) {
            std::snprintf(s.st.action, sizeof s.st.action, "Pressure easing: holding mip bias %+.2f for %.1f s",
                          static_cast<double>(s.bias), static_cast<double>(s.calm_ms) / 1000.0);
            return;
        }
        s.since_adjust_ms = 0.0;
        const float before = s.bias;
        set_bias(s, std::max(wanted, s.bias - 0.10f));
        if (std::fabs(s.bias - before) >= 0.005f) {
            s.st.adjustments++;
            std::snprintf(s.st.action, sizeof s.st.action, "%s: texture mip bias %+.2f (target %.1f ms)", bottleneck_name(s.st.bottleneck),
                          static_cast<double>(s.bias), target);
            push_event(s.st, s.st.action);
        }
        return;
    }
    s.since_adjust_ms = 0.0;
    if (wanted <= 0.0f) {
        std::snprintf(s.st.action, sizeof s.st.action, "No pressure; user texture detail restored");
    } else {
        std::snprintf(s.st.action, sizeof s.st.action, "%s: holding mip bias %+.2f", bottleneck_name(s.st.bottleneck),
                      static_cast<double>(s.bias));
    }
}

void write_json_string(std::ostream& f, const char* text) {
    f << '"';
    if (text) {
        for (const unsigned char* p = reinterpret_cast<const unsigned char*>(text); *p; ++p) {
            switch (*p) {
                case '"': f << "\\\""; break;
                case '\\': f << "\\\\"; break;
                case '\b': f << "\\b"; break;
                case '\f': f << "\\f"; break;
                case '\n': f << "\\n"; break;
                case '\r': f << "\\r"; break;
                case '\t': f << "\\t"; break;
                default:
                    if (*p < 0x20) {
                        char esc[7];
                        std::snprintf(esc, sizeof esc, "\\u%04x", static_cast<unsigned>(*p));
                        f << esc;
                    } else {
                        f << static_cast<char>(*p);
                    }
            }
        }
    }
    f << '"';
}

std::filesystem::path path_from_utf8(const std::string& text) {
    return std::filesystem::path(std::u8string(reinterpret_cast<const char8_t*>(text.data()), text.size()));
}

// A one-second snapshot next to fefw.ini for the launcher's Performance page.
// The presenting thread writes it through a temporary file so a reader never
// sees a half-written JSON document. This is a non-critical status file, so
// replacement is atomic without the metadata flush used for configuration files.
void write_status(State& s, bool force = false) {
    const auto now = std::chrono::steady_clock::now();
    const std::string ini = config_file_path();
    if (ini.empty()) return;
    if (!force && now - s.last_status < std::chrono::seconds(1)) return;
    s.last_status = now;
    std::string dir;
#ifdef _WIN32
    const std::size_t sep = ini.find_last_of("/\\");
#else
    const std::size_t sep = ini.find_last_of('/');
#endif
    if (sep != std::string::npos) dir = ini.substr(0, sep + 1);
    const std::string path = dir + "perf_status.json";
    const std::string tmp = path + ".tmp";
    const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::system_clock::now().time_since_epoch()).count();
    const audio::AudioSnapshot au = audio::snapshot();
    const double au_ms = au.stats.sample_rate ? 1000.0 / static_cast<double>(au.stats.sample_rate) : 0.0;
    std::ostringstream f;
    f << "{\"updated_unix_ms\":" << ms << ",\"frames\":" << s.st.frames << ",\"enabled\":" << (s.p.enabled ? "true" : "false")
      << ",\"mode\":";
    write_json_string(f, mode_name(s.p.mode));
    f << ",\"scene\":";
    write_json_string(f, scene_name(s.st.scene));
    f << ",\"bottleneck\":";
    write_json_string(f, bottleneck_name(s.st.bottleneck));
    f << ",\"avg_fps\":" << s.st.avg_fps << ",\"low1_fps\":" << s.st.low1_fps << ",\"low01_fps\":" << s.st.low01_fps
      << ",\"p50_ms\":" << s.st.p50_ms << ",\"p95_ms\":" << s.st.p95_ms << ",\"p99_ms\":" << s.st.p99_ms
      << ",\"cpu_ms\":" << s.st.cpu_ms << ",\"gpu_ms\":" << s.st.gpu_ms << ",\"game_gpu_ms\":" << s.st.game_gpu_ms
      << ",\"present_gpu_ms\":" << s.st.present_gpu_ms << ",\"pacing_wait_ms\":" << s.st.pacing_wait_ms
      << ",\"upload_ms\":" << s.st.upload_ms
      << ",\"replay_ms\":" << s.st.replay_ms << ",\"vram_percent\":" << s.st.vram_percent << ",\"shader_backlog\":" << s.st.shader_backlog
      << ",\"vram_used_mb\":" << s.st.vram_used_mb << ",\"vram_budget_mb\":" << s.st.vram_budget_mb
      << ",\"displayed_fps\":" << s.st.displayed_fps << ",\"frame_gen_ratio\":" << s.st.frame_gen_ratio
      << ",\"frame_history_ms\":[";
    for (int i = 0; i < s.st.frame_history_count; ++i) {
        if (i) f << ',';
        f << s.st.frame_history_ms[i];
    }
    f << "]"
      << ",\"target_fps\":" << s.st.target_fps << ",\"mip_bias\":" << s.bias << ",\"adjustments\":" << s.st.adjustments
      << ",\"adjust_interval_ms\":" << s.p.adjust_interval_ms << ",\"release_hold_ms\":" << s.p.release_hold_ms
      << ",\"spikes\":" << s.st.spikes << ",\"action\":";
    write_json_string(f, s.st.action);
    f << ",\"profile_reason\":";
    write_json_string(f, s.st.profile_reason);
    f << ",\"audio_sink\":";
    write_json_string(f, au.sink.c_str());
    f << ",\"audio_sample_rate\":" << au.stats.sample_rate
      << ",\"audio_underruns\":" << au.stats.underruns << ",\"audio_dropped_frames\":" << au.stats.frames_dropped
      << ",\"audio_queue_ms\":" << au.queued_frames * au_ms
      << ",\"audio_queue_low_ms\":" << au.stats.queued_low_frames * au_ms
      << ",\"audio_queue_peak_ms\":" << au.stats.queued_peak_frames * au_ms
      << ",\"audio_slow_dsp_frames\":" << au.slow_dsp_frames
      << ",\"audio_longest_dsp_ms\":" << static_cast<double>(au.longest_dsp_ns) / 1e6 << "}\n";
    const std::string text = f.str();
    const auto discard_tmp = [&] {
        std::error_code ec;
        std::filesystem::remove(path_from_utf8(tmp), ec);
    };
    platform::File* out = platform::file_open(tmp.c_str(), true);
    if (!out) return;
    const bool wrote = platform::file_write(out, text.data(), text.size()) == text.size();
    platform::file_close(out);
    if (!wrote) {
        discard_tmp();
        return;
    }
    std::error_code ec;
    std::filesystem::rename(path_from_utf8(tmp), path_from_utf8(path), ec);
    if (ec) {
        // A reader that opened the snapshot without delete sharing (older tools, some test readers) can block the
        // rename. Keep the snapshot current by overwriting it in place as a fallback.
        platform::File* direct = platform::file_open(path.c_str(), true);
        if (direct) {
            (void)platform::file_write(direct, text.data(), text.size());
            platform::file_close(direct);
        }
        discard_tmp();
    }
}

void load(State& s) {
    s.p.enabled = config_get_bool("perf", "enabled", true);
    s.p.mode = mode_from_word(config_get_str("perf", "mode", "automatic").c_str());
    s.p.stability = config_get_bool("perf", "stability", true);
    s.p.scene_profiles = config_get_bool("perf", "scene_profiles", true);
    const std::string ov = config_get_str("perf", "scene_override", "auto");
    s.p.scene_manual = ov != "auto" && !ov.empty();
    s.p.scene_override = scene_from_word(ov.c_str());
    s.p.adaptive_mip = config_get_bool("perf", "adaptive_mip", false);
    s.p.max_mip_bias = static_cast<float>(std::clamp(config_get_double("perf", "max_mip_bias", 0.75), 0.0, 2.0));
    s.p.target_fps = static_cast<int>(std::clamp<int64_t>(config_get_int("perf", "target_fps", 60), 0, 360));
    s.p.adjust_interval_ms = static_cast<int>(std::clamp<int64_t>(config_get_int("perf", "adjust_interval_ms", 500), 100, 5000));
    s.p.release_hold_ms = static_cast<int>(std::clamp<int64_t>(config_get_int("perf", "release_hold_ms", 2000), 0, 10000));
    s.loaded = true;   // frame() reads it: without this the policy was re-read every frame
    s.st.loaded = true;
    s.st.enabled = s.p.enabled;
    s.st.mode = s.p.mode;
    s.st.stability = s.p.stability;
    s.st.scene_profiles = s.p.scene_profiles;
    s.st.scene_manual = s.p.scene_manual;
    s.st.scene_override = s.p.scene_override;
    s.st.adaptive_mip = s.p.adaptive_mip;
    s.st.max_mip_bias = s.p.max_mip_bias;
    s.st.target_fps = s.p.target_fps;
    if (!s.announced_policy) {
        s.announced_policy = true;
        NXLOG_I(kTag, "adaptive controller: %s, mode %s, target %d fps, stability %s, scene profiles %s, mip bias %s (max %.2f), interval %d ms, release hold %d ms",
                s.p.enabled ? "on" : "off", mode_name(s.p.mode), target_ms(s.p), s.p.stability ? "on" : "off",
                s.p.scene_profiles ? "on" : "off", s.p.adaptive_mip ? "on" : "off", static_cast<double>(s.p.max_mip_bias),
                s.p.adjust_interval_ms, s.p.release_hold_ms);
    }
}

}  // namespace

const char* mode_name(Mode m) {
    switch (m) {
        case Mode::Automatic: return "Automatic";
        case Mode::Conservative: return "Conservative";
        case Mode::Balanced: return "Balanced";
        case Mode::Aggressive: return "Aggressive";
        case Mode::Manual: return "Manual";
    }
    return "Automatic";
}

const char* bottleneck_name(Bottleneck b) {
    switch (b) {
        case Bottleneck::Cpu: return "CPU-bound";
        case Bottleneck::Gpu: return "GPU-bound";
        case Bottleneck::Vram: return "VRAM pressure";
        case Bottleneck::Streaming: return "Streaming";
        case Bottleneck::Shader: return "Shader compilation";
        case Bottleneck::Scheduling: return "CPU scheduling";
        case Bottleneck::Sync: return "Synchronization stalls";
        default: return "No dominant bottleneck";
    }
}

#ifdef _WIN32
#define nxrt_stricmp _stricmp
#else
#include <strings.h>
#define nxrt_stricmp strcasecmp
#endif

const char* scene_name(Scene s) {
    switch (s) {
        case Scene::Crowded: return "Crowded";
        case Scene::Combat: return "Combat";
        case Scene::Cinematic: return "Cinematic";
        case Scene::Menu: return "Menu";
        case Scene::Loading: return "Loading";
        default: return "Exploration";
    }
}

Mode mode_from_word(const char* word) {
    if (!word) return Mode::Automatic;
    if (!nxrt_stricmp(word, "conservative")) return Mode::Conservative;
    if (!nxrt_stricmp(word, "balanced")) return Mode::Balanced;
    if (!nxrt_stricmp(word, "aggressive")) return Mode::Aggressive;
    if (!nxrt_stricmp(word, "manual")) return Mode::Manual;
    return Mode::Automatic;
}

Scene scene_from_word(const char* word) {
    if (!word) return Scene::Exploration;
    if (!nxrt_stricmp(word, "crowded")) return Scene::Crowded;
    if (!nxrt_stricmp(word, "combat")) return Scene::Combat;
    if (!nxrt_stricmp(word, "cinematic")) return Scene::Cinematic;
    if (!nxrt_stricmp(word, "menu")) return Scene::Menu;
    if (!nxrt_stricmp(word, "loading")) return Scene::Loading;
    return Scene::Exploration;
}

void reload() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    const bool was_loaded = s.loaded;
    s.loaded = false;
    load(s);
    if (was_loaded) {
        set_bias(s, 0.0f);
        s.since_adjust_ms = 0.0;
        s.calm_ms = 0.0;
        std::snprintf(s.st.action, sizeof s.st.action, "Policy reloaded: %s / %s", mode_name(s.p.mode),
                      s.p.adaptive_mip ? "adaptive texture detail" : "monitoring only");
        push_event(s.st, s.st.action);
    }
}

void frame(const Sample& sample) {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    if (!s.loaded) load(s);
    s.st.frames++;
    s.st.enabled = s.p.enabled;
    s.st.mode = s.p.mode;
    s.st.stability = s.p.stability;
    s.st.scene_profiles = s.p.scene_profiles;
    s.st.scene_manual = s.p.scene_manual;
    s.st.scene_override = s.p.scene_override;
    s.st.adaptive_mip = s.p.adaptive_mip;
    s.st.max_mip_bias = s.p.max_mip_bias;
    s.st.target_fps = s.p.target_fps;
    s.st.vram_percent = sample.vram_percent;
    s.st.shader_backlog = std::max(0, sample.shader_backlog);
    s.st.vram_used_mb = static_cast<double>(sample.vram_used_bytes) / (1024.0 * 1024.0);
    s.st.vram_budget_mb = static_cast<double>(sample.vram_budget_bytes) / (1024.0 * 1024.0);
    s.fg_ratio = std::max(0.0f, sample.frame_gen_ratio);
    const double upload = s.upload_total < 0 ? 0.0 : std::max(0.0, sample.upload_total_ms - s.upload_total);
    const double replay = s.replay_total < 0 ? 0.0 : std::max(0.0, sample.replay_total_ms - s.replay_total);
    const double present = s.present_total < 0 ? 0.0 : std::max(0.0, sample.present_total_ms - s.present_total);
    s.upload_total = sample.upload_total_ms;
    s.replay_total = sample.replay_total_ms;
    s.present_total = sample.present_total_ms;

    if (sample.menu_open) {
        s.frame_ms = 0.0;
        s.st.scene = Scene::Menu;
        s.st.bottleneck = classify(s);
        std::snprintf(s.st.action, sizeof s.st.action, "F1 menu open; adaptive changes paused");
        std::snprintf(s.st.profile_reason, sizeof s.st.profile_reason, "%s", scene_why(s, Scene::Menu));
        act(s);
        write_status(s);
        return;
    }

    const double wall = std::max(0.0, sample.cpu_ms);
    s.frame_ms = wall;
    const double pacing = std::clamp(sample.pacing_wait_ms, 0.0, wall);
    const double cpu_active = wall - pacing;
    const double game_gpu = std::max(0.0, sample.game_gpu_ms);
    const double present_gpu = std::max(0.0, sample.present_gpu_ms);
    const double total_gpu = std::max(std::max(0.0, sample.gpu_ms), game_gpu + present_gpu);
    if (wall > 0.1 && wall < 1000.0) {
        Point& p = s.ring[s.head];
        p.cpu = wall;
        p.cpu_active = cpu_active;
        p.gpu = total_gpu;
        p.game_gpu = game_gpu;
        p.present_gpu = present_gpu;
        p.pacing = pacing;
        p.upload = upload;
        p.replay = replay;
        p.present = present;
        p.backlog = sample.shader_backlog;
        p.vram = sample.vram_percent;
        s.head = (s.head + 1) % kWindow;
        s.count = std::min(s.count + 1, kWindow);
        if (s.p50 > 0 && sample.cpu_ms > s.p50 * 2.0) s.st.spikes++;
        if (++s.since_refresh >= kRefreshFrames || s.count == 1) {
            s.since_refresh = 0;
            refresh(s);
        }
    }
    if (!s.count) {
        std::snprintf(s.st.action, sizeof s.st.action, "Collecting frame-time samples");
        return;
    }
    s.st.scene = classify_scene(s);
    s.st.bottleneck = classify(s);
    std::snprintf(s.st.profile_reason, sizeof s.st.profile_reason, "%s", scene_why(s, s.st.scene));
    if (s.st.bottleneck != s.last_bottleneck && s.st.frames > 30) {
        char line[160];
        std::snprintf(line, sizeof line, "Bottleneck: %s", bottleneck_name(s.st.bottleneck));
        push_event(s.st, line);
        s.last_bottleneck = s.st.bottleneck;
    }
    if (s.st.scene != s.last_scene && s.st.frames > 30) {
        char line[160];
        std::snprintf(line, sizeof line, "Profile: %s (%s)", scene_name(s.st.scene), scene_why(s, s.st.scene));
        push_event(s.st, line);
        s.last_scene = s.st.scene;
    }
    act(s);
    s.st.mip_bias = s.bias;
    if (!s.p.enabled) {
        std::snprintf(s.st.action, sizeof s.st.action, "Controller off; measurements only");
    } else if (s.p.mode == Mode::Manual) {
        std::snprintf(s.st.action, sizeof s.st.action, "Manual mode: user settings untouched");
    }
    const auto now = std::chrono::steady_clock::now();
    if (now - s.last_log > std::chrono::seconds(1)) {
        s.last_log = now;
                NXLOG_D(kTag, "%s, profile %s, %.1f fps, %.2f/%.2f ms CPU/GPU (wait %.2f ms), VRAM %d%%, shaders %d, bias %.2f: %s", bottleneck_name(s.st.bottleneck),
                scene_name(s.st.scene), s.st.avg_fps, s.cpu_avg, s.gpu_avg, s.pacing_avg, s.st.vram_percent, s.st.shader_backlog,
                static_cast<double>(s.bias), s.st.action);
    }
    write_status(s);
}

Status status() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    Status out = s.st;
    out.mip_bias = s.bias;
    if (!s.loaded) {
        out.loaded = false;
        out.enabled = s.p.enabled;
    }
    return out;
}

void flush_status() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    write_status(s, true);
}

namespace test {
void reset() {
    State& s = state();
    std::lock_guard<std::mutex> lk(s.mu);
    s.head = s.count = 0;
    s.since_refresh = 0;
    s.since_adjust_ms = 0.0;
    s.calm_ms = 0.0;
    s.frame_ms = 0.0;
    s.fg_ratio = 0.0f;
    s.upload_total = s.replay_total = s.present_total = -1;
    s.p50 = s.p95 = s.p99 = s.avg = s.cpu_avg = s.gpu_avg = s.game_gpu_avg = s.present_gpu_avg = s.pacing_avg = s.upload_avg = s.replay_avg = s.present_avg = 0;
    s.st = Status{};
    s.bias = 0;
    s.last_bottleneck = Bottleneck::None;
    s.last_scene = Scene::Exploration;
    s.loaded = false;
    s.announced_policy = false;
    gfx::tuning().lod_bias_auto.store(0.0f, std::memory_order_relaxed);
}
}  // namespace test

}  // namespace nxrt::perf
