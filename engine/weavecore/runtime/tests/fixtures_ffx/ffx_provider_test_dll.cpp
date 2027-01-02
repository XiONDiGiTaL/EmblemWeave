// SPDX-License-Identifier: GPL-3.0-or-later
// Stand-in FidelityFX SDK 2.4 DLL for the runtime probe regression tests. It exports the query API and reports the
// provider list of an older Radeon GPU: FSR 3.1.6 only, no FSR 4.1.2. CMake builds it as the upscaler DLL and as the
// loader-named DLL so the loader-selection path can be tested.
#include "ffx_api.h"

namespace {
constexpr uint64_t kVersionId = 17700776140660019206ull;   // the FSR 3.1.6 provider id from the SDK 2.4 DLL
constexpr const char* kVersionName = "3.1.6";
}  // namespace

extern "C" FFX_API_ENTRY ffxReturnCode_t ffxQuery(ffxContext*, ffxQueryDescHeader* desc) {
    if (!desc || desc->type != FFX_API_QUERY_DESC_TYPE_GET_VERSIONS) return FFX_API_RETURN_ERROR_UNKNOWN_DESCTYPE;
    auto* query = reinterpret_cast<ffxQueryDescGetVersions*>(desc);
    if (!query->outputCount) return FFX_API_RETURN_ERROR_PARAMETER;
    if (!query->versionIds || !query->versionNames) {
        *query->outputCount = 1;   // count-only query
        return FFX_API_RETURN_OK;
    }
    if (*query->outputCount < 1) return FFX_API_RETURN_ERROR_PARAMETER;
    query->versionIds[0] = kVersionId;
    query->versionNames[0] = kVersionName;
    *query->outputCount = 1;
    return FFX_API_RETURN_OK;
}
