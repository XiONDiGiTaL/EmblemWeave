// SPDX-License-Identifier: GPL-3.0-or-later
// The mod pages the launcher read from GameBanana, for the F1 menu's Mods tab.
//
// The launcher downloads a mod's page (name, author, version, description, preview image) and keeps it in its data
// folder (`mod-info-cache.json`) and its decoded previews (`mod-thumbs/<id>.ewthumb`). The engine reads those files
// instead of making requests of its own: it has no HTTP client, and a preview is what the launcher already showed.
// The preview file is raw RGBA with a 12-byte header ("EWTH", width, height, little-endian), so no image decoder is
// needed here.
//
// Everything is a read of files the launcher owns. A missing launcher folder or a malformed file gives an empty
// result, never an error the menu must handle: the Mods tab then shows what it showed before.
#pragma once

#include <cstddef>
#include <cstdint>
#include <functional>
#include <map>
#include <string>
#include <vector>

#include "nxrt/mods.h"

namespace nxrt::game_identity {
struct Identity;
}

namespace nxrt::mod_info {

struct Page {
    unsigned long long id = 0;   // GameBanana mod id
    std::string name;
    std::string author;
    std::string version;
    std::string description;     // plain text, line breaks kept
};

// The identity fields of an installed mod's own manifest (emblemweave.json, with plugin.json as a fallback).
// This is a small, read-only view for the F1 menu and diagnostics; the launcher's full manifest reader remains
// apps/emblemweave/src/modmanifest.rs. Invalid JSON is reported as invalid instead of being silently treated as absent.
struct InstalledManifest {
    bool present = false;        // at least one manifest file existed
    bool invalid = false;        // a manifest file was not valid JSON of the expected object shape
    std::string source;          // emblemweave.json or plugin.json, empty when none
    std::string error;           // parse or read problem, empty when valid
    std::string id;
    std::string title;
    std::string version;
    std::string author;
    std::vector<std::string> dependencies;
    std::vector<std::string> conflicts;
    std::vector<std::string> supported_api_versions;
    std::vector<std::string> required_runtime;
    std::vector<std::string> supported_game_version;
    std::vector<std::string> required_capabilities;
    std::vector<std::string> optional_capabilities;
};

// How a finding affects eligibility to load code. Blocking findings reject the mod; warnings and informational notes do not.
enum class FindingKind {
    InvalidManifest,       // blocking: malformed/unreadable manifest
    UnsupportedApi,        // blocking: supported_api_versions rejects this runtime's NxModApi/NXP
    IncompatibleRuntime,   // blocking: required_runtime does not include this runtime
    IncompatibleGameBuild, // blocking: supported_game_version rejects the known game build/version
    MissingCapability,     // blocking: a required capability is not provided
    MissingDependency,     // blocking: missing or ambiguous dependency
    RejectedDependency,    // blocking (propagated): a required dependency is itself rejected
    DependencyCycle,       // blocking: dependency cycle
    DuplicateId,           // blocking: duplicate mod id among enabled mods
    ActiveConflict,        // blocking: conflicts with another enabled mod (both rejected)
    OptionalCapability,    // warning: optional capability not provided
    UnverifiedGameBuild,   // warning: game build unknown/fingerprint only; requirement not verified
    ManifestWarning,       // warning: wrong-typed manifest field ignored, other notes
    LegacyNoManifest,      // warning/informational: explicit legacy policy (no manifest; not verified)
    Info,
};
// True when a finding blocks loading code under the compatibility enforcement policy.
bool finding_blocks(FindingKind kind);

struct ManifestFinding {
    FindingKind kind = FindingKind::Info;
    std::string text;
};

// Findings that need only the manifest and host facts. `manifest_compat` checks supported_api_versions for the
// `nxmod` and `nxp` namespaces, required_runtime against runtime_id(), required_capabilities against the interfaces
// this runtime always serves, optional_capabilities as warnings, and supported_game_version against `game` when a known
// authoritative build id is supplied. With no game identity (or only a fingerprint), a stated game version requirement
// is an explicit `unverified` warning, never a pass: unknown is not compatible.
struct ManifestCompat {
    std::vector<std::string> errors;
    std::vector<std::string> warnings;
    std::vector<ManifestFinding> findings;
};
ManifestCompat manifest_compat(const InstalledManifest& mf, unsigned nxmod_version,
                               const game_identity::Identity* game = nullptr);

// The full manifest findings for one installed mod folder, shared by the F1 Mods page, the runtime loader and the runtime
// report so they cannot disagree. `evaluate_all_manifests()` runs the whole policy over every installed mod in one pass:
// manifest validity, duplicate identifiers, API/runtime/game/capability checks, missing/ambiguous dependencies, active
// conflicts (both sides are rejected), dependency cycles and transitive rejection through required dependencies.
// `self_folder` matches InstalledMod::folder (the folder name when the field is empty); `manifest_for` returns the
// cached manifest of any installed mod folder (including `self_folder`). A folder with no manifest is a legacy mod:
// it stays eligible (no manifest checks can be made) with an explicit LegacyNoManifest warning; absent information is
// never reported as verified compatibility.
struct ManifestEvaluation {
    std::vector<std::string> errors;                 // blocking findings, in deterministic order
    std::vector<std::string> warnings;               // non-blocking findings, in deterministic order
    std::vector<ManifestFinding> findings;           // every finding with its kind, same order as errors then warnings
    std::vector<std::string> missing_dependencies;
    std::vector<std::string> rejected_dependencies;  // required dependencies that were themselves rejected
    std::vector<std::string> active_conflicts;
    bool invalid_manifest = false;
    bool legacy_no_manifest = false;
    bool eligible() const { return errors.empty(); }
};
using ManifestLookupFn = std::function<const InstalledManifest&(const std::string&)>;
std::map<std::string, ManifestEvaluation> evaluate_all_manifests(
    const std::vector<InstalledMod>& mods, const ManifestLookupFn& manifest_for, unsigned nxmod_version,
    const game_identity::Identity* game = nullptr);
ManifestEvaluation evaluate_manifest(const InstalledManifest& mf, const std::string& self_folder,
                                     const std::vector<InstalledMod>& mods, const ManifestLookupFn& manifest_for,
                                     unsigned nxmod_version, const game_identity::Identity* game = nullptr);
// Host runtime id for manifest required_runtime checks (NXRT_HOST_ID when built with one, else "emblemweave").
const char* runtime_id();

// The launcher's data folder: %APPDATA%\EmblemWeave on Windows, $XDG_CONFIG_HOME/EmblemWeave (else
// ~/.config/EmblemWeave) elsewhere. Empty when the host names no such folder.
std::string launcher_dir();

// The page address for a mod id. Built from the id, never read from a file, so the browser can only be sent to a
// GameBanana mod page.
std::string page_url(unsigned long long id);

// Pages the launcher kept, in the order its cache holds them. A lenient reader: bad entries are skipped.
std::vector<Page> launcher_pages();

// The first page with this id, or nullptr.
const Page* find(const std::vector<Page>& pages, unsigned long long id);

// The GameBanana id an installed mod records in its own `emblemweave.json`, or 0 when it records none. `folder` is
// that mod's folder on disk.
unsigned long long installed_id(const std::string& folder);

// Reads the manifest identity and requirement lists from `folder` (the mod folder on disk). Never throws; a missing
// file gives present=false, malformed JSON gives invalid=true with `error` set.
InstalledManifest installed_manifest(const std::string& folder);

// True when the API tokens accept `version` for namespace `ns` (for example ns="nxmod", version=7). Token syntax is
// `ns:min-max` or `ns:version`, as in emblemweave.json supported_api_versions. If no token names `ns`, `stated` is set
// to false and the result is true (the manifest does not constrain that namespace). A malformed token for `ns` is false.
bool api_versions_accept(const std::vector<std::string>& tokens, const char* ns, unsigned version, bool* stated = nullptr);

// True only for an https address on a host the menu may open: GameBanana and GitHub. A mod's own metadata is data the
// menu does not control, so the address it names is checked before the browser is asked for it and anything else is
// refused. The check is the whole host, not a prefix: `https://github.com.example/` is not GitHub.
bool allowed_source_url(const std::string& url);

// Where a mod's own page is. A GameBanana id gives its mod page. Otherwise the mod's `emblemweave.json` `source` is
// used when it passes allowed_source_url (Trinity and Trinity Core ship one, pointing at their repository), and
// UNBURGER, which has no page and no record, is named here. Empty when nothing is known: the menu then shows no link.
std::string source_url(const std::string& folder, unsigned long long gamebanana_id);

// The launcher's decoded preview of one page: RGBA8 rows from the top, `w` x `h` pixels. False when the launcher
// has no preview for that id.
bool thumbnail(unsigned long long id, std::vector<unsigned char>* rgba, int* w, int* h);

}  // namespace nxrt::mod_info
