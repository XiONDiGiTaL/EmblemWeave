// SPDX-License-Identifier: GPL-3.0-or-later
// The Mods tab's source links (src/services/mod_info.cpp): the address check, and where an installed mod's page comes from.
// The menu opens a browser with these addresses, and a mod's own `emblemweave.json` is data the menu does not control, so
// the allowlist is the security boundary this file covers.
#include <chrono>
#include <filesystem>
#include <fstream>
#include <map>
#include <string>
#include <vector>

#include "nxrt/game_identity.h"
#include "nxrt/mod_info.h"
#include "test_framework.h"
NXTEST_GROUP(svc_mod_info)

namespace fs = std::filesystem;

namespace {

// A folder for one test, removed afterwards even when an assertion fails.
struct TempDir {
    fs::path path;
    TempDir() {
        const auto stamp = std::chrono::steady_clock::now().time_since_epoch().count();
        path = fs::temp_directory_path() / ("nxrt_mod_info_" + std::to_string(stamp));
        fs::create_directories(path);
    }
    ~TempDir() {
        std::error_code ec;
        fs::remove_all(path, ec);
    }
};

void write_file(const fs::path& path, const std::string& text) {
    std::ofstream out(path, std::ios::binary);
    out << text;
}

}  // namespace

NXTEST(source_url_allows_only_https_gamebanana_and_github) {
    CHECK(nxrt::mod_info::allowed_source_url("https://github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger"));
    CHECK(nxrt::mod_info::allowed_source_url("https://github.com/XiONDiGiTaL/Trinity"));
    CHECK(nxrt::mod_info::allowed_source_url("https://gamebanana.com/mods/745342"));
    CHECK(nxrt::mod_info::allowed_source_url("https://www.gamebanana.com/mods/745342"));
    CHECK(nxrt::mod_info::allowed_source_url("https://GitHub.com/XiONDiGiTaL/Trinity"));   // the host is not case sensitive
    CHECK(nxrt::mod_info::allowed_source_url("https://github.com:443/x/y"));
    CHECK(nxrt::mod_info::allowed_source_url("https://user@github.com/x/y"));
    // Anything that is not https on one of those two hosts is refused: a plain http link, another host, a host that only
    // starts with the name, user information that hides the real host, and a scheme that is not https at all.
    CHECK(!nxrt::mod_info::allowed_source_url("http://github.com/x/y"));
    CHECK(!nxrt::mod_info::allowed_source_url("https://github.com.example/x"));
    CHECK(!nxrt::mod_info::allowed_source_url("https://evil.example/github.com"));
    CHECK(!nxrt::mod_info::allowed_source_url("https://github.com@evil.example/x"));
    CHECK(!nxrt::mod_info::allowed_source_url("https://notgithub.com/x"));
    CHECK(!nxrt::mod_info::allowed_source_url("file:///C:/Windows/System32/cmd.exe"));
    CHECK(!nxrt::mod_info::allowed_source_url("javascript:alert(1)"));
    CHECK(!nxrt::mod_info::allowed_source_url(""));
    CHECK(!nxrt::mod_info::allowed_source_url("https://"));
}

NXTEST(source_url_prefers_the_gamebanana_page_and_reads_a_mods_own_source) {
    // A GameBanana id always wins: the page is built from the id, never from the folder.
    CHECK_EQ(nxrt::mod_info::source_url("/nowhere", 745342), std::string("https://gamebanana.com/mods/745342"));
    // The Trinity bundle records its repository in its own emblemweave.json.
    TempDir trinity;
    write_file(trinity.path / "emblemweave.json", R"({"title":"Trinity Core","source":"https://github.com/XiONDiGiTaL/Trinity"})");
    CHECK_EQ(nxrt::mod_info::source_url(trinity.path.string(), 0), std::string("https://github.com/XiONDiGiTaL/Trinity"));
    // A record that points somewhere else gives no link, and the install itself is still usable.
    TempDir hostile;
    write_file(hostile.path / "emblemweave.json", R"({"title":"x","source":"https://evil.example/payload"})");
    CHECK(nxrt::mod_info::source_url(hostile.path.string(), 0).empty());
    // No record at all: UNBURGER is the one project named here, by the folder the launcher gives it.
    TempDir unburger;
    const fs::path folder = unburger.path / "UNBURGER";
    fs::create_directories(folder);
    CHECK_EQ(nxrt::mod_info::source_url(folder.string(), 0),
             std::string("https://github.com/rsc-pl/Fire-Emblem-Fortune-Weave-Unburger"));
    TempDir other;
    const fs::path other_folder = other.path / "Some Mod";
    fs::create_directories(other_folder);
    CHECK(nxrt::mod_info::source_url(other_folder.string(), 0).empty());
    CHECK(nxrt::mod_info::source_url("", 0).empty());
}

NXTEST(installed_manifest_reads_identity_lists_and_reports_invalid_json) {
    TempDir none;
    const auto absent = nxrt::mod_info::installed_manifest(none.path.string());
    CHECK(!absent.present);
    CHECK(!absent.invalid);

    TempDir good;
    write_file(good.path / "emblemweave.json",
               R"({"id":"org.example.good","title":"Good Mod","version":"1.2.3","author":"Tester",)"
               R"("dependencies":["core","lib"],"conflicts":"bad.mod",)"
               R"("supported_api_versions":["nxmod:1-7","nxp:1"]})");
    const auto m = nxrt::mod_info::installed_manifest(good.path.string());
    CHECK(m.present);
    CHECK(!m.invalid);
    CHECK(m.error.empty());
    CHECK_EQ(m.source, std::string("emblemweave.json"));
    CHECK_EQ(m.id, std::string("org.example.good"));
    CHECK_EQ(m.title, std::string("Good Mod"));
    CHECK_EQ(m.version, std::string("1.2.3"));
    CHECK_EQ(m.author, std::string("Tester"));
    CHECK_EQ(m.dependencies.size(), size_t(2));
    CHECK_EQ(m.dependencies[0], std::string("core"));
    CHECK_EQ(m.conflicts.size(), size_t(1));
    CHECK_EQ(m.conflicts[0], std::string("bad.mod"));
    bool stated = false;
    CHECK(nxrt::mod_info::api_versions_accept(m.supported_api_versions, "nxmod", 7, &stated));
    CHECK(stated);
    stated = false;
    CHECK(nxrt::mod_info::api_versions_accept(m.supported_api_versions, "nxmod", 6, &stated));
    CHECK(stated);
    stated = false;
    CHECK(!nxrt::mod_info::api_versions_accept(m.supported_api_versions, "nxmod", 8, &stated));
    CHECK(stated);
    stated = false;
    CHECK(nxrt::mod_info::api_versions_accept(m.supported_api_versions, "nxp", 1, &stated));
    CHECK(stated);
    stated = false;
    CHECK(nxrt::mod_info::api_versions_accept(m.supported_api_versions, "other", 1, &stated));
    CHECK(!stated);

    TempDir bad;
    write_file(bad.path / "emblemweave.json", "{ not json");
    const auto broken = nxrt::mod_info::installed_manifest(bad.path.string());
    CHECK(broken.present);
    CHECK(broken.invalid);
    CHECK(!broken.error.empty());
    CHECK(broken.error.find("emblemweave.json") != std::string::npos);

    TempDir wrong_type;
    write_file(wrong_type.path / "emblemweave.json", R"({"id":5,"title":"Still Read","dependencies":3})");
    const auto partial = nxrt::mod_info::installed_manifest(wrong_type.path.string());
    CHECK(partial.present);
    CHECK(!partial.invalid);
    CHECK_EQ(partial.title, std::string("Still Read"));
    CHECK(partial.id.empty());
    CHECK(!partial.error.empty());

    TempDir plugin_only;
    write_file(plugin_only.path / "plugin.json",
               R"({"id":"org.example.plugin","name":"Plugin Mod","version":"2.0","abi":{"min":1,"max":4}})");
    const auto p = nxrt::mod_info::installed_manifest(plugin_only.path.string());
    CHECK(p.present);
    CHECK(!p.invalid);
    CHECK_EQ(p.source, std::string("plugin.json"));
    CHECK_EQ(p.id, std::string("org.example.plugin"));
    CHECK_EQ(p.title, std::string("Plugin Mod"));
    CHECK_EQ(p.version, std::string("2.0"));
}

NXTEST(manifest_fields_override_plugin_fallback_and_broken_primary_stays_invalid) {
    TempDir fallback;
    write_file(fallback.path / "emblemweave.json", R"({"title":"Primary Title","supported_api_versions":["nxmod:7"]})");
    write_file(fallback.path / "plugin.json", R"({"id":"org.example.legacy","name":"Legacy Name","version":"9.9"})");
    const auto m = nxrt::mod_info::installed_manifest(fallback.path.string());
    CHECK(m.present);
    CHECK(!m.invalid);
    CHECK_EQ(m.title, std::string("Primary Title"));
    CHECK_EQ(m.id, std::string("org.example.legacy"));
    CHECK_EQ(m.version, std::string("9.9"));

    TempDir mixed;
    write_file(mixed.path / "emblemweave.json", "{ broken");
    write_file(mixed.path / "plugin.json", R"({"id":"org.example.fallback","name":"Fallback"})");
    const auto bad = nxrt::mod_info::installed_manifest(mixed.path.string());
    CHECK(bad.present);
    CHECK(bad.invalid);
    CHECK(!bad.error.empty());
    CHECK_EQ(bad.id, std::string("org.example.fallback"));
}

NXTEST(api_versions_accept_handles_ranges_and_malformed_tokens) {
    const std::vector<std::string> tokens = {"nxmod:3-7", "nxp:1"};
    bool stated = false;
    CHECK(nxrt::mod_info::api_versions_accept(tokens, "nxmod", 3, &stated));
    CHECK(stated);
    CHECK(nxrt::mod_info::api_versions_accept(tokens, "nxmod", 5));
    CHECK(!nxrt::mod_info::api_versions_accept(tokens, "nxmod", 8));
    CHECK(!nxrt::mod_info::api_versions_accept(tokens, "nxmod", 2));
    stated = true;
    CHECK(nxrt::mod_info::api_versions_accept({}, "nxmod", 7, &stated));
    CHECK(!stated);
    stated = false;
    CHECK(!nxrt::mod_info::api_versions_accept({"nxmod:not-a-range"}, "nxmod", 7, &stated));
    CHECK(stated);
    CHECK(!nxrt::mod_info::api_versions_accept({"nxmod:5-2"}, "nxmod", 4));
    CHECK(nxrt::mod_info::api_versions_accept({"NXMOD:7"}, "nxmod", 7));
    CHECK(!nxrt::mod_info::api_versions_accept({"nxmod:7-7"}, "nxmod", 6));
    stated = false;
    CHECK(!nxrt::mod_info::api_versions_accept({"nxmod"}, "nxmod", 7, &stated));
    CHECK(stated);
}

NXTEST(manifest_compat_checks_api_runtime_capabilities_and_game_version_note) {
    nxrt::mod_info::InstalledManifest ok;
    ok.supported_api_versions = {"nxmod:1-7", "nxp:1"};
    ok.required_runtime = {"emblemweave"};
    ok.required_capabilities = {"nxp.notice", "nxp.host"};
    ok.supported_game_version = {"*"};
    const auto good = nxrt::mod_info::manifest_compat(ok, 7);
    CHECK(good.errors.empty());
    CHECK(good.warnings.empty());

    nxrt::mod_info::InstalledManifest bad;
    bad.supported_api_versions = {"nxmod:1-3", "nxp:2"};
    bad.required_runtime = {"other-runtime"};
    bad.required_capabilities = {"nxp.notice", "nxp.future"};
    bad.supported_game_version = {"2.0.0"};
    const auto r = nxrt::mod_info::manifest_compat(bad, 7);
    REQUIRE(r.errors.size() == 4u);
    CHECK(r.errors[0].find("requires NxModApi nxmod:1-3; this runtime provides NxModApi 7") != std::string::npos);
    CHECK(r.errors[1].find("requires NXP nxp:2; this runtime provides NXP 1") != std::string::npos);
    CHECK(r.errors[2].find("requires runtime other-runtime; this runtime is ") != std::string::npos);
    CHECK(r.errors[3].find("requires capability: nxp.future") != std::string::npos);
    REQUIRE(r.warnings.size() == 1u);
    CHECK(r.warnings[0].find("game version requirement not checked by the runtime: 2.0.0") != std::string::npos);
    CHECK(r.findings.size() == 5u);
    CHECK(r.findings.back().kind == nxrt::mod_info::FindingKind::UnverifiedGameBuild);
}

NXTEST(game_build_compatibility_checks_known_identity_and_warns_on_unknown_or_fingerprint) {
    nxrt::mod_info::InstalledManifest mf;
    mf.present = true;
    mf.supported_game_version = {"131072"};
    mf.optional_capabilities = {"nxp.future"};

    // Unknown game identity: the requirement is unverified, never a pass and never a blocking mismatch.
    const auto unknown = nxrt::mod_info::manifest_compat(mf, 7, nullptr);
    CHECK(unknown.errors.empty());
    REQUIRE(unknown.warnings.size() == 2u);
    CHECK(unknown.warnings[0].find("optional capability not provided: nxp.future") != std::string::npos);
    CHECK(unknown.warnings[1].find("game version requirement not checked by the runtime: 131072") != std::string::npos);

    // A fingerprint is known but not authoritative: game version requirements stay unverified.
    nxrt::game_identity::Identity fp;
    fp.known = true;
    fp.authoritative = false;
    fp.build = "exefs-fnv1a64:0123456789abcdef";
    fp.source = "exefs-fingerprint";
    const auto fp_check = nxrt::mod_info::manifest_compat(mf, 7, &fp);
    CHECK(fp_check.errors.empty());
    CHECK(fp_check.warnings.back().find("exefs fingerprint is not an authoritative build ID") != std::string::npos);

    // An authoritative build: matching version or build ID verifies; another version blocks.
    nxrt::game_identity::Identity id;
    id.known = true;
    id.authoritative = true;
    id.supported = true;
    id.build = "nso:DB93B0125F4850601D61C3EDDE012F8EB2ECFE77";
    id.version = "131072";
    id.source = "nso-header";
    mf.optional_capabilities.clear();
    const auto match_version = nxrt::mod_info::manifest_compat(mf, 7, &id);
    CHECK(match_version.errors.empty());
    CHECK(match_version.warnings.empty());
    mf.supported_game_version = {"DB93B0125F4850601D61C3EDDE012F8EB2ECFE77"};
    const auto match_id = nxrt::mod_info::manifest_compat(mf, 7, &id);
    CHECK(match_id.errors.empty());
    CHECK(match_id.warnings.empty());
    mf.supported_game_version = {"2.0.0"};
    const auto mismatch = nxrt::mod_info::manifest_compat(mf, 7, &id);
    REQUIRE(mismatch.errors.size() == 1u);
    CHECK(mismatch.errors[0].find("does not satisfy supported_game_version: 2.0.0") != std::string::npos);
    REQUIRE(mismatch.findings.size() == 1u);
    CHECK(mismatch.findings[0].kind == nxrt::mod_info::FindingKind::IncompatibleGameBuild);

    // An authoritative build this module does not list has no known game version: a version-number requirement is
    // unverified (not a false mismatch), while a requirement naming another build ID still blocks.
    nxrt::game_identity::Identity unlisted = id;
    unlisted.supported = false;
    unlisted.version.clear();
    mf.supported_game_version = {"131072"};
    const auto unlisted_version = nxrt::mod_info::manifest_compat(mf, 7, &unlisted);
    CHECK(unlisted_version.errors.empty());
    REQUIRE(unlisted_version.warnings.size() == 1u);
    CHECK(unlisted_version.warnings[0].find("game version requirement not checked by the runtime (build is not listed by this game module): 131072") !=
          std::string::npos);
    mf.supported_game_version = {"nso:0123456789ABCDEF0123456789ABCDEF01234567"};
    const auto unlisted_build = nxrt::mod_info::manifest_compat(mf, 7, &unlisted);
    REQUIRE(unlisted_build.errors.size() == 1u);
    CHECK(unlisted_build.errors[0].find("does not satisfy supported_game_version") != std::string::npos);
}

NXTEST(evaluate_all_manifests_propagates_rejection_cycles_conflicts_and_legacy) {
    nxrt::InstalledMod a{"A", "", false, "", false, "", "A", true};
    nxrt::InstalledMod b{"B", "", false, "", false, "", "B", true};
    nxrt::InstalledMod c{"C", "", false, "", false, "", "C", true};
    nxrt::InstalledMod badapi{"BadApi", "", false, "", false, "", "BadApi", true};
    nxrt::InstalledMod child{"Child", "", false, "", false, "", "Child", true};
    nxrt::InstalledMod first{"First", "", false, "", false, "", "First", true};
    nxrt::InstalledMod second{"Second", "", false, "", false, "", "Second", true};
    nxrt::InstalledMod legacy{"Legacy", "", false, "", false, "", "Legacy", true};
    const std::vector<nxrt::InstalledMod> mods = {a, b, c, badapi, child, first, second, legacy};
    std::map<std::string, nxrt::mod_info::InstalledManifest> manifests;
    auto manifest_for = [&](const std::string& folder) -> const nxrt::mod_info::InstalledManifest& { return manifests[folder]; };
    manifests["A"].present = true;
    manifests["A"].id = "fixture.a";
    manifests["A"].dependencies = {"fixture.b"};
    manifests["B"].present = true;
    manifests["B"].id = "fixture.b";
    manifests["B"].dependencies = {"fixture.a"};
    manifests["C"].present = true;
    manifests["C"].id = "fixture.c";
    manifests["C"].dependencies = {"fixture.a"};
    manifests["BadApi"].present = true;
    manifests["BadApi"].id = "fixture.bad";
    manifests["BadApi"].supported_api_versions = {"nxmod:1-3"};
    manifests["Child"].present = true;
    manifests["Child"].id = "fixture.child";
    manifests["Child"].dependencies = {"fixture.bad"};
    manifests["First"].present = true;
    manifests["First"].id = "fixture.first";
    manifests["First"].conflicts = {"fixture.second"};
    manifests["Second"].present = true;
    manifests["Second"].id = "fixture.second";
    // Legacy has no manifest: explicit legacy warning, still eligible.

    const auto all = nxrt::mod_info::evaluate_all_manifests(mods, manifest_for, 7);
    REQUIRE(all.size() == mods.size());
    // Cycle members are rejected and name the cycle.
    CHECK(!all.at("A").eligible());
    CHECK(!all.at("B").eligible());
    CHECK(std::any_of(all.at("A").errors.begin(), all.at("A").errors.end(), [](const std::string& e) {
        return e.find("dependency cycle among enabled mods: A, B") != std::string::npos;
    }));
    // A dependant of a rejected mod is rejected transitively with its provider's reason.
    CHECK(!all.at("C").eligible());
    CHECK(std::any_of(all.at("C").errors.begin(), all.at("C").errors.end(), [](const std::string& e) {
        return e.find("dependency rejected: fixture.a (A: dependency cycle") != std::string::npos;
    }));
    CHECK_EQ(all.at("C").rejected_dependencies.size(), size_t(1));
    CHECK(!all.at("Child").eligible());
    CHECK(std::any_of(all.at("Child").errors.begin(), all.at("Child").errors.end(), [](const std::string& e) {
        return e.find("dependency rejected: fixture.bad (BadApi: requires NxModApi") != std::string::npos;
    }));
    // A one-sided conflict declaration rejects both enabled mods.
    CHECK(!all.at("First").eligible());
    CHECK(!all.at("Second").eligible());
    CHECK(std::any_of(all.at("Second").errors.begin(), all.at("Second").errors.end(), [](const std::string& e) {
        return e.find("conflicts with enabled mod: fixture.first") != std::string::npos;
    }));
    // Legacy policy: eligible, with an explicit warning that it is not verified.
    CHECK(all.at("Legacy").eligible());
    CHECK(all.at("Legacy").legacy_no_manifest);
    REQUIRE(all.at("Legacy").warnings.size() == 1u);
    CHECK(all.at("Legacy").warnings[0].find("legacy mod: no manifest") != std::string::npos);
    CHECK(all.at("Legacy").findings[0].kind == nxrt::mod_info::FindingKind::LegacyNoManifest);
    // Findings carry their classification.
    CHECK(all.at("BadApi").findings[0].kind == nxrt::mod_info::FindingKind::UnsupportedApi);
    CHECK(nxrt::mod_info::finding_blocks(nxrt::mod_info::FindingKind::UnsupportedApi));
    CHECK(!nxrt::mod_info::finding_blocks(nxrt::mod_info::FindingKind::OptionalCapability));
}

NXTEST(evaluate_manifest_shares_dependency_conflict_and_duplicate_checks) {
    nxrt::InstalledMod core{"Core Mod", "", false, "", false, "", "Core Mod", true};
    nxrt::InstalledMod dep{"Dep Mod", "", false, "", false, "", "Dep Mod", true};
    nxrt::InstalledMod other{"Other Mod", "", false, "", false, "", "Other Mod", true};
    nxrt::InstalledMod dup_a{"Dup A", "", false, "", false, "", "Dup A", true};
    nxrt::InstalledMod dup_b{"Dup B", "", false, "", false, "", "Dup B", true};
    nxrt::InstalledMod off{"_Off Mod", "", false, "", false, "", "_Off Mod", false};
    const std::vector<nxrt::InstalledMod> mods = {core, dep, other, dup_a, dup_b, off};
    std::map<std::string, nxrt::mod_info::InstalledManifest> manifests;
    auto manifest_for = [&](const std::string& folder) -> const nxrt::mod_info::InstalledManifest& {
        return manifests[folder];
    };
    manifests["Core Mod"].present = true;
    manifests["Core Mod"].id = "org.core";
    manifests["Dep Mod"].present = true;
    manifests["Dep Mod"].id = "org.dep";
    manifests["Dep Mod"].dependencies = {"org.core", "fixture.missing.dep"};
    manifests["Dep Mod"].conflicts = {"other", "fixture.off"};
    manifests["Other Mod"].present = true;
    manifests["Other Mod"].id = "org.other";
    manifests["Other Mod"].title = "Other";
    manifests["Dup A"].present = true;
    manifests["Dup A"].id = "fixture.shared";
    manifests["Dup B"].present = true;
    manifests["Dup B"].id = "fixture.shared";
    manifests["_Off Mod"].present = true;
    manifests["_Off Mod"].id = "fixture.off";

    const auto dep_eval = nxrt::mod_info::evaluate_manifest(manifests["Dep Mod"], "Dep Mod", mods, manifest_for, 7);
    REQUIRE(dep_eval.missing_dependencies.size() == 1u);
    CHECK_EQ(dep_eval.missing_dependencies[0], std::string("fixture.missing.dep"));
    REQUIRE(dep_eval.active_conflicts.size() == 1u);
    CHECK_EQ(dep_eval.active_conflicts[0], std::string("other"));
    REQUIRE(dep_eval.errors.size() == 2u);
    CHECK_EQ(dep_eval.errors[0], std::string("missing dependency: fixture.missing.dep"));
    CHECK_EQ(dep_eval.errors[1], std::string("conflicts with enabled mod: other"));
    CHECK(dep_eval.warnings.empty());

    const auto dup_eval = nxrt::mod_info::evaluate_manifest(manifests["Dup A"], "Dup A", mods, manifest_for, 7);
    REQUIRE(dup_eval.errors.size() == 1u);
    CHECK_EQ(dup_eval.errors[0], std::string("duplicate mod identifier among enabled mods: fixture.shared"));

    // A disabled mod is not a duplicate and does not satisfy a conflict.
    const auto off_eval = nxrt::mod_info::evaluate_manifest(manifests["_Off Mod"], "_Off Mod", mods, manifest_for, 7);
    CHECK(off_eval.errors.empty());
    CHECK(off_eval.warnings.empty());
}
