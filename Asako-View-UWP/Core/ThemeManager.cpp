#include "pch.h"
#include "ThemeManager.h"

using namespace winrt::Windows::Storage;
using namespace winrt::Windows::UI;
using namespace winrt::Windows::UI::ViewManagement;
using namespace winrt::Windows::UI::Xaml::Media;

namespace asako
{
    namespace
    {
        struct FamilyHex
        {
            uint32_t light[9];
            uint32_t dark[9];
        };

        // Order: canvas, chrome, surface, elevated, line, ink, muted, accent, soft
        constexpr FamilyHex kFamilies[4] = {
            // 0: 宣纸 Paper
            {
                { 0xECE9E2, 0xF4F2EC, 0xFAF9F5, 0xFFFFFF, 0xD7D2C8, 0x20221F, 0x605E55, 0x285F78, 0xE0EDF2 },
                { 0x191B1B, 0x202323, 0x242827, 0x2D3230, 0x424945, 0xE8E7DD, 0xB2B5AC, 0x8CC9DC, 0x293E45 }
            },
            // 1: 护眼纸感 Sepia
            {
                { 0xE7DEC9, 0xEFE8D7, 0xF7F2E6, 0xFCF9F0, 0xD9CBB0, 0x302419, 0x64553C, 0x84471E, 0xEEE1CD },
                { 0x1E1914, 0x28211B, 0x30271F, 0x392E24, 0x564637, 0xF0E3C9, 0xBFAE97, 0xEAB47F, 0x493322 }
            },
            // 2: 曜石 Obsidian
            {
                { 0xE3E8EE, 0xEBF0F5, 0xF5F8FC, 0xFFFFFF, 0xCBD4DE, 0x192430, 0x4D5E71, 0x1F5B87, 0xDCEAF6 },
                { 0x131417, 0x191B20, 0x1F2229, 0x272B34, 0x3A414C, 0xECEBE6, 0xA1AAB9, 0x78B9E0, 0x213340 }
            },
            // 3: 深夜 Midnight
            {
                { 0xE9E8F0, 0xF1F1F7, 0xFAFAFF, 0xFFFFFF, 0xD5D6E2, 0x191C2E, 0x565D75, 0x414FA0, 0xE5E8FA },
                { 0x030406, 0x0B0D12, 0x10131A, 0x191D27, 0x2A3040, 0xF0F1F8, 0x9EA5BB, 0x9BB9FF, 0x202C47 }
            },
        };

        double LinearChannel(uint8_t byte)
        {
            const double v = byte / 255.0;
            return (v <= 0.04045) ? (v / 12.92) : std::pow((v + 0.055) / 1.055, 2.4);
        }

        double Luminance(Color c)
        {
            return 0.2126 * LinearChannel(c.R) + 0.7152 * LinearChannel(c.G) + 0.0722 * LinearChannel(c.B);
        }

        constexpr const wchar_t* kKeyFamily = L"ThemeFamily";
        constexpr const wchar_t* kKeyObsidianMigration = L"ObsidianDefaultMigratedV1";
        constexpr const wchar_t* kKeyAppearance = L"AppearanceMode";
        constexpr const wchar_t* kKeyUiScale = L"UiScale";

        bool g_hasPluginPalette = false;
        ThemePalette g_pluginPalette{};
        std::wstring g_pluginThemeName;
    }

    Color ThemePalette::OnAccent() const
    {
        return Luminance(accent) > 0.17912878
            ? ThemeManager::ColorFromHex(0x101214)
            : ThemeManager::ColorFromHex(0xFFFFFF);
    }

    Color ThemeManager::ColorFromHex(uint32_t rgb, uint8_t alpha)
    {
        return ColorHelper::FromArgb(
            alpha,
            static_cast<uint8_t>((rgb >> 16) & 0xFF),
            static_cast<uint8_t>((rgb >> 8) & 0xFF),
            static_cast<uint8_t>(rgb & 0xFF));
    }

    SolidColorBrush ThemeManager::Brush(Color c)
    {
        return SolidColorBrush(c);
    }

    ThemePalette ThemeManager::GetPalette(ThemeFamilyId family, bool dark)
    {
        if (family == ThemeFamilyId::PluginCustom && g_hasPluginPalette)
        {
            return g_pluginPalette;
        }
        int idx = static_cast<int>(family);
        if (idx < 0 || idx > 3) idx = 0;
        const uint32_t* slots = dark ? kFamilies[idx].dark : kFamilies[idx].light;

        ThemePalette p{};
        p.isDark = dark;
        p.canvas = ColorFromHex(slots[0]);
        p.chrome = ColorFromHex(slots[1]);
        p.surface = ColorFromHex(slots[2]);
        p.elevated = ColorFromHex(slots[3]);
        p.line = ColorFromHex(slots[4]);
        p.ink = ColorFromHex(slots[5]);
        p.muted = ColorFromHex(slots[6]);
        p.accent = ColorFromHex(slots[7]);
        p.soft = ColorFromHex(slots[8]);
        return p;
    }

    bool ThemeManager::ResolveIsDark(AppearanceMode mode)
    {
        if (mode == AppearanceMode::Light) return false;
        if (mode == AppearanceMode::Dark) return true;

        try
        {
            UISettings settings;
            Color bg = settings.GetColorValue(UIColorType::Background);
            return Luminance(bg) < 0.25;
        }
        catch (...)
        {
            return false;
        }
    }

    void ThemeManager::SetPluginPalette(const ThemePalette& palette, std::wstring const& name)
    {
        g_pluginPalette = palette;
        g_pluginThemeName = name;
        g_hasPluginPalette = true;
    }

    winrt::hstring ThemeManager::PluginThemeName()
    {
        return g_pluginThemeName.empty() ? L"插件主题" : winrt::hstring(g_pluginThemeName);
    }

    bool ThemeManager::HasPluginPalette()
    {
        return g_hasPluginPalette;
    }

    std::optional<Color> ThemeManager::ParseHexString(std::wstring_view hex)
    {
        while (!hex.empty() && (hex.front() == L'#' || hex.front() == L' ')) hex.remove_prefix(1);
        if (hex.size() != 6) return std::nullopt;
        uint32_t value = 0;
        for (wchar_t ch : hex)
        {
            uint32_t d = 0;
            if (ch >= L'0' && ch <= L'9') d = ch - L'0';
            else if (ch >= L'a' && ch <= L'f') d = 10 + (ch - L'a');
            else if (ch >= L'A' && ch <= L'F') d = 10 + (ch - L'A');
            else return std::nullopt;
            value = (value << 4) | d;
        }
        return ColorFromHex(value);
    }

    winrt::hstring ThemeManager::FamilyDisplayName(ThemeFamilyId family)
    {
        switch (family)
        {
        case ThemeFamilyId::Paper: return L"宣纸 Paper";
        case ThemeFamilyId::Sepia: return L"护眼纸感 Sepia";
        case ThemeFamilyId::Obsidian: return L"曜石 Obsidian";
        case ThemeFamilyId::Midnight: return L"深夜 Midnight";
        case ThemeFamilyId::PluginCustom: return PluginThemeName();
        default: return L"宣纸 Paper";
        }
    }

    winrt::hstring ThemeManager::FamilyIdString(ThemeFamilyId family)
    {
        switch (family)
        {
        case ThemeFamilyId::Paper: return L"paper";
        case ThemeFamilyId::Sepia: return L"sepia";
        case ThemeFamilyId::Obsidian: return L"obsidian";
        case ThemeFamilyId::Midnight: return L"midnight";
        case ThemeFamilyId::PluginCustom: return L"plugin";
        default: return L"paper";
        }
    }

    ThemeFamilyId ThemeManager::LoadSavedFamily()
    {
        try
        {
            auto values = ApplicationData::Current().LocalSettings().Values();
            bool migrated = values.TryLookup(kKeyObsidianMigration) != nullptr;
            int saved = -1;
            if (auto v = values.TryLookup(kKeyFamily))
            {
                int i = winrt::unbox_value_or<int>(v, 0);
                if (i >= 0 && i <= 3) saved = i;
            }
            if (!migrated)
            {
                values.Insert(kKeyObsidianMigration, winrt::box_value(1));
                if (saved == static_cast<int>(ThemeFamilyId::Paper))
                {
                    values.Insert(kKeyFamily, winrt::box_value(static_cast<int>(ThemeFamilyId::Obsidian)));
                    return ThemeFamilyId::Obsidian;
                }
                if (saved >= 0) return static_cast<ThemeFamilyId>(saved);
                return ThemeFamilyId::Obsidian;
            }
            if (saved >= 0) return static_cast<ThemeFamilyId>(saved);
        }
        catch (...) {}
        // 1.11.0: old default Paper migrates once to Obsidian; later explicit
        // Paper choices are preserved because the migration marker is set.
        return ThemeFamilyId::Obsidian;
    }

    AppearanceMode ThemeManager::LoadSavedAppearance()
    {
        try
        {
            auto values = ApplicationData::Current().LocalSettings().Values();
            if (auto v = values.TryLookup(kKeyAppearance))
            {
                int i = winrt::unbox_value_or<int>(v, 0);
                if (i >= 0 && i <= 2) return static_cast<AppearanceMode>(i);
            }
        }
        catch (...) {}
        return AppearanceMode::System;
    }

    double ThemeManager::LoadSavedUiScale()
    {
        try
        {
            auto values = ApplicationData::Current().LocalSettings().Values();
            if (auto v = values.TryLookup(kKeyUiScale))
            {
                double s = winrt::unbox_value_or<double>(v, 1.0);
                return std::clamp(s, 0.85, 1.40);
            }
        }
        catch (...) {}
        return 1.0;
    }

    void ThemeManager::SaveFamily(ThemeFamilyId family)
    {
        try
        {
            ApplicationData::Current().LocalSettings().Values().Insert(kKeyFamily, winrt::box_value(static_cast<int>(family)));
        }
        catch (...) {}
    }

    void ThemeManager::SaveAppearance(AppearanceMode mode)
    {
        try
        {
            ApplicationData::Current().LocalSettings().Values().Insert(kKeyAppearance, winrt::box_value(static_cast<int>(mode)));
        }
        catch (...) {}
    }

    void ThemeManager::SaveUiScale(double scale)
    {
        try
        {
            ApplicationData::Current().LocalSettings().Values().Insert(kKeyUiScale, winrt::box_value(std::clamp(scale, 0.85, 1.40)));
        }
        catch (...) {}
    }
}
