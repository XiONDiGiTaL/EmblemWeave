// SPDX-License-Identifier: GPL-3.0-or-later
// nxp.host version 1: this runtime's identity as a versioned interface (NxModApi v6 get_interface). Trinity's
// include/nxp/nxp.h defines the contract (NXP_INTERFACE_HOST, NxpHostInfoApi); include/nxrt/mod_nxp.h mirrors it with the
// byte layout pinned by static asserts. Before this existed the launcher documentation listed nxp.host among the names a
// mod can ask for, but nothing registered it, so get_interface answered NULL for a name the contract says is available.
//
// The table is built once and never changes: the strings are static, and the capabilities describe what a code mod can
// reach through this host. They are advisory only — get_interface stays authoritative, e.g. nxp.capture answers NULL
// while no renderer is bound even though NXP_CAP_CAPTURE is set here.
#include "nxrt/mod_nxp.h"

#include "nxrt/mod_api.h"
#include "nxrt/log.h"

namespace nxrt::nxmod::nxp {
namespace {

// The build's identity, for a bug report: the runtime is compiled per game build, and this is the string the About panel
// shows. A build without the generated header reports an empty string rather than inventing a version.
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
constexpr const char* kHostId = NXRT_HOST_ID;
#else
constexpr const char* kHostId = "";
#endif
#if defined(NXRT_HOST_NAME)
constexpr const char* kHostName = NXRT_HOST_NAME;
#else
constexpr const char* kHostName = "";
#endif

HostInfo g_table{};

const bool g_ready = [] {
    g_table.size = kHostInfoShortSize;   // no game_language yet: see the header
    g_table.version = kVersion;
    g_table.api_version = NXMOD_API_VERSION;
    g_table.abi_version = 1;             // NXP_ABI_VERSION
    g_table.host_id = kHostId;
    g_table.host_name = kHostName;
    g_table.host_version = kBuildIdentity;
    g_table.capabilities = kCapHostInfo | kCapLog | kCapUiPanel | kCapFrame | kCapNxmod | kCapInput | kCapCapture;
    g_table.game_language = nullptr;
    return true;
}();

}  // namespace

const HostInfo* host_table() {
    (void)g_ready;
    return &g_table;
}

}  // namespace nxrt::nxmod::nxp
