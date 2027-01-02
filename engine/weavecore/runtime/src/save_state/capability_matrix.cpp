// SPDX-License-Identifier: GPL-3.0-or-later
// Save-state capability matrix (nxrt/save_state.h): the classification of every runtime state piece that an audit or a future
// capture/restore coordinator needs. The rows are the single source of truth for docs/SAVE_STATES.md, section 2.
#include "nxrt/save_state.h"

namespace nxrt::save_state {

const char* state_class_text(StateClass c) {
    switch (c) {
        case StateClass::DirectlySerializable: return "1 direct";
        case StateClass::Reconstructible: return "2 reconstructible";
        case StateClass::QuiesceRequired: return "3 quiesce required";
        case StateClass::ReinitRequired: return "4 reinit required";
        case StateClass::Unsupported: return "5 unsupported";
    }
    return "unknown";
}

const std::vector<SubsystemState>& subsystem_matrix() {
    // implementation names the files and functions that own the state. No row is restorable today: capture and restore are
    // disabled until a capture path and a restore path both exist.
    static const std::vector<SubsystemState> rows = {
        {"guest.memory", "Guest memory regions and mappings", StateClass::DirectlySerializable, false,
         "src/mem/memory.cpp; src/kernel/svc_memory.cpp",
         "Identity-mapped main image, heap section and alias views, stack and kernel regions; needs all writers stopped and alias pages recorded once"},
        {"guest.context", "Per-thread guest registers (KThread::ctx)", StateClass::DirectlySerializable, false,
         "include/nxrt/kernel.h; src/kernel/thread.cpp host_thread_main",
         "Plain Ctx per thread (x/v registers, NZCV, TLS, exclusive monitor); only meaningful when the thread is frozen at a known point"},
        {"guest.threads", "Guest thread objects, TLS, stacks and priorities", StateClass::DirectlySerializable, false,
         "src/kernel/thread.cpp thread_create; src/kernel/svc_thread.cpp",
         "Names, priorities, core masks, entry arguments, TLS blocks and guest stack ranges live in KThread and guest memory"},
        {"guest.modules", "Loaded module list, bases and executable identity", StateClass::DirectlySerializable, false,
         "game-build/weavecore/src/weavecore_main.cpp; src/loader/module.cpp",
         "Module names, bases and NxModule ABI are known; an ExeFS build identity hash is not computed or stored yet"},
        {"runtime.config", "Runtime configuration and loaded mod list", StateClass::DirectlySerializable, false,
         "src/diag/config.cpp; src/services/mods_dll.cpp; src/services/mod_info.cpp",
         "Resolved config values and the deterministic mod order are readable; mod_fingerprint() publishes an FNV-1a identity of enabled mods in load order (folder, manifest/plugin, code libraries/sites, RomFS path/size tree) for the snapshot gate. Disabled mods do not contribute"},
        {"game.metadata", "Scene, chapter, map, playtime and frame number", StateClass::DirectlySerializable, false,
         "games/fortunesweave/*.cpp (no scene/playtime publication path yet)",
         "Needs a game hook that publishes a stable scene id and session playtime; current slot metadata fields are never filled by capture"},
        {"thread.host_stacks", "Native host stacks and lifted-call continuations", StateClass::Unsupported, false,
         "src/kernel/thread.cpp host_thread_main; src/platform/win32/platform_win32.cpp thread_start; src/platform/posix/platform_posix.cpp thread_start",
         "Lifted C++ calls nest on 64 MiB host stacks (128 MiB main) with return addresses and locals; a Ctx copy cannot rebuild them"},
        {"thread.sync", "Kernel wait state, events, mutex words and handle table", StateClass::QuiesceRequired, false,
         "src/kernel/kernel_sync.cpp; src/kernel/handles.cpp; include/nxrt/kernel.h",
         "Waiters sit on host condition variables and mutexes with guest-memory words; a stop-the-world barrier must park every waiter and rebuild host waits"},
        {"time.clocks", "System tick, timers, sleeps and frame limiter", StateClass::QuiesceRequired, false,
         "src/kernel/time.cpp system_tick; src/kernel/kernel_sync.cpp block_on_wake; src/gfx/frame_limiter.cpp",
         "Monotonic host clock feeds the guest tick; pending sleeps and pacing must be rebased against the captured tick"},
        {"input.state", "Input devices, held buttons and pending events", StateClass::Reconstructible, false,
         "src/services/hid.cpp; src/gfx/input.cpp; src/gfx/play/play.cpp PlaySource",
         "Pad and keyboard state is sampled from live devices at 200 Hz; transient edges are dropped at the capture boundary and held state is re-read"},
        {"gpu.device", "Vulkan device, queues, swapchain and in-flight command buffers", StateClass::ReinitRequired, false,
         "src/gfx/vk_device.cpp; src/gfx/vk_renderer.cpp; src/gfx/nvn/nvn_gpu.cpp",
         "Device-lifetime handles and submitted work cannot be copied; the capture must drain them and the restore creates a new device, queues and swapchain"},
        {"gpu.nvn_objects", "NVN objects, textures, buffers, programs and pipelines", StateClass::ReinitRequired, false,
         "src/gfx/nvn/nvn_objects.cpp; nvn_cmd_handles.cpp; nvn_gpu_texture.cpp; nvn_pipeline.cpp; nvn_shaders.cpp",
         "Guest-visible NVN objects reference host Vulkan pools and caches; definitions and pool bytes must be replayed after restore; shader, pipeline and prewarm caches are rebuildable"},
        {"gpu.submission", "NVN command queue, replay worker and render thread", StateClass::QuiesceRequired, false,
         "src/gfx/nvn/nvn_cmdq.cpp worker_main; src/gfx/nvn/nvn_gpu.cpp render thread; nvn_replay.cpp",
         "The cmdq worker and the single present/render thread must drain before capture; their queues are host memory"},
        {"audio.state", "Audio renderers, voices, wave buffers and playback position", StateClass::ReinitRequired, false,
         "src/services/audio.cpp; src/services/audren/; src/services/audio_sink.cpp; audio_xaudio2.cpp; audio_sdl.cpp",
         "Wave buffers live in guest memory, but audio renderer objects, DSP threads and the host device do not survive; playback resumes approximately after rebuild"},
        {"fs.handles", "Open files, save volume and save journal", StateClass::QuiesceRequired, false,
         "src/services/fs.cpp; src/services/fs_volume.cpp",
         "Handle objects are service state; pending I/O must finish, files reopen by path, and the copy-on-write save journal must be consistent on disk"},
        {"io.streaming", "Texture preparation, shader compile, preload pack and prewarm workers", StateClass::QuiesceRequired, false,
         "src/gfx/nvn/nvn_texprep.cpp; nvn_prewarm.cpp; nvn_shaders.cpp pack_build",
         "Background queues and caches must drain; pending work is dropped or re-queued after restore, never serialized"},
        {"mods.hooks", "Code mods (DLL), hook chains and NXP/Trinity plugins", StateClass::Unsupported, false,
         "src/services/mods_dll.cpp; mod_nxp_host.cpp; src/core/hooks.cpp",
         "Hook registrations follow the deterministic load order, but native plugin objects, heaps and captured interfaces live in host memory and cannot be copied"},
        {"runtime.globals", "Host statics, allocator, C++ runtime and TLS", StateClass::Unsupported, false,
         "src/** (host static and thread-local storage)",
         "Process-lifetime C++ objects, allocator state and host TLS are not guest memory; only a fresh process with rebuilt subsystems is safe"},
        {"presentation.overlay", "F1 overlay, Save State Manager and ImGui state", StateClass::ReinitRequired, false,
         "src/gfx/overlay.cpp; src/gfx/play/play_save_state_ui.cpp; src/gfx/ui_theme.cpp",
         "UI state is host-only and recreated after restore; capture screenshots need an overlay-free frame readback"},
    };
    return rows;
}

}  // namespace nxrt::save_state
