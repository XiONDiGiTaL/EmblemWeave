// SPDX-License-Identifier: GPL-3.0-or-later
// Save-state snapshot manifest (EWMF), reader support and the compatibility gate (nxrt/save_state.h, docs/SAVE_STATES.md "Snapshot
// format and compatibility gate"). Pure data handling: no capture or restore path exists yet, and validate_* only reports whether
// a container's sections describe a state this runtime could load.
#include "nxrt/save_state.h"

#include <algorithm>
#include <cstring>
#include <string>
#include <utility>
#include <vector>

#include "nxrt/game.h"
#include "nxrt/game_identity.h"
#include "nxrt/services_api.h"

namespace nxrt::save_state {
namespace {

constexpr char kManifestMagic[4] = {'E', 'W', 'M', 'F'};
constexpr size_t kManifestMaxBytes = 64 * 1024;
constexpr size_t kManifestMaxString = 512;
constexpr size_t kManifestMaxFeature = 96;
constexpr size_t kManifestMaxFeatures = 64;
constexpr size_t kManifestMaxSectionTag = 32;
constexpr size_t kManifestMaxSections = 64;

void put_u16(std::vector<uint8_t>& out, uint16_t v) {
    out.push_back(static_cast<uint8_t>(v & 0xFF));
    out.push_back(static_cast<uint8_t>((v >> 8) & 0xFF));
}
void put_u32(std::vector<uint8_t>& out, uint32_t v) {
    for (int i = 0; i < 4; ++i) out.push_back(static_cast<uint8_t>((v >> (8 * i)) & 0xFF));
}
void put_u64(std::vector<uint8_t>& out, uint64_t v) {
    for (int i = 0; i < 8; ++i) out.push_back(static_cast<uint8_t>((v >> (8 * i)) & 0xFF));
}
uint32_t get_u32(const uint8_t* p) {
    uint32_t v = 0;
    for (int i = 0; i < 4; ++i) v |= static_cast<uint32_t>(p[i]) << (8 * i);
    return v;
}
uint64_t get_u64(const uint8_t* p) {
    uint64_t v = 0;
    for (int i = 0; i < 8; ++i) v |= static_cast<uint64_t>(p[i]) << (8 * i);
    return v;
}
void put_str(std::vector<uint8_t>& out, const std::string& s) {
    put_u16(out, static_cast<uint16_t>(s.size()));
    out.insert(out.end(), s.begin(), s.end());
}

struct ManifestCursor {
    const uint8_t* p = nullptr;
    size_t size = 0, pos = 0;
    bool ok = true;
    bool need(size_t n) {
        if (!ok || n > size - pos) {
            ok = false;
            return false;
        }
        return true;
    }
    uint8_t u8() {
        if (!need(1)) return 0;
        return p[pos++];
    }
    uint16_t u16() {
        if (!need(2)) return 0;
        const uint16_t v = static_cast<uint16_t>(p[pos] | (p[pos + 1] << 8));
        pos += 2;
        return v;
    }
    uint32_t u32() {
        if (!need(4)) return 0;
        const uint32_t v = get_u32(p + pos);
        pos += 4;
        return v;
    }
    uint64_t u64() {
        if (!need(8)) return 0;
        const uint64_t v = get_u64(p + pos);
        pos += 8;
        return v;
    }
    std::string str(size_t max_len) {
        const uint16_t n = u16();
        if (!ok || n == 0 || n > max_len || !need(n)) {
            ok = false;
            return {};
        }
        std::string s(reinterpret_cast<const char*>(p + pos), n);
        pos += n;
        return s;
    }
};

bool has_string(const std::vector<std::string>& v, const std::string& s) {
    return std::find(v.begin(), v.end(), s) != v.end();
}

bool has_section(const std::vector<ManifestSection>& v, const std::string& tag) {
    for (const ManifestSection& s : v)
        if (s.tag == tag) return true;
    return false;
}

// Shared decoder. `unsupported_format` is set when the bytes are an EWMF manifest of a format this build does not know, so
// decode_manifest and validate_snapshot classify it the same way.
bool decode_manifest_raw(const std::vector<uint8_t>& bytes, Manifest* out, std::string* err, bool* unsupported_format) {
    if (unsupported_format) *unsupported_format = false;
    auto fail = [&](const std::string& msg) {
        if (err) *err = msg;
        return false;
    };
    if (!out) return fail("no output manifest");
    if (bytes.size() < 8 || std::memcmp(bytes.data(), kManifestMagic, 4) != 0) return fail("manifest section is not EWMF data");
    const uint32_t fmt = get_u32(bytes.data() + 4);
    if (fmt != kManifestFormat) {
        if (unsupported_format) *unsupported_format = true;
        return fail("manifest format " + std::to_string(fmt) + " is not supported");
    }
    if (bytes.size() > kManifestMaxBytes) return fail("manifest is larger than 64 KiB");
    ManifestCursor c{bytes.data(), bytes.size(), 4};
    Manifest m;
    m.format_version = c.u32();
    m.runtime_abi = c.u32();
    m.captured_frame = c.u64();
    m.captured_tick = c.u64();
    const uint8_t complete = c.u8();
    if (!c.ok || complete > 1) return fail("manifest header is truncated or invalid");
    m.capture_complete = complete == 1;
    m.runtime_version = c.str(kManifestMaxString);
    m.game_id = c.str(kManifestMaxString);
    m.game_build = c.str(kManifestMaxString);
    m.platform = c.str(kManifestMaxString);
    m.mod_fingerprint = c.str(kManifestMaxString);
    if (!c.ok) return fail("manifest identity fields are empty or malformed");
    const uint16_t nf = c.u16();
    if (!c.ok || nf > kManifestMaxFeatures) return fail("manifest has too many required features");
    for (uint16_t i = 0; i < nf; ++i) {
        std::string f = c.str(kManifestMaxFeature);
        if (!c.ok) return fail("manifest feature name is malformed");
        if (has_string(m.required_features, f)) return fail("manifest repeats feature '" + f + "'");
        m.required_features.push_back(std::move(f));
    }
    const uint16_t ns = c.u16();
    if (!c.ok || ns > kManifestMaxSections) return fail("manifest has too many sections");
    for (uint16_t i = 0; i < ns; ++i) {
        ManifestSection s;
        s.tag = c.str(kManifestMaxSectionTag);
        const uint8_t req = c.u8();
        s.size = c.u64();
        s.checksum = c.u64();
        if (!c.ok || req > 1) return fail("manifest section entry is malformed");
        if (s.tag == kManifestTag) return fail("the manifest cannot list itself as a section");
        if (has_section(m.sections, s.tag)) return fail("manifest repeats section '" + s.tag + "'");
        s.required = req == 1;
        m.sections.push_back(std::move(s));
    }
    if (!c.ok || c.pos != bytes.size()) return fail("manifest has trailing or missing bytes");
    *out = std::move(m);
    return true;
}

}  // namespace

bool encode_manifest(const Manifest& m, std::vector<uint8_t>* out, std::string* err) {
    auto fail = [&](const std::string& msg) {
        if (err) *err = msg;
        if (out) out->clear();
        return false;
    };
    if (!out) return fail("no output buffer");
    // Not static: these point into this call's manifest.
    const std::pair<const char*, const std::string*> kIdentity[] = {
        {"runtime_version", &m.runtime_version}, {"game_id", &m.game_id}, {"game_build", &m.game_build},
        {"platform", &m.platform}, {"mod_fingerprint", &m.mod_fingerprint},
    };
    for (const auto& f : kIdentity) {
        if (f.second->empty()) return fail(std::string("manifest ") + f.first + " is empty");
        if (f.second->size() > kManifestMaxString) return fail(std::string("manifest ") + f.first + " is too long");
    }
    if (m.required_features.size() > kManifestMaxFeatures) return fail("manifest has too many required features");
    for (size_t i = 0; i < m.required_features.size(); ++i) {
        const std::string& f = m.required_features[i];
        if (f.empty() || f.size() > kManifestMaxFeature) return fail("manifest feature name is empty or too long");
        for (size_t j = 0; j < i; ++j)
            if (m.required_features[j] == f) return fail("manifest repeats feature '" + f + "'");
    }
    if (m.sections.size() > kManifestMaxSections) return fail("manifest has too many sections");
    for (size_t i = 0; i < m.sections.size(); ++i) {
        const ManifestSection& s = m.sections[i];
        if (s.tag.empty() || s.tag.size() > kManifestMaxSectionTag) return fail("manifest section tag is empty or too long");
        if (s.tag == kManifestTag) return fail("the manifest cannot list itself as a section");
        for (size_t j = 0; j < i; ++j)
            if (m.sections[j].tag == s.tag) return fail("manifest repeats section '" + s.tag + "'");
    }
    std::vector<uint8_t> b;
    b.insert(b.end(), kManifestMagic, kManifestMagic + 4);
    put_u32(b, m.format_version);
    put_u32(b, m.runtime_abi);
    put_u64(b, m.captured_frame);
    put_u64(b, m.captured_tick);
    b.push_back(m.capture_complete ? 1 : 0);
    put_str(b, m.runtime_version);
    put_str(b, m.game_id);
    put_str(b, m.game_build);
    put_str(b, m.platform);
    put_str(b, m.mod_fingerprint);
    put_u16(b, static_cast<uint16_t>(m.required_features.size()));
    for (const std::string& f : m.required_features) put_str(b, f);
    put_u16(b, static_cast<uint16_t>(m.sections.size()));
    for (const ManifestSection& s : m.sections) {
        put_str(b, s.tag);
        b.push_back(s.required ? 1 : 0);
        put_u64(b, s.size);
        put_u64(b, s.checksum);
    }
    if (b.size() > kManifestMaxBytes) return fail("manifest is larger than 64 KiB");
    *out = std::move(b);
    return true;
}

bool decode_manifest(const std::vector<uint8_t>& bytes, Manifest* out, std::string* err) {
    return decode_manifest_raw(bytes, out, err, nullptr);
}

ReaderSupport current_support() {
    ReaderSupport r;
    r.runtime_abi = kSnapshotAbi;
#if defined(NXRT_HOST_ID)
    r.runtime_version = NXRT_HOST_ID;
#else
    r.runtime_version = "weavecore";
#endif
#if defined(NXRT_BUILD_COMMIT)
    if (*NXRT_BUILD_COMMIT) {
        r.runtime_version += "+";
        r.runtime_version += NXRT_BUILD_COMMIT;
    } else
#endif
        r.runtime_version += "+unknown";
#if defined(_WIN32)
#if defined(_M_ARM64)
    r.platform = "windows-arm64";
#elif defined(_M_IX86)
    r.platform = "windows-x86";
#else
    r.platform = "windows-x64";
#endif
#elif defined(__linux__)
#if defined(__aarch64__)
    r.platform = "linux-aarch64";
#elif defined(__x86_64__)
    r.platform = "linux-x86_64";
#else
    r.platform = "linux";
#endif
#else
    r.platform = "unknown";
#endif
    // The game build identity comes from the installed game's ExeFS main executable (NSO build ID when present, otherwise a
    // labeled deterministic exefs fingerprint); it is empty when no identity can be found, and validate_snapshot refuses to
    // treat an unknown identity as compatible. The mod fingerprint is published from the same enabled-mod scan the loader
    // uses; both are compatibility identifiers (FNV-1a), not security signatures.
    r.game_id = game::info().id;
    r.game_build = game_identity::current().build;
    r.mod_fingerprint = services::modapi::mod_fingerprint();
    return r;
}

const char* reject_text(Reject r) {
    switch (r) {
        case Reject::None: return "compatible";
        case Reject::EmptySlot: return "empty slot";
        case Reject::InvalidContainer: return "unreadable or corrupt state file";
        case Reject::MissingManifest: return "missing manifest";
        case Reject::BadManifest: return "bad manifest";
        case Reject::UnsupportedManifest: return "unsupported manifest format";
        case Reject::IncompleteCapture: return "incomplete capture";
        case Reject::UnsupportedPlatform: return "different platform";
        case Reject::RuntimeAbiMismatch: return "different runtime ABI";
        case Reject::RuntimeVersionMismatch: return "different runtime build";
        case Reject::GameMismatch: return "different game build";
        case Reject::GameBuildUnknown: return "game build identity unknown";
        case Reject::ModMismatch: return "different mod set";
        case Reject::MissingRequiredFeature: return "missing required feature";
        case Reject::UnsupportedRequiredSection: return "unsupported required section";
        case Reject::MissingRequiredSection: return "missing required section";
        case Reject::UnlistedSection: return "undeclared section";
        case Reject::SectionMismatch: return "section size or checksum mismatch";
    }
    return "unknown";
}

Validation validate_snapshot(const std::vector<Section>& sections, const ReaderSupport& reader) {
    auto rej = [](Reject code, std::string why) { return Validation{code, std::move(why)}; };
    // 1. Manifest section: present once, EWMF, format 1, decodable.
    const Section* man = nullptr;
    for (const Section& s : sections) {
        if (s.tag != kManifestTag) continue;
        if (man) return rej(Reject::BadManifest, "state has more than one manifest section");
        man = &s;
    }
    if (!man) return rej(Reject::MissingManifest, "state has no manifest section");
    Manifest m;
    std::string perr;
    bool unsupported = false;
    if (!decode_manifest_raw(man->bytes, &m, &perr, &unsupported)) {
        if (unsupported) return rej(Reject::UnsupportedManifest, perr);
        return rej(Reject::BadManifest, perr);
    }
    // 2. Structural section table: no duplicate tags, every non-manifest section declared by the manifest.
    std::vector<const Section*> actual;
    for (const Section& s : sections) {
        if (s.tag == kManifestTag) continue;
        for (const Section* a : actual)
            if (a->tag == s.tag) return rej(Reject::BadManifest, "state has duplicate section '" + s.tag + "'");
        actual.push_back(&s);
    }
    for (const Section* a : actual)
        if (!has_section(m.sections, a->tag)) return rej(Reject::UnlistedSection, "section '" + a->tag + "' is not declared in the manifest");
    // 3. Capture completeness and compatibility.
    if (!m.capture_complete) return rej(Reject::IncompleteCapture, "capture was not completed; the state is not loadable");
    if (m.platform != reader.platform)
        return rej(Reject::UnsupportedPlatform, "state platform '" + m.platform + "' does not match runtime platform '" + reader.platform + "'");
    if (m.runtime_abi != reader.runtime_abi)
        return rej(Reject::RuntimeAbiMismatch, "state ABI " + std::to_string(m.runtime_abi) + " does not match runtime ABI " + std::to_string(reader.runtime_abi));
    if (m.runtime_version != reader.runtime_version)
        return rej(Reject::RuntimeVersionMismatch, "state runtime '" + m.runtime_version + "' does not match runtime build '" + reader.runtime_version + "'");
    if (reader.game_build.empty())
        return rej(Reject::GameBuildUnknown, "runtime game build identity is unknown; state build '" + m.game_build + "' cannot be verified");
    // Legacy compatibility: snapshots captured before the game module rename
    // carry the old game id. Only the renamed id accepts that alias; a different
    // game id is still rejected, and the game build must match exactly.
    const bool legacy_game_id = reader.game_id == "fortunesweave" && m.game_id == "fefw";
    if ((m.game_id != reader.game_id && !legacy_game_id) || m.game_build != reader.game_build)
        return rej(Reject::GameMismatch, "state game '" + m.game_id + "' build '" + m.game_build + "' does not match '" + reader.game_id + "' build '" + reader.game_build + "'");
    if (m.mod_fingerprint != reader.mod_fingerprint)
        return rej(Reject::ModMismatch, "state mods '" + m.mod_fingerprint + "' do not match runtime mods '" + reader.mod_fingerprint + "'");
    for (const std::string& f : m.required_features)
        if (!has_string(reader.features, f)) return rej(Reject::MissingRequiredFeature, "runtime does not implement required feature '" + f + "'");
    // 4. Section contract: unknown required refused, required present, size and checksum match. Optional sections may be omitted.
    for (const ManifestSection& d : m.sections) {
        const bool known = has_string(reader.known_sections, d.tag);
        const Section* a = nullptr;
        for (const Section* s : actual)
            if (s->tag == d.tag) { a = s; break; }
        if (d.required && !known) return rej(Reject::UnsupportedRequiredSection, "required section '" + d.tag + "' is not supported by this runtime");
        if (!a) {
            if (d.required) return rej(Reject::MissingRequiredSection, "required section '" + d.tag + "' is missing");
            continue;
        }
        if (a->bytes.size() != d.size || checksum_bytes(a->bytes.data(), a->bytes.size()) != d.checksum)
            return rej(Reject::SectionMismatch, "section '" + d.tag + "' does not match its declared size or checksum");
    }
    // 5. Sections this reader needs, whichever way the manifest marked them.
    for (const std::string& tag : reader.required_sections) {
        bool present = false;
        for (const Section* a : actual)
            if (a->tag == tag) { present = true; break; }
        if (!present) return rej(Reject::MissingRequiredSection, "this runtime needs section '" + tag + "', which is missing");
    }
    return {};
}

SlotValidation validate_slot_state(const std::string& storage_dir, int slot, const ReaderSupport& reader) {
    SlotValidation out;
    out.slot = scan_slot(storage_dir, slot);
    auto fail = [&](Reject code, std::string why) {
        out.state.code = code;
        out.state.reason = std::move(why);
        return out;
    };
    if (out.slot.status == Status::Empty) return fail(Reject::EmptySlot, "slot " + std::to_string(slot) + " is empty");
    if (out.slot.state_path.empty()) return fail(Reject::InvalidContainer, "slot " + std::to_string(slot) + " has no state file");
    std::vector<Section> sections;
    std::string cerr;
    ContainerError kind = ContainerError::None;
    if (!read_container(out.slot.state_path, &sections, &cerr, &kind)) return fail(Reject::InvalidContainer, cerr);
    out.state = validate_snapshot(sections, reader);
    return out;
}

}  // namespace nxrt::save_state
