// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <cctype>
#include <cstdint>
#include <string_view>

namespace nxrt::services {

enum class Language : uint32_t {   // nn::settings::Language / set LanguageCode order (Switchbrew "Settings services")
    Japanese = 0, AmericanEnglish, French, German, Italian, Spanish, Chinese, Korean, Dutch, Portuguese, Russian, Taiwanese,
    BritishEnglish, CanadianFrench, LatinAmericanSpanish, SimplifiedChinese, TraditionalChinese, BrazilianPortuguese, Count
};

struct LangName {
    const char* name;
    Language lang;
    const char* code;
};
inline constexpr LangName kLangs[] = {
    {"Japanese", Language::Japanese, "ja"},
    {"AmericanEnglish", Language::AmericanEnglish, "en-US"},
    {"French", Language::French, "fr"},
    {"German", Language::German, "de"},
    {"Italian", Language::Italian, "it"},
    {"Spanish", Language::Spanish, "es"},
    {"Chinese", Language::Chinese, "zh-CN"},
    {"Korean", Language::Korean, "ko"},
    {"Dutch", Language::Dutch, "nl"},
    {"Portuguese", Language::Portuguese, "pt"},
    {"Russian", Language::Russian, "ru"},
    {"Taiwanese", Language::Taiwanese, "zh-TW"},
    {"BritishEnglish", Language::BritishEnglish, "en-GB"},
    {"CanadianFrench", Language::CanadianFrench, "fr-CA"},
    {"LatinAmericanSpanish", Language::LatinAmericanSpanish, "es-419"},
    {"SimplifiedChinese", Language::SimplifiedChinese, "zh-Hans"},
    {"TraditionalChinese", Language::TraditionalChinese, "zh-Hant"},
    {"BrazilianPortuguese", Language::BrazilianPortuguese, "pt-BR"},
};

// The settings service and both controls.ini editors accept a name or a language code.
inline const LangName* find_language(std::string_view value) {
    auto matches = [value](std::string_view key) {
        if (value.size() != key.size()) return false;
        for (size_t i = 0; i < key.size(); ++i)
            if (std::tolower(static_cast<unsigned char>(value[i])) != std::tolower(static_cast<unsigned char>(key[i]))) return false;
        return true;
    };
    for (const LangName& n : kLangs)
        if (matches(n.name) || matches(n.code)) return &n;
    return nullptr;
}

}  // namespace nxrt::services
