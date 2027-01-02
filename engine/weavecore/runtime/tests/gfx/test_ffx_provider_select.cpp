// SPDX-License-Identifier: GPL-3.0-or-later
// FidelityFX provider selection rules (extras/ffx_provider_select.h): FSR 4 only under [upscale] mode = fsr4, FSR 3
// pinned otherwise, and an FSR-4-only list refused when FSR 4 was not asked for.
#include <string>
#include <vector>

#include "test_framework.h"

#include "extras/ffx_provider_select.h"
#include "extras/temporal.h"
#include "nxrt/render_status.h"

NXTEST_GROUP(ffx_provider_select)

namespace {
using nxrt::extras::ffx_select::Choice;
using nxrt::extras::ffx_select::Version;

std::vector<Version> sdk24() {
    return {{17700776140655833092ull, "2.3.4"}, {17700776140660019206ull, "3.1.6"}, {17700776140664213506ull, "4.1.2"}};
}

const char* translate_fsr4_note_template(const char* s) {
    const std::string key(s);
    if (key == "FSR 4.1.2 is unavailable: %s Your FSR 4 selection is kept, but FSR 4 does not run. The FidelityFX path falls back to %s.")
        return "TR-FALLBACK: %s | %s";
    if (key == "FSR 4.1.2 is unavailable: %s Your FSR 4 selection is kept, but FSR 4 does not run, and no FSR 3.1 fallback is available.")
        return "TR-NO-FALLBACK: %s";
    if (key == "FSR 4.1.2 is not offered on this GPU/driver: %s %s is used instead when the FidelityFX upscaler runs.")
        return "TR-NOT-OFFERED: %s | %s";
    if (key == "FSR 4.1.2 is not offered: the runtime has not checked the FidelityFX provider yet. Your FSR 4 selection is kept.")
        return "TR-UNCHECKED";
    return s;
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

// One wording for the F1 menu, the Display page and the live render status: the reason and fallback cannot drift apart.
NXTEST(fsr4_unavailable_note_names_reason_and_fallback) {
    using nxrt::extras::Fsr4Note;
    nxrt::extras::Fsr4Capability cap;
    cap.checked = true;
    cap.available = false;
    cap.reason = "The FidelityFX provider on Test GPU offers FSR 3.1.6, not FSR 4.1.2.";
    cap.fallback = "FSR 3.1.6";
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::Selected),
             std::string("FSR 4.1.2 is unavailable: The FidelityFX provider on Test GPU offers FSR 3.1.6, not FSR 4.1.2. Your FSR 4 "
                         "selection is kept, but FSR 4 does not run. The FidelityFX path falls back to FSR 3.1.6."));
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::NotOffered),
             std::string("FSR 4.1.2 is not offered on this GPU/driver: The FidelityFX provider on Test GPU offers FSR 3.1.6, not FSR "
                         "4.1.2. FSR 3.1.6 is used instead when the FidelityFX upscaler runs."));
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::RuntimeStatus),
             std::string("FSR 4.1.2 is unavailable: The FidelityFX provider on Test GPU offers FSR 3.1.6, not FSR 4.1.2. Your FSR 4 "
                         "selection is kept, but FSR 4 does not run. The FidelityFX path falls back to FSR 3.1.6."));
}

NXTEST(fsr4_unavailable_note_handles_missing_reason_fallback_and_unchecked) {
    using nxrt::extras::Fsr4Note;
    nxrt::extras::Fsr4Capability cap;
    cap.checked = true;
    cap.available = false;
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::Selected),
             std::string("FSR 4.1.2 is unavailable: the runtime did not give a reason. Your FSR 4 selection is kept, but FSR 4 does "
                         "not run, and no FSR 3.1 fallback is available."));
    CHECK(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::NotOffered).empty());

    cap.available = true;
    CHECK(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::Selected).empty());
    CHECK(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::NotOffered).empty());

    nxrt::extras::Fsr4Capability unchecked;
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(unchecked, Fsr4Note::Selected),
             std::string("FSR 4.1.2 is not offered: the runtime has not checked the FidelityFX provider yet. Your FSR 4 selection is "
                         "kept."));
    CHECK(nxrt::extras::fsr4_unavailable_note(unchecked, Fsr4Note::NotOffered).empty());
}

NXTEST(fsr4_unavailable_note_fits_the_live_render_status) {
    nxrt::extras::Fsr4Capability cap;
    cap.checked = true;
    cap.reason = "The FidelityFX provider on Test GPU offers FSR 3.1.6, not FSR 4.1.2.";
    cap.fallback = "FSR 3.1.6";
    const std::string note = nxrt::extras::fsr4_unavailable_note(cap, nxrt::extras::Fsr4Note::RuntimeStatus);
    nxrt::render_status::set_fallback(true, note.c_str());
    const nxrt::render_status::Snapshot snapshot = nxrt::render_status::snapshot();
    CHECK_EQ(std::string(snapshot.reason), note);
    CHECK(snapshot.reason[sizeof(snapshot.reason) - 1] == '\0');
    nxrt::render_status::set_fallback(false, "");
}

NXTEST(fsr4_unavailable_note_translates_the_shared_templates) {
    using nxrt::extras::Fsr4Note;
    nxrt::extras::Fsr4Capability cap;
    cap.checked = true;
    cap.reason = "Reason text.";
    cap.fallback = "FSR 3.1.6";
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::Selected, translate_fsr4_note_template),
             std::string("TR-FALLBACK: Reason text. | FSR 3.1.6"));
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::RuntimeStatus, translate_fsr4_note_template),
             std::string("TR-FALLBACK: Reason text. | FSR 3.1.6"));
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::NotOffered, translate_fsr4_note_template),
             std::string("TR-NOT-OFFERED: Reason text. | FSR 3.1.6"));
    cap.fallback.clear();
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(cap, Fsr4Note::Selected, translate_fsr4_note_template),
             std::string("TR-NO-FALLBACK: Reason text."));
    nxrt::extras::Fsr4Capability unchecked;
    CHECK_EQ(nxrt::extras::fsr4_unavailable_note(unchecked, Fsr4Note::Selected, translate_fsr4_note_template), std::string("TR-UNCHECKED"));
}
