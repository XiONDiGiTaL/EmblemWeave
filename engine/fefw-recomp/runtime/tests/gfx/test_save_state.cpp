// SPDX-License-Identifier: GPL-3.0-or-later
// Save-state groundwork: container format, checksums, metadata, five-slot storage, hotkey parsing/conflicts, and the manager UI
// rendering honestly with capture/restore blockers.
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <memory>
#include <string>
#include <vector>

#include "gfx_test_util.h"
#include "test_framework.h"

#include "imgui.h"
#include "imgui_internal.h"
#include "nxrt/gfx.h"
#include "nxrt/input.h"
#include "nxrt/overlay.h"
#include "nxrt/save_state.h"
#include "play/play_save_state_ui.h"

NXTEST_GROUP(save_state)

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
    i.game_build = "fefw-1.0.0+abc123";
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
    CHECK_MSG(log.find("Hotkeys and storage") != std::string::npos, "hotkey section missing:\n" + log);
    CHECK_MSG(log.find("Reset hotkeys") != std::string::npos, "hotkey reset control missing:\n" + log);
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
