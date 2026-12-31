#pragma once

#include "pch.h"

namespace asako
{
    enum class ThemeFamilyId : int
    {
        Paper = 0,
        Sepia = 1,
        Obsidian = 2,
        Midnight = 3,
        PluginCustom = 4,
    };

    enum class AppearanceMode : int
    {
        System = 0,
        Light = 1,
        Dark = 2,
    };

    // Exact 9-slot palette shared with AsakoView DESIGN_SYSTEM.md & Theme::palette()
    struct ThemePalette
    {
        bool isDark = false;
        winrt::Windows::UI::Color canvas{};    // 阅读画布
        winrt::Windows::UI::Color chrome{};    // 标题栏 / 标签栏
        winrt::Windows::UI::Color surface{};   // 工具栏 / 侧栏
        winrt::Windows::UI::Color elevated{};  // 浮层 / 弹窗
        winrt::Windows::UI::Color line{};      // 分隔线
        winrt::Windows::UI::Color ink{};       // 正文
        winrt::Windows::UI::Color muted{};     // 次文
        winrt::Windows::UI::Color accent{};    // 强调色
        winrt::Windows::UI::Color soft{};      // 柔和高亮

        winrt::Windows::UI::Color OnAccent() const;
    };

    class ThemeManager
    {
    public:
        static ThemePalette GetPalette(ThemeFamilyId family, bool dark);
        static void SetPluginPalette(const ThemePalette& palette, std::wstring const& name);
        static winrt::hstring PluginThemeName();
        static bool HasPluginPalette();

        static bool ResolveIsDark(AppearanceMode mode);
        static winrt::hstring FamilyDisplayName(ThemeFamilyId family);
        static winrt::hstring FamilyIdString(ThemeFamilyId family);

        static ThemeFamilyId LoadSavedFamily();
        static AppearanceMode LoadSavedAppearance();
        static double LoadSavedUiScale();
        static void SaveFamily(ThemeFamilyId family);
        static void SaveAppearance(AppearanceMode mode);
        static void SaveUiScale(double scale);

        static winrt::Windows::UI::Xaml::Media::SolidColorBrush Brush(winrt::Windows::UI::Color c);
        static winrt::Windows::UI::Color ColorFromHex(uint32_t rgb, uint8_t alpha = 255);
        static std::optional<winrt::Windows::UI::Color> ParseHexString(std::wstring_view hex);
    };
}
