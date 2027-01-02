// SPDX-License-Identifier: GPL-3.0-or-later
// Adaptive performance controller (S35).
//
// The controller is deliberately narrow: it measures every presented frame,
// classifies the dominant bottleneck, selects a scene profile and explains its
// decisions. The only visual setting it changes live is the sampler mip bias
// (a texture-detail offset); every other optimization is a start-up knob owned
// by its subsystem and exposed in the launcher/F1 Performance pages.
//
// Why mip bias: the NVN back end rebuilds cached samplers from a key that
// includes the bias, so a change is live and safe. Render-target sizes,
// shadow maps, occlusion and scene traversal are fixed when the game chooses
// its render configuration; changing them mid-frame would be a renderer
// rewrite, not an optimization toggle.
#pragma once

#include <cstddef>
#include <cstdint>

namespace nxrt::perf {

enum class Mode : std::uint8_t { Automatic = 0, Conservative, Balanced, Aggressive, Manual };
enum class Bottleneck : std::uint8_t { None = 0, Cpu, Gpu, Vram, Streaming, Shader, Scheduling, Sync };
enum class Scene : std::uint8_t { Exploration = 0, Crowded, Combat, Cinematic, Menu, Loading };

const char* mode_name(Mode m);
const char* bottleneck_name(Bottleneck b);
const char* scene_name(Scene s);
Mode mode_from_word(const char* word);
Scene scene_from_word(const char* word);

// Recent presented frame times kept for the launcher's graph (oldest first).
constexpr int kFrameHistory = 120;

struct Sample {
    double cpu_ms = 0.0;             // wall time between presented frames
    double gpu_ms = 0.0;             // total GPU time this frame (game submissions + present pass)
    double game_gpu_ms = 0.0;        // game submission GPU time (optional breakdown; summed with present_gpu_ms)
    double present_gpu_ms = 0.0;     // present pass GPU time (optional breakdown)
    double pacing_wait_ms = 0.0;     // frame-limiter wait included in cpu_ms (not CPU work)
    double upload_total_ms = 0.0;    // HitchPhase kHpRenderUpload, cumulative
    double replay_total_ms = 0.0;    // HitchPhase kHpRenderReplay, cumulative
    double present_total_ms = 0.0;   // HitchPhase kHpRenderPresent, cumulative
    int shader_backlog = 0;          // background shader jobs waiting/running
    int vram_percent = -1;           // process use of the video-memory budget
    uint64_t vram_used_bytes = 0;    // process video-memory use in bytes (0: not known)
    uint64_t vram_budget_bytes = 0;  // process video-memory budget in bytes (0: not known)
    float frame_gen_ratio = 0.0f;    // displayed frames per rendered frame (0 or <= 1: frame generation off)
    bool menu_open = false;          // the F1 menu owns the screen this frame
};

struct Status {
    bool loaded = false;
    bool enabled = false;
    bool stability = false;
    bool scene_profiles = false;
    bool adaptive_mip = false;
    Mode mode = Mode::Automatic;
    Scene scene = Scene::Exploration;
    Scene scene_override = Scene::Exploration;
    bool scene_manual = false;
    Bottleneck bottleneck = Bottleneck::None;
    // True bucket lows: frames per second over the slowest 1 % and 0.1 % of the window (their mean frame time).
    // With the 300-frame window, the 0.1 % bucket is one frame (the single worst interval).
    double avg_fps = 0.0, low1_fps = 0.0, low01_fps = 0.0;
    double p50_ms = 0.0, p95_ms = 0.0, p99_ms = 0.0, worst_ms = 0.0;   // wall frame interval
    double cpu_ms = 0.0;             // active CPU time per frame: wall interval minus pacing wait
    double gpu_ms = 0.0;             // total GPU time per frame: game submissions + present pass
    double game_gpu_ms = 0.0, present_gpu_ms = 0.0;   // the two GPU parts of gpu_ms
    double pacing_wait_ms = 0.0;     // frame-limiter wait excluded from cpu_ms
    double upload_ms = 0.0, replay_ms = 0.0;
    float frame_history_ms[kFrameHistory] = {};   // the last kFrameHistory presented frames, oldest first
    int frame_history_count = 0;
    int vram_percent = -1;
    double vram_used_mb = 0.0, vram_budget_mb = 0.0;   // process video-memory use and budget (0: not known)
    double displayed_fps = 0.0;      // avg_fps (rendered) scaled by frame generation; equals avg_fps without frame generation
    float frame_gen_ratio = 0.0f;    // displayed frames per rendered frame (0 or <= 1: frame generation off)
    int shader_backlog = 0;
    int target_fps = 60;
    float mip_bias = 0.0f;           // the controller's live offset
    float max_mip_bias = 0.75f;
    std::uint64_t frames = 0;
    std::uint64_t adjustments = 0;
    std::uint64_t spikes = 0;
    char action[192] = {};
    char profile_reason[128] = {};
    char events[6][160] = {};
    int event_count = 0;

    // Local session history (perf_history.h): bounded sessions beside emblemweave.ini, compared against the median of
    // comparable prior sessions (same effective configuration, render path, GPU and driver). The saved record covers every
    // measured gameplay frame of the current configuration segment; avg_fps/low*_fps/p*_ms above stay the rolling 300-frame window.
    bool history_available = false;
    int history_sessions = 0;         // stored sessions including this one
    int history_interrupted = 0;      // prior sessions that did not close cleanly (crash or forced exit)
    int baseline_count = 0;           // comparable prior sessions in the median baseline (0: none yet)
    bool regression = false;
    bool improvement = false;
    double baseline_avg_fps = 0.0, baseline_low1_fps = 0.0, baseline_p99_ms = 0.0;
    double avg_fps_change_pct = 0.0, low1_fps_change_pct = 0.0, p99_change_pct = 0.0;
    char history_note[192] = {};      // comparison result or why it is not available yet
};

// Reads [perf] from nxrt's configuration (the launcher writes those keys to
// emblemweave.ini). Safe to call again after the F1 page writes a key: the controller
// releases its mip offset before adopting the new policy.
void reload();

// Presented-thread call, once per frame. It is cheap when the menu is closed:
// a 300-sample ring, a percentile refresh every 30 frames and a 250 ms-gated
// VRAM read by the caller. No locks are shared with the render thread.
void frame(const Sample& s);

// A copy for the launcher's overlay/F1 pages. Presenting thread.
Status status();

// Writes perf_status.json immediately (runtime shutdown), even when the once-a-second timer has not elapsed, so data from the
// last second before exit (such as final audio DSP counters) reaches the launcher's reports and bundles. Also closes and
// writes this run's local session-history record when the configuration has a file path.
void flush_status();

// Test hook: clears the measurement window and releases the mip offset.
namespace test {
void reset();
}

}  // namespace nxrt::perf
