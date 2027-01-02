// SPDX-License-Identifier: GPL-3.0-or-later
// nxp.host version 1: this runtime's identity as a versioned interface (NxModApi v6 get_interface). Trinity's
// include/nxp/nxp.h defines the contract (NXP_INTERFACE_HOST, NxpHostInfoApi); include/nxrt/mod_nxp.h mirrors it with the
// byte layout pinned by static asserts. Before this existed the launcher documentation listed nxp.host among the names a
// mod can ask for, but nothing registered it, so get_interface answered NULL for a name the contract says is available.
//
// The table is built once, on first use, and never changes: the strings are static, and the capabilities describe what a
// code mod can reach through this host. They are advisory only - get_interface stays authoritative, e.g. nxp.capture
// answers NULL while no renderer is bound even though NXP_CAP_CAPTURE is set here.
#include "nxrt/mod_nxp.h"

#include "nxrt/mod_api.h"
#include "nxrt/mod_notice.h"
#include "nxrt/log.h"
#include "nxrt/services.h"

namespace nxrt::nxmod::nxp {
namespace {

// The build's identity, for a bug report: the runtime is compiled per game build, and this is the string the About panel
// shows (NXRT_BUILD_COMMIT, defined on the nxrt target). A build without git reports an empty string rather than inventing a
// version.
constexpr const char* kBuildIdentity =
#ifdef NXRT_BUILD_COMMIT
    NXRT_BUILD_COMMIT;
#else
    "";
#endif

// The host's id and name are build inputs (NXRT_HOST_ID / NXRT_HOST_NAME, runtime/CMakeLists.txt), because this source is
// shared by several hosts: EmblemWeave's game build sets them to its own product, and a plain build of this tree answers
// with the project it lives in. Nothing here may name one host, or a different host's build would misreport itself. A build
// that sets neither reports an empty id, which a mod reads as unknown.
#if defined(NXRT_HOST_ID)
constexpr const char* kProductId = NXRT_HOST_ID;
#else
constexpr const char* kProductId = "";
#endif
#if defined(NXRT_HOST_NAME)
constexpr const char* kProductName = NXRT_HOST_NAME;
#else
constexpr const char* kProductName = "";
#endif

}  // namespace

// nn::settings Language -> Trinity's canonical tag. The runtime's own language codes ("en-US", "ja", "fr") are the 8-byte
// strings the settings services return, not BCP-47, so they cannot be published as they are: the tag comes from this table.
const char* language_tag(uint32_t language) {
    using L = ::nxrt::services::Language;
    switch (static_cast<L>(language)) {
    case L::Japanese: return kLanguageJaJp;
    case L::AmericanEnglish: return kLanguageEnUs;
    case L::French: return kLanguageFrFr;
    case L::German: return kLanguageDeDe;
    case L::Italian: return kLanguageItIt;
    case L::Spanish: return kLanguageEsEs;
    case L::Chinese: return kLanguageZhCn;
    case L::Korean: return kLanguageKoKr;
    case L::Dutch: return kLanguageNlNl;
    case L::Portuguese: return kLanguagePtPt;
    case L::Russian: return kLanguageRuRu;
    case L::Taiwanese: return kLanguageZhTw;
    case L::BritishEnglish: return kLanguageEnGb;
    case L::CanadianFrench: return kLanguageFrCa;
    case L::LatinAmericanSpanish: return kLanguageEs419;
    case L::SimplifiedChinese: return kLanguageZhHans;
    case L::TraditionalChinese: return kLanguageZhHant;
    case L::BrazilianPortuguese: return kLanguagePtBr;
    case L::Count: break;
    }
    return nullptr;
}

const HostInfo* host_table() {
    // First use, not process start: the profile (including [system] language) is read from the config on its own first use,
    // and a mod asks for this interface once its DLL is loaded, long after. The table is immutable afterwards, as the
    // contract requires.
    static const HostInfo table = [] {
        HostInfo t{};
        const char* tag = language_tag(static_cast<uint32_t>(::nxrt::services::profile().language));
        t.size = tag ? kHostInfoSize : kHostInfoShortSize;   // the short table says "no language", per the contract
        t.version = kVersion;
        t.api_version = NXMOD_API_VERSION;
        t.abi_version = 1;             // NXP_ABI_VERSION
        t.host_id = kProductId;
        t.host_name = kProductName;
        t.host_version = kBuildIdentity;
        t.capabilities = kCapHostInfo | kCapLog | kCapUiPanel | kCapFrame | kCapNxmod | kCapInput | kCapCapture |
                         kCapRender | kCapNotice | kCapGraphics | (tag ? kCapGameLanguage : 0u);
        t.game_language = tag;
        if (tag) NXLOG_D("mods", "nxp.host: game language %s (%s)", tag, ::nxrt::services::language_code(
                                                                          ::nxrt::services::profile().language));
        return t;
    }();
    return &table;
}

void notice_post_nxp(int level, const char* text) { ::nxrt::modnotice::post("nxp", level, text); }

const NoticeTable* notice_table() {
    static const NoticeTable table = {sizeof(NoticeTable), kVersion, &notice_post_nxp};
    return &table;
}

}  // namespace nxrt::nxmod::nxp
