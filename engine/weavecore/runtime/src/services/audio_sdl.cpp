// SPDX-License-Identifier: GPL-3.0-or-later
// SDL3 host sink (Linux and other POSIX hosts): an AudioSink that plays the guest's interleaved int16 PCM through SDL3.
// SDL chooses the platform backend (PipeWire, PulseAudio, ALSA, ...), so this file has no audio-server-specific code.
//
// The sink keeps a bounded queue in an SDL audio stream. write() copies the caller's frames into the stream, scaled by the
// process master volume (above 100% under the same peak limiter as the Windows sink), and never waits for the device. When the
// stream already holds kMaxQueuedFrames, the rest is dropped and reported as frames_dropped. The stream is drained by SDL's
// device thread, so queued_frames() is the device's own clock and the renderer paces itself by it, exactly as with XAudio2.
//
// There is no output server in a headless session. SDL may still start its dummy or disk driver; that is not playback, so open()
// rejects it and the audio service keeps the null sink (silence) with a warning. The same happens when SDL audio cannot start or
// no playback endpoint exists. Nothing in the game fails because sound is unavailable.
#include <SDL3/SDL.h>

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

#include "nxrt/audio_sink.h"
#include "nxrt/config.h"
#include "nxrt/log.h"

namespace nxrt::audio {
namespace {

constexpr uint32_t kChunkFrames = 1024;          // frames per SDL stream write (about 21 ms at 48 kHz)
constexpr uint32_t kMaxQueuedFrames = 64 * 1024; // the same total capacity as the XAudio2 sink's 64 buffers
constexpr uint32_t kMaxReopens = 3;
constexpr uint64_t kReopenWindowMs = 30000;
constexpr uint64_t kDeviceCheckMs = 1000;

// Background suspension (Android lifecycle): a true value makes every live SdlSink pause its device and drop writes until resumed.
std::atomic<bool> g_output_suspended{false};

std::string lower_ascii(std::string s) {
    for (char& c : s) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    return s;
}

std::string narrow_ascii(const std::wstring& w) {
    std::string out;
    out.reserve(w.size());
    for (wchar_t c : w) out.push_back(c >= 0 && c < 128 ? static_cast<char>(c) : '?');
    return out;
}

bool parse_device_id(const std::wstring& w, SDL_AudioDeviceID* out) {
    if (w.empty()) return false;
    try {
        size_t used = 0;
        const unsigned long value = std::stoul(w, &used);
        if (used != w.size() || value == 0 || value > 0xFFFFFFFFul) return false;
        *out = static_cast<SDL_AudioDeviceID>(value);
        return true;
    } catch (...) {
        return false;
    }
}

void log_devices(const std::vector<OutputDevice>& devices) {
    if (devices.empty()) NXLOG_I("audio", "sdl: no active output endpoints");
    for (const OutputDevice& d : devices) {
        NXLOG_I("audio", "sdl: output device%s: %s [%s]", d.is_default ? " (default)" : "", d.name.c_str(),
                narrow_ascii(d.id).c_str());
    }
}

// The endpoint [audio] device asks for. "default" (or empty) is SDL's default endpoint. Otherwise an exact id wins, then the
// first endpoint whose friendly name contains the text (ASCII case-insensitive). No match: a warning and the default.
SDL_AudioDeviceID pick_device(const std::vector<OutputDevice>& devices, const std::string& want) {
    if (want.empty() || lower_ascii(want) == "default") return SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK;
    for (const OutputDevice& d : devices) {
        SDL_AudioDeviceID id = 0;
        if (narrow_ascii(d.id) == want && parse_device_id(d.id, &id)) return id;
    }
    const std::string needle = lower_ascii(want);
    for (const OutputDevice& d : devices) {
        SDL_AudioDeviceID id = 0;
        if (lower_ascii(d.name).find(needle) != std::string::npos && parse_device_id(d.id, &id)) return id;
    }
    NXLOG_W("audio", "sdl: [audio] device = %s matches no active output device; using the default device", want.c_str());
    return SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK;
}

class SdlSink final : public AudioSink {
public:
    SdlSink();
    ~SdlSink() override;

    bool open(uint32_t sample_rate, uint32_t channels) override;
    void close() override;
    uint32_t write(const int16_t* pcm, uint32_t frames) override;
    uint32_t queued_frames() override;
    void set_suspended(bool suspended);
    static std::mutex& registry_mu();
    static std::vector<SdlSink*>& registry();
    bool has_device_clock() const override { return true; }
    const char* name() const override { return "sdl"; }
    SinkStats stats() override;

private:
    // SDL requests data from the stream on its audio thread, before it copies frames for the device. When the callback needs more
    // data than the stream holds, playback is about to run dry: count one underrun per dry stretch (cleared once a later write is
    // queued). This is the device's own callback, so an underrun is seen even when the game thread is busy and does not poll the
    // queue at the exact moment it empties. It touches atomics only: the callback never takes mu_ (write() holds mu_ while it calls
    // SDL_PutAudioStreamData, which takes SDL's stream lock, the lock held during the callback).
    static void SDLCALL stream_get_callback(void* userdata, SDL_AudioStream* stream, int additional_amount, int total_amount);
    bool ensure_audio_locked();
    void release_audio_locked();
    void close_device_locked();
    bool open_device_locked();
    void follow_device_locked();
    uint32_t queued_locked();
    uint32_t submit_locked(const int16_t* pcm, uint32_t frames);
    void note_queue_locked(uint32_t frames);
    SinkStats stats_locked() const;

    std::mutex mu_;
    SDL_AudioStream* stream_ = nullptr;
    bool owns_audio_ = false;       // this sink called SDL_InitSubSystem and must balance it
    bool resumed_ = false;          // the stream was resumed; SDL opens it paused
    bool suspended_ = g_output_suspended.load();   // app in background: device paused, writes dropped
    std::atomic<bool> started_{false};          // a frame has been submitted since the stream opened
    std::atomic<bool> callback_starved_{false}; // the callback already counted this dry stretch
    uint32_t want_rate_ = 0, want_channels_ = 0;
    uint32_t rate_ = 0, channels_ = 0;
    bool follow_default_ = false;
    std::wstring opened_default_id_;
    uint64_t next_device_check_ms_ = 0;
    uint64_t reopen_window_start_ms_ = 0;
    int reopens_in_window_ = 0;
    bool reopen_gave_up_ = false;

    std::vector<int16_t> scratch_;   // volume scaling for one chunk, reused by the audio renderer's thread
    BoostLimiter boost_;

    // Counters. open() does not reset them, as the interface says.
    uint64_t frames_written_ = 0;
    uint64_t frames_accepted_ = 0;
    uint64_t frames_dropped_ = 0;
    std::atomic<uint64_t> underruns_{0};
    uint64_t submitted_frames_ = 0;
    uint32_t queue_peak_frames_ = 0;
    uint32_t queue_low_frames_ = 0xffffffffu;
    uint32_t queue_peak_buffers_ = 0;
};

std::mutex& SdlSink::registry_mu() {
    static std::mutex mu;
    return mu;
}

std::vector<SdlSink*>& SdlSink::registry() {
    static std::vector<SdlSink*> sinks;
    return sinks;
}

SdlSink::SdlSink() {
    std::lock_guard<std::mutex> lk(registry_mu());
    registry().push_back(this);
}

SdlSink::~SdlSink() {
    close();
    std::lock_guard<std::mutex> lk(registry_mu());
    auto& sinks = registry();
    sinks.erase(std::remove(sinks.begin(), sinks.end(), this), sinks.end());
}

void SdlSink::set_suspended(bool suspended) {
    std::lock_guard<std::mutex> lk(mu_);
    if (suspended_ == suspended) return;
    suspended_ = suspended;
    if (!stream_) return;
    if (suspended) {
        SDL_PauseAudioStreamDevice(stream_);
        SDL_ClearAudioStream(stream_);
        resumed_ = false;
        callback_starved_.store(false, std::memory_order_relaxed);
    } else {
        resumed_ = false;   // the next write resumes the device
    }
}

bool SdlSink::ensure_audio_locked() {
    if (!SDL_WasInit(SDL_INIT_AUDIO)) {
        if (!SDL_InitSubSystem(SDL_INIT_AUDIO)) {
            NXLOG_W("audio", "SDL3 audio did not start (%s): no sound", SDL_GetError());
            return false;
        }
        owns_audio_ = true;
    }
    const char* driver = SDL_GetCurrentAudioDriver();
    if (!driver) {
        NXLOG_W("audio", "SDL3 audio has no driver: no sound");
        release_audio_locked();
        return false;
    }
    // The dummy driver is SDL's "there is no device" fallback, and disk writes a file instead of playing. Neither is a sink.
    // Reject both, so auto can fall back to the null sink instead of silently consuming the game's audio.
    if (std::strcmp(driver, "dummy") == 0 || std::strcmp(driver, "disk") == 0) {
        NXLOG_W("audio", "SDL3 audio has no output server (driver %s): no sound", driver);
        release_audio_locked();
        return false;
    }
    return true;
}

void SdlSink::release_audio_locked() {
    if (owns_audio_) {
        owns_audio_ = false;
        SDL_QuitSubSystem(SDL_INIT_AUDIO);
    }
}

void SdlSink::close_device_locked() {
    if (stream_) {
        NXLOG_I("audio", "%s", format_stats(name(), stats_locked()).c_str());
        SDL_SetAudioStreamGetCallback(stream_, nullptr, nullptr);
        SDL_DestroyAudioStream(stream_);   // waits for SDL's audio thread to leave this stream
        stream_ = nullptr;
    }
    resumed_ = false;
    started_.store(false, std::memory_order_relaxed);
    callback_starved_.store(false, std::memory_order_relaxed);
    submitted_frames_ = 0;
    rate_ = channels_ = 0;
    scratch_.clear();
}

bool SdlSink::open_device_locked() {
    close_device_locked();
    if (!ensure_audio_locked()) return false;

    const std::vector<OutputDevice> devices = list_output_devices();
    log_devices(devices);
    if (devices.empty()) {
        NXLOG_W("audio", "sdl: no audio output device: no sound");
        release_audio_locked();
        return false;
    }

    const SDL_AudioDeviceID device = pick_device(devices, config_get_str("audio", "device", "default"));
    follow_default_ = device == SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK;
    opened_default_id_.clear();
    if (follow_default_) {
        const std::wstring def = default_output_id();
        opened_default_id_ = def;
    }

    SDL_AudioSpec want{};
    want.format = SDL_AUDIO_S16;
    want.channels = static_cast<int>(want_channels_);
    want.freq = static_cast<int>(want_rate_);
    stream_ = SDL_OpenAudioDeviceStream(device, &want, &SdlSink::stream_get_callback, this);
    if (!stream_) {
        NXLOG_W("audio", "sdl: no audio output device (SDL_OpenAudioDeviceStream: %s)", SDL_GetError());
        release_audio_locked();
        return false;
    }
    const SDL_AudioDeviceID opened = SDL_GetAudioStreamDevice(stream_);
    if (opened == 0) {
        NXLOG_W("audio", "sdl: the audio stream has no device (%s)", SDL_GetError());
        close_device_locked();
        release_audio_locked();
        return false;
    }
    const char* opened_name = SDL_GetAudioDeviceName(opened);
    SDL_AudioSpec src{}, dst{};
    if (SDL_GetAudioStreamFormat(stream_, &src, &dst)) {
        NXLOG_I("audio", "sdl: opened %u Hz, %u channels on %s (%s); device %d Hz, %d channels", want_rate_, want_channels_,
                opened_name ? opened_name : "an unnamed device", SDL_GetCurrentAudioDriver() ? SDL_GetCurrentAudioDriver() : "?",
                dst.freq, dst.channels);
    } else {
        NXLOG_I("audio", "sdl: opened %u Hz, %u channels on %s, volume %.2f", want_rate_, want_channels_,
                opened_name ? opened_name : "an unnamed device", effective_volume());
    }
    rate_ = want_rate_;
    channels_ = want_channels_;
    scratch_.reserve(static_cast<size_t>(kChunkFrames) * channels_);
    boost_ = BoostLimiter{};
    return true;
}

bool SdlSink::open(uint32_t sample_rate, uint32_t channels) {
    std::lock_guard<std::mutex> lk(mu_);
    want_rate_ = want_channels_ = 0;
    close_device_locked();
    release_audio_locked();

    if (channels != 2 && channels != 6) {
        NXLOG_W("audio", "sdl: %u channels not supported (2 or 6)", channels);
        return false;
    }
    if (sample_rate < 8000 || sample_rate > 192000) {
        NXLOG_W("audio", "sdl: sample rate %u out of range", sample_rate);
        return false;
    }
    want_rate_ = sample_rate;
    want_channels_ = channels;
    if (!open_device_locked()) {
        want_rate_ = want_channels_ = 0;
        return false;
    }
    return true;
}

void SdlSink::close() {
    std::lock_guard<std::mutex> lk(mu_);
    want_rate_ = want_channels_ = 0;
    close_device_locked();
    release_audio_locked();
}

void SdlSink::follow_device_locked() {
    if (want_rate_ == 0 || suspended_) return;
    const uint64_t now = SDL_GetTicks();
    if (now < next_device_check_ms_) return;
    next_device_check_ms_ = now + kDeviceCheckMs;

    const bool lost = !stream_ || SDL_GetAudioStreamDevice(stream_) == 0 ||
                      (resumed_ && SDL_AudioStreamDevicePaused(stream_));
    if (!lost && !follow_default_) return;
    // default_output_id() can initialize and release SDL audio itself; this sink may hold a reference, so that is a no-op.
    const std::wstring def = default_output_id();
    if (def.empty()) return;   // no output device at all: look again in a second
    if (!lost && def == opened_default_id_) return;

    if (now - reopen_window_start_ms_ > kReopenWindowMs) {
        reopen_window_start_ms_ = now;
        reopens_in_window_ = 0;
    }
    if (reopens_in_window_ >= static_cast<int>(kMaxReopens)) {
        if (!reopen_gave_up_) {
            reopen_gave_up_ = true;
            NXLOG_W("audio", "sdl: the output device keeps changing; not opening it again for a while");
        }
        return;
    }
    reopens_in_window_++;
    reopen_gave_up_ = false;
    NXLOG_I("audio", "sdl: %s: opening the output device again",
            lost ? "the output device was lost" : "the default output device changed");
    if (open_device_locked()) {
        resumed_ = false;
        started_.store(false, std::memory_order_relaxed);
        callback_starved_.store(false, std::memory_order_relaxed);
        submitted_frames_ = 0;
    }
}

uint32_t SdlSink::queued_locked() {
    if (!stream_) return 0;
    const int bytes = SDL_GetAudioStreamQueued(stream_);
    if (bytes <= 0) return 0;
    const size_t block = static_cast<size_t>(channels_) * sizeof(int16_t);
    return block ? static_cast<uint32_t>(static_cast<size_t>(bytes) / block) : 0;
}

void SDLCALL SdlSink::stream_get_callback(void* userdata, SDL_AudioStream*, int additional_amount, int) {
    auto* self = static_cast<SdlSink*>(userdata);
    if (self == nullptr || additional_amount <= 0) return;
    if (!self->started_.load(std::memory_order_acquire)) return;
    if (!self->callback_starved_.exchange(true, std::memory_order_acq_rel)) {
        self->underruns_.fetch_add(1, std::memory_order_relaxed);
    }
}

void SdlSink::note_queue_locked(uint32_t frames) {
    if (frames > queue_peak_frames_) queue_peak_frames_ = frames;
    const uint32_t buffers = (frames + kChunkFrames - 1) / kChunkFrames;
    if (buffers > queue_peak_buffers_) queue_peak_buffers_ = buffers;
    if (started_.load(std::memory_order_relaxed) && frames > 0 && submitted_frames_ > rate_ / 2 + frames) {
        if (frames < queue_low_frames_) queue_low_frames_ = frames;
    }
}

uint32_t SdlSink::write(const int16_t* pcm, uint32_t frames) {
    std::lock_guard<std::mutex> lk(mu_);
    if (suspended_) {
        frames_written_ += frames;
        frames_dropped_ += frames;
        return 0;
    }
    follow_device_locked();
    const uint32_t accepted = (pcm && frames) ? submit_locked(pcm, frames) : 0;
    frames_written_ += frames;
    frames_accepted_ += accepted;
    frames_dropped_ += frames - accepted;
    return accepted;
}

uint32_t SdlSink::submit_locked(const int16_t* pcm, uint32_t frames) {
    if (!stream_ || channels_ == 0) return 0;
    const float volume = effective_volume();
    uint32_t accepted = 0;
    while (accepted < frames) {
        const uint32_t queued = queued_locked();
        note_queue_locked(queued);
        if (queued >= kMaxQueuedFrames) break;
        const uint32_t room = kMaxQueuedFrames - queued;
        uint32_t n = std::min(frames - accepted, kChunkFrames);
        n = std::min(n, room);
        if (n == 0) break;

        const int16_t* src = pcm + static_cast<size_t>(accepted) * channels_;
        const int16_t* put = src;
        if (volume != 1.0f) {
            scratch_.resize(static_cast<size_t>(n) * channels_);
            if (volume > 1.0f) {
                std::memcpy(scratch_.data(), src, static_cast<size_t>(n) * channels_ * sizeof(int16_t));
                apply_boost(scratch_.data(), n, channels_, volume, rate_, boost_);
            } else {
                for (size_t i = 0; i < scratch_.size(); i++) {
                    scratch_[i] = static_cast<int16_t>(std::lrint(static_cast<float>(src[i]) * volume));
                }
                boost_.gain = 1.0f;
            }
            put = scratch_.data();
        } else {
            boost_.gain = 1.0f;
        }

        if (!SDL_PutAudioStreamData(stream_, put, static_cast<int>(static_cast<size_t>(n) * channels_ * sizeof(int16_t)))) {
            NXLOG_W("audio", "sdl: the audio stream did not accept frames (%s)", SDL_GetError());
            break;
        }
        // Count what the stream accepted even if the resume below fails: the frames are queued, and the next write retries
        // the resume. Counting them after a failed resume would report queued audio as dropped.
        submitted_frames_ += n;
        accepted += n;
        if (!resumed_) {
            if (!SDL_ResumeAudioStreamDevice(stream_)) {
                NXLOG_W("audio", "sdl: the audio device did not resume (%s)", SDL_GetError());
                break;
            }
            resumed_ = true;
            started_.store(true, std::memory_order_release);
        }
        note_queue_locked(queued_locked());
    }
    if (accepted > 0) callback_starved_.store(false, std::memory_order_release);
    return accepted;
}

uint32_t SdlSink::queued_frames() {
    std::lock_guard<std::mutex> lk(mu_);
    const uint32_t q = queued_locked();
    note_queue_locked(q);
    return q;
}

SinkStats SdlSink::stats_locked() const {
    SinkStats s;
    s.frames_written = frames_written_;
    s.frames_accepted = frames_accepted_;
    s.frames_dropped = frames_dropped_;
    s.underruns = underruns_.load(std::memory_order_relaxed);
    s.queued_peak = queue_peak_buffers_;
    s.queued_peak_frames = queue_peak_frames_;
    s.queued_low_frames = queue_low_frames_ == 0xffffffffu ? 0 : queue_low_frames_;
    s.sample_rate = rate_;
    return s;
}

SinkStats SdlSink::stats() {
    std::lock_guard<std::mutex> lk(mu_);
    return stats_locked();
}

}  // namespace

std::shared_ptr<AudioSink> make_sdl_sink() { return std::make_shared<SdlSink>(); }

void set_sdl_output_suspended(bool suspended) {
    if (g_output_suspended.exchange(suspended) == suspended) return;
    std::lock_guard<std::mutex> lk(SdlSink::registry_mu());
    for (SdlSink* s : SdlSink::registry()) s->set_suspended(suspended);
    NXLOG_I("audio", "sdl: output %s", suspended ? "paused (app in background)" : "resumed (app in foreground)");
}

}  // namespace nxrt::audio
