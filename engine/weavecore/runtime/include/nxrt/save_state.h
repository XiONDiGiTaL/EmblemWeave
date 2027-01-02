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
#include <functional>
#include <memory>
#include <string>
#include <vector>

#include "nxrt/execution.h"

namespace nxrt::save_state {

constexpr int kSlotCount = 5;
constexpr uint32_t kSchemaVersion = 1;
constexpr size_t kMaxContainerBytes = 16ull * 1024 * 1024 * 1024;   // 16 GiB guard for read/write
constexpr const char* kManifestTag = "manifest";                 // the one section every state must have
constexpr uint32_t kManifestFormat = 1;                           // manifest layout (EWMF) version
constexpr uint32_t kSnapshotAbi = 1;                              // snapshot semantics this runtime implements

// What this build can actually do. Capture and restore are separate: the UI never implies one while it is unavailable.
struct Capabilities {
    bool capture = false;
    bool restore = false;
    std::string capture_blocker;
    std::string restore_blocker;
};
Capabilities capabilities();

// ---- subsystem capability matrix --------------------------------------------------------------------------------------------
// The classification the audit uses for every piece of runtime state (docs/SAVE_STATES.md). It is the machine-readable source
// for the documented matrix; restorable_today is true only for a subsystem that a working capture/restore path handles now.
enum class StateClass : uint8_t {
    DirectlySerializable = 1,    // plain data, once every writer is stopped
    Reconstructible = 2,         // rebuilt from other captured data or the live device
    QuiesceRequired = 3,         // needs the owning subsystem drained and synchronized
    ReinitRequired = 4,          // device/process-lifetime objects, rebuilt after restore
    Unsupported = 5,             // unsafe or impossible to restore with the current architecture
};
struct SubsystemState {
    const char* id;
    const char* name;
    StateClass cls;
    bool restorable_today;
    const char* implementation;  // where the state lives: files and functions, or "none"
    const char* note;
};
const char* state_class_text(StateClass c);               // "1 direct", "2 reconstructible", ...
const std::vector<SubsystemState>& subsystem_matrix();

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

// ---- transactional slot writes (the storage layer the future capture path commits through) -----------------------------------
// A complete slot payload is committed as one folder transaction: the files are written into a staging folder beside the slot,
// verified, then swapped in with two same-volume directory renames. A failure or interruption leaves the previous slot intact.
// recover_slots() repairs an interrupted swap (restoring slotN.old-* when slotN is missing), removes slotN.old-* left beside a
// committed slot, and removes stale slotN.tmp-* folders whose owning process is gone. These functions never capture runtime state.
struct SlotWrite {
    std::vector<Section> sections;        // written as state.ewstate
    std::vector<uint8_t> screenshot_png;  // PNG bytes written as screenshot.png
    SlotInfo metadata;                    // name/time/game fields; slot is forced and capture_complete is set on commit
};
bool commit_slot(const std::string& storage_dir, int slot, const SlotWrite& payload, std::string* err = nullptr);
// Returns the number of folders repaired or removed in *changed when not null. Stops at the first error and reports the slot.
bool recover_slots(const std::string& storage_dir, int count = kSlotCount, int* changed = nullptr, std::string* err = nullptr);

// ---- snapshot manifest and compatibility validation -------------------------------------------------------------------------
// The manifest is a required container section (tag "manifest", bytes starting with "EWMF"). It names the runtime, game
// executable identity, platform, mod set and semantic features a state needs, and declares every other section as required or
// optional with its size and checksum. Integrity (checksums) and compatibility (this section) are checked separately: a valid
// container is not a loadable state. Layout: docs/SAVE_STATES.md, "Snapshot format".
struct ManifestSection {
    std::string tag;
    bool required = true;     // unknown required section: refuse; unknown optional section: ignore
    uint64_t size = 0;
    uint64_t checksum = 0;    // FNV-1a 64 of the section bytes
};
struct Manifest {
    uint32_t format_version = kManifestFormat;
    uint32_t runtime_abi = kSnapshotAbi;
    std::string runtime_version;   // host id + build commit (non-empty)
    std::string game_id;           // nxrt::game::Info::id, e.g. "fortunesweave" (non-empty)
    std::string game_build;        // executable/build identity of the game data (non-empty when a real identity exists)
    std::string platform;          // "windows-x64", "linux-x86_64", ...
    std::string mod_fingerprint;   // loaded mods, in load order ("mods:none" when none)
    uint64_t captured_frame = 0;
    uint64_t captured_tick = 0;    // runtime tick at the capture point
    bool capture_complete = false; // false: a partial capture; never loadable
    std::vector<std::string> required_features;   // semantic features a reader must implement
    std::vector<ManifestSection> sections;        // every non-manifest section, with integrity data
};
bool encode_manifest(const Manifest& m, std::vector<uint8_t>* out, std::string* err = nullptr);
bool decode_manifest(const std::vector<uint8_t>& bytes, Manifest* out, std::string* err = nullptr);

// What a reader can load. current_support() fills game_build from game_identity::current() (the NSO build ID, or a labeled
// exefs fingerprint, or empty when unknown) and mod_fingerprint from the pending enabled mod set in load order. An empty
// game_build means unknown and is refused by validate_snapshot (Reject::GameBuildUnknown); it never proves compatibility.
struct ReaderSupport {
    uint32_t runtime_abi = kSnapshotAbi;
    std::string runtime_version;
    std::string game_id;
    std::string game_build;
    std::string platform;
    std::string mod_fingerprint;
    std::vector<std::string> features;           // features this reader implements
    std::vector<std::string> known_sections;     // section tags this reader can decode
    std::vector<std::string> required_sections;  // section tags a load needs from the container
};
ReaderSupport current_support();

enum class Reject {
    None,
    EmptySlot,                  // validate_slot_state: no slot folder or files
    InvalidContainer,           // validate_slot_state: state file unreadable, truncated, wrong schema or bad checksum
    MissingManifest,            // no "manifest" section
    BadManifest,                // two manifests, not EWMF, malformed, missing identity text, or duplicate section tags
    UnsupportedManifest,        // manifest format newer or unknown
    UnlistedSection,            // container has a section the manifest does not declare
    IncompleteCapture,          // capture_complete is false
    UnsupportedPlatform,
    RuntimeAbiMismatch,
    RuntimeVersionMismatch,
    GameMismatch,               // game id or executable identity differs
    GameBuildUnknown,           // reader has no game build identity; unknown is not compatible
    ModMismatch,
    MissingRequiredFeature,     // manifest needs a semantic feature the reader does not implement
    UnsupportedRequiredSection, // manifest marks a section required that the reader does not know
    MissingRequiredSection,     // a section required by the manifest, or needed by the reader, is absent
    SectionMismatch,            // declared section size or checksum differs from the bytes
};
struct Validation {
    Reject code = Reject::None;
    std::string reason;         // one readable sentence
    bool ok() const { return code == Reject::None; }
};
const char* reject_text(Reject r);
// Checks, in this order: manifest section (present once, EWMF, format, decodable), section table (duplicate tags, sections not
// declared by the manifest), capture_complete, platform, runtime ABI and version, game id and build (an empty reader
// game_build is GameBuildUnknown, never a pass), mods (a changed mod fingerprint rejects; there is no override path here),
// required features, section contract (unknown required, required present, size/checksum), reader-required sections. Unknown
// optional sections are allowed when omitted and are integrity-checked but never interpreted when present.
Validation validate_snapshot(const std::vector<Section>& sections, const ReaderSupport& reader);

// Slot-level gate for a future loader: scans the slot, reads state.ewstate and runs validate_snapshot. It never changes the
// slot and says nothing about screenshots or metadata; a non-Ok result must refuse the load. capture/restore stay disabled.
struct SlotValidation {
    SlotInfo slot;
    Validation state;
    bool ok() const { return state.ok(); }
};
SlotValidation validate_slot_state(const std::string& storage_dir, int slot, const ReaderSupport& reader);

// ---- snapshot coordinator (framework for the future capture/restore path) ---------------------------------------------------
// The coordinator owns subsystem ordering, versioned subsystem chunks, the execution barrier, validation before mutation,
// busy rejection and rollback of a failed restore. It does not capture live runtime state by itself: every subsystem and a
// stop-the-world ExecutionBarrier must be registered first. The runtime has neither yet, so capabilities() stays false and no
// production path calls this class; the framework is real and tested so the checkpoint work can use one serializer.
enum class CoordinatorError {
    None,
    Busy,
    InvalidRegistry,
    QuiesceFailed,
    CaptureFailed,
    ValidationFailed,
    MissingSubsystem,
    UnsupportedSubsystemVersion,
    CorruptSubsystem,
    RestoreFailed,
    RollbackFailed,
    CommitFailed,
    QuiesceBusy,
    QuiesceTimedOut,
    QuiesceUnsafe,
    QuiesceShuttingDown,
    QuiesceUnavailable,
};
const char* coordinator_error_text(CoordinatorError e);

// Runtime-owned execution barrier. quiesce() must park every guest thread and host worker at a safe point, or return false
// with a reason; resume() releases them. quiesce_outcome() supplies the detailed status a runtime barrier reports; the default
// maps the legacy bool interface to Unknown (coordinator QuiesceFailed) so existing barrier implementations stay valid.
struct ExecutionBarrier {
    virtual bool quiesce(std::string* err) = 0;
    virtual execution::BarrierOutcome quiesce_outcome(std::string* err) {
        execution::BarrierOutcome outcome;
        std::string why;
        const bool ok = quiesce(&why);
        outcome.status = ok ? execution::BarrierStatus::Quiesced : execution::BarrierStatus::Unknown;
        outcome.reason = why;
        if (err) *err = why;
        return outcome;
    }
    virtual void resume() = 0;
    virtual ~ExecutionBarrier() = default;
};

// Each subsystem payload is stored as "EWSC" | u32 version (little-endian) | payload bytes. The section tag names the
// subsystem, the manifest records length and checksum, and the chunk version rejects payloads newer than this reader.
bool encode_subsystem_chunk(uint32_t version, const std::vector<uint8_t>& payload, std::vector<uint8_t>* out,
                            std::string* err = nullptr);
bool decode_subsystem_chunk(const std::vector<uint8_t>& bytes, uint32_t expected_version, std::vector<uint8_t>* payload,
                            CoordinatorError* kind = nullptr, std::string* err = nullptr);
std::string subsystem_feature(const std::string& id, uint32_t version);   // "subsystem.<id>.v<version>"

struct SnapshotSubsystem {
    std::string id;                         // section tag: 1..32 bytes, not "manifest"
    std::string name;                       // readable name for errors (id when empty)
    uint32_t version = 1;                   // payload version; 0 is invalid
    std::vector<std::string> dependencies;  // subsystem ids that capture and restore before this one
    // Both callbacks run while the ExecutionBarrier is quiesced. capture must only read live state; restore must return false
    // on failure and must be safe to call again with the pre-restore payload during rollback.
    std::function<bool(std::vector<uint8_t>* payload, std::string* err)> capture;
    std::function<bool(const std::vector<uint8_t>& payload, std::string* err)> restore;
};

// Identity fields for a new snapshot manifest (the values a ReaderSupport compares against).
struct CaptureSpec {
    uint32_t runtime_abi = kSnapshotAbi;
    std::string runtime_version;
    std::string game_id;
    std::string game_build;
    std::string platform;
    std::string mod_fingerprint;
    uint64_t captured_frame = 0;
    uint64_t captured_tick = 0;
    std::vector<std::string> extra_required_features;
};

// Runtime-owned barrier and subsystem registration for the restricted checkpoint path (guest memory + execution contexts).
// Registration is real, but it does not imply full save-state capability: GPU/audio/filesystem state and legacy modules are
// not covered, so capabilities() stays false until the remaining phases are complete.
class SnapshotCoordinator;
std::unique_ptr<ExecutionBarrier> make_runtime_execution_barrier();
bool register_runtime_checkpoint_subsystems(SnapshotCoordinator& coordinator, std::string* err = nullptr);

class SnapshotCoordinator {
public:
    SnapshotCoordinator();
    ~SnapshotCoordinator();
    SnapshotCoordinator(const SnapshotCoordinator&) = delete;
    SnapshotCoordinator& operator=(const SnapshotCoordinator&) = delete;
    SnapshotCoordinator(SnapshotCoordinator&&) noexcept;
    SnapshotCoordinator& operator=(SnapshotCoordinator&&) noexcept;

    // Registration fails while another operation is running, for duplicate/invalid ids, version 0, or missing callbacks.
    bool add_subsystem(SnapshotSubsystem subsystem, std::string* err = nullptr);
    // Dependency order, dependencies first, used for both capture and restore. Fails on unknown dependencies or cycles.
    bool capture_order(std::vector<std::string>* order, std::string* err = nullptr) const;
    bool restore_order(std::vector<std::string>* order, std::string* err = nullptr) const;
    bool busy() const;

    // Captures all registered subsystems while `barrier` is quiesced. No file is written and the barrier resumes on every
    // return path. Sections are [manifest, subsystem chunks in dependency order]; `manifest` is returned when non-null.
    bool capture(ExecutionBarrier& barrier, const CaptureSpec& spec, std::vector<Section>* sections,
                 Manifest* manifest = nullptr, std::string* err = nullptr, CoordinatorError* kind = nullptr);

    // Validates the sections and decodes every subsystem chunk before quiescing or mutating anything. A failure inside a
    // restore callback rolls back every touched subsystem (including the failing one) to its pre-restore payload.
    bool restore(ExecutionBarrier& barrier, const std::vector<Section>& sections, const ReaderSupport& reader,
                 std::string* err = nullptr, CoordinatorError* kind = nullptr);

    // capture -> validate against reader -> commit_slot (transactional replace); the old slot stays intact on any failure.
    // `slot_payload.sections` is replaced by the captured sections; metadata and screenshot come from slot_payload.
    bool capture_slot(ExecutionBarrier& barrier, const std::string& storage_dir, int slot, const CaptureSpec& spec,
                      const ReaderSupport& reader, const SlotWrite& slot_payload,
                      std::string* err = nullptr, CoordinatorError* kind = nullptr);
    // Validates the slot state first, then restores it; the slot is never modified.
    bool restore_slot(ExecutionBarrier& barrier, const std::string& storage_dir, int slot, const ReaderSupport& reader,
                      std::string* err = nullptr, CoordinatorError* kind = nullptr);

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

}  // namespace nxrt::save_state
