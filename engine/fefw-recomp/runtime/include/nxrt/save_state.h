// SPDX-License-Identifier: GPL-3.0-or-later
// Save-state groundwork: the versioned container, five-slot storage, metadata and hotkey configuration.
//
// True mid-execution save states are NOT enabled in this build. The recompiled game runs on native host threads whose continuation
// lives on host call stacks and in host-side sync/graphics/audio objects; the runtime has no stop-the-world quiesce or execution
// resume. capabilities() reports that honestly so the UI, hotkeys and launcher never present a memory dump as a save state.
// The format, storage, scanning, metadata and compatibility checks below are real and tested, so the capture/restore serializer can
// be plugged in once the runtime can freeze and resume execution. See docs/SAVE_STATES.md.
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace nxrt::save_state {

constexpr int kSlotCount = 5;
constexpr uint32_t kSchemaVersion = 1;
constexpr size_t kMaxContainerBytes = 16ull * 1024 * 1024 * 1024;   // 16 GiB guard for read/write

// What this build can actually do. Capture and restore are separate: the UI never implies one while it is unavailable.
struct Capabilities {
    bool capture = false;
    bool restore = false;
    std::string capture_blocker;
    std::string restore_blocker;
};
Capabilities capabilities();

// ---- hotkeys ----------------------------------------------------------------------------------------------------------------
// Modifier bits (independent of SDL so the format and core stay portable); scancode is an SDL scancode, 0 = unbound.
enum ModBits : uint8_t { kModShift = 1, kModCtrl = 2, kModAlt = 4 };
struct Hotkey {
    int scancode = 0;
    uint8_t mods = 0;
    bool operator==(const Hotkey& o) const { return scancode == o.scancode && mods == o.mods; }
    bool bound() const { return scancode != 0; }
};

std::string hotkey_text(const Hotkey& k);                          // "Shift+1", "Ctrl+Keypad 1", "F6", "Shift+F2"
bool parse_hotkey(const std::string& text, Hotkey* out);           // false for empty/unknown names or modifier-only
int scancode_from_name(const std::string& name);                   // 0 when unknown
const char* name_from_scancode(int scancode);                      // nullptr when unknown

struct Settings {
    std::string storage_dir;                                       // empty: default (%APPDATA%\EmblemWeave\SaveStates etc.)
    bool confirm_load = true;                                      // confirmation option for hotkey loads
    Hotkey menu_key;                                               // Save State Manager open/close key (default F6)
    Hotkey save[kSlotCount];
    Hotkey load[kSlotCount];
};
Settings default_settings();
bool parse_settings_text(const std::string& text, Settings* out);  // reads the [save_state] section
std::string settings_text(const Settings& s);                      // canonical settings file contents
bool read_settings_file(const std::string& path, Settings* out);
bool write_settings_file(const std::string& path, const Settings& s, std::string* err = nullptr);

std::string settings_path();                                       // launcher data folder + save_states.ini
std::string default_storage_dir();                                 // launcher data folder + SaveStates
std::string resolve_storage_dir(const Settings& s);                // env NXRT_SAVE_STATE_DIR > s.storage_dir > [save_state] storage_dir > default
std::string resolve_storage_dir();
Settings load_settings();
bool save_settings(const Settings& s, std::string* err = nullptr);
Settings active_settings();                                        // settings the hotkey path uses (kept in sync by set_active_settings)
void set_active_settings(const Settings& s);
uint64_t settings_generation();                                    // increments when active settings change (rebind, reset)

struct Conflict {
    bool conflict = false;
    std::string with;                                              // what owns the combination
};
Conflict find_conflict(const Settings& s, const Hotkey& k, const std::string& own_action);
std::string action_label(const std::string& action);               // "manager", "save_1" .. "save_5", "load_1" .. "load_5"
bool action_from_label(const std::string& action, std::string* normalized);
Hotkey get_hotkey(const Settings& s, const std::string& action);
bool set_hotkey(Settings* s, const std::string& action, const Hotkey& k, std::string* err);
void reset_hotkeys(Settings* s);                                   // back to factory hotkeys (keeps storage_dir and confirm_load)

// Rebinding capture: while active, the play event loop sends the next physical key press here and keeps it from the game and ImGui.
void begin_rebind(const std::string& action);
bool rebind_active();
std::string rebind_action();
void cancel_rebind();
bool capture_rebind_key(int scancode, uint8_t mods);               // true when the key was consumed by the capture
// Result of the last rebind attempt for the manager's status line.
bool last_rebind_result(bool* ok, std::string* message);

// Hotkey matching for a physical key edge while the overlay is closed. `down` false consumes the matching release without acting.
// Key repeats are consumed but never fire. Returns true when the key belongs to a save-state hotkey and must not reach the game.
bool handle_key_event(int scancode, uint8_t mods, bool down, bool repeat, bool overlay_blocked);

// ---- slots and metadata -----------------------------------------------------------------------------------------------------
enum class Status {
    Empty,            // no slot folder or no files
    Ok,               // state container + metadata + screenshot pass validation
    MissingMetadata,  // files exist but metadata.json is absent
    MissingScreenshot,// state is valid but screenshot.png is absent
    Corrupted,        // checksum/JSON/container failure
    Incompatible,     // schema/version mismatch
    Incomplete,       // state.ewstate absent or marked capture_complete=false
};
const char* status_text(Status s);

struct SlotInfo {
    int slot = 0;
    Status status = Status::Empty;
    std::string name;
    std::string saved_at;              // ISO-8601 local timestamp string
    std::string last_loaded;
    double playtime_seconds = 0.0;
    std::string scene;                 // chapter/scene identifier when available
    std::string game_build;
    std::string runtime_version;
    std::string mod_fingerprint;
    uint64_t captured_frame = 0;
    uint64_t state_bytes = 0;
    uint64_t screenshot_bytes = 0;
    int screenshot_w = 0, screenshot_h = 0;
    std::string checksum;              // "fnv1a64:..."
    std::string detail;                // why a slot is not Ok
    bool capture_complete = false;
    std::string blocker;               // capture blocker stored with an incomplete state
    std::string state_path, screenshot_path, thumbnail_path, metadata_path;
};

std::string slot_dir(const std::string& storage_dir, int slot);
SlotInfo scan_slot(const std::string& storage_dir, int slot);
std::vector<SlotInfo> scan_slots(const std::string& storage_dir, int count = kSlotCount);
bool rename_slot(const std::string& storage_dir, int slot, const std::string& new_name, std::string* err = nullptr);
bool delete_slot(const std::string& storage_dir, int slot, std::string* err = nullptr);

// Metadata JSON is a flat object. These helpers are shared by tests, future capture and rename (which rewrites it).
std::string metadata_json(const SlotInfo& info);
bool parse_metadata_json(const std::string& json, SlotInfo* info, std::string* err = nullptr);

// ---- versioned container format ---------------------------------------------------------------------------------------------
// "EWSTATE1" | u32 schema | u32 section_count | [u8 tag_len | tag | u64 data_len]... | u64 checksum | payload bytes
// Checksum is FNV-1a 64 over the concatenated section payloads (integrity only; compatibility is checked separately).
struct Section {
    std::string tag;
    std::vector<uint8_t> bytes;
};
enum class ContainerError { None, Io, BadMagic, UnsupportedSchema, Truncated, Corrupt, TooLarge, TooManySections };
uint64_t checksum_bytes(const void* data, size_t size);
bool write_container(const std::string& path, const std::vector<Section>& sections, std::string* err = nullptr);
bool read_container(const std::string& path, std::vector<Section>* sections, std::string* err = nullptr, ContainerError* kind = nullptr);
bool write_atomic(const std::string& path, const void* data, size_t size, std::string* err = nullptr);
std::string iso8601_now();

}  // namespace nxrt::save_state
