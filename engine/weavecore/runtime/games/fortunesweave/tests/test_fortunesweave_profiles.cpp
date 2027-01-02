// SPDX-License-Identifier: GPL-3.0-or-later
// Game configuration profiles (fortunesweave_profiles.h): round trip, import/export, validation, platform restrictions and defaults.
#include <cstdio>
#include <map>
#include <string>

#include "fortunesweave_profiles.h"
#include "test_framework.h"

NXTEST_GROUP(fortunesweave_profiles)

namespace {
namespace pf = nxrt::games::fortunesweave::profiles;

pf::Profile sample_profile() {
    pf::Profile p;
    p.name = "Handheld";
    p.values["fortunesweave.output"] = "1080p";
    p.values["fortunesweave.render_ratio"] = "0.67";
    p.values["fortunesweave.shadow_size"] = "2048";
    p.values["fortunesweave.quality"] = "handheld";
    p.values["fortunesweave.ambient_occlusion"] = "off";
    p.values["fortunesweave.file_cache_mb"] = "1024";
    p.values["media.movie_decoder"] = "ffmpeg";
    p.values["media.movie_hwaccel"] = "true";
    p.values["display.windows_hdr"] = "auto";
    p.values["tweaks.language"] = "french";
    return p;
}
}  // namespace

NXTEST(profile_store_round_trips_through_text) {
    pf::Store store;
    store.profiles.push_back(sample_profile());
    pf::Profile second;
    second.name = "Docked 4K";
    second.values["fortunesweave.output"] = "2160p";
    second.values["fortunesweave.render_ratio"] = "1.0";
    store.profiles.push_back(second);

    const std::string text = pf::format_profiles(store);
    CHECK(text.rfind("nxprofiles 1\n", 0) == 0);
    pf::Store back;
    std::string err;
    REQUIRE(pf::parse_profiles(text, &back, &err));
    REQUIRE(back.profiles.size() == 2);
    CHECK_EQ(back.profiles[0].name, std::string("Handheld"));
    CHECK_EQ(back.profiles[0].values["media.movie_decoder"], std::string("ffmpeg"));
    CHECK_EQ(back.profiles[1].name, std::string("Docked 4K"));
    CHECK_EQ(back.profiles[1].values.at("fortunesweave.render_ratio"), std::string("1.0"));
    CHECK(back.profiles[1].values.find("fortunesweave.shadow_size") == back.profiles[1].values.end());
}

NXTEST(sanitize_normalizes_ranges_and_drops_unknown_keys) {
    const std::string text = "nxprofiles 1\n"
                             "[profile \"Imported\"]\n"
                             "fortunesweave.output = 4K\n"
                             "fortunesweave.shadow_size = 9999\n"
                             "fortunesweave.ambient_occlusion = false\n"
                             "fortunesweave.file_cache_mb = 10\n"
                             "fortunesweave.rt_pool_overflow_mb = 9000\n"
                             "display.npc_distance = 1.5\n"
                             "tweaks.language = French\n"
                             "fs.romfs = D:/not-part-of-a-profile\n"
                             "perf.mode = aggressive\n";
    pf::Store store;
    std::string err;
    REQUIRE(pf::parse_profiles(text, &store, &err));
    REQUIRE(store.profiles.size() == 1);
    pf::Profile p = store.profiles[0];
    CHECK(p.values.find("fs.romfs") == p.values.end());     // unknown keys are ignored while parsing
    CHECK(p.values.find("perf.mode") == p.values.end());
    CHECK_EQ(p.values["fortunesweave.output"], std::string("4K"));   // raw until sanitized
    const int dropped = pf::sanitize_profile(&p, true);
    CHECK_EQ(dropped, 1);                                    // 9999 is not a valid shadow size
    CHECK_EQ(p.values["fortunesweave.output"], std::string("2160p"));
    CHECK(p.values.find("fortunesweave.shadow_size") == p.values.end());
    CHECK_EQ(p.values["fortunesweave.ambient_occlusion"], std::string("0"));
    CHECK_EQ(p.values["fortunesweave.file_cache_mb"], std::string("512"));
    CHECK_EQ(p.values["fortunesweave.rt_pool_overflow_mb"], std::string("3072"));
    CHECK_EQ(p.values["display.npc_distance"], std::string("1.5"));
    CHECK_EQ(p.values["tweaks.language"], std::string("French"));
    CHECK(p.values.find("fs.romfs") == p.values.end());
}

NXTEST(windows_only_values_are_downgraded_on_linux_imports) {
    pf::Profile p = sample_profile();
    pf::sanitize_profile(&p, false);
    CHECK_EQ(p.values["media.movie_decoder"], std::string("dav1d"));
    CHECK_EQ(p.values["media.movie_hwaccel"], std::string("0"));
    CHECK_EQ(p.values["display.windows_hdr"], std::string("preserve"));
    // Windows keeps its own values.
    pf::Profile w = sample_profile();
    pf::sanitize_profile(&w, true);
    CHECK_EQ(w.values["media.movie_decoder"], std::string("ffmpeg"));
    CHECK_EQ(w.values["media.movie_hwaccel"], std::string("1"));
    CHECK_EQ(w.values["display.windows_hdr"], std::string("auto"));
}

NXTEST(single_profile_file_exports_and_imports) {
    pf::Profile p = sample_profile();
    pf::sanitize_profile(&p, true);
    const std::string text = pf::format_profile_file(p);
    pf::Profile back;
    std::string err;
    REQUIRE(pf::parse_profile_file(text, &back, &err));
    CHECK_EQ(back.name, std::string("Handheld"));
    CHECK_EQ(back.values["fortunesweave.output"], std::string("1080p"));
    CHECK_EQ(back.values["fortunesweave.ambient_occlusion"], std::string("0"));

    pf::Store two;
    two.profiles.push_back(p);
    two.profiles.push_back(p);
    pf::Profile not_one;
    CHECK(!pf::parse_profile_file(pf::format_profiles(two), &not_one, &err));
    CHECK(err.find("2 profiles") != std::string::npos);
    CHECK(!pf::parse_profile_file("garbage\n", &not_one, &err));
}

NXTEST(profile_names_and_format_errors_are_rejected) {
    std::string name;
    CHECK(pf::valid_name("  Docked 4K  ", &name) && name == "Docked 4K");
    CHECK(!pf::valid_name("", &name));
    CHECK(!pf::valid_name("bad\"name", &name));
    CHECK(!pf::valid_name("bad]name", &name));
    CHECK(!pf::valid_name(std::string(60, 'x'), &name));

    pf::Store store;
    std::string err;
    CHECK(!pf::parse_profiles("not a profiles file\n", &store, &err));
    CHECK(!pf::parse_profiles("nxprofiles 1\nfortunesweave.output = 1080p\n", &store, &err));   // key outside a profile
    CHECK(!pf::parse_profiles("nxprofiles 1\n[profile \"\"]\n", &store, &err));
}

NXTEST(differences_from_defaults_lists_only_changed_keys) {
    std::map<std::string, std::string> values;
    values["fortunesweave.output"] = "console";      // default
    values["fortunesweave.quality"] = "CONSOLE";     // same by meaning
    values["fortunesweave.render_ratio"] = "0.0";    // same number
    values["fortunesweave.shadow_size"] = "4096";    // different
    values["fortunesweave.ambient_occlusion"] = "off"; // different
    values["not.a.key"] = "1";              // not a profile key
    const std::vector<std::string> diff = pf::differences_from_defaults(values, true);
    REQUIRE(diff.size() == 2);
    CHECK_EQ(diff[0], std::string("fortunesweave.shadow_size"));
    CHECK_EQ(diff[1], std::string("fortunesweave.ambient_occlusion"));
}

NXTEST(profiles_file_saves_and_loads) {
    const std::string path = "fortunesweave_profiles_test.profiles";
    pf::Store store;
    store.profiles.push_back(sample_profile());
    std::string err;
    REQUIRE(pf::save_profiles(path, store, &err));
    pf::Store loaded;
    REQUIRE(pf::load_profiles(path, &loaded, &err));
    REQUIRE(loaded.profiles.size() == 1);
    CHECK_EQ(loaded.profiles[0].name, std::string("Handheld"));
    CHECK_EQ(loaded.profiles[0].values["fortunesweave.quality"], std::string("handheld"));
    std::remove(path.c_str());
}
