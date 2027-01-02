// SPDX-License-Identifier: GPL-3.0-or-later
// Save-state groundwork: container format, checksums, metadata, five-slot storage, hotkey parsing/conflicts, and the manager UI
// rendering honestly with capture/restore blockers.
#include <algorithm>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <new>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include "gfx_test_util.h"
#include "test_framework.h"

#include "imgui.h"
#include "imgui_internal.h"
#include "nxrt/gfx.h"
#include "nxrt/input.h"
#include "nxrt/overlay.h"
#include "nxrt/game_identity.h"
#include "nxrt/save_state.h"
#include "play/play_save_state_ui.h"

NXTEST_GROUP(save_state)

// test_framework.h has CHECK/REQUIRE but not the message/equality required variants used by the coordinator tests.
#define REQUIRE_MSG(cond, msg)                                                        \
    do {                                                                              \
        if (!(cond)) {                                                                \
            ::nxtest::fail(__FILE__, __LINE__, #cond, (msg));                         \
            return;                                                                   \
        }                                                                             \
    } while (0)
#define REQUIRE_EQ(a, b)                                                              \
    do {                                                                              \
        auto&& nx_a = (a);                                                            \
        auto&& nx_b = (b);                                                            \
        if (!(nx_a == nx_b)) {                                                        \
            ::nxtest::fail(__FILE__, __LINE__, #a " == " #b,                          \
                           "left " + ::nxtest::to_s(nx_a) + ", right " + ::nxtest::to_s(nx_b)); \
            return;                                                                   \
        }                                                                             \
    } while (0)

using namespace gfxtest;

namespace {

namespace ss = nxrt::save_state;
namespace fs = std::filesystem;

struct TempDir {
    fs::path path;
    explicit TempDir(const char* name) {
        const auto tick = std::chrono::steady_clock::now().time_since_epoch().count();
        path = fs::temp_directory_path() / (std::string("ew_save_state_test_") + name + "_" + std::to_string(tick));
        std::error_code ec;
        fs::remove_all(path, ec);
        fs::create_directories(path, ec);
    }
    ~TempDir() {
        std::error_code ec;
        fs::remove_all(path, ec);
    }
    std::string str() const {
        const std::u8string u = path.u8string();
        return std::string(u.begin(), u.end());
    }
};

std::string u8(const fs::path& p) {
    const std::u8string s = p.u8string();
    return std::string(s.begin(), s.end());
}

void write_file(const fs::path& p, const std::string& text) {
    std::error_code ec;
    fs::create_directories(p.parent_path(), ec);
    std::string err;
    REQUIRE(ss::write_atomic(u8(p), text.data(), text.size(), &err));
}

ss::SlotInfo info_for(int slot, const std::string& name) {
    ss::SlotInfo i;
    i.slot = slot;
    i.name = name;
    i.saved_at = "2026-12-27T12:34:56";
    i.last_loaded = "2026-12-26T08:00:00";
    i.playtime_seconds = 3725.5;
    i.scene = "Chapter 7 - \"Ashfield\"\nNorth gate";
    i.game_build = "fortunesweave-1.0.0+abc123";
    i.runtime_version = "0.1.48";
    i.mod_fingerprint = "mods:none";
    i.captured_frame = 4242;
    i.screenshot_w = 32;
    i.screenshot_h = 18;
    i.checksum = "fnv1a64:0123456789abcdef";
    i.capture_complete = true;
    i.status = ss::Status::Ok;
    return i;
}

void build_slot(const fs::path& root, const ss::SlotInfo& base, size_t memory_bytes = 4096, bool write_meta = true, bool write_shot = true,
                bool capture_complete = true) {
    ss::SlotInfo i = base;
    i.capture_complete = capture_complete;
    const fs::path dir = root / ("slot" + std::to_string(i.slot));
    std::error_code ec;
    fs::create_directories(dir, ec);
    const fs::path state = dir / "state.ewstate";
    std::vector<ss::Section> sections;
    sections.push_back({"header", {1, 2, 3, 4}});
    sections.push_back({"guest.memory", std::vector<uint8_t>(memory_bytes, 0xA5)});
    sections.push_back({"contexts", {7, 7, 7}});
    std::string err;
    REQUIRE(ss::write_container(u8(state), sections, &err));
    i.state_bytes = fs::file_size(state, ec);
    const fs::path shot = dir / "screenshot.png";
    if (write_shot) {
        std::vector<uint8_t> px(32 * 18 * 4);
        for (size_t p = 0; p < px.size(); p += 4) {
            px[p] = static_cast<uint8_t>((p / 4) % 255);
            px[p + 1] = 0x80;
            px[p + 2] = 0x20;
            px[p + 3] = 255;
        }
        REQUIRE(nxrt::gfx::save_png_rgba(u8(shot), px.data(), 32, 18));
        i.screenshot_bytes = fs::file_size(shot, ec);
    }
    if (write_meta) {
        const fs::path meta = dir / "metadata.json";
        const std::string json = ss::metadata_json(i);
        write_file(meta, json);
    }
}

void set_env(const char* name, const std::string& value) {
#ifdef _WIN32
    _putenv_s(name, value.c_str());
#else
    setenv(name, value.c_str(), 1);
#endif
}

void clear_env(const char* name) {
#ifdef _WIN32
    _putenv_s(name, "");
#else
    unsetenv(name);
#endif
}

}  // namespace

NXTEST(capabilities_refuse_capture_and_restore_with_reasons) {
    const ss::Capabilities cap = ss::capabilities();
    CHECK(!cap.capture);
    CHECK(!cap.restore);
    CHECK(cap.capture_blocker.find("host") != std::string::npos);
    CHECK(cap.restore_blocker.find("restore") != std::string::npos || cap.restore_blocker.find("Restore") != std::string::npos);
    CHECK(ss::kSlotCount == 5);
    CHECK(ss::kSchemaVersion == 1);
}

NXTEST(default_hotkeys_and_text_round_trip) {
    const ss::Settings d = ss::default_settings();
    CHECK(d.menu_key.scancode == 63);   // F6, unused
    CHECK(d.confirm_load);
    for (int i = 0; i < ss::kSlotCount; ++i) {
        CHECK(d.save[i].scancode == 30 + i);
        CHECK(d.save[i].mods == ss::kModShift);
        CHECK(d.load[i].mods == ss::kModCtrl);
        const ss::Hotkey round = [&] {
            ss::Hotkey h;
            CHECK(ss::parse_hotkey(ss::hotkey_text(d.save[i]), &h));
            return h;
        }();
        CHECK(round == d.save[i]);
    }
    CHECK(ss::hotkey_text(d.save[0]) == "Shift+1");
    CHECK(ss::hotkey_text(d.load[4]) == "Ctrl+5");
    CHECK(ss::hotkey_text(d.menu_key) == "F6");
}

NXTEST(hotkey_parser_supports_functions_keypad_and_modifiers) {
    ss::Hotkey h;
    REQUIRE(ss::parse_hotkey("Shift+F2", &h));
    CHECK(h.scancode == 59);
    CHECK(h.mods == ss::kModShift);
    REQUIRE(ss::parse_hotkey("Ctrl+Keypad 5", &h));
    CHECK(h.scancode == 93);
    CHECK(h.mods == ss::kModCtrl);
    REQUIRE(ss::parse_hotkey("Ctrl+Alt+Shift+Keypad +", &h));
    CHECK(h.scancode == 87);
    CHECK(h.mods == (ss::kModShift | ss::kModCtrl | ss::kModAlt));
    REQUIRE(ss::parse_hotkey("F8", &h));
    CHECK(h.scancode == 65);
    CHECK(h.mods == 0);
    REQUIRE(ss::parse_hotkey("Unbound", &h));
    CHECK(!h.bound());
    CHECK(!ss::parse_hotkey("Shift+NotAKey", &h));
    CHECK(ss::parse_hotkey("", &h));
    CHECK(!h.bound());
    const ss::Hotkey scan{404, 0};
    CHECK(ss::hotkey_text(scan) == "Scan404");
    REQUIRE(ss::parse_hotkey("Scan404", &h));
    CHECK(h.scancode == 404);
}

NXTEST(conflict_detection_covers_reserved_keys_and_other_actions) {
    const ss::Settings d = ss::default_settings();
    auto conflict = [&](const ss::Hotkey& k, const char* own) { return ss::find_conflict(d, k, own).conflict; };
    CHECK(conflict({58, 0}, "menu"));          // F1 overlay
    CHECK(conflict({59, 0}, "save_1"));        // F2 fps
    CHECK(conflict({67, 0}, "load_1"));        // F10 launcher menu
    CHECK(conflict({60, 0}, "save_2"));        // F3 ReShade preset
    CHECK(conflict({69, 0}, "menu"));          // F12 debugger key
    CHECK(conflict({67, ss::kModShift}, "save_1"));   // F10 is reserved even with modifiers (launcher checks the raw key)
    CHECK(conflict({60, ss::kModCtrl}, "save_1"));    // F3 ReShade key is reserved with modifiers too
    CHECK(!conflict({59, ss::kModShift}, "save_1"));   // Shift+F2 is a distinct combination (F2 handler ignores chords)
    CHECK(!conflict({58, ss::kModCtrl}, "manager"));   // Ctrl+F1 is a distinct combination (F1 overlay ignores chords)
    CHECK(!conflict({63, 0}, "manager"));      // same action, own key
    CHECK(conflict({30, ss::kModShift}, "load_1"));    // used by save_1
    CHECK(conflict({30, ss::kModCtrl}, "save_1"));     // used by load_1
    CHECK(!conflict({30, ss::kModShift | ss::kModCtrl}, "manager"));   // distinct modifier combination is free
    // Rebinding through set_hotkey rejects conflicts and accepts free combinations.
    ss::Settings s = d;
    std::string err;
    CHECK(!ss::set_hotkey(&s, "save_1", {31, ss::kModShift}, &err));   // Shift+2 is save_2
    CHECK(err.find("Save Slot 2") != std::string::npos);
    CHECK(!ss::set_hotkey(&s, "save_1", {58, 0}, &err));
    CHECK(ss::set_hotkey(&s, "save_1", {65, ss::kModShift}, &err));    // Shift+F8 (not bare F8)
    CHECK(ss::get_hotkey(s, "save_1") == (ss::Hotkey{65, ss::kModShift}));
    CHECK(ss::set_hotkey(&s, "manager", {62, ss::kModCtrl | ss::kModAlt}, &err));   // Ctrl+Alt+F5
    CHECK(ss::get_hotkey(s, "manager") == (ss::Hotkey{62, ss::kModCtrl | ss::kModAlt}));
    // Reset returns factory bindings but keeps storage and confirm_load.
    s.storage_dir = "/tmp/custom";
    s.confirm_load = false;
    ss::reset_hotkeys(&s);
    CHECK(ss::get_hotkey(s, "save_1") == d.save[0]);
    CHECK(ss::get_hotkey(s, "manager") == d.menu_key);
    CHECK(s.storage_dir == "/tmp/custom");
    CHECK(s.confirm_load);
}

NXTEST(settings_file_round_trips_and_ignores_bad_values_safely) {
    TempDir tmp("settings");
    ss::Settings s = ss::default_settings();
    s.storage_dir = u8(tmp.path / "states");
    s.confirm_load = false;
    REQUIRE(ss::set_hotkey(&s, "save_2", {90, ss::kModShift}, nullptr));   // Shift+Keypad 2
    std::string err;
    const std::string path = u8(tmp.path / "save_states.ini");
    REQUIRE(ss::write_settings_file(path, s, &err));
    ss::Settings got;
    REQUIRE(ss::read_settings_file(path, &got));
    CHECK(got.storage_dir == s.storage_dir);
    CHECK(!got.confirm_load);
    CHECK(got.save[1] == s.save[1]);
    CHECK(got.menu_key == s.menu_key);
    // Bad values fall back to defaults, valid keys still load.
    const std::string text = "[save_state]\nmenu_key = F1\nsave_1 = Bogus+Key\nload_1 = Ctrl+Keypad 3\nconfirm_load = no\n";
    ss::Settings parsed;
    REQUIRE(ss::parse_settings_text(text, &parsed));
    CHECK(parsed.menu_key == ss::default_settings().menu_key);
    CHECK(parsed.save[0] == ss::default_settings().save[0]);
    CHECK(parsed.load[0] == (ss::Hotkey{91, ss::kModCtrl}));
    CHECK(!parsed.confirm_load);
}

NXTEST(metadata_json_round_trips_all_fields_and_escapes) {
    const ss::SlotInfo src = info_for(3, "My \"quoted\" slot\\name");
    const std::string json = ss::metadata_json(src);
    ss::SlotInfo got;
    std::string err;
    REQUIRE(ss::parse_metadata_json(json, &got, &err));
    CHECK(got.slot == 3);
    CHECK(got.name == src.name);
    CHECK(got.saved_at == src.saved_at);
    CHECK(got.last_loaded == src.last_loaded);
    CHECK(got.scene == src.scene);
    CHECK(got.game_build == src.game_build);
    CHECK(got.runtime_version == src.runtime_version);
    CHECK(got.mod_fingerprint == src.mod_fingerprint);
    CHECK(got.captured_frame == src.captured_frame);
    CHECK(got.playtime_seconds == src.playtime_seconds);
    CHECK(got.screenshot_w == 32);
    CHECK(got.screenshot_h == 18);
    CHECK(got.capture_complete);
    CHECK(got.checksum == src.checksum);
    // Missing metadata fields still parse to defaults rather than guessing.
    ss::SlotInfo minimal;
    REQUIRE(ss::parse_metadata_json("{\"schema\":1,\"slot\":2,\"name\":\"Two\"}", &minimal, &err));
    CHECK(minimal.slot == 2);
    CHECK(minimal.name == "Two");
    CHECK(!minimal.capture_complete);
    // Unsupported metadata schema is flagged.
    ss::SlotInfo old;
    REQUIRE(ss::parse_metadata_json("{\"schema\":99,\"slot\":1,\"name\":\"Old\"}", &old, &err));
    CHECK(old.status == ss::Status::Incompatible);
    CHECK(!ss::parse_metadata_json("{\"schema\":1,\"slot\":", &old, &err));
}

NXTEST(container_round_trips_empty_minimal_and_large_states) {
    TempDir tmp("container");
    auto path = u8(tmp.path / "state.ewstate");
    std::string err;
    ss::ContainerError kind = ss::ContainerError::None;
    // Empty container.
    REQUIRE(ss::write_container(path, {}, &err));
    std::vector<ss::Section> out;
    REQUIRE(ss::read_container(path, &out, &err, &kind));
    CHECK(kind == ss::ContainerError::None);
    CHECK(out.empty());
    // Minimal + tags + binary data.
    const std::vector<ss::Section> sections = {{"header", {1, 2, 3}}, {"contexts", {0, 255, 128}}, {"guest.memory", {9, 8, 7, 6, 5}}};
    REQUIRE(ss::write_container(path, sections, &err));
    REQUIRE(ss::read_container(path, &out, &err, &kind));
    REQUIRE(out.size() == 3);
    CHECK(out[0].tag == "header");
    CHECK(out[2].tag == "guest.memory");
    CHECK(out[2].bytes == sections[2].bytes);
    // Large state (8 MiB) exercises chunked reading and checksumming.
    std::vector<uint8_t> large(8u * 1024 * 1024);
    for (size_t i = 0; i < large.size(); ++i) large[i] = static_cast<uint8_t>(i * 31 + 7);
    const std::vector<ss::Section> big = {{"guest.memory", large}};
    REQUIRE(ss::write_container(path, big, &err));
    REQUIRE(ss::read_container(path, &out, &err, &kind));
    REQUIRE(out.size() == 1);
    CHECK(out[0].bytes.size() == large.size());
    CHECK(out[0].bytes == large);
    CHECK(ss::checksum_bytes(large.data(), large.size()) == ss::checksum_bytes(out[0].bytes.data(), out[0].bytes.size()));
    // Standard FNV-1a 64 test vector: the launcher verifier computes the same value.
    CHECK(ss::checksum_bytes("a", 1) == 0xaf63dc4c8601ec8cull);
}

NXTEST(container_rejects_corruption_truncation_magic_and_schema) {
    TempDir tmp("corrupt");
    auto path = u8(tmp.path / "state.ewstate");
    const std::vector<ss::Section> sections = {{"guest.memory", {1, 2, 3, 4, 5, 6, 7, 8}}, {"contexts", {42}}};
    std::string err;
    ss::ContainerError kind = ss::ContainerError::None;
    REQUIRE(ss::write_container(path, sections, &err));
    std::vector<uint8_t> bytes;
    {
        std::FILE* f = std::fopen(path.c_str(), "rb");
        REQUIRE(f != nullptr);
        std::fseek(f, 0, SEEK_END);
        const long n = std::ftell(f);
        std::fseek(f, 0, SEEK_SET);
        bytes.resize(static_cast<size_t>(n));
        CHECK(std::fread(bytes.data(), 1, bytes.size(), f) == bytes.size());
        std::fclose(f);
    }
    auto must_fail = [&](const std::vector<uint8_t>& data, ss::ContainerError want) {
        std::FILE* f = std::fopen(path.c_str(), "wb");
        REQUIRE(f != nullptr);
        if (!data.empty()) CHECK(std::fwrite(data.data(), 1, data.size(), f) == data.size());
        std::fclose(f);
        std::vector<ss::Section> out;
        ss::ContainerError k = ss::ContainerError::None;
        std::string e;
        CHECK(!ss::read_container(path, &out, &e, &k));
        CHECK(k == want);
        CHECK(!e.empty());
    };
    // Truncated file.
    must_fail(std::vector<uint8_t>(bytes.begin(), bytes.begin() + 10), ss::ContainerError::Truncated);
    // Trailing garbage.
    auto trailing = bytes;
    trailing.push_back(0xEE);
    must_fail(trailing, ss::ContainerError::Corrupt);
    // Flipped payload byte but same length: checksum catches it.
    auto flipped = bytes;
    flipped.back() ^= 0xFF;
    must_fail(flipped, ss::ContainerError::Corrupt);
    // Bad magic.
    auto magic = bytes;
    magic[0] = 'X';
    must_fail(magic, ss::ContainerError::BadMagic);
    // Unsupported schema.
    auto schema = bytes;
    schema[8] = 9;
    must_fail(schema, ss::ContainerError::UnsupportedSchema);
    // Missing file.
    std::vector<ss::Section> out;
    CHECK(!ss::read_container(u8(tmp.path / "absent.ewstate"), &out, &err, &kind));
    CHECK(kind == ss::ContainerError::Io);
}

NXTEST(atomic_write_replaces_existing_file_and_leaves_no_temp_files) {
    TempDir tmp("atomic");
    const std::string path = u8(tmp.path / "file.bin");
    std::string err;
    REQUIRE(ss::write_atomic(path, "first", 5, &err));
    REQUIRE(ss::write_atomic(path, "second-longer", 13, &err));
    std::string got;
    {
        std::FILE* f = std::fopen(path.c_str(), "rb");
        REQUIRE(f != nullptr);
        char buf[64];
        got.assign(buf, std::fread(buf, 1, sizeof buf, f));
        std::fclose(f);
    }
    CHECK(got == "second-longer");
    int files = 0;
    for (const auto& e : fs::directory_iterator(tmp.path)) {
        (void)e;
        ++files;
    }
    CHECK(files == 1);
}

NXTEST(five_slots_are_independent_and_validate_metadata_and_screenshot) {
    TempDir tmp("slots");
    const std::string root = tmp.str();
    // Empty storage: five empty slots, extensible count.
    auto slots = ss::scan_slots(root);
    REQUIRE(slots.size() == 5);
    for (int i = 0; i < 5; ++i) {
        CHECK(slots[i].slot == i + 1);
        CHECK(slots[i].status == ss::Status::Empty);
    }
    // Occupy slots 1 and 5 (the middle stays empty).
    build_slot(tmp.path, info_for(1, "Opening"));
    build_slot(tmp.path, info_for(5, "Chapter 7"));
    slots = ss::scan_slots(root);
    CHECK(slots[0].status == ss::Status::Ok);
    CHECK(slots[0].name == "Opening");
    CHECK(slots[0].screenshot_w == 32 && slots[0].screenshot_h == 18);
    CHECK(slots[0].state_bytes > 4096);
    CHECK(slots[0].screenshot_bytes > 0);
    CHECK(slots[1].status == ss::Status::Empty);
    CHECK(slots[4].status == ss::Status::Ok);
    CHECK(slots[4].name == "Chapter 7");
    // A sixth slot is visible through the extensible scan API.
    build_slot(tmp.path, info_for(6, "Future slot"));
    auto six = ss::scan_slots(root, 6);
    REQUIRE(six.size() == 6);
    CHECK(six[5].status == ss::Status::Ok);
    CHECK(six[5].name == "Future slot");
    CHECK(ss::scan_slots(root).size() == 5);
}

NXTEST(slot_status_classifies_missing_corrupt_incompatible_and_incomplete) {
    TempDir tmp("status");
    const std::string root = tmp.str();
    // Missing metadata.
    build_slot(tmp.path, info_for(1, "No meta"), 4096, false, true);
    CHECK(ss::scan_slot(root, 1).status == ss::Status::MissingMetadata);
    // Missing screenshot.
    build_slot(tmp.path, info_for(2, "No shot"), 4096, true, false);
    CHECK(ss::scan_slot(root, 2).status == ss::Status::MissingScreenshot);
    // Corrupted state payload.
    build_slot(tmp.path, info_for(3, "Bad state"));
    {
        const std::string p = u8(tmp.path / "slot3" / "state.ewstate");
        std::FILE* f = std::fopen(p.c_str(), "r+b");
        REQUIRE(f != nullptr);
        std::fseek(f, 0, SEEK_END);
        const long n = std::ftell(f);
        std::fseek(f, n - 1, SEEK_SET);
        const unsigned char b = 0xFF;
        CHECK(std::fwrite(&b, 1, 1, f) == 1);
        std::fclose(f);
    }
    CHECK(ss::scan_slot(root, 3).status == ss::Status::Corrupted);
    // Incomplete capture (no complete state yet).
    build_slot(tmp.path, info_for(4, "Incomplete"), 4096, true, true, false);
    const ss::SlotInfo inc = ss::scan_slot(root, 4);
    CHECK(inc.status == ss::Status::Incomplete);
    CHECK(!inc.detail.empty());
    // Unsupported metadata schema.
    build_slot(tmp.path, info_for(5, "Old meta"));
    write_file(tmp.path / "slot5" / "metadata.json", "{\"schema\":7,\"slot\":5,\"name\":\"Old meta\",\"capture_complete\":true}");
    CHECK(ss::scan_slot(root, 5).status == ss::Status::Incompatible);
    // Unsupported container schema.
    build_slot(tmp.path, info_for(6, "Old state"));
    {
        const std::string p = u8(tmp.path / "slot6" / "state.ewstate");
        std::FILE* f = std::fopen(p.c_str(), "r+b");
        REQUIRE(f != nullptr);
        std::fseek(f, 8, SEEK_SET);
        const unsigned char v = 42;
        CHECK(std::fwrite(&v, 1, 1, f) == 1);
        std::fclose(f);
    }
    CHECK(ss::scan_slot(root, 6).status == ss::Status::Incompatible);
    // Missing state file with metadata present.
    build_slot(tmp.path, info_for(7, "No state"));
    fs::remove(tmp.path / "slot7" / "state.ewstate");
    CHECK(ss::scan_slot(root, 7).status == ss::Status::Incomplete);
    // Malformed metadata JSON.
    write_file(tmp.path / "slot5" / "metadata.json", "{not json");
    CHECK(ss::scan_slot(root, 5).status == ss::Status::Corrupted);
}

NXTEST(rename_and_delete_preserve_other_slots) {
    TempDir tmp("manage");
    const std::string root = tmp.str();
    build_slot(tmp.path, info_for(1, "First"));
    build_slot(tmp.path, info_for(2, "Second"));
    std::string err;
    REQUIRE(ss::rename_slot(root, 2, "  Renamed \"slot\"  ", &err));
    auto slots = ss::scan_slots(root);
    CHECK(slots[1].status == ss::Status::Ok);
    CHECK(slots[1].name == "Renamed \"slot\"");
    CHECK(slots[0].name == "First");
    // Long names are bounded, control characters removed, empty names fall back.
    std::string long_name(200, 'x');
    REQUIRE(ss::rename_slot(root, 2, long_name, &err));
    CHECK(ss::scan_slot(root, 2).name.size() == 64);
    REQUIRE(ss::rename_slot(root, 2, "bad\nname\twith\rcontrols", &err));
    CHECK(ss::scan_slot(root, 2).name == "badnamewithcontrols");
    REQUIRE(ss::rename_slot(root, 2, "   ", &err));
    CHECK(ss::scan_slot(root, 2).name == "Slot 2");
    // Rename refuses an empty slot.
    CHECK(!ss::rename_slot(root, 4, "Nope", &err));
    CHECK(err.find("no metadata") != std::string::npos);
    // Delete slot 2; slot 1 stays intact.
    REQUIRE(ss::delete_slot(root, 2, &err));
    slots = ss::scan_slots(root);
    CHECK(slots[1].status == ss::Status::Empty);
    CHECK(slots[0].status == ss::Status::Ok);
    CHECK(!ss::delete_slot(root, 2, &err));
}

NXTEST(hotkey_dispatch_respects_modifiers_repeat_and_overlay_block) {
    TempDir tmp("rebind");
    set_env("NXRT_SAVE_STATE_SETTINGS", u8(tmp.path / "save_states.ini"));
    const ss::Settings d = ss::default_settings();
    ss::set_active_settings(d);
    // Shift+1 save, Ctrl+1 load, exact modifiers only, repeat consumed without firing.
    CHECK(ss::handle_key_event(30, ss::kModShift, true, false, false));
    CHECK(ss::handle_key_event(30, ss::kModShift, true, true, false));    // repeat: consumed, not fired
    CHECK(ss::handle_key_event(30, ss::kModShift, false, false, false));  // release consumed
    CHECK(ss::handle_key_event(30, ss::kModCtrl, true, false, false));
    CHECK(!ss::handle_key_event(30, 0, true, false, false));              // plain 1 belongs to the game
    CHECK(!ss::handle_key_event(30, ss::kModShift, true, false, true));   // overlay/menu open blocks hotkeys
    CHECK(!ss::handle_key_event(35, ss::kModShift, true, false, false));  // Shift+6 is unbound and passes through
    // Manager key is the overlay's job: handle_key_event must not consume it as a save/load action.
    CHECK(!ss::handle_key_event(63, 0, true, false, false));
    // Rebind capture: start, send a modifier-only press (keeps waiting), then a real key with modifiers.
    ss::begin_rebind("save_3");
    CHECK(ss::rebind_active());
    CHECK(ss::capture_rebind_key(225, ss::kModShift));   // Shift alone: still waiting
    CHECK(ss::rebind_active());
    CHECK(ss::capture_rebind_key(64, ss::kModShift));    // Shift+F7
    CHECK(!ss::rebind_active());
    const ss::Hotkey got = ss::get_hotkey(ss::active_settings(), "save_3");
    CHECK(got == (ss::Hotkey{64, ss::kModShift}));
    // Conflict rejected, message explains which action owns it.
    ss::begin_rebind("load_2");
    CHECK(ss::capture_rebind_key(64, ss::kModShift));
    const ss::Hotkey unchanged = ss::get_hotkey(ss::active_settings(), "load_2");
    CHECK(unchanged == d.load[1]);
    bool ok = true;
    std::string msg;
    CHECK(ss::last_rebind_result(&ok, &msg));
    CHECK(!ok);
    CHECK(msg.find("Save Slot 3") != std::string::npos);
    // Restore defaults for any later test that relies on the active settings.
    ss::set_active_settings(d);
    clear_env("NXRT_SAVE_STATE_SETTINGS");
}

NXTEST(manager_ui_renders_with_f1_theme_and_reports_capture_restore_blockers) {
    TempDir tmp("ui");
    set_env("NXRT_SAVE_STATE_DIR", tmp.str());
    DeviceDesc dd;
    dd.validation = 1;
    dd.headless = 1;
    const auto dev = Device::create(dd);
    REQUIRE(dev != nullptr);
    RendererDesc rd;
    rd.headless_width = 1280;
    rd.headless_height = 720;
    const auto rend = Renderer::create(*dev, rd);
    REQUIRE(rend != nullptr);
    Overlay::Context oc;
    oc.device = dev.get();
    oc.renderer = rend.get();
    const auto overlay = Overlay::create(oc);
    REQUIRE(overlay != nullptr);
    overlay->install_on_renderer();
    auto& o = *overlay;

    std::string log;
    bool log_this_frame = false;
    o.set_menu([] {});   // main menu present, so F1/F6 switching semantics match the running game
    o.set_secondary_menu(63, 0, [&] {
        if (log_this_frame) {
            ImGui::Begin("##savelog", nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoSavedSettings);
            ImGui::LogToBuffer();
        }
        nxrt::play::draw_save_state_menu(o);
        if (log_this_frame) {
            const ImGuiContext* ctx = ImGui::GetCurrentContext();
            if (ctx->LogBuffer.c_str()) log.assign(ctx->LogBuffer.c_str(), ctx->LogBuffer.size());
            ImGui::LogFinish();
            ImGui::End();
            log_this_frame = false;
        }
    });
    const auto frames = [&](int n) {
        for (int i = 0; i < n; ++i) {
            FrameInfo fi;
            if (rend->begin_frame(&fi)) rend->end_frame();
        }
    };
    // F6 opens the Save State Manager page directly through the overlay's own second key.
    nxrt::input::Event e;
    e.type = nxrt::input::EventType::KeyDown;
    e.u.key.scancode = 63;
    CHECK(o.handle_event(e));
    CHECK(o.visible());
    CHECK(o.secondary_active());
    e.type = nxrt::input::EventType::KeyUp;
    CHECK(o.handle_event(e));
    frames(3);
    CHECK(o.secondary_active());
    log_this_frame = true;
    frames(2);
    CHECK_MSG(log.find("Save State Manager") != std::string::npos, "manager title missing from log:\n" + log);
    CHECK_MSG(log.find("not yet available in this runtime build") != std::string::npos, "capability banner missing:\n" + log);
    CHECK_MSG(log.find("host call stacks") != std::string::npos, "capture blocker missing:\n" + log);
    CHECK_MSG(log.find("Slot 1") != std::string::npos && log.find("Slot 5") != std::string::npos, "five slots missing:\n" + log);
    CHECK_MSG(log.find("Hotkeys and storage") != std::string::npos, "hotkey dialog control missing:\n" + log);
    CHECK_MSG(log.find("Open folder") != std::string::npos, "storage folder control missing:\n" + log);
    CHECK_MSG(log.find("Save states are not yet available in this runtime build") != std::string::npos, "capability title missing:\n" + log);
    // F6 closes it again.
    e.type = nxrt::input::EventType::KeyDown;
    e.flags = 0;
    CHECK(o.handle_event(e));
    CHECK(!o.visible());
    // F1 opens the main menu, F6 switches to the manager, F1 switches back to the main menu without closing.
    e.u.key.scancode = 58;
    CHECK(o.handle_event(e));
    CHECK(o.visible());
    CHECK(!o.secondary_active());
    e.u.key.scancode = 63;
    CHECK(o.handle_event(e));
    CHECK(o.secondary_active());
    e.u.key.scancode = 58;
    CHECK(o.handle_event(e));
    CHECK(o.visible());
    CHECK(!o.secondary_active());
    clear_env("NXRT_SAVE_STATE_DIR");
}

namespace {

ss::ReaderSupport reader_for_tests() {
    ss::ReaderSupport r;
    r.runtime_abi = ss::kSnapshotAbi;
    r.runtime_version = "weavecore+test";
    r.game_id = "fortunesweave";
    r.game_build = "exefs:0123456789abcdef";
    r.platform = "windows-x64";
    r.mod_fingerprint = "mods:none";
    r.features = {"memory.regions.v1", "contexts.v1"};
    r.known_sections = {ss::kManifestTag, "guest.memory", "guest.context"};
    r.required_sections = {"guest.memory", "guest.context"};
    return r;
}

std::vector<uint8_t> manifest_bytes(const ss::Manifest& m) {
    std::vector<uint8_t> b;
    std::string err;
    if (!ss::encode_manifest(m, &b, &err)) return {};
    return b;
}

ss::Manifest manifest_for(const ss::ReaderSupport& r, const std::vector<ss::Section>& payload, bool complete = true,
                          bool extra_optional = false) {
    ss::Manifest m;
    m.runtime_abi = r.runtime_abi;
    m.runtime_version = r.runtime_version;
    m.game_id = r.game_id;
    m.game_build = r.game_build;
    m.platform = r.platform;
    m.mod_fingerprint = r.mod_fingerprint;
    m.captured_frame = 4242;
    m.captured_tick = 987654321;
    m.capture_complete = complete;
    m.required_features = r.features;
    for (const ss::Section& s : payload) {
        ss::ManifestSection d;
        d.tag = s.tag;
        d.required = !(extra_optional && s.tag == "vendor.future");
        d.size = s.bytes.size();
        d.checksum = ss::checksum_bytes(s.bytes.data(), s.bytes.size());
        m.sections.push_back(d);
    }
    return m;
}

std::vector<ss::Section> payload_for_tests() {
    return {{"guest.memory", {1, 2, 3, 4, 5}}, {"guest.context", std::vector<uint8_t>(64, 0xAB)}};
}

std::vector<ss::Section> sections_with_manifest(const ss::Manifest& m, const std::vector<ss::Section>& payload) {
    std::vector<ss::Section> out;
    const std::vector<uint8_t> b = manifest_bytes(m);
    if (b.empty()) return out;
    out.push_back({ss::kManifestTag, b});
    out.insert(out.end(), payload.begin(), payload.end());
    return out;
}

void expect_reject(const std::vector<ss::Section>& sections, const ss::ReaderSupport& r, ss::Reject want, const char* what) {
    const ss::Validation v = ss::validate_snapshot(sections, r);
    CHECK_MSG(v.code == want, std::string(what) + ": expected '" + ss::reject_text(want) + "', got '" + ss::reject_text(v.code) + "' (" + v.reason + ")");
    CHECK_MSG(!v.reason.empty(), std::string(what) + ": a rejection needs a readable reason");
}

}  // namespace

NXTEST(capability_matrix_lists_every_class_and_reports_nothing_restorable) {
    const std::vector<ss::SubsystemState>& rows = ss::subsystem_matrix();
    CHECK_MSG(rows.size() >= 15, "the matrix must cover memory, threads, graphics, audio, files, mods and host state");
    bool seen[6] = {};
    std::vector<std::string> ids;
    for (const ss::SubsystemState& row : rows) {
        CHECK(row.id && *row.id);
        CHECK(row.name && *row.name);
        CHECK(row.implementation && *row.implementation);
        CHECK(row.note && *row.note);
        const int cls = static_cast<int>(row.cls);
        CHECK(cls >= 1 && cls <= 5);
        if (cls >= 1 && cls <= 5) seen[cls] = true;
        CHECK_MSG(!row.restorable_today, std::string("matrix marks ") + row.id + " restorable while capture and restore are unavailable");
        CHECK_MSG(std::find(ids.begin(), ids.end(), row.id) == ids.end(), std::string("duplicate matrix id ") + row.id);
        ids.emplace_back(row.id);
    }
    for (int c = 1; c <= 5; ++c) {
        CHECK_MSG(seen[c], "classification " + std::to_string(c) + " has no matrix row");
        CHECK(std::string(ss::state_class_text(static_cast<ss::StateClass>(c))).size() > 2);
    }
    const ss::Capabilities cap = ss::capabilities();
    CHECK(!cap.capture && !cap.restore);
    const ss::ReaderSupport cur = ss::current_support();
    CHECK_EQ(cur.runtime_abi, ss::kSnapshotAbi);
    CHECK_MSG(!cur.platform.empty() && cur.platform != "unknown", "platform must name this build's target");
    nxrt::game_identity::reset_for_tests();
    CHECK(cur.game_build.empty());         // no exefs main is configured in the test environment; unknown stays empty
    CHECK_MSG(cur.mod_fingerprint.rfind("mods:", 0) == 0 && cur.mod_fingerprint != "mods:unreadable",
              "current_support must publish the enabled mod configuration fingerprint: " + cur.mod_fingerprint);
    CHECK(cur.features.empty());            // no snapshot feature is implemented yet
}

NXTEST(manifest_round_trips_and_rejects_invalid_fields) {
    const ss::ReaderSupport r = reader_for_tests();
    const std::vector<ss::Section> payload = payload_for_tests();
    ss::Manifest m = manifest_for(r, payload);
    m.required_features.push_back("threads.checkpoint.v1");
    m.captured_frame = 123456789;
    m.captured_tick = 0x1122334455667788ull;
    std::vector<uint8_t> bytes;
    std::string err;
    REQUIRE(ss::encode_manifest(m, &bytes, &err));
    CHECK(bytes.size() > 29);
    ss::Manifest back;
    REQUIRE(ss::decode_manifest(bytes, &back, &err));
    CHECK_EQ(back.format_version, ss::kManifestFormat);
    CHECK_EQ(back.runtime_abi, m.runtime_abi);
    CHECK(back.runtime_version == m.runtime_version);
    CHECK(back.game_id == m.game_id);
    CHECK(back.game_build == m.game_build);
    CHECK(back.platform == m.platform);
    CHECK(back.mod_fingerprint == m.mod_fingerprint);
    CHECK_EQ(back.captured_frame, m.captured_frame);
    CHECK_EQ(back.captured_tick, m.captured_tick);
    CHECK(back.capture_complete);
    CHECK(back.required_features == m.required_features);
    REQUIRE(back.sections.size() == m.sections.size());
    for (size_t i = 0; i < m.sections.size(); ++i) {
        CHECK(back.sections[i].tag == m.sections[i].tag);
        CHECK(back.sections[i].required == m.sections[i].required);
        CHECK_EQ(back.sections[i].size, m.sections[i].size);
        CHECK_EQ(back.sections[i].checksum, m.sections[i].checksum);
    }

    // Invalid manifests are refused before they can be written.
    auto rejects = [&](const ss::Manifest& bad, const char* what) {
        std::vector<uint8_t> out = {1, 2, 3};
        std::string e;
        CHECK_MSG(!ss::encode_manifest(bad, &out, &e), std::string(what) + " was encoded");
        CHECK_MSG(out.empty() && !e.empty(), std::string(what) + " needs an error and an empty output");
    };
    {
        ss::Manifest b = manifest_for(r, payload);
        b.game_build.clear();
        rejects(b, "empty game_build");
    }
    {
        ss::Manifest b = manifest_for(r, payload);
        b.runtime_version.clear();
        rejects(b, "empty runtime_version");
    }
    {
        ss::Manifest b = manifest_for(r, payload);
        b.sections.push_back(b.sections.back());
        rejects(b, "duplicate section tag");
    }
    {
        ss::Manifest b = manifest_for(r, payload);
        ss::ManifestSection self;
        self.tag = ss::kManifestTag;
        b.sections.push_back(self);
        rejects(b, "manifest listing itself");
    }
    {
        ss::Manifest b = manifest_for(r, payload);
        ss::ManifestSection long_tag;
        long_tag.tag = std::string(40, 'x');
        b.sections.push_back(long_tag);
        rejects(b, "section tag over 32 bytes");
    }
    {
        ss::Manifest b = manifest_for(r, payload);
        b.required_features.push_back(b.required_features.front());
        rejects(b, "duplicate feature");
    }
    {
        ss::Manifest b = manifest_for(r, payload);
        b.required_features.push_back("");
        rejects(b, "empty feature");
    }
    {
        ss::Manifest b = manifest_for(r, payload);
        for (int i = 0; i < 70; ++i) {
            ss::ManifestSection s;
            s.tag = "extra" + std::to_string(i);
            b.sections.push_back(s);
        }
        rejects(b, "more than 64 sections");
    }

    // Malformed bytes are refused on decode.
    auto bad_decode = [&](const std::vector<uint8_t>& raw, const char* what) {
        ss::Manifest out;
        std::string e;
        CHECK_MSG(!ss::decode_manifest(raw, &out, &e), std::string(what) + " was decoded");
        CHECK_MSG(!e.empty(), std::string(what) + " needs an error text");
    };
    {
        std::vector<uint8_t> b = bytes;
        b[0] = 'X';
        bad_decode(b, "bad magic");
    }
    {
        std::vector<uint8_t> b = bytes;
        b.resize(bytes.size() - 3);
        bad_decode(b, "truncated manifest");
    }
    {
        std::vector<uint8_t> b = bytes;
        b.push_back(0);
        bad_decode(b, "manifest with trailing byte");
    }
    {
        std::vector<uint8_t> b;
        ss::Manifest future = manifest_for(r, payload);
        future.format_version = ss::kManifestFormat + 1;
        REQUIRE(ss::encode_manifest(future, &b, &err));
        ss::Manifest out;
        CHECK(!ss::decode_manifest(b, &out, &err));
        CHECK_MSG(err.find("not supported") != std::string::npos, "unsupported format message: " + err);
    }
    {
        ss::Manifest incomplete = manifest_for(r, payload, false);
        std::vector<uint8_t> b;
        REQUIRE(ss::encode_manifest(incomplete, &b, &err));
        ss::Manifest out;
        REQUIRE(ss::decode_manifest(b, &out, &err));
        CHECK(!out.capture_complete);
    }
}

NXTEST(validation_accepts_matching_snapshot_and_handles_optional_sections) {
    const ss::ReaderSupport r = reader_for_tests();
    std::vector<ss::Section> payload = payload_for_tests();
    payload.push_back({"vendor.future", {9, 9, 9}});
    ss::Manifest m = manifest_for(r, payload, true, true);   // vendor.future is optional and unknown to the reader
    m.sections.push_back({"vendor.missing", false, 0, 0});   // optional section that was left out
    const std::vector<ss::Section> sections = sections_with_manifest(m, payload);
    REQUIRE(!sections.empty());
    ss::Validation v = ss::validate_snapshot(sections, r);
    CHECK_MSG(v.ok(), "a matching state with unknown optional sections must validate: " + v.reason);
    CHECK(v.reason.empty());
    CHECK(std::string(ss::reject_text(ss::Reject::None)) == "compatible");

    // The same unknown section marked required is refused.
    ss::Manifest req = m;
    for (ss::ManifestSection& d : req.sections)
        if (d.tag == "vendor.future") d.required = true;
    expect_reject(sections_with_manifest(req, payload), r, ss::Reject::UnsupportedRequiredSection, "unknown required section");

    // A section the reader needs can be optional in the manifest, but it must still be present.
    ss::Manifest opt = manifest_for(r, payload_for_tests());
    for (ss::ManifestSection& d : opt.sections)
        if (d.tag == "guest.context") d.required = false;
    std::vector<ss::Section> only_mem = payload_for_tests();
    only_mem.pop_back();
    CHECK(ss::validate_snapshot(sections_with_manifest(opt, payload_for_tests()), r).ok());
    expect_reject(sections_with_manifest(opt, only_mem), r, ss::Reject::MissingRequiredSection, "reader-required section absent");

    // An unknown optional section that is present is still integrity-checked.
    std::vector<ss::Section> bad_optional = payload;
    bad_optional[2].bytes[0] ^= 0xFF;
    expect_reject(sections_with_manifest(m, bad_optional), r, ss::Reject::SectionMismatch, "tampered optional section");
}

NXTEST(current_support_mod_fingerprint_feeds_the_snapshot_gate) {
    const ss::ReaderSupport cur = ss::current_support();
    CHECK(cur.mod_fingerprint.rfind("mods:", 0) == 0);
    const std::vector<ss::Section> payload = payload_for_tests();
    ss::ReaderSupport r = reader_for_tests();
    r.mod_fingerprint = cur.mod_fingerprint;
    const ss::Manifest m = manifest_for(r, payload);
    const std::vector<ss::Section> sections = sections_with_manifest(m, payload);
    REQUIRE(!sections.empty());
    CHECK(ss::validate_snapshot(sections, r).ok());
    ss::ReaderSupport other = r;
    other.mod_fingerprint = "mods:v2:0000000000000000";
    expect_reject(sections, other, ss::Reject::ModMismatch, "different active mod fingerprint");
}

NXTEST(game_build_identity_reaches_current_support_and_unknown_is_rejected) {
    nxrt::game_identity::Identity id;
    id.known = true;
    id.authoritative = true;
    id.supported = true;
    id.build = "nso:DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";
    id.version = "131072";
    id.source = "nso-header";
    nxrt::game_identity::set_current_for_tests(id);
    const ss::ReaderSupport cur = ss::current_support();
    CHECK_EQ(cur.game_build, id.build);
    CHECK_EQ(cur.game_id, std::string("fortunesweave"));
    const std::vector<ss::Section> payload = payload_for_tests();
    ss::ReaderSupport r = reader_for_tests();
    r.game_build = cur.game_build;
    r.mod_fingerprint = cur.mod_fingerprint;
    const ss::Manifest m = manifest_for(r, payload);
    const std::vector<ss::Section> sections = sections_with_manifest(m, payload);
    REQUIRE(!sections.empty());
    CHECK(ss::validate_snapshot(sections, r).ok());
    // An empty build identity is unknown, never compatible; a different build is a mismatch.
    ss::ReaderSupport unknown = r;
    unknown.game_build.clear();
    expect_reject(sections, unknown, ss::Reject::GameBuildUnknown, "unknown runtime game build");
    ss::ReaderSupport other = r;
    other.game_build = "nso:0000000000000000000000000000000000000001";
    expect_reject(sections, other, ss::Reject::GameMismatch, "different known game build");
    nxrt::game_identity::reset_for_tests();
}

NXTEST(validation_rejects_incompatible_incomplete_and_corrupt_snapshots) {
    const ss::ReaderSupport r = reader_for_tests();
    const std::vector<ss::Section> payload = payload_for_tests();
    const ss::Manifest m = manifest_for(r, payload);
    const std::vector<ss::Section> good = sections_with_manifest(m, payload);
    REQUIRE(!good.empty());
    CHECK(ss::validate_snapshot(good, r).ok());

    expect_reject({}, r, ss::Reject::MissingManifest, "empty section list");
    expect_reject(payload, r, ss::Reject::MissingManifest, "state without manifest");

    {
        std::vector<ss::Section> s = good;
        s[0].bytes = {'n', 'o', 't', ' ', 'm'};

        expect_reject(s, r, ss::Reject::BadManifest, "manifest section that is not EWMF");
    }
    {
        std::vector<ss::Section> s = good;
        s[0].bytes.resize(s[0].bytes.size() - 1);
        expect_reject(s, r, ss::Reject::BadManifest, "truncated manifest section");
    }
    {
        std::vector<ss::Section> s = good;
        s.push_back(s[0]);
        expect_reject(s, r, ss::Reject::BadManifest, "two manifest sections");
    }
    {
        ss::Manifest future = m;
        future.format_version = ss::kManifestFormat + 1;
        expect_reject(sections_with_manifest(future, payload), r, ss::Reject::UnsupportedManifest, "future manifest format");
    }
    {
        expect_reject(sections_with_manifest(manifest_for(r, payload, false), payload), r, ss::Reject::IncompleteCapture, "incomplete capture");
    }
    {
        ss::ReaderSupport other = r;
        other.platform = "linux-x86_64";
        expect_reject(good, other, ss::Reject::UnsupportedPlatform, "platform mismatch");
    }
    {
        ss::ReaderSupport other = r;
        other.runtime_abi = ss::kSnapshotAbi + 1;
        expect_reject(good, other, ss::Reject::RuntimeAbiMismatch, "runtime ABI mismatch");
    }
    {
        ss::ReaderSupport other = r;
        other.runtime_version = "weavecore+other";
        expect_reject(good, other, ss::Reject::RuntimeVersionMismatch, "runtime build mismatch");
    }
    {
        ss::ReaderSupport other = r;
        other.game_build = "exefs:fedcba9876543210";
        expect_reject(good, other, ss::Reject::GameMismatch, "game executable mismatch");
    }
    {
        ss::ReaderSupport other = r;
        other.game_build.clear();
        expect_reject(good, other, ss::Reject::GameBuildUnknown, "unknown runtime game build");
    }
    {
        ss::ReaderSupport other = r;
        other.game_id = "other";
        expect_reject(good, other, ss::Reject::GameMismatch, "game id mismatch");
    }
    {
        // Legacy compatibility: a snapshot captured before the module rename has
        // the old game id and stays loadable when the build matches.
        ss::Manifest legacy = m;
        legacy.game_id = "fefw";
        CHECK(ss::validate_snapshot(sections_with_manifest(legacy, payload), r).ok());
    }
    {
        ss::ReaderSupport other = r;
        other.mod_fingerprint = "mods:abc";
        expect_reject(good, other, ss::Reject::ModMismatch, "mod set mismatch");
    }
    {
        ss::Manifest need = m;
        need.required_features.push_back("nvn.rebuild.v1");
        expect_reject(sections_with_manifest(need, payload), r, ss::Reject::MissingRequiredFeature, "required feature not implemented");
    }
    {
        std::vector<ss::Section> short_payload = payload;
        short_payload.pop_back();
        expect_reject(sections_with_manifest(m, short_payload), r, ss::Reject::MissingRequiredSection, "declared required section missing");
    }
    {
        std::vector<ss::Section> extra = payload;
        extra.push_back({"vendor.extra", {7}});
        expect_reject(sections_with_manifest(m, extra), r, ss::Reject::UnlistedSection, "undeclared section present");
    }
    {
        std::vector<ss::Section> tampered = payload;
        tampered[0].bytes[0] ^= 0xFF;
        expect_reject(sections_with_manifest(m, tampered), r, ss::Reject::SectionMismatch, "section checksum mismatch");
    }
    {
        std::vector<ss::Section> grown = payload;
        grown[1].bytes.push_back(0);
        expect_reject(sections_with_manifest(m, grown), r, ss::Reject::SectionMismatch, "section size mismatch");
    }
    {
        std::vector<ss::Section> dup = good;
        dup.push_back(payload[0]);
        expect_reject(dup, r, ss::Reject::BadManifest, "duplicate section in the container");
    }
    for (int i = 1; i <= 16; ++i) {
        const ss::Reject code = static_cast<ss::Reject>(i);
        CHECK(std::string(ss::reject_text(code)).size() > 2);
    }
}

NXTEST(manifest_wire_layout_matches_golden_bytes) {
    ss::Manifest m;
    m.format_version = 1;
    m.runtime_abi = 1;
    m.runtime_version = "rt";
    m.game_id = "gid";
    m.game_build = "bld";
    m.platform = "win";
    m.mod_fingerprint = "none";
    m.captured_frame = 0x0102030405060708ull;
    m.captured_tick = 0x1112131415161718ull;
    m.capture_complete = true;
    m.required_features = {"feat"};
    m.sections.push_back({"mem", true, 3, 0x0A0B0C0D0E0F1011ull});
    std::vector<uint8_t> bytes;
    std::string err;
    REQUIRE(ss::encode_manifest(m, &bytes, &err));
    // Hand-computed EWMF bytes in the order docs/SAVE_STATES.md documents (little-endian).
    const std::vector<uint8_t> want = {
        'E', 'W', 'M', 'F', 1, 0, 0, 0, 1, 0, 0, 0,
        8, 7, 6, 5, 4, 3, 2, 1, 0x18, 0x17, 0x16, 0x15, 0x14, 0x13, 0x12, 0x11, 1,
        2, 0, 'r', 't', 3, 0, 'g', 'i', 'd', 3, 0, 'b', 'l', 'd', 3, 0, 'w', 'i', 'n', 4, 0, 'n', 'o', 'n', 'e',
        1, 0, 4, 0, 'f', 'e', 'a', 't',
        1, 0, 3, 0, 'm', 'e', 'm', 1, 3, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x10, 0x0F, 0x0E, 0x0D, 0x0C, 0x0B, 0x0A};
    CHECK_MSG(bytes == want, "encoded manifest does not match the documented EWMF layout");
    ss::Manifest back;
    REQUIRE(ss::decode_manifest(want, &back, &err));
    CHECK_EQ(back.format_version, 1u);
    CHECK_EQ(back.runtime_abi, 1u);
    CHECK(back.runtime_version == "rt");
    CHECK(back.game_id == "gid");
    CHECK(back.game_build == "bld");
    CHECK(back.platform == "win");
    CHECK(back.mod_fingerprint == "none");
    CHECK_EQ(back.captured_frame, 0x0102030405060708ull);
    CHECK_EQ(back.captured_tick, 0x1112131415161718ull);
    CHECK(back.capture_complete);
    CHECK(back.required_features.size() == 1 && back.required_features[0] == "feat");
    REQUIRE(back.sections.size() == 1);
    CHECK(back.sections[0].tag == "mem" && back.sections[0].required);
    CHECK_EQ(back.sections[0].size, 3u);
    CHECK_EQ(back.sections[0].checksum, 0x0A0B0C0D0E0F1011ull);
}

NXTEST(manifest_boundaries_accept_exact_limits_and_refuse_one_more) {
    const ss::ReaderSupport r = reader_for_tests();
    ss::Manifest base;
    base.runtime_abi = ss::kSnapshotAbi;
    base.runtime_version = r.runtime_version;
    base.game_id = r.game_id;
    base.game_build = r.game_build;
    base.platform = r.platform;
    base.mod_fingerprint = r.mod_fingerprint;
    base.capture_complete = true;
    auto accepts = [&](const ss::Manifest& m, const char* what) {
        std::vector<uint8_t> b;
        std::string e;
        CHECK_MSG(ss::encode_manifest(m, &b, &e) && !b.empty(), std::string(what) + " was refused: " + e);
        ss::Manifest back;
        CHECK_MSG(ss::decode_manifest(b, &back, &e), std::string(what) + " did not decode: " + e);
    };
    auto refuses = [&](const ss::Manifest& m, const char* what) {
        std::vector<uint8_t> b;
        std::string e;
        CHECK_MSG(!ss::encode_manifest(m, &b, &e), std::string(what) + " was accepted");
    };
    {
        ss::Manifest m = base;
        m.game_build = std::string(512, 'b');
        accepts(m, "512-byte identity");
        m.game_build.push_back('b');
        refuses(m, "513-byte identity");
    }
    {
        ss::Manifest m = base;
        m.required_features = {std::string(96, 'f')};
        accepts(m, "96-byte feature");
        m.required_features = {std::string(97, 'f')};
        refuses(m, "97-byte feature");
    }
    {
        ss::Manifest m = base;
        for (int i = 0; i < 64; ++i) m.required_features.push_back("feat" + std::to_string(i));
        accepts(m, "64 features");
        m.required_features.push_back("feat64");
        refuses(m, "65 features");
    }
    {
        ss::Manifest m = base;
        const std::string long_tag(32, 't');
        ss::ManifestSection one;
        one.tag = long_tag;
        m.sections.push_back(one);
        accepts(m, "32-byte section tag");
        ss::Manifest two = base;
        ss::ManifestSection too_long;
        too_long.tag = long_tag + "u";
        two.sections.push_back(too_long);
        refuses(two, "33-byte section tag");
    }
    {
        ss::Manifest m = base;
        for (int i = 0; i < 64; ++i) {
            ss::ManifestSection s;
            s.tag = "sec" + std::to_string(i);
            m.sections.push_back(s);
        }
        accepts(m, "64 sections");
        ss::ManifestSection extra;
        extra.tag = "sec64";
        m.sections.push_back(extra);
        refuses(m, "65 sections");
    }
}

NXTEST(validate_slot_state_checks_slots_and_refuses_incompatible_ones) {
    TempDir tmp("slot_validate");
    const ss::ReaderSupport r = reader_for_tests();
    const std::vector<ss::Section> payload = payload_for_tests();
    const ss::Manifest m = manifest_for(r, payload);
    const std::vector<ss::Section> sections = sections_with_manifest(m, payload);
    REQUIRE(!sections.empty());
    const fs::path dir = tmp.path / "slot1";
    std::error_code ec;
    fs::create_directories(dir, ec);
    std::string err;
    const fs::path state = dir / "state.ewstate";
    REQUIRE(ss::write_container(u8(state), sections, &err));
    std::vector<uint8_t> px(32 * 18 * 4, 0x80);
    REQUIRE(nxrt::gfx::save_png_rgba(u8(dir / "screenshot.png"), px.data(), 32, 18));
    ss::SlotInfo info = info_for(1, "Validated");
    info.state_bytes = fs::file_size(state, ec);
    write_file(dir / "metadata.json", ss::metadata_json(info));

    ss::SlotValidation okv = ss::validate_slot_state(tmp.str(), 1, r);
    CHECK_MSG(okv.ok(), "a matching slot must pass the slot gate: " + okv.state.reason);
    CHECK(okv.slot.status == ss::Status::Ok);
    const ss::SlotValidation empty = ss::validate_slot_state(tmp.str(), 2, r);
    CHECK(empty.state.code == ss::Reject::EmptySlot);
    CHECK(!empty.ok());
    ss::ReaderSupport other = r;
    other.mod_fingerprint = "mods:abc";
    CHECK(ss::validate_slot_state(tmp.str(), 1, other).state.code == ss::Reject::ModMismatch);
    // current_support() has no executable or mod identity yet, so it refuses the same readable slot.
    CHECK(ss::validate_slot_state(tmp.str(), 1, ss::current_support()).state.code != ss::Reject::None);

    // A changed container byte fails the container checksum before any manifest check.
    std::string raw;
    {
        std::ifstream f(fs::u8path(u8(state)), std::ios::binary);
        REQUIRE(static_cast<bool>(f));
        raw.assign((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    }
    REQUIRE(!raw.empty());
    raw.back() = static_cast<char>(raw.back() ^ 0x01);
    {
        std::ofstream f(fs::u8path(u8(state)), std::ios::binary | std::ios::trunc);
        REQUIRE(static_cast<bool>(f));
        f.write(raw.data(), static_cast<std::streamsize>(raw.size()));
    }
    const ss::SlotValidation bad = ss::validate_slot_state(tmp.str(), 1, r);
    CHECK(bad.state.code == ss::Reject::InvalidContainer);
    CHECK(!bad.ok());
}

NXTEST(manifest_survives_container_round_trip_and_byte_tampering_is_caught) {
    TempDir tmp("manifest_container");
    const ss::ReaderSupport r = reader_for_tests();
    const std::vector<ss::Section> payload = payload_for_tests();
    const ss::Manifest m = manifest_for(r, payload);
    const std::vector<ss::Section> sections = sections_with_manifest(m, payload);
    REQUIRE(!sections.empty());
    const std::string path = ss::slot_dir(tmp.str(), 1) + "/state.ewstate";
    std::string err;
    REQUIRE(ss::write_container(path, sections, &err));
    std::vector<ss::Section> read;
    REQUIRE(ss::read_container(path, &read, &err));
    ss::Validation v = ss::validate_snapshot(read, r);
    CHECK_MSG(v.ok(), "a stored manifest state must validate after a container round trip: " + v.reason);
    CHECK_EQ(read.size(), sections.size());

    // A changed byte anywhere in the container fails the container checksum before validation runs.
    std::string bytes;
    {
        std::ifstream f(fs::u8path(path), std::ios::binary);
        REQUIRE(static_cast<bool>(f));
        bytes.assign((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    }
    REQUIRE(!bytes.empty());
    bytes[bytes.size() - 1] = static_cast<char>(bytes[bytes.size() - 1] ^ 0x01);
    {
        std::ofstream f(fs::u8path(path), std::ios::binary | std::ios::trunc);
        REQUIRE(static_cast<bool>(f));
        f.write(bytes.data(), static_cast<std::streamsize>(bytes.size()));
    }
    ss::ContainerError kind = ss::ContainerError::None;
    CHECK(!ss::read_container(path, &read, &err, &kind));
    CHECK(kind == ss::ContainerError::Corrupt);
}

NXTEST(commit_slot_writes_verified_slot_and_overwrites_atomically) {
    TempDir tmp("commit");
    const ss::ReaderSupport r = reader_for_tests();
    const std::vector<ss::Section> payload = payload_for_tests();
    const std::vector<ss::Section> sections = sections_with_manifest(manifest_for(r, payload), payload);
    REQUIRE(!sections.empty());
    const fs::path shot_path = tmp.path / "shot.png";
    std::vector<uint8_t> pixels(32 * 18 * 4, 0x55);
    REQUIRE(nxrt::gfx::save_png_rgba(u8(shot_path), pixels.data(), 32, 18));
    const auto read_bytes = [](const fs::path& p) {
        std::ifstream f(p, std::ios::binary);
        return std::vector<uint8_t>((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    };
    const std::vector<uint8_t> png = read_bytes(shot_path);
    REQUIRE(!png.empty());
    build_slot(tmp.path, info_for(2, "Stable"));

    ss::SlotWrite w;
    w.sections = sections;
    w.screenshot_png = png;
    w.metadata = info_for(1, "  First save  ");
    w.metadata.capture_complete = false;
    w.metadata.checksum.clear();
    w.metadata.state_bytes = 0;
    std::string err;
    REQUIRE(ss::commit_slot(tmp.str(), 1, w, &err));
    ss::SlotInfo s1 = ss::scan_slot(tmp.str(), 1);
    CHECK(s1.status == ss::Status::Ok);
    CHECK(s1.name == "First save");
    CHECK(s1.capture_complete);
    CHECK_EQ(s1.screenshot_w, 32);
    CHECK_EQ(s1.screenshot_h, 18);
    CHECK(s1.checksum.rfind("fnv1a64:", 0) == 0);
    CHECK_EQ(s1.state_bytes, static_cast<uint64_t>(fs::file_size(fs::u8path(s1.state_path))));
    CHECK_EQ(s1.screenshot_bytes, static_cast<uint64_t>(png.size()));
    CHECK(s1.saved_at == "2026-12-27T12:34:56");
    const ss::SlotValidation v = ss::validate_slot_state(tmp.str(), 1, r);
    CHECK_MSG(v.ok(), "committed slot must pass the manifest gate: " + v.state.reason);

    // Invalid payloads are refused before the existing slot is touched.
    ss::SlotWrite bad = w;
    bad.sections.clear();
    CHECK(!ss::commit_slot(tmp.str(), 1, bad, &err));
    CHECK(!err.empty());
    CHECK(ss::scan_slot(tmp.str(), 1).name == "First save");
    bad = w;
    bad.screenshot_png = {1, 2, 3};
    CHECK(!ss::commit_slot(tmp.str(), 1, bad, &err));
    CHECK(ss::scan_slot(tmp.str(), 1).status == ss::Status::Ok);
    CHECK(!ss::commit_slot(tmp.str(), 0, w, &err));
    CHECK(!ss::commit_slot(tmp.str(), 1001, w, &err));

    // Overwrite: the new files replace the old slot without disturbing slot 2 or leaving staging folders behind.
    std::vector<ss::Section> payload2 = payload;
    payload2[0].bytes[0] = 0xEE;
    const std::vector<ss::Section> sections2 = sections_with_manifest(manifest_for(r, payload2), payload2);
    REQUIRE(!sections2.empty());
    ss::SlotWrite w2 = w;
    w2.sections = sections2;
    w2.metadata = info_for(1, "Replaced");
    REQUIRE(ss::commit_slot(tmp.str(), 1, w2, &err));
    s1 = ss::scan_slot(tmp.str(), 1);
    CHECK(s1.status == ss::Status::Ok && s1.name == "Replaced");
    const ss::SlotValidation v2 = ss::validate_slot_state(tmp.str(), 1, r);
    CHECK_MSG(v2.ok(), "overwritten slot must validate: " + v2.state.reason);
    std::vector<ss::Section> stored;
    REQUIRE(ss::read_container(s1.state_path, &stored, &err));
    bool found_new_memory = false;
    for (const ss::Section& sec : stored) {
        if (sec.tag == "guest.memory") {
            found_new_memory = true;
            CHECK_EQ(sec.bytes[0], static_cast<uint8_t>(0xEE));
        }
    }
    CHECK(found_new_memory);
    const ss::SlotInfo s2 = ss::scan_slot(tmp.str(), 2);
    CHECK(s2.status == ss::Status::Ok && s2.name == "Stable");
    int leftovers = 0;
    for (fs::directory_iterator it(tmp.path), end; it != end; ++it) {
        const std::string n = u8(it->path().filename());
        if (n.find(".tmp-") != std::string::npos || n.find(".old-") != std::string::npos) ++leftovers;
    }
    CHECK_EQ(leftovers, 0);
}

NXTEST(recover_slots_repairs_interrupted_commit_and_cleans_stale_folders) {
    TempDir tmp("recover");
    build_slot(tmp.path, info_for(1, "Before crash"));
    fs::rename(tmp.path / "slot1", tmp.path / "slot1.old-crash");
    fs::create_directories(tmp.path / "slot1.tmp-999999999-dead");
    write_file(tmp.path / "slot1.tmp-999999999-dead" / "state.ewstate", "partial");
    fs::create_directories(tmp.path / "slot1.tmp-notapid");
    build_slot(tmp.path, info_for(2, "Stable"));
    fs::create_directories(tmp.path / "slot2.old-leftover");
    write_file(tmp.path / "slot2.old-leftover" / "junk", "old");

    int changed = 0;
    std::string err;
    REQUIRE(ss::recover_slots(tmp.str(), ss::kSlotCount, &changed, &err));
    CHECK_EQ(changed, 4);   // restored slot 1, removed two staging folders, removed slot 2's backup
    const ss::SlotInfo one = ss::scan_slot(tmp.str(), 1);
    CHECK(one.status == ss::Status::Ok);
    CHECK(one.name == "Before crash");
    CHECK(ss::scan_slot(tmp.str(), 2).name == "Stable");
    std::error_code ec;
    CHECK(!fs::exists(tmp.path / "slot1.old-crash", ec));
    CHECK(!fs::exists(tmp.path / "slot1.tmp-999999999-dead", ec));
    CHECK(!fs::exists(tmp.path / "slot1.tmp-notapid", ec));
    CHECK(!fs::exists(tmp.path / "slot2.old-leftover", ec));
    REQUIRE(ss::recover_slots(tmp.str(), ss::kSlotCount, &changed, &err));
    CHECK_EQ(changed, 0);

    // Ambiguous backups with no slot folder are left untouched and reported instead of guessing which slot is newer.
    fs::create_directories(tmp.path / "slot3.old-a");
    fs::create_directories(tmp.path / "slot3.old-b");
    CHECK(!ss::recover_slots(tmp.str(), ss::kSlotCount, &changed, &err));
    CHECK(err.find("backup folders") != std::string::npos);
    CHECK(fs::exists(tmp.path / "slot3.old-a", ec) && fs::exists(tmp.path / "slot3.old-b", ec));
}

NXTEST(concurrent_commits_to_one_slot_stay_consistent) {
    TempDir tmp("concurrent");
    const ss::ReaderSupport r = reader_for_tests();
    const std::vector<ss::Section> base_payload = payload_for_tests();
    const fs::path shot_path = tmp.path / "shot.png";
    std::vector<uint8_t> pixels(16 * 9 * 4, 0x22);
    REQUIRE(nxrt::gfx::save_png_rgba(u8(shot_path), pixels.data(), 16, 9));
    std::ifstream shot_in(shot_path, std::ios::binary);
    const std::vector<uint8_t> png((std::istreambuf_iterator<char>(shot_in)), std::istreambuf_iterator<char>());
    REQUIRE(!png.empty());

    const auto make_write = [&](uint8_t marker, const char* name) {
        std::vector<ss::Section> payload = base_payload;
        payload[0].bytes[0] = marker;
        ss::SlotWrite w;
        w.sections = sections_with_manifest(manifest_for(r, payload), payload);
        w.screenshot_png = png;
        w.metadata = info_for(1, name);
        return w;
    };
    ss::SlotWrite wa = make_write(0xAA, "Thread A");
    ss::SlotWrite wb = make_write(0xBB, "Thread B");
    REQUIRE(!wa.sections.empty() && !wb.sections.empty());
    bool ok_a = false, ok_b = false;
    std::string err_a, err_b;
    std::thread ta([&] { ok_a = ss::commit_slot(tmp.str(), 1, wa, &err_a); });
    std::thread tb([&] { ok_b = ss::commit_slot(tmp.str(), 1, wb, &err_b); });
    ta.join();
    tb.join();
    CHECK_MSG(ok_a, "first concurrent commit failed: " + err_a);
    CHECK_MSG(ok_b, "second concurrent commit failed: " + err_b);
    const ss::SlotInfo final_slot = ss::scan_slot(tmp.str(), 1);
    CHECK(final_slot.status == ss::Status::Ok);
    CHECK(final_slot.name == "Thread A" || final_slot.name == "Thread B");
    const ss::SlotValidation v = ss::validate_slot_state(tmp.str(), 1, r);
    CHECK_MSG(v.ok(), "the surviving concurrent slot must be complete: " + v.state.reason);
    std::vector<ss::Section> stored;
    std::string err;
    REQUIRE(ss::read_container(final_slot.state_path, &stored, &err));
    uint8_t marker = 0;
    for (const ss::Section& sec : stored)
        if (sec.tag == "guest.memory") marker = sec.bytes[0];
    CHECK_EQ(marker, static_cast<uint8_t>(final_slot.name == "Thread A" ? 0xAA : 0xBB));
    int leftovers = 0;
    for (fs::directory_iterator it(tmp.path), end; it != end; ++it) {
        const std::string n = u8(it->path().filename());
        if (n.find(".tmp-") != std::string::npos || n.find(".old-") != std::string::npos) ++leftovers;
    }
    CHECK_EQ(leftovers, 0);
}

namespace {

struct RecordingBarrier : ss::ExecutionBarrier {
    bool quiesced = false;
    bool fail_quiesce = false;
    int quiesce_count = 0;
    int resume_count = 0;
    std::string fail_reason = "fake barrier refused to quiesce";
    bool quiesce(std::string* err) override {
        if (fail_quiesce) {
            if (err) *err = fail_reason;
            return false;
        }
        quiesced = true;
        ++quiesce_count;
        return true;
    }
    void resume() override {
        quiesced = false;
        ++resume_count;
    }
};

struct BlockingBarrier : ss::ExecutionBarrier {
    std::mutex mu;
    std::condition_variable cv;
    bool entered = false;
    bool release = false;
    bool quiesced = false;
    int quiesce_count = 0;
    int resume_count = 0;
    bool quiesce(std::string*) override {
        std::unique_lock<std::mutex> lk(mu);
        ++quiesce_count;
        quiesced = true;
        entered = true;
        cv.notify_all();
        cv.wait(lk, [&] { return release; });
        return true;
    }
    void resume() override {
        std::lock_guard<std::mutex> lk(mu);
        quiesced = false;
        ++resume_count;
    }
    void wait_until_entered() {
        std::unique_lock<std::mutex> lk(mu);
        cv.wait(lk, [&] { return entered; });
    }
    void allow() {
        std::lock_guard<std::mutex> lk(mu);
        release = true;
        cv.notify_all();
    }
};

ss::CaptureSpec coordinator_spec() {
    ss::CaptureSpec s;
    s.runtime_abi = ss::kSnapshotAbi;
    s.runtime_version = "weavecore+test";
    s.game_id = "fortunesweave";
    s.game_build = "exefs:0123456789abcdef";
    s.platform = "windows-x64";
    s.mod_fingerprint = "mods:none";
    s.captured_frame = 4242;
    s.captured_tick = 987654321;
    s.extra_required_features = {"memory.regions.v1"};
    return s;
}

ss::ReaderSupport coordinator_reader(const std::vector<std::pair<std::string, uint32_t>>& subs, const ss::CaptureSpec& spec) {
    ss::ReaderSupport r;
    r.runtime_abi = spec.runtime_abi;
    r.runtime_version = spec.runtime_version;
    r.game_id = spec.game_id;
    r.game_build = spec.game_build;
    r.platform = spec.platform;
    r.mod_fingerprint = spec.mod_fingerprint;
    r.features = spec.extra_required_features;
    r.known_sections.push_back(ss::kManifestTag);
    for (const auto& [id, version] : subs) {
        r.features.push_back(ss::subsystem_feature(id, version));
        r.known_sections.push_back(id);
        r.required_sections.push_back(id);
    }
    return r;
}

size_t section_index(const std::vector<ss::Section>& sections, const std::string& tag) {
    for (size_t i = 0; i < sections.size(); ++i)
        if (sections[i].tag == tag) return i;
    return sections.size();
}

bool has_feature(const ss::Manifest& m, const std::string& feature) {
    return std::find(m.required_features.begin(), m.required_features.end(), feature) != m.required_features.end();
}

std::vector<uint8_t> read_all_bytes(const std::string& path) {
    std::ifstream f(fs::u8path(path), std::ios::binary);
    return std::vector<uint8_t>((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
}

}  // namespace

NXTEST(coordinator_quiesces_orders_and_restores_memory_host_resources) {
    RecordingBarrier b;
    std::vector<uint8_t> mem = {1, 2, 3, 4};
    std::vector<uint8_t> ctx = {0x10, 0x11, 0x12, 0x13};
    std::vector<uint8_t> host_gpu;
    std::vector<std::string> capture_calls, restore_calls;
    bool unquiesced = false;
    ss::SnapshotCoordinator c;
    ss::CaptureSpec spec = coordinator_spec();

    ss::SnapshotSubsystem gpu;
    gpu.id = "gpu.scene";
    gpu.name = "GPU scene";
    gpu.version = 1;
    gpu.dependencies = {"guest.context"};
    gpu.capture = [&](std::vector<uint8_t>* out, std::string*) {
        if (!b.quiesced) unquiesced = true;
        capture_calls.push_back("gpu.scene");
        *out = {0x47, 0x50, 0x55};
        return true;
    };
    gpu.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        if (!b.quiesced) unquiesced = true;
        restore_calls.push_back("gpu.scene");
        if (in != std::vector<uint8_t>{0x47, 0x50, 0x55}) return false;
        host_gpu = mem;
        host_gpu.insert(host_gpu.end(), ctx.begin(), ctx.end());
        return true;
    };
    std::string err;
    CHECK_MSG(c.add_subsystem(std::move(gpu), &err), "add gpu: " + err);

    ss::SnapshotSubsystem context;
    context.id = "guest.context";
    context.version = 1;
    context.dependencies = {"guest.memory"};
    context.capture = [&](std::vector<uint8_t>* out, std::string*) {
        if (!b.quiesced) unquiesced = true;
        capture_calls.push_back("guest.context");
        *out = ctx;
        return true;
    };
    context.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        if (!b.quiesced) unquiesced = true;
        restore_calls.push_back("guest.context");
        if (in.size() != 4) return false;
        ctx = in;
        return true;
    };
    CHECK_MSG(c.add_subsystem(std::move(context), &err), "add context: " + err);

    ss::SnapshotSubsystem memory;
    memory.id = "guest.memory";
    memory.version = 1;
    memory.capture = [&](std::vector<uint8_t>* out, std::string*) {
        if (!b.quiesced) unquiesced = true;
        capture_calls.push_back("guest.memory");
        *out = mem;
        return true;
    };
    memory.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        if (!b.quiesced) unquiesced = true;
        restore_calls.push_back("guest.memory");
        if (in.size() != 4) return false;
        mem = in;
        return true;
    };
    CHECK_MSG(c.add_subsystem(std::move(memory), &err), "add memory: " + err);

    const std::vector<std::string> want_order = {"guest.memory", "guest.context", "gpu.scene"};
    std::vector<std::string> order;
    REQUIRE(c.capture_order(&order, &err));
    CHECK(order == want_order);
    REQUIRE(c.restore_order(&order, &err));
    CHECK(order == want_order);

    std::vector<ss::Section> sections;
    ss::Manifest manifest;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    REQUIRE_MSG(c.capture(b, spec, &sections, &manifest, &err, &kind), "capture failed: " + err);
    CHECK(kind == ss::CoordinatorError::None);
    CHECK_EQ(b.quiesce_count, 1);
    CHECK_EQ(b.resume_count, 1);
    CHECK(!b.quiesced);
    CHECK(!unquiesced);
    CHECK(capture_calls == want_order);
    REQUIRE_EQ(sections.size(), 4u);
    CHECK(sections[0].tag == ss::kManifestTag);
    CHECK(sections[1].tag == "guest.memory");
    CHECK(sections[2].tag == "guest.context");
    CHECK(sections[3].tag == "gpu.scene");
    CHECK(manifest.capture_complete);
    CHECK_EQ(manifest.captured_frame, spec.captured_frame);
    CHECK_EQ(manifest.captured_tick, spec.captured_tick);
    CHECK(has_feature(manifest, "memory.regions.v1"));
    CHECK(has_feature(manifest, ss::subsystem_feature("guest.memory", 1)));
    CHECK(has_feature(manifest, ss::subsystem_feature("guest.context", 1)));
    CHECK(has_feature(manifest, ss::subsystem_feature("gpu.scene", 1)));
    REQUIRE_EQ(manifest.sections.size(), 3u);
    CHECK(manifest.sections[0].tag == "guest.memory" && manifest.sections[0].required);
    CHECK_EQ(manifest.sections[0].size, sections[1].bytes.size());
    CHECK_EQ(manifest.sections[0].checksum, ss::checksum_bytes(sections[1].bytes.data(), sections[1].bytes.size()));

    mem = {9, 9, 9, 9};
    ctx = {0xEE, 0xEE, 0xEE, 0xEE};
    host_gpu = {0x99};
    restore_calls.clear();
    ss::ReaderSupport reader = coordinator_reader({{"guest.memory", 1}, {"guest.context", 1}, {"gpu.scene", 1}}, spec);
    REQUIRE_MSG(c.restore(b, sections, reader, &err, &kind), "restore failed: " + err);
    CHECK(kind == ss::CoordinatorError::None);
    CHECK(restore_calls == want_order);
    CHECK(mem == std::vector<uint8_t>({1, 2, 3, 4}));
    CHECK(ctx == std::vector<uint8_t>({0x10, 0x11, 0x12, 0x13}));
    CHECK(host_gpu == std::vector<uint8_t>({1, 2, 3, 4, 0x10, 0x11, 0x12, 0x13}));
    CHECK_EQ(b.quiesce_count, 2);
    CHECK_EQ(b.resume_count, 2);
    CHECK(!b.quiesced);
    CHECK(!unquiesced);

    // Repeated capture/restore cycles keep ordering, quiesce balance and reconstructed host resources intact.
    mem = {5, 6, 7, 8};
    ctx = {0x20, 0x21, 0x22, 0x23};
    capture_calls.clear();
    REQUIRE(c.capture(b, spec, &sections, &manifest, &err, &kind));
    CHECK(capture_calls == want_order);
    mem = {0, 0, 0, 0};
    ctx = {0, 0, 0, 0};
    host_gpu.clear();
    restore_calls.clear();
    REQUIRE(c.restore(b, sections, reader, &err, &kind));
    CHECK(restore_calls == want_order);
    CHECK(mem == std::vector<uint8_t>({5, 6, 7, 8}));
    CHECK(ctx == std::vector<uint8_t>({0x20, 0x21, 0x22, 0x23}));
    CHECK(host_gpu == std::vector<uint8_t>({5, 6, 7, 8, 0x20, 0x21, 0x22, 0x23}));
    CHECK_EQ(b.quiesce_count, 4);
    CHECK_EQ(b.resume_count, 4);
    CHECK(!c.busy());
}

NXTEST(coordinator_rejects_invalid_registries_specs_and_refused_quiesce) {
    for (int i = 0; i <= 11; ++i)
        CHECK(std::string(ss::coordinator_error_text(static_cast<ss::CoordinatorError>(i))).size() > 2);
    RecordingBarrier b;
    ss::SnapshotCoordinator c;
    ss::CaptureSpec spec = coordinator_spec();
    std::vector<ss::Section> sections;
    std::string err;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    CHECK(!c.capture(b, spec, &sections, nullptr, &err, &kind));
    CHECK(kind == ss::CoordinatorError::InvalidRegistry);
    CHECK(!err.empty());
    CHECK_EQ(b.quiesce_count, 0);

    ss::SnapshotSubsystem base;
    base.id = "base";
    base.version = 1;
    base.capture = [](std::vector<uint8_t>* out, std::string*) { out->clear(); return true; };
    base.restore = [](const std::vector<uint8_t>&, std::string*) { return true; };
    auto rejects_add = [&](ss::SnapshotSubsystem s, const char* what) {
        std::string e;
        CHECK_MSG(!c.add_subsystem(std::move(s), &e), std::string(what) + " was accepted");
        CHECK_MSG(!e.empty(), std::string(what) + " needs an error text");
    };
    {
        ss::SnapshotSubsystem s = base;
        s.id.clear();
        rejects_add(s, "empty id");
    }
    {
        ss::SnapshotSubsystem s = base;
        s.id = std::string(33, 'x');
        rejects_add(s, "33-byte id");
    }
    {
        ss::SnapshotSubsystem s = base;
        s.id = ss::kManifestTag;
        rejects_add(s, "manifest id");
    }
    {
        ss::SnapshotSubsystem s = base;
        s.version = 0;
        rejects_add(s, "version 0");
    }
    {
        ss::SnapshotSubsystem s = base;
        s.capture = nullptr;
        rejects_add(s, "missing capture callback");
    }
    {
        ss::SnapshotSubsystem s = base;
        s.restore = nullptr;
        rejects_add(s, "missing restore callback");
    }
    {
        ss::SnapshotSubsystem s = base;
        s.dependencies = {"base"};
        rejects_add(s, "self dependency");
    }
    REQUIRE_MSG(c.add_subsystem(base, &err), "add base: " + err);
    rejects_add(base, "duplicate id");
    std::vector<std::string> order;
    REQUIRE(c.capture_order(&order, &err));
    CHECK(order == std::vector<std::string>({"base"}));
    REQUIRE(c.restore_order(&order, &err));
    CHECK(order == std::vector<std::string>({"base"}));

    // An invalid manifest identity is refused before the barrier is asked to stop the world.
    ss::CaptureSpec bad_spec = spec;
    bad_spec.runtime_version.clear();
    CHECK(!c.capture(b, bad_spec, &sections, nullptr, &err, &kind));
    CHECK(kind == ss::CoordinatorError::CaptureFailed);
    CHECK(!err.empty());
    CHECK_EQ(b.quiesce_count, 0);
    CHECK(sections.empty());

    // A barrier that refuses keeps live state untouched, does not resume, and clears the busy flag.
    b.fail_quiesce = true;
    b.fail_reason = "barrier is locked by another subsystem";
    CHECK(!c.capture(b, spec, &sections, nullptr, &err, &kind));
    CHECK(kind == ss::CoordinatorError::QuiesceFailed);
    CHECK(err.find("barrier is locked") != std::string::npos);
    CHECK_EQ(b.quiesce_count, 0);
    CHECK_EQ(b.resume_count, 0);
    CHECK(!c.busy());
    b.fail_quiesce = false;

    // Dependency cycles and unknown dependencies are registry errors, not partial captures.
    ss::SnapshotCoordinator cyclic;
    ss::SnapshotSubsystem x = base;
    x.id = "x";
    x.dependencies = {"y"};
    ss::SnapshotSubsystem y = base;
    y.id = "y";
    y.dependencies = {"x"};
    REQUIRE(cyclic.add_subsystem(x, &err));
    REQUIRE(cyclic.add_subsystem(y, &err));
    CHECK(!cyclic.capture_order(&order, &err));
    CHECK(err.find("cycle") != std::string::npos);
    ss::CoordinatorError ck = ss::CoordinatorError::None;
    CHECK(!cyclic.capture(b, spec, &sections, nullptr, &err, &ck));
    CHECK(ck == ss::CoordinatorError::InvalidRegistry);
    CHECK_EQ(b.quiesce_count, 0);

    ss::SnapshotCoordinator unknown;
    ss::SnapshotSubsystem z = base;
    z.id = "z";
    z.dependencies = {"absent"};
    REQUIRE(unknown.add_subsystem(z, &err));
    CHECK(!unknown.restore_order(&order, &err));
    CHECK(err.find("unknown subsystem") != std::string::npos);

    // Chunk encoding and decoding helpers reject invalid versions and bad magic.
    std::vector<uint8_t> chunk;
    CHECK(!ss::encode_subsystem_chunk(0, {1}, &chunk, &err));
    REQUIRE(ss::encode_subsystem_chunk(1, {1, 2, 3}, &chunk, &err));
    std::vector<uint8_t> payload;
    ss::CoordinatorError dk = ss::CoordinatorError::None;
    CHECK(ss::decode_subsystem_chunk(chunk, 1, &payload, &dk, &err));
    CHECK(dk == ss::CoordinatorError::None);
    CHECK(payload == std::vector<uint8_t>({1, 2, 3}));
    CHECK(!ss::decode_subsystem_chunk(chunk, 2, &payload, &dk, &err));
    CHECK(dk == ss::CoordinatorError::UnsupportedSubsystemVersion);
    std::vector<uint8_t> bad_magic = chunk;
    bad_magic[0] = 'X';
    CHECK(!ss::decode_subsystem_chunk(bad_magic, 1, &payload, &dk, &err));
    CHECK(dk == ss::CoordinatorError::CorruptSubsystem);
}

NXTEST(coordinator_rejects_bad_states_before_quiesce_and_mutation) {
    RecordingBarrier b;
    std::vector<uint8_t> mem = {1, 2, 3, 4};
    std::vector<uint8_t> ctx = {5, 6, 7, 8};
    ss::SnapshotCoordinator c;
    ss::SnapshotSubsystem memory;
    memory.id = "guest.memory";
    memory.version = 1;
    memory.capture = [&](std::vector<uint8_t>* out, std::string*) {
        *out = mem;
        return true;
    };
    memory.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        mem = in;
        return true;
    };
    ss::SnapshotSubsystem context;
    context.id = "guest.context";
    context.version = 1;
    context.dependencies = {"guest.memory"};
    context.capture = [&](std::vector<uint8_t>* out, std::string*) {
        *out = ctx;
        return true;
    };
    context.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        ctx = in;
        return true;
    };
    std::string err;
    REQUIRE_MSG(c.add_subsystem(std::move(memory), &err), "add memory: " + err);
    REQUIRE_MSG(c.add_subsystem(std::move(context), &err), "add context: " + err);
    const ss::CaptureSpec spec = coordinator_spec();
    const ss::ReaderSupport reader = coordinator_reader({{"guest.memory", 1}, {"guest.context", 1}}, spec);
    std::vector<ss::Section> sections;
    ss::Manifest manifest;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    REQUIRE_MSG(c.capture(b, spec, &sections, &manifest, &err, &kind), "capture failed: " + err);
    REQUIRE_EQ(sections.size(), 3u);

    const auto expect_reject = [&](const std::vector<ss::Section>& state, const ss::ReaderSupport& r,
                                   ss::CoordinatorError want, const char* what) {
        const int q_before = b.quiesce_count;
        const int r_before = b.resume_count;
        const std::vector<uint8_t> m_before = mem;
        const std::vector<uint8_t> c_before = ctx;
        std::string e;
        ss::CoordinatorError k = ss::CoordinatorError::None;
        CHECK_MSG(!c.restore(b, state, r, &e, &k), std::string(what) + " was accepted");
        CHECK_MSG(k == want, std::string(what) + ": got '" + ss::coordinator_error_text(k) + "' (" + e + ")");
        CHECK_MSG(!e.empty(), std::string(what) + " needs an error text");
        CHECK_EQ(b.quiesce_count, q_before);
        CHECK_EQ(b.resume_count, r_before);
        CHECK(!b.quiesced);
        CHECK(mem == m_before);
        CHECK(ctx == c_before);
    };

    ss::ReaderSupport changed_mods = reader;
    changed_mods.mod_fingerprint = "mods:different";
    expect_reject(sections, changed_mods, ss::CoordinatorError::ValidationFailed, "mod mismatch");

    std::vector<ss::Section> truncated_manifest = sections;
    truncated_manifest[0].bytes.resize(truncated_manifest[0].bytes.size() - 2);
    expect_reject(truncated_manifest, reader, ss::CoordinatorError::ValidationFailed, "truncated manifest");

    // A manifest-valid state whose registered subsystem section is absent is refused as MissingSubsystem.
    ss::Manifest optional_manifest;
    std::string e;
    REQUIRE(ss::decode_manifest(sections[0].bytes, &optional_manifest, &e));
    for (ss::ManifestSection& ms : optional_manifest.sections)
        if (ms.tag == "guest.context") ms.required = false;
    std::vector<uint8_t> manifest_bytes;
    REQUIRE(ss::encode_manifest(optional_manifest, &manifest_bytes, &e));
    std::vector<ss::Section> missing = sections;
    missing[0].bytes = manifest_bytes;
    const size_t context_at = section_index(missing, "guest.context");
    REQUIRE(context_at < missing.size());
    missing.erase(missing.begin() + static_cast<std::ptrdiff_t>(context_at));
    ss::ReaderSupport no_required_sections = reader;
    no_required_sections.required_sections.clear();
    REQUIRE(ss::validate_snapshot(missing, no_required_sections).ok());
    expect_reject(missing, no_required_sections, ss::CoordinatorError::MissingSubsystem, "missing subsystem section");

    // A self-consistent manifest around a truncated chunk passes validate_snapshot, then fails chunk decoding.
    std::vector<ss::Section> corrupt = sections;
    const size_t memory_at = section_index(corrupt, "guest.memory");
    REQUIRE(memory_at < corrupt.size());
    corrupt[memory_at].bytes = {'E', 'W', 'S', 'C', 1};
    ss::Manifest corrupt_manifest;
    REQUIRE(ss::decode_manifest(corrupt[0].bytes, &corrupt_manifest, &e));
    for (ss::ManifestSection& ms : corrupt_manifest.sections) {
        if (ms.tag == "guest.memory") {
            ms.size = corrupt[memory_at].bytes.size();
            ms.checksum = ss::checksum_bytes(corrupt[memory_at].bytes.data(), corrupt[memory_at].bytes.size());
        }
    }
    REQUIRE(ss::encode_manifest(corrupt_manifest, &manifest_bytes, &e));
    corrupt[0].bytes = manifest_bytes;
    REQUIRE(ss::validate_snapshot(corrupt, reader).ok());
    expect_reject(corrupt, reader, ss::CoordinatorError::CorruptSubsystem, "truncated subsystem chunk");

    // A newer chunk version with a matching manifest feature is refused before quiescing or mutation.
    std::vector<uint8_t> version_mem = {0x5A};
    ss::SnapshotCoordinator vc;
    ss::SnapshotSubsystem vs;
    vs.id = "guest.memory";
    vs.version = 1;
    vs.capture = [&](std::vector<uint8_t>* out, std::string*) {
        *out = version_mem;
        return true;
    };
    vs.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        version_mem = in;
        return true;
    };
    REQUIRE_MSG(vc.add_subsystem(std::move(vs), &e), "add versioned subsystem: " + e);
    std::vector<uint8_t> newer_chunk;
    REQUIRE(ss::encode_subsystem_chunk(2, {0xAA, 0xBB}, &newer_chunk, &e));
    ss::Manifest newer;
    newer.runtime_abi = spec.runtime_abi;
    newer.runtime_version = spec.runtime_version;
    newer.game_id = spec.game_id;
    newer.game_build = spec.game_build;
    newer.platform = spec.platform;
    newer.mod_fingerprint = spec.mod_fingerprint;
    newer.capture_complete = true;
    newer.required_features = {ss::subsystem_feature("guest.memory", 2)};
    ss::ManifestSection newer_section;
    newer_section.tag = "guest.memory";
    newer_section.required = true;
    newer_section.size = newer_chunk.size();
    newer_section.checksum = ss::checksum_bytes(newer_chunk.data(), newer_chunk.size());
    newer.sections.push_back(newer_section);
    std::vector<uint8_t> newer_manifest_bytes;
    REQUIRE(ss::encode_manifest(newer, &newer_manifest_bytes, &e));
    const std::vector<ss::Section> newer_sections = {{ss::kManifestTag, newer_manifest_bytes}, {"guest.memory", newer_chunk}};
    ss::ReaderSupport newer_reader = reader;
    newer_reader.features = {ss::subsystem_feature("guest.memory", 2)};
    newer_reader.known_sections = {ss::kManifestTag, "guest.memory"};
    newer_reader.required_sections = {"guest.memory"};
    REQUIRE(ss::validate_snapshot(newer_sections, newer_reader).ok());
    RecordingBarrier vb;
    std::string verr;
    ss::CoordinatorError vk = ss::CoordinatorError::None;
    CHECK(!vc.restore(vb, newer_sections, newer_reader, &verr, &vk));
    CHECK(vk == ss::CoordinatorError::UnsupportedSubsystemVersion);
    CHECK(verr.find("version 2") != std::string::npos);
    CHECK_EQ(vb.quiesce_count, 0);
    CHECK(version_mem == std::vector<uint8_t>({0x5A}));
}

NXTEST(coordinator_rolls_back_partial_restore_and_recovers) {
    RecordingBarrier b;
    std::vector<uint8_t> a = {0x01}, bb = {0x02}, cc = {0x03};
    bool fail_b_new = false;
    bool throw_b_new = false;
    bool fail_c_new = false;
    bool fail_c_rollback = false;
    std::vector<std::string> calls;
    ss::SnapshotCoordinator c;

    ss::SnapshotSubsystem sa;
    sa.id = "a";
    sa.version = 1;
    sa.capture = [&](std::vector<uint8_t>* out, std::string*) {
        *out = a;
        return true;
    };
    sa.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        calls.push_back("a");
        if (in.size() != 1) return false;
        a = in;
        return true;
    };
    ss::SnapshotSubsystem sb;
    sb.id = "b";
    sb.version = 1;
    sb.dependencies = {"a"};
    sb.capture = [&](std::vector<uint8_t>* out, std::string*) {
        *out = bb;
        return true;
    };
    sb.restore = [&](const std::vector<uint8_t>& in, std::string* err) {
        calls.push_back("b");
        if (in.size() != 1) return false;
        bb = in;
        if (in[0] == 0x02 && throw_b_new) throw std::bad_alloc();
        if (in[0] == 0x02 && fail_b_new) {
            if (err) *err = "b refused the new state";
            return false;
        }
        return true;
    };
    ss::SnapshotSubsystem sc;
    sc.id = "c";
    sc.version = 1;
    sc.dependencies = {"b"};
    sc.capture = [&](std::vector<uint8_t>* out, std::string*) {
        *out = cc;
        return true;
    };
    sc.restore = [&](const std::vector<uint8_t>& in, std::string* err) {
        calls.push_back("c");
        if (in.size() != 1) return false;
        cc = in;
        if (in[0] == 0x03 && fail_c_new) {
            if (err) *err = "c refused the new state";
            return false;
        }
        if (in[0] == 0x30 && fail_c_rollback) {
            if (err) *err = "c refused the rollback state";
            return false;
        }
        return true;
    };
    std::string err;
    REQUIRE_MSG(c.add_subsystem(std::move(sa), &err), "add a: " + err);
    REQUIRE_MSG(c.add_subsystem(std::move(sb), &err), "add b: " + err);
    REQUIRE_MSG(c.add_subsystem(std::move(sc), &err), "add c: " + err);
    const ss::CaptureSpec spec = coordinator_spec();
    const ss::ReaderSupport reader = coordinator_reader({{"a", 1}, {"b", 1}, {"c", 1}}, spec);
    std::vector<ss::Section> sections;
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    REQUIRE_MSG(c.capture(b, spec, &sections, nullptr, &err, &kind), "capture failed: " + err);
    REQUIRE_EQ(b.quiesce_count, 1);

    // b mutates its state and then fails; rollback must restore b and a, and never call c.
    a = {0x10};
    bb = {0x20};
    cc = {0x30};
    fail_b_new = true;
    calls.clear();
    CHECK(!c.restore(b, sections, reader, &err, &kind));
    CHECK(kind == ss::CoordinatorError::RestoreFailed);
    CHECK(err.find("restored previous subsystem state") != std::string::npos);
    CHECK(a == std::vector<uint8_t>({0x10}));
    CHECK(bb == std::vector<uint8_t>({0x20}));
    CHECK(cc == std::vector<uint8_t>({0x30}));
    CHECK(calls == std::vector<std::string>({"a", "b", "b", "a"}));
    CHECK(!b.quiesced);
    CHECK(!c.busy());
    REQUIRE_EQ(b.quiesce_count, 2);
    REQUIRE_EQ(b.resume_count, 2);

    // Fixing the failing subsystem lets the same state restore cleanly after the failed attempt.
    fail_b_new = false;
    calls.clear();
    REQUIRE_MSG(c.restore(b, sections, reader, &err, &kind), "recovery restore failed: " + err);
    CHECK(a == std::vector<uint8_t>({0x01}));
    CHECK(bb == std::vector<uint8_t>({0x02}));
    CHECK(cc == std::vector<uint8_t>({0x03}));
    CHECK(calls == std::vector<std::string>({"a", "b", "c"}));
    REQUIRE_EQ(b.quiesce_count, 3);
    REQUIRE_EQ(b.resume_count, 3);
    CHECK(!b.quiesced);

    // An allocation failure thrown by a restore callback still rolls back every touched subsystem.
    a = {0x10};
    bb = {0x20};
    cc = {0x30};
    fail_b_new = false;
    throw_b_new = true;
    calls.clear();
    CHECK(!c.restore(b, sections, reader, &err, &kind));
    CHECK(kind == ss::CoordinatorError::RestoreFailed);
    CHECK(err.find("out of memory") != std::string::npos);
    CHECK(err.find("restored previous subsystem state") != std::string::npos);
    CHECK(a == std::vector<uint8_t>({0x10}));
    CHECK(bb == std::vector<uint8_t>({0x20}));
    CHECK(cc == std::vector<uint8_t>({0x30}));
    CHECK(calls == std::vector<std::string>({"a", "b", "b", "a"}));
    CHECK(!b.quiesced);
    CHECK(!c.busy());
    REQUIRE_EQ(b.quiesce_count, 4);
    REQUIRE_EQ(b.resume_count, 4);

    // If rollback itself fails, the coordinator reports RollbackFailed and still releases the barrier.
    a = {0x10};
    bb = {0x20};
    cc = {0x30};
    fail_b_new = false;
    throw_b_new = false;
    fail_c_new = true;
    fail_c_rollback = true;
    calls.clear();
    CHECK(!c.restore(b, sections, reader, &err, &kind));
    CHECK(kind == ss::CoordinatorError::RollbackFailed);
    CHECK(err.find("c refused the new state") != std::string::npos);
    CHECK(err.find("rollback failed for subsystem 'c'") != std::string::npos);
    CHECK(calls == std::vector<std::string>({"a", "b", "c", "c", "b", "a"}));
    CHECK(!b.quiesced);
    CHECK(!c.busy());
    REQUIRE_EQ(b.quiesce_count, 5);
    REQUIRE_EQ(b.resume_count, 5);

    // Once the rollback failure is fixed, the runtime recovers on the next restore.
    fail_c_new = false;
    fail_c_rollback = false;
    a = {0x10};
    bb = {0x20};
    cc = {0x30};
    REQUIRE_MSG(c.restore(b, sections, reader, &err, &kind), "recovery after rollback failure failed: " + err);
    CHECK(a == std::vector<uint8_t>({0x01}));
    CHECK(bb == std::vector<uint8_t>({0x02}));
    CHECK(cc == std::vector<uint8_t>({0x03}));
    REQUIRE_EQ(b.quiesce_count, 6);
    REQUIRE_EQ(b.resume_count, 6);
}

NXTEST(coordinator_capture_failure_and_allocation_failure_are_clean) {
    RecordingBarrier b;
    std::vector<uint8_t> mem = {1, 2, 3};
    int mode = 0;   // 0 ok, 1 return false, 2 throw bad_alloc
    ss::SnapshotCoordinator c;
    ss::SnapshotSubsystem memory;
    memory.id = "guest.memory";
    memory.version = 1;
    memory.capture = [&](std::vector<uint8_t>* out, std::string* err) {
        if (mode == 1) {
            if (err) *err = "out of memory while copying guest memory";
            return false;
        }
        if (mode == 2) throw std::bad_alloc();
        *out = mem;
        return true;
    };
    memory.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        mem = in;
        return true;
    };
    std::string err;
    REQUIRE_MSG(c.add_subsystem(std::move(memory), &err), "add memory: " + err);
    const ss::CaptureSpec spec = coordinator_spec();
    std::vector<ss::Section> sections;
    ss::CoordinatorError kind = ss::CoordinatorError::None;

    mode = 1;
    CHECK(!c.capture(b, spec, &sections, nullptr, &err, &kind));
    CHECK(kind == ss::CoordinatorError::CaptureFailed);
    CHECK(err.find("out of memory while copying guest memory") != std::string::npos);
    CHECK(sections.empty());
    CHECK_EQ(b.quiesce_count, 1);
    CHECK_EQ(b.resume_count, 1);
    CHECK(!b.quiesced);
    CHECK(!c.busy());

    mode = 2;
    CHECK(!c.capture(b, spec, &sections, nullptr, &err, &kind));
    CHECK(kind == ss::CoordinatorError::CaptureFailed);
    CHECK(err.find("out of memory") != std::string::npos);
    CHECK(sections.empty());
    CHECK_EQ(b.quiesce_count, 2);
    CHECK_EQ(b.resume_count, 2);
    CHECK(!b.quiesced);

    // A failed capture leaves the coordinator usable; the next capture succeeds.
    mode = 0;
    REQUIRE_MSG(c.capture(b, spec, &sections, nullptr, &err, &kind), "capture after failures failed: " + err);
    CHECK_EQ(sections.size(), 2u);
    CHECK_EQ(b.quiesce_count, 3);
    CHECK_EQ(b.resume_count, 3);
}

NXTEST(coordinator_slot_pipeline_round_trips_cycles_and_keeps_old_slot_on_failure) {
    TempDir tmp("coord_slot");
    const fs::path shot_path = tmp.path / "shot.png";
    std::vector<uint8_t> pixels(16 * 9 * 4, 0x33);
    REQUIRE(nxrt::gfx::save_png_rgba(u8(shot_path), pixels.data(), 16, 9));
    std::ifstream shot_in(shot_path, std::ios::binary);
    const std::vector<uint8_t> png((std::istreambuf_iterator<char>(shot_in)), std::istreambuf_iterator<char>());
    REQUIRE(!png.empty());

    RecordingBarrier b;
    std::vector<uint8_t> mem = {1, 2, 3};
    int mode = 0;
    ss::SnapshotCoordinator c;
    ss::SnapshotSubsystem memory;
    memory.id = "guest.memory";
    memory.version = 1;
    memory.capture = [&](std::vector<uint8_t>* out, std::string* err) {
        if (mode == 1) {
            if (err) *err = "out of memory in capture callback";
            return false;
        }
        if (mode == 2) throw std::bad_alloc();
        *out = mem;
        return true;
    };
    memory.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        mem = in;
        return true;
    };
    std::string err;
    REQUIRE_MSG(c.add_subsystem(std::move(memory), &err), "add memory: " + err);
    const ss::CaptureSpec spec = coordinator_spec();
    const ss::ReaderSupport reader = coordinator_reader({{"guest.memory", 1}}, spec);
    ss::SlotWrite w;
    w.screenshot_png = png;
    w.metadata = info_for(1, "Coordinator slot");
    ss::CoordinatorError kind = ss::CoordinatorError::None;
    REQUIRE_MSG(c.capture_slot(b, tmp.str(), 1, spec, reader, w, &err, &kind), "first capture_slot failed: " + err);
    CHECK(kind == ss::CoordinatorError::None);
    CHECK_EQ(b.quiesce_count, 1);
    CHECK_EQ(b.resume_count, 1);
    CHECK(!b.quiesced);
    const ss::SlotInfo saved = ss::scan_slot(tmp.str(), 1);
    CHECK(saved.status == ss::Status::Ok);
    CHECK(saved.runtime_version == spec.runtime_version);
    CHECK(saved.game_build == spec.game_build);
    CHECK(saved.mod_fingerprint == spec.mod_fingerprint);
    CHECK_EQ(saved.captured_frame, spec.captured_frame);
    CHECK(ss::validate_slot_state(tmp.str(), 1, reader).ok());
    {
        std::vector<ss::Section> stored;
        REQUIRE(ss::read_container(ss::scan_slot(tmp.str(), 1).state_path, &stored, &err));
        REQUIRE_EQ(stored.size(), 2u);
        CHECK(stored[0].tag == ss::kManifestTag);
        CHECK(stored[1].tag == "guest.memory");
        std::vector<uint8_t> payload;
        ss::CoordinatorError dk = ss::CoordinatorError::None;
        REQUIRE(ss::decode_subsystem_chunk(stored[1].bytes, 1, &payload, &dk, &err));
        CHECK(payload == std::vector<uint8_t>({1, 2, 3}));
    }

    mem = {9, 9, 9};
    REQUIRE_MSG(c.restore_slot(b, tmp.str(), 1, reader, &err, &kind), "first restore_slot failed: " + err);
    CHECK(mem == std::vector<uint8_t>({1, 2, 3}));
    CHECK_EQ(b.quiesce_count, 2);
    CHECK_EQ(b.resume_count, 2);

    // Repeated save/load cycles: each cycle overwrites atomically and restores its own captured bytes.
    for (int cycle = 0; cycle < 3; ++cycle) {
        const std::vector<uint8_t> want = {static_cast<uint8_t>(0x40 + cycle), 0x50, 0x60};
        mem = want;
        w.metadata = info_for(1, "Cycle " + std::to_string(cycle));
        REQUIRE_MSG(c.capture_slot(b, tmp.str(), 1, spec, reader, w, &err, &kind), "cycle capture failed: " + err);
        mem = {0xEE, 0xEE, 0xEE};
        REQUIRE_MSG(c.restore_slot(b, tmp.str(), 1, reader, &err, &kind), "cycle restore failed: " + err);
        CHECK(mem == want);
        CHECK(ss::scan_slot(tmp.str(), 1).name == "Cycle " + std::to_string(cycle));
        CHECK(ss::validate_slot_state(tmp.str(), 1, reader).ok());
    }
    CHECK_EQ(b.quiesce_count, 8);
    CHECK_EQ(b.resume_count, 8);
    CHECK(!b.quiesced);

    // A failing capture (return false or allocation failure) keeps the previous slot intact and leaves no staging folder.
    const ss::SlotInfo before = ss::scan_slot(tmp.str(), 1);
    const std::vector<uint8_t> state_before = read_all_bytes(before.state_path);
    w.metadata = info_for(1, "Should not land");
    for (int fail_mode = 1; fail_mode <= 2; ++fail_mode) {
        mode = fail_mode;
        CHECK(!c.capture_slot(b, tmp.str(), 1, spec, reader, w, &err, &kind));
        CHECK(kind == ss::CoordinatorError::CaptureFailed);
        CHECK(!err.empty());
        const ss::SlotInfo now = ss::scan_slot(tmp.str(), 1);
        CHECK(now.status == ss::Status::Ok);
        CHECK(now.name == before.name);
        CHECK(read_all_bytes(now.state_path) == state_before);
        CHECK(ss::validate_slot_state(tmp.str(), 1, reader).ok());
        int leftovers = 0;
        for (fs::directory_iterator it(tmp.path), end; it != end; ++it) {
            const std::string n = u8(it->path().filename());
            if (n.find(".tmp-") != std::string::npos || n.find(".old-") != std::string::npos) ++leftovers;
        }
        CHECK_EQ(leftovers, 0);
        CHECK(!c.busy());
    }
    CHECK_EQ(b.quiesce_count, b.resume_count);
    CHECK(!b.quiesced);

    // Compatibility validation happens before commit_slot, so a state the reader rejects never replaces the slot.
    mode = 0;
    mem = {1, 2, 3};
    ss::ReaderSupport wrong_reader = reader;
    wrong_reader.mod_fingerprint = "mods:changed";
    CHECK(!c.capture_slot(b, tmp.str(), 1, spec, wrong_reader, w, &err, &kind));
    CHECK(kind == ss::CoordinatorError::ValidationFailed);
    CHECK(err.find("ModMismatch") != std::string::npos || err.find("mods:") != std::string::npos);
    CHECK(ss::scan_slot(tmp.str(), 1).name == before.name);
    CHECK(read_all_bytes(ss::scan_slot(tmp.str(), 1).state_path) == state_before);
    CHECK_EQ(b.quiesce_count, b.resume_count);
    CHECK(!b.quiesced);

    // A truncated slot file and an empty slot are refused before the barrier is asked to quiesce.
    TempDir tmp2("coord_slot_bad");
    std::error_code ec;
    fs::copy(tmp.path / "slot1", tmp2.path / "slot1", fs::copy_options::recursive, ec);
    REQUIRE(!ec);
    {
        std::ofstream out(tmp2.path / "slot1" / "state.ewstate", std::ios::binary | std::ios::trunc);
        const char junk[] = "EWSTATE1";
        out.write(junk, 8);
    }
    const int q_before = b.quiesce_count;
    const std::vector<uint8_t> mem_before = mem;
    CHECK(!c.restore_slot(b, tmp2.str(), 1, reader, &err, &kind));
    CHECK(kind == ss::CoordinatorError::ValidationFailed);
    CHECK(!err.empty());
    CHECK_EQ(b.quiesce_count, q_before);
    CHECK(mem == mem_before);
    CHECK(!c.restore_slot(b, tmp2.str(), 2, reader, &err, &kind));
    CHECK(kind == ss::CoordinatorError::ValidationFailed);
    CHECK_EQ(b.quiesce_count, q_before);

    // Slots with invalid metadata or a missing screenshot are not loadable even when the state container itself is valid.
    mem = {1, 2, 3};
    TempDir tmp_meta("coord_slot_meta");
    fs::copy(tmp.path / "slot1", tmp_meta.path / "slot1", fs::copy_options::recursive, ec);
    REQUIRE(!ec);
    write_file(tmp_meta.path / "slot1" / "metadata.json", "{not json");
    const int q_meta = b.quiesce_count;
    const std::vector<uint8_t> m_meta = mem;
    CHECK(!c.restore_slot(b, tmp_meta.str(), 1, reader, &err, &kind));
    CHECK(kind == ss::CoordinatorError::ValidationFailed);
    CHECK(err.find("Corrupted") != std::string::npos);
    CHECK_EQ(b.quiesce_count, q_meta);
    CHECK(mem == m_meta);

    TempDir tmp_shot("coord_slot_shot");
    fs::copy(tmp.path / "slot1", tmp_shot.path / "slot1", fs::copy_options::recursive, ec);
    REQUIRE(!ec);
    fs::remove(tmp_shot.path / "slot1" / "screenshot.png", ec);
    REQUIRE(!ec);
    CHECK(!c.restore_slot(b, tmp_shot.str(), 1, reader, &err, &kind));
    CHECK(kind == ss::CoordinatorError::ValidationFailed);
    CHECK(err.find("Missing screenshot") != std::string::npos);
    CHECK_EQ(b.quiesce_count, q_meta);
    CHECK(mem == m_meta);
    CHECK(!c.busy());
}

NXTEST(coordinator_rejects_overlapping_operations_as_busy_and_reports_quiesce_failure) {
    BlockingBarrier blocking;
    RecordingBarrier second;
    std::vector<uint8_t> mem = {1, 2};
    ss::SnapshotCoordinator c;
    ss::SnapshotSubsystem memory;
    memory.id = "guest.memory";
    memory.version = 1;
    memory.capture = [&](std::vector<uint8_t>* out, std::string*) {
        *out = mem;
        return true;
    };
    memory.restore = [&](const std::vector<uint8_t>& in, std::string*) {
        mem = in;
        return true;
    };
    std::string err;
    REQUIRE_MSG(c.add_subsystem(std::move(memory), &err), "add memory: " + err);
    const ss::CaptureSpec spec = coordinator_spec();
    const ss::ReaderSupport reader = coordinator_reader({{"guest.memory", 1}}, spec);
    std::vector<ss::Section> captured;
    std::string capture_err;
    ss::CoordinatorError capture_kind = ss::CoordinatorError::None;
    bool capture_ok = false;
    std::thread worker([&] { capture_ok = c.capture(blocking, spec, &captured, nullptr, &capture_err, &capture_kind); });
    blocking.wait_until_entered();
    CHECK(c.busy());
    std::vector<ss::Section> other_sections;
    std::string busy_err;
    ss::CoordinatorError busy_kind = ss::CoordinatorError::None;
    CHECK(!c.capture(second, spec, &other_sections, nullptr, &busy_err, &busy_kind));
    CHECK(busy_kind == ss::CoordinatorError::Busy);
    CHECK(busy_err.find("already running") != std::string::npos);
    CHECK_EQ(second.quiesce_count, 0);
    ss::CoordinatorError restore_busy_kind = ss::CoordinatorError::None;
    CHECK(!c.restore(second, captured, reader, &busy_err, &restore_busy_kind));
    CHECK(restore_busy_kind == ss::CoordinatorError::Busy);
    CHECK_EQ(second.quiesce_count, 0);
    blocking.allow();
    worker.join();
    CHECK_MSG(capture_ok, "blocking capture failed: " + capture_err);
    CHECK(capture_kind == ss::CoordinatorError::None);
    CHECK_EQ(blocking.quiesce_count, 1);
    CHECK_EQ(blocking.resume_count, 1);
    CHECK(!blocking.quiesced);
    CHECK(!c.busy());

    // A barrier that refuses keeps capture/restore from mutating anything and never calls resume().
    RecordingBarrier fail_barrier;
    fail_barrier.fail_quiesce = true;
    fail_barrier.fail_reason = "barrier is locked";
    std::vector<ss::Section> failed_sections;
    std::string ferr;
    ss::CoordinatorError fk = ss::CoordinatorError::None;
    CHECK(!c.capture(fail_barrier, spec, &failed_sections, nullptr, &ferr, &fk));
    CHECK(fk == ss::CoordinatorError::QuiesceFailed);
    CHECK(ferr.find("barrier is locked") != std::string::npos);
    CHECK_EQ(fail_barrier.quiesce_count, 0);
    CHECK_EQ(fail_barrier.resume_count, 0);
    CHECK(!c.busy());
    mem = {9, 9};
    std::string rerr;
    ss::CoordinatorError rk = ss::CoordinatorError::None;
    CHECK(!c.restore(fail_barrier, captured, reader, &rerr, &rk));
    CHECK(rk == ss::CoordinatorError::QuiesceFailed);
    CHECK(rerr.find("barrier is locked") != std::string::npos);
    CHECK_EQ(fail_barrier.quiesce_count, 0);
    CHECK_EQ(fail_barrier.resume_count, 0);
    CHECK(mem == std::vector<uint8_t>({9, 9}));
    CHECK(!c.busy());
}
