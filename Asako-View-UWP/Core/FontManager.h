#pragma once

#include "pch.h"

namespace asako
{
    enum class FontRole : int
    {
        Ui = 0,       // 界面默认字体
        Reading = 1,  // 文档阅读字体
        Heading = 2,  // 文档标题字体
        Mono = 3,     // 等宽 / 源码字体
    };

    struct FontFamilyEntry
    {
        std::wstring name;       // Canonical resolvable DirectWrite family name (e.g. "Microsoft YaHei")
        std::wstring label;      // Bilingual display label (e.g. "微软雅黑  /  Microsoft YaHei")
        std::wstring searchKey;  // Lowercased whitespace/hyphen-stripped `|`-joined localized aliases
    };

    struct FontSettings
    {
        std::wstring uiFont;
        std::wstring readingFont;
        std::wstring headingFont;
        std::wstring monoFont;
        double contentFontSize = 16.0; // 12.0 - 28.0 px

        std::wstring ResolvedName(FontRole role) const;
        winrt::Windows::UI::Xaml::Media::FontFamily ResolvedFamily(FontRole role) const;
    };

    class FontManager
    {
    public:
        static FontManager& Instance();

        static winrt::hstring RoleTitle(FontRole role);
        static std::wstring DefaultFontName(FontRole role);
        static winrt::hstring PreviewSample(FontRole role);

        static FontSettings LoadSaved();
        static void SaveRoleFont(FontRole role, std::wstring const& familyName);
        static void SaveContentFontSize(double px);

        // Enumerates installed system font families via DirectWrite (AppContainer-safe)
        // with full Chinese + English localized alias indexing. Cached after first call.
        std::vector<FontFamilyEntry> const& GetSystemFonts();
        std::vector<FontFamilyEntry> Search(std::wstring_view query);
        size_t IndexedFontCount();

    private:
        FontManager() = default;
        void EnsureIndexedLocked();

        std::mutex m_mutex;
        bool m_indexed = false;
        std::vector<FontFamilyEntry> m_fonts;
    };
}
