// SPDX-License-Identifier: GPL-3.0-or-later
// FidelityFX provider selection rules (extras/ffx_provider_select.h): FSR 4 only under [upscale] mode = fsr4, FSR 3
// pinned otherwise, and an FSR-4-only list refused when FSR 4 was not asked for.
#include <string>
#include <vector>

#include "test_framework.h"

#include "extras/ffx_provider_select.h"

NXTEST_GROUP(ffx_provider_select)

namespace {
using nxrt::extras::ffx_select::Choice;
using nxrt::extras::ffx_select::Version;

std::vector<Version> sdk24() {
    return {{17700776140655833092ull, "2.3.4"}, {17700776140660019206ull, "3.1.6"}, {17700776140664213506ull, "4.1.2"}};
}
}  // namespace

NXTEST(fsr4_mode_pins_fsr4_when_listed) {
    const Choice c = nxrt::extras::ffx_select::choose(sdk24(), true);
    CHECK(c.kind == Choice::Kind::Pinned);
    CHECK_EQ(c.id, 17700776140664213506ull);
    CHECK_EQ(c.name, std::string("4.1.2"));
}

NXTEST(other_modes_pin_fsr3_not_fsr4) {
    const Choice c = nxrt::extras::ffx_select::choose(sdk24(), false);
    CHECK(c.kind == Choice::Kind::Pinned);
    CHECK_EQ(c.id, 17700776140660019206ull);
    CHECK_EQ(c.name, std::string("3.1.6"));
}

NXTEST(fsr4_mode_pins_prefixed_name) {
    const std::vector<Version> v = {{7, "FSR 3.1.6"}, {9, "FSR 4.1.2"}};
    const Choice c = nxrt::extras::ffx_select::choose(v, true);
    CHECK(c.kind == Choice::Kind::Pinned);
    CHECK_EQ(c.id, 9ull);
}

NXTEST(fsr4_mode_falls_back_to_newest_when_not_listed) {
    const Choice c = nxrt::extras::ffx_select::choose({{2, "3.1.6"}, {1, "2.3.4"}}, true);
    CHECK(c.kind == Choice::Kind::FallbackNewest);
    CHECK_EQ(c.id, 0ull);
}

NXTEST(other_modes_refuse_an_fsr4_only_provider_list) {
    const Choice c = nxrt::extras::ffx_select::choose({{9, "4.1.2"}}, false);
    CHECK(c.kind == Choice::Kind::RejectOnlyFsr4);
    CHECK_EQ(c.name, std::string("4.1.2"));
}

NXTEST(other_modes_pin_newest_non_fsr4_when_no_fsr3) {
    const Choice c = nxrt::extras::ffx_select::choose({{9, "4.1.2"}, {2, "2.3.4"}}, false);
    CHECK(c.kind == Choice::Kind::Pinned);
    CHECK_EQ(c.id, 2ull);
    CHECK_EQ(c.name, std::string("2.3.4"));
}

NXTEST(empty_or_unknown_list_leaves_the_provider_default) {
    CHECK(nxrt::extras::ffx_select::choose({}, true).kind == Choice::Kind::FallbackNewest);
    CHECK(nxrt::extras::ffx_select::choose({}, false).kind == Choice::Kind::None);
    // "FSR 40" must not be mistaken for FSR 4.x.
    CHECK(nxrt::extras::ffx_select::major_is("FSR 4.1.2", '4'));
    CHECK(nxrt::extras::ffx_select::major_is("4.1.2", '4'));
    CHECK(!nxrt::extras::ffx_select::major_is("FSR 40.0", '4'));
    CHECK(!nxrt::extras::ffx_select::major_is("40.0", '4'));
}
