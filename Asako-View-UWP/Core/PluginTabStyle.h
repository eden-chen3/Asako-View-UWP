#pragma once

// Pure validation and patch application for the 1.12.0 extension tab_style
// protocol. The host keeps manifest defaults separate from the live look so a
// null/empty field can restore exactly the default it came from.

#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <utility>

namespace asako
{
    inline bool IsTabControlChar(wchar_t ch)
    {
        const uint32_t c = static_cast<uint32_t>(ch);
        return c <= 0x1Fu || (c >= 0x7Fu && c <= 0x9Fu);
    }

    inline bool IsTabWhitespace(wchar_t ch)
    {
        const uint32_t c = static_cast<uint32_t>(ch);
        return c == 0x20u || c == 0x09u || c == 0x0Au || c == 0x0Du ||
            c == 0x0Cu || c == 0x0Bu || c == 0x85u || c == 0xA0u ||
            c == 0x1680u || (c >= 0x2000u && c <= 0x200Au) ||
            c == 0x2028u || c == 0x2029u || c == 0x202Fu ||
            c == 0x205Fu || c == 0x3000u;
    }

    inline std::wstring TrimTabWhitespace(std::wstring_view value)
    {
        size_t first = 0;
        size_t last = value.size();
        while (first < last && IsTabWhitespace(value[first])) ++first;
        while (last > first && IsTabWhitespace(value[last - 1])) --last;
        return std::wstring(value.substr(first, last - first));
    }

    inline std::wstring TakeTabScalars(std::wstring_view value, size_t maxScalars)
    {
        size_t count = 0;
        size_t i = 0;
        while (i < value.size() && count < maxScalars)
        {
            const wchar_t ch = value[i++];
            if (ch >= 0xD800 && ch <= 0xDBFF && i < value.size() &&
                value[i] >= 0xDC00 && value[i] <= 0xDFFF)
            {
                ++i;
            }
            ++count;
        }
        return std::wstring(value.substr(0, i));
    }

    inline bool IsTabIconPath(std::wstring_view icon)
    {
        if (icon.empty() || icon.size() > 2048) return false;
        if (icon.front() != L'm' && icon.front() != L'M') return false;
        constexpr std::wstring_view allowed = L"mMlLhHvVcCsSqQtTaAzZeE., +-";
        for (wchar_t ch : icon)
        {
            const bool digit = ch >= L'0' && ch <= L'9';
            if (!digit && allowed.find(ch) == std::wstring_view::npos) return false;
        }
        return true;
    }

    inline bool IsTabIconName(std::wstring_view icon)
    {
        if (icon.empty() || icon.size() > 96) return false;
        if (icon.front() < L'a' || icon.front() > L'z') return false;
        for (wchar_t ch : icon)
        {
            const bool lower = ch >= L'a' && ch <= L'z';
            const bool digit = ch >= L'0' && ch <= L'9';
            if (!lower && !digit && ch != L'-') return false;
        }
        return true;
    }

    inline bool IsValidTabIcon(std::wstring_view icon)
    {
        return IsTabIconPath(icon) || IsTabIconName(icon);
    }

    // Strict #RRGGBB, matching the desktop manifest/runtime parser.
    inline bool TryParseTabColor(std::wstring_view value, uint32_t& rgb)
    {
        if (value.size() != 7 || value.front() != L'#') return false;
        uint32_t parsed = 0;
        for (size_t i = 1; i < 7; ++i)
        {
            const wchar_t ch = value[i];
            uint32_t digit = 0;
            if (ch >= L'0' && ch <= L'9') digit = static_cast<uint32_t>(ch - L'0');
            else if (ch >= L'a' && ch <= L'f') digit = static_cast<uint32_t>(ch - L'a' + 10);
            else if (ch >= L'A' && ch <= L'F') digit = static_cast<uint32_t>(ch - L'A' + 10);
            else return false;
            parsed = (parsed << 4) | digit;
        }
        rgb = parsed;
        return true;
    }

    // Trim Unicode whitespace, reject remaining control characters (matches the
    // desktop trim-then-check order), and cap at 100 Unicode scalar values.
    // A normalized empty string means "use the base title".
    inline bool NormalizeTabTitle(std::wstring_view value, std::wstring& out)
    {
        std::wstring trimmed = TrimTabWhitespace(value);
        for (wchar_t ch : trimmed)
        {
            if (IsTabControlChar(ch)) return false;
        }
        out = TakeTabScalars(trimmed, 100);
        return true;
    }

    // Control characters are rejected before trimming, matching tab_badge; the
    // trimmed result is capped at 12 Unicode scalar values.
    inline bool NormalizeTabBadge(std::wstring_view value, std::wstring& out)
    {
        for (wchar_t ch : value)
        {
            if (IsTabControlChar(ch)) return false;
        }
        std::wstring trimmed = TrimTabWhitespace(value);
        out = TakeTabScalars(trimmed, 12);
        return true;
    }

    struct PluginTabStyle
    {
        // Empty means the tab's regular title; never baked into the base title.
        std::wstring titleOverride;
        // Empty means the default tab glyph (puzzle/current tab glyph).
        std::wstring icon;
        // Empty means no badge.
        std::wstring badge;
        std::optional<uint32_t> accent;
        std::optional<uint32_t> tint;
        std::optional<uint32_t> dot;
    };

    enum class TabStyleFieldMode
    {
        Keep,
        Reset,
        Set,
    };

    struct PluginTabStyleField
    {
        TabStyleFieldMode mode = TabStyleFieldMode::Keep;
        std::wstring value;
    };

    struct PluginTabStylePatch
    {
        // Null style or an empty object restores every field to its default.
        bool resetAll = false;
        PluginTabStyleField title;
        PluginTabStyleField icon;
        PluginTabStyleField badge;
        PluginTabStyleField accent;
        PluginTabStyleField tint;
        PluginTabStyleField dot;
    };

    // Applies a complete patch atomically. On any validation failure `out` is
    // untouched and false is returned; no partially updated style escapes.
    inline bool ApplyPluginTabStyle(
        PluginTabStyle const& current,
        PluginTabStyle const& defaults,
        PluginTabStylePatch const& patch,
        PluginTabStyle& out)
    {
        if (patch.resetAll)
        {
            PluginTabStyle next = defaults;
            next.titleOverride.clear();
            out = std::move(next);
            return true;
        }

        PluginTabStyle next = current;

        switch (patch.title.mode)
        {
        case TabStyleFieldMode::Reset:
            next.titleOverride.clear();
            break;
        case TabStyleFieldMode::Set:
        {
            std::wstring normalized;
            if (!NormalizeTabTitle(patch.title.value, normalized)) return false;
            next.titleOverride = std::move(normalized);
            break;
        }
        default:
            break;
        }

        switch (patch.icon.mode)
        {
        case TabStyleFieldMode::Reset:
            next.icon = defaults.icon;
            break;
        case TabStyleFieldMode::Set:
            if (!IsValidTabIcon(patch.icon.value)) return false;
            next.icon = patch.icon.value;
            break;
        default:
            break;
        }

        switch (patch.badge.mode)
        {
        case TabStyleFieldMode::Reset:
            next.badge = defaults.badge;
            break;
        case TabStyleFieldMode::Set:
        {
            std::wstring normalized;
            if (!NormalizeTabBadge(patch.badge.value, normalized)) return false;
            // An explicit empty badge clears even a manifest default, matching
            // the desktop protocol where only null restores the default.
            next.badge = std::move(normalized);
            break;
        }
        default:
            break;
        }

        auto applyColor = [&](PluginTabStyleField const& field, std::optional<uint32_t>& target,
            std::optional<uint32_t> const& fallback) -> bool
        {
            switch (field.mode)
            {
            case TabStyleFieldMode::Reset:
                target = fallback;
                return true;
            case TabStyleFieldMode::Set:
            {
                uint32_t rgb = 0;
                if (!TryParseTabColor(field.value, rgb)) return false;
                target = rgb;
                return true;
            }
            default:
                return true;
            }
        };

        if (!applyColor(patch.accent, next.accent, defaults.accent)) return false;
        if (!applyColor(patch.tint, next.tint, defaults.tint)) return false;
        if (!applyColor(patch.dot, next.dot, defaults.dot)) return false;

        out = std::move(next);
        return true;
    }
}
