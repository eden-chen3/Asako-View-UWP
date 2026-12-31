#include "pch.h"
#include "FontManager.h"
#include <dwrite.h>
#include <wrl/client.h>

using Microsoft::WRL::ComPtr;
using namespace winrt::Windows::Storage;
using namespace winrt::Windows::UI::Xaml::Media;

namespace asako
{
    namespace
    {
        constexpr const wchar_t* kKeyFontUi = L"FontUi";
        constexpr const wchar_t* kKeyFontReading = L"FontReading";
        constexpr const wchar_t* kKeyFontHeading = L"FontHeading";
        constexpr const wchar_t* kKeyFontMono = L"FontMono";
        constexpr const wchar_t* kKeyContentFontSize = L"ContentFontSize";

        const wchar_t* KeyForRole(FontRole role)
        {
            switch (role)
            {
            case FontRole::Ui: return kKeyFontUi;
            case FontRole::Reading: return kKeyFontReading;
            case FontRole::Heading: return kKeyFontHeading;
            case FontRole::Mono: return kKeyFontMono;
            default: return kKeyFontUi;
            }
        }

        std::wstring NormalizeSearchKey(std::wstring_view s)
        {
            std::wstring out;
            out.reserve(s.size());
            for (wchar_t ch : s)
            {
                if (ch == L' ' || ch == L'\t' || ch == L'-' || ch == L'_') continue;
                if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
                out.push_back(ch);
            }
            return out;
        }

        std::wstring LowerAscii(std::wstring_view s)
        {
            std::wstring out(s);
            for (auto& ch : out)
            {
                if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
            }
            return out;
        }
    }

    std::wstring FontSettings::ResolvedName(FontRole role) const
    {
        std::wstring const* chosen = nullptr;
        switch (role)
        {
        case FontRole::Ui: chosen = &uiFont; break;
        case FontRole::Reading: chosen = &readingFont; break;
        case FontRole::Heading: chosen = &headingFont; break;
        case FontRole::Mono: chosen = &monoFont; break;
        }
        if (chosen && !chosen->empty()) return *chosen;
        return FontManager::DefaultFontName(role);
    }

    FontFamily FontSettings::ResolvedFamily(FontRole role) const
    {
        std::wstring name = ResolvedName(role);
        if (role == FontRole::Mono && monoFont.empty())
        {
            return FontFamily(L"Cascadia Mono, Consolas, Courier New");
        }
        return FontFamily(name);
    }

    FontManager& FontManager::Instance()
    {
        static FontManager s_mgr;
        return s_mgr;
    }

    winrt::hstring FontManager::RoleTitle(FontRole role)
    {
        switch (role)
        {
        case FontRole::Ui: return L"界面默认字体";
        case FontRole::Reading: return L"文档阅读字体";
        case FontRole::Heading: return L"文档标题字体";
        case FontRole::Mono: return L"等宽 / 源码字体";
        default: return L"界面默认字体";
        }
    }

    std::wstring FontManager::DefaultFontName(FontRole role)
    {
        switch (role)
        {
        case FontRole::Ui: return L"Microsoft YaHei UI";
        case FontRole::Reading: return L"Microsoft YaHei";
        case FontRole::Heading: return L"Microsoft YaHei UI";
        case FontRole::Mono: return L"Consolas";
        default: return L"Microsoft YaHei UI";
        }
    }

    winrt::hstring FontManager::PreviewSample(FontRole role)
    {
        if (role == FontRole::Mono)
            return L"Aa  0123   { let x = 42; }";
        return L"朝禊  ·  山色入窗来   Aa 123";
    }

    FontSettings FontManager::LoadSaved()
    {
        FontSettings s{};
        try
        {
            auto values = ApplicationData::Current().LocalSettings().Values();
            auto readStr = [&](const wchar_t* key) -> std::wstring {
                if (auto v = values.TryLookup(key))
                {
                    return std::wstring(winrt::unbox_value_or<winrt::hstring>(v, L""));
                }
                return {};
            };
            s.uiFont = readStr(kKeyFontUi);
            s.readingFont = readStr(kKeyFontReading);
            s.headingFont = readStr(kKeyFontHeading);
            s.monoFont = readStr(kKeyFontMono);
            if (auto v = values.TryLookup(kKeyContentFontSize))
            {
                s.contentFontSize = std::clamp(winrt::unbox_value_or<double>(v, 16.0), 12.0, 28.0);
            }
        }
        catch (...) {}
        return s;
    }

    void FontManager::SaveRoleFont(FontRole role, std::wstring const& familyName)
    {
        try
        {
            ApplicationData::Current().LocalSettings().Values().Insert(
                KeyForRole(role), winrt::box_value(winrt::hstring(familyName)));
        }
        catch (...) {}
    }

    void FontManager::SaveContentFontSize(double px)
    {
        try
        {
            ApplicationData::Current().LocalSettings().Values().Insert(
                kKeyContentFontSize, winrt::box_value(std::clamp(px, 12.0, 28.0)));
        }
        catch (...) {}
    }

    void FontManager::EnsureIndexedLocked()
    {
        if (m_indexed) return;
        m_indexed = true;
        m_fonts.clear();

        ComPtr<IDWriteFactory> factory;
        if (FAILED(DWriteCreateFactory(
            DWRITE_FACTORY_TYPE_SHARED,
            __uuidof(IDWriteFactory),
            reinterpret_cast<IUnknown**>(factory.GetAddressOf()))))
        {
            return;
        }

        ComPtr<IDWriteFontCollection> collection;
        if (FAILED(factory->GetSystemFontCollection(&collection, TRUE)) || !collection)
        {
            return;
        }

        const UINT32 count = collection->GetFontFamilyCount();
        m_fonts.reserve(count);

        for (UINT32 i = 0; i < count; ++i)
        {
            ComPtr<IDWriteFontFamily> family;
            if (FAILED(collection->GetFontFamily(i, &family)) || !family) continue;

            ComPtr<IDWriteLocalizedStrings> names;
            if (FAILED(family->GetFamilyNames(&names)) || !names) continue;

            const UINT32 nameCount = names->GetCount();
            if (nameCount == 0) continue;

            std::vector<std::pair<std::wstring, std::wstring>> pairs;
            pairs.reserve(nameCount);

            for (UINT32 j = 0; j < nameCount; ++j)
            {
                UINT32 locLen = 0, strLen = 0;
                if (FAILED(names->GetLocaleNameLength(j, &locLen)) ||
                    FAILED(names->GetStringLength(j, &strLen)) || strLen == 0)
                {
                    continue;
                }
                std::wstring locale(locLen + 1, L'\0');
                std::wstring value(strLen + 1, L'\0');
                if (SUCCEEDED(names->GetLocaleName(j, locale.data(), locLen + 1)) &&
                    SUCCEEDED(names->GetString(j, value.data(), strLen + 1)))
                {
                    locale.resize(locLen);
                    value.resize(strLen);
                    pairs.emplace_back(LowerAscii(locale), std::move(value));
                }
            }
            if (pairs.empty()) continue;

            std::wstring canonical;
            std::wstring zhName;
            bool zhExactCn = false;
            std::wstring keyJoined;

            for (auto const& [loc, val] : pairs)
            {
                if (loc == L"en-us" && canonical.empty()) canonical = val;
                if (loc.rfind(L"zh", 0) == 0)
                {
                    if (loc == L"zh-cn")
                    {
                        zhName = val;
                        zhExactCn = true;
                    }
                    else if (!zhExactCn && zhName.empty())
                    {
                        zhName = val;
                    }
                }
                if (!keyJoined.empty()) keyJoined.push_back(L'|');
                keyJoined += NormalizeSearchKey(val);
            }
            if (canonical.empty()) canonical = pairs.front().second;

            FontFamilyEntry entry{};
            entry.name = canonical;
            entry.label = (!zhName.empty() && zhName != canonical)
                ? (zhName + L"  /  " + canonical)
                : canonical;
            entry.searchKey = std::move(keyJoined);
            m_fonts.push_back(std::move(entry));
        }

        std::sort(m_fonts.begin(), m_fonts.end(), [](FontFamilyEntry const& a, FontFamilyEntry const& b)
        {
            return NormalizeSearchKey(a.name) < NormalizeSearchKey(b.name);
        });
    }

    std::vector<FontFamilyEntry> const& FontManager::GetSystemFonts()
    {
        std::lock_guard lock(m_mutex);
        EnsureIndexedLocked();
        return m_fonts;
    }

    std::vector<FontFamilyEntry> FontManager::Search(std::wstring_view query)
    {
        std::lock_guard lock(m_mutex);
        EnsureIndexedLocked();
        std::wstring q = NormalizeSearchKey(query);
        if (q.empty()) return m_fonts;

        std::vector<FontFamilyEntry> out;
        for (auto const& f : m_fonts)
        {
            if (f.searchKey.find(q) != std::wstring::npos)
            {
                out.push_back(f);
            }
        }
        return out;
    }

    size_t FontManager::IndexedFontCount()
    {
        std::lock_guard lock(m_mutex);
        EnsureIndexedLocked();
        return m_fonts.size();
    }
}
