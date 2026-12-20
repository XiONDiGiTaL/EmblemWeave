# Cinematic Playback Architecture

## Overview

Fire Emblem: Fortune's Weave uses **WebM container with AV1 video** for cinematics. Audio is in separate **Opus files** decoded via the `hwopus` service.

## Container & Codec

| Aspect | Detail |
|--------|--------|
| Container | WebM (Matroska subset) |
| Video Codec | AV1 (AOMedia Video 1) |
| Audio Codec | Opus (separate files) |
| Video Decoder | dav1d (primary, CPU; vendored on Windows, system libdav1d on Linux) / FFmpeg libavcodec (optional, Windows only, D3D11VA hwaccel) |
| Audio Decoder | hwopus service (HLE of `nn::hwopus`) |

## Decoder Pipeline

```
┌─────────────────────────────────────────────────────────────────┐
│                      movie::Extractor (MF)                      │
│  • Parses WebM via Media Foundation (nn::movie::MediaExtractor) │
│  • Track selection: video (kind=0) + audio (kind=1/2)           │
│  • Preroll: waits for first decoded samples from ALL tracks     │
└──────────────────────────┬──────────────────────────────────────┘
                           │
          ┌────────────────┴────────────────┐
          ▼                                 ▼
┌───────────────────────┐         ┌───────────────────────┐
│   Video Decoder       │         │   Audio Decoder       │
│   (movie::VideoDecoder)│         │   (hwopus)           │
│                       │         │                       │
│ • dav1d (4-8 threads) │         │ • Opus decoder (FFmpeg│
│ • Pictures ahead: 30  │         │   shared libraries)   │
│ • Optional late-frame │         │ • 175 Opus files      │
│   skip (movie_clock)  │         │   (BGM/SE/VOICE)      │
│ • GPU fence wait      │         │                       │
└───────────┬───────────┘         └───────────┬───────────┘
            │                                 │
            ▼                                 ▼
    ┌───────────────┐                 ┌───────────────┐
    │ NV12 frames   │                 │ PCM (s16le)   │
    │ → Vulkan tex  │                 │ → AudioRenderer│
    └───────┬───────┘                 └───────────────┘
            │
            ▼
    ┌───────────────┐
    │ Present       │
    │ (Vulkan swap) │
    └───────────────┘
```

## Key Components

### movie_vdec.cpp (Video Decoder)

**Location**: `engine/fefw-recomp/runtime/src/media/movie_vdec.cpp`

**Features**:
- Dual backend: dav1d (default) + FFmpeg (optional on Windows; unavailable on Linux)
- dav1d: `video_decoder_threads` (default half the logical CPUs, clamped to 4-8), `max_frame_delay=1` on this branch, `video_decode_ahead` pictures ahead (30 by default)
- Linux links the distribution's `libdav1d` (x86-64 assembly when the system package provides it); the vendored dav1d 1.5.1 build is used on Windows
- FFmpeg: dynamic DLL loading, D3D11VA hwaccel path
- Frame queue with optional host-clock late-picture skipping (`movie_clock`, default true on this branch)
- GPU fence wait for frame release (`pending_free` + `serial_done`)
- Per-call logging via `video_decoder_log=1`
- A 5 s stats line while a movie plays: packets/pictures/frames, queue depth, late skips, decode time and acquire-gap percentiles

**AV1 Config Parsing (FIXED)**:
```cpp
// WebM AV1CodecConfigurationRecord (variable-length header)
// marker(1) | version(7) | seq_profile(3) | seq_level_idx_0(5) | seq_tier_0(1) 
// | high_bitdepth(1) | twelve_bit(1) | monochrome(1) | chroma_subsampling_x(1)
// | chroma_subsampling_y(1) | chroma_sample_position(2) | reserved(3)
// | initial_presentation_delay_present(1) | [initial_presentation_delay_minus_one(4)]
// | configOBUsLength(16) | [byte_align] | configOBUs...
```

### movie_mf.cpp (Extractor)

**Location**: `engine/fefw-recomp/runtime/src/media/movie_mf.cpp`

**Features**:
- HLE of `movie::Extractor` and `movie::MediaExtractor`
- Media Foundation topology for WebM parsing
- Track selection via `ext_select()` / `ext_select_locked()`
- Preroll synchronization: `ext_preroll()` waits for first samples from ALL selected tracks (2s timeout)
- Seek handling with loop restart optimization
- Per-track queues with timestamps

### hwopus (Audio Decoder) - IMPLEMENTED

**Location**: `engine/fefw-recomp/runtime/src/services/misc.cpp` (lines 36-400, 590-680)

**Implementation**: FFmpeg libavcodec (libopus) via dynamic DLL loading

**Opus Packet Format**:
```
Nintendo 8-byte header: [u32_be payload_size][u32_be final_range]
Opus packet: [TOC][frame(s)...]
```

**Features**:
- Dynamic FFmpeg DLL loading (avcodec-62.dll, avutil-60.dll, swresample-6.dll) following movie_ffmpeg.cpp pattern
- OpusDecoder struct with AVCodecContext, AVFrame, SwrContext
- Nintendo 8-byte header parsing (u32 BE payload size, u32 BE final range)
- Planar float (FLTP) output converted to interleaved int16 PCM
- Fallback to silence on decode failure
- Logs decoder initialization and decode errors

**Opus Files** (175 total, matching movie IDs):
- `BGM_MV00_00.opus` - Background music
- `SE_MV00_00.opus` - Sound effects  
- `VOICE_MV00_00.opus` - Character voices
- etc.

### Synchronization

**Video Clock** (`movie_clock` in `movie_vdec.cpp`):
- Frame presentation time comes from the container/dav1d `timestamp` field; the unit (us, ns or ms) is learned from the spacing.
- On this branch `movie_clock` defaults to `true`. When enabled, a waiting picture is skipped only when the next picture is at least 50 ms overdue against the host clock, and a stall over one second rearms the clock. `movie_clock = 0` turns the skipping off.
- Fortune's Weave's own movie player also paces presentation from the frame timestamp (`kVfTime`).
- The picture-ahead queue (30 pictures by default) hides decode latency.

**Audio Clock** (AudioRenderer):
- Pushes decoded PCM through the host audio sink.
- Video and audio run as separate pipelines; there is no shared host master clock or explicit cross-clock correction.
- No A/V lip-sync or drift measurement has been performed in this investigation on Linux or Windows. Earlier text calling drift a proven known issue overstated the evidence; the residual video-acquire cadence is documented below and in the Issue #177 validation report.

### Linux playback path (Issue #177)

- `recomp/scripts/build_game.sh` configures the native game with `-DNXRT_DAV1D=ON`; `runtime/cmake/media_deps.cmake` links the system `libdav1d` and defines `NXRT_DAV1D_SYSTEM` (the distribution package decides whether x86-64 assembly is present) instead of the Windows-configured vendored copy.
- FFmpeg DLL loading and Media Foundation remain Windows-only (`movie_absent_posix.cpp` answers unavailable on POSIX).
- The Linux banner labels the decoder as `(system library, ...)` and reports the thread priority accurately: the decode worker requests the configured nice value on a best-effort basis, while the system libdav1d task threads keep their default priority because system libdav1d does not call `dav1d_nxrt_thread_hook`. Raising above nice 0 needs `CAP_SYS_NICE` or a negative `RLIMIT_NICE`; a refusal is logged once. On the validation host every `movie-vdec` and `dav1d-worker` thread stayed at nice 0.
- Live validation of the 1440p opening movie on 2026-12-20 held 30 fps with 0 late pictures skipped and 0 audio underruns/dropped. Residual acquire cadence was 16.7/33.3/33.3/50.0 ms repeating across four frames, 129/3164 gaps (4.1%) over 50 ms, histogram bounds p95 <= 50.0 ms and p99 <= 66.7 ms, max 92.3 ms (direct host-clock parsing: p95 49.9 ms, p99 52.3 ms). The historical Windows assembly benchmark had 9.2-11.1% gaps over 50 ms with the same 30 fps and 0 skips, so this run shows no Linux decoder-starvation defect; it is not a claim of perfectly uniform cadence or verified A/V sync. See [ISSUE_177_OBELISK_AND_VIDEO_VALIDATION_REPORT.md](../ISSUE_177_OBELISK_AND_VIDEO_VALIDATION_REPORT.md).

## Configuration

**nxrt.ini** (or `NXRT_*` env vars):
```ini
[media]
movies = host              # Enable host decoder
movie_decoder = dav1d      # dav1d | ffmpeg
movie_hwaccel = 1          # D3D11VA for FFmpeg

[log]
level = debug
video_decoder_log = 1      # Per-call movie decoder logging
```

## Game Data Requirements

**Complete .nup package** (update 131072):
- 252,686 files, 27.7 GB
- Includes all cinematic WebM videos and Opus audio
- RomFS content index: `Fs.bin.zst` (required for validation Ok)

**Folder-based RomFS** (NOT RECOMMENDED):
- Issue #70 showed incomplete folders cause cinematic problems
- Must have exact file count and structure matching .nup

## Shader Cache (Required for Testing)

**Problem**: Title screen renders black without shader cache.

**Solution**:
1. Run game once (generates `shader_cache/programs.bin`)
2. Run `fefw.exe --prepare-shaders` to pre-compile
3. Subsequent runs have no shader compilation stalls

**Files**:
- `shader_cache/programs.bin` - Program list
- `shader_cache/prepare.state` - Preparation status
- `pipeline_cache.bin` - Vulkan pipeline cache

## Debugging

**Enable verbose logging**:
```ini
[log]
level = debug
video_decoder_log = 1
```

**Key log messages**:
```
movie::VideoDecoder on the host: AV1 through dav1d 1.5.5 (system library, 8 threads; decode worker requests above normal priority (best effort), system dav1d task threads keep their default priority, 30 pictures ahead), 24 imports routed
movie: AV1 config: 17 bytes of configOBUs
movie: movie clock: timestamps in ns (picture spacing 34000000)
movie: stats: packets 3258, pictures 3193, frames acquired 3164, released 3160, queue 64 packets (0.4 MiB, max 64), feed waits 3190 (104702.3 ms); decode 4.65 ms per packet (slowest 20.6) over 150, 0 late pictures skipped; frame gaps 33.3 ms mean (p95 <= 50.0, p99 <= 66.7, max 92.3), 129 over 50 ms
```

**Common failures**:
- `Unknown OBU type 0` → AV1 config parsing (FIXED)
- `movie decoder made no progress for 5 s` → Decoder stall (FIXED)
- `preroll: no decoded sample after 2 s` → Track selection or decoder init failure
- Black screen + audio → Missing shader cache

## Performance

**Measured on the Linux validation host** (2560x1440 opening movie, dav1d 1.5.5 system library, 8 threads, 30 pictures ahead):
- Decode: about 4.7-12.3 ms/packet in 5 s windows (mean 7.3 ms/packet), window slowest up to 50.6 ms
- Process CPU during the movie: mean 63.5%, p95 87.2%; GPU busy during the movie: mean 14.9%, p95 19.0% (overall run including post-movie samples: GPU busy mean 21.0%, max 59.0%)
- Movie presentation: 30 fps, 0 late pictures skipped; acquire cadence histogram bounds p95 <= 50.0 ms, p99 <= 66.7 ms (max 92.3 ms)
- Frame budget at 30 fps: 33.3 ms; the picture-ahead queue absorbs decode jitter

**Bottlenecks**:
1. Shader compilation (first run only)
2. Texture upload bandwidth
3. dav1d CPU usage (4-8 threads)
4. Residual 4-vsync cadence gaps (see Linux playback path above); A/V sync is not measured

## Future Improvements

1. **Add A/V clock synchronization** - Master clock with audio as reference
2. **Movie asset validation** - Check for cinematic files in game data validation
3. **Hardware decode** - Enable FFmpeg D3D11VA path for AV1
4. **Shader cache distribution** - Ship pre-compiled cache