#pragma once

// Document paper presets and the PaperKey color map ported from Asako View
// 1.12.0. Paper/ink are display-only: near-neutral pixels are mapped by
// luminance while chromatic content (photos, stamps, illustrations) is kept.
// Built-in and user presets share the resolved PaperStyle passed to renderers.

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <string>
#include <vector>

namespace asako
{
    enum class PaperPreset : int
    {
        Original = 0,
        White = 1,
        Dark = 2,
        Xuan = 3,
        Green = 4,
    };

    struct PaperColorPair
    {
        uint8_t paper[3] = { 255, 255, 255 };
        uint8_t ink[3] = { 0, 0, 0 };
    };

    inline bool IsValidPaperPreset(PaperPreset preset)
    {
        const int value = static_cast<int>(preset);
        return value >= static_cast<int>(PaperPreset::Original) &&
            value <= static_cast<int>(PaperPreset::Green);
    }

    inline PaperColorPair PaperPresetColors(PaperPreset preset)
    {
        switch (preset)
        {
        case PaperPreset::White: return { { 255, 255, 255 }, { 0x20, 0x22, 0x1F } };
        case PaperPreset::Dark: return { { 26, 29, 36 }, { 0xE2, 0xE4, 0xE9 } };
        case PaperPreset::Xuan: return { { 244, 236, 216 }, { 0x30, 0x24, 0x19 } };
        case PaperPreset::Green: return { { 210, 227, 199 }, { 0x18, 0x22, 0x1B } };
        case PaperPreset::Original:
        default:
            return {};
        }
    }

    inline uint32_t PaperPresetRgb(PaperPreset preset)
    {
        if (preset == PaperPreset::Original) return 0xFFFFFFu;
        const auto colors = PaperPresetColors(preset);
        return (static_cast<uint32_t>(colors.paper[0]) << 16) |
            (static_cast<uint32_t>(colors.paper[1]) << 8) |
            static_cast<uint32_t>(colors.paper[2]);
    }

    inline wchar_t const* PaperPresetName(PaperPreset preset)
    {
        switch (preset)
        {
        case PaperPreset::White: return L"纯白";
        case PaperPreset::Dark: return L"暗夜";
        case PaperPreset::Xuan: return L"宣纸";
        case PaperPreset::Green: return L"护眼绿";
        case PaperPreset::Original:
        default:
            return L"原始显示";
        }
    }

    struct PaperPresetInfo
    {
        std::wstring id;
        std::wstring name;
        uint32_t paperRgb = 0xFFFFFFu;
        uint32_t inkRgb = 0x000000u;
        bool custom = false;
        bool autoInk = true;
    };

    struct PaperStyle
    {
        bool active = false;
        std::wstring id = L"original";
        std::wstring name = L"原始显示";
        uint32_t paperRgb = 0xFFFFFFu;
        uint32_t inkRgb = 0x000000u;
    };

    inline std::vector<PaperPresetInfo> BuiltinPaperPresets()
    {
        std::vector<PaperPresetInfo> presets;
        for (int value = static_cast<int>(PaperPreset::Original);
             value <= static_cast<int>(PaperPreset::Green); ++value)
        {
            const auto preset = static_cast<PaperPreset>(value);
            const auto colors = PaperPresetColors(preset);
            PaperPresetInfo info;
            switch (preset)
            {
            case PaperPreset::White: info.id = L"white"; break;
            case PaperPreset::Dark: info.id = L"dark"; break;
            case PaperPreset::Xuan: info.id = L"xuan"; break;
            case PaperPreset::Green: info.id = L"green"; break;
            case PaperPreset::Original:
            default: info.id = L"original"; break;
            }
            info.name = PaperPresetName(preset);
            info.paperRgb = preset == PaperPreset::Original ? 0xFFFFFFu : PaperPresetRgb(preset);
            info.inkRgb = preset == PaperPreset::Original ? 0x000000u :
                ((static_cast<uint32_t>(colors.ink[0]) << 16) |
                 (static_cast<uint32_t>(colors.ink[1]) << 8) | colors.ink[2]);
            presets.push_back(std::move(info));
        }
        return presets;
    }

    inline PaperStyle MakePaperStyle(PaperPresetInfo const& info)
    {
        PaperStyle style;
        style.active = info.id != L"original";
        style.id = info.id;
        style.name = info.name;
        style.paperRgb = info.paperRgb;
        style.inkRgb = info.inkRgb;
        return style;
    }

    inline PaperStyle MakePaperStyle(PaperPreset preset)
    {
        const auto presets = BuiltinPaperPresets();
        const int value = IsValidPaperPreset(preset) ? static_cast<int>(preset) : 0;
        return MakePaperStyle(presets[static_cast<size_t>(value)]);
    }

    // Resolves a tab/background preset reference against the current catalog.
    // Stable IDs keep renamed presets connected; a missing ID (deleted preset)
    // falls back to the original display, matching the live-refresh policy.
    inline PaperStyle ResolvePaperPresetById(
        std::wstring const& id, std::vector<PaperPresetInfo> const& presets)
    {
        if (id.empty() || id == L"original") return MakePaperStyle(PaperPreset::Original);
        for (const auto& info : presets)
        {
            if (info.id == id) return MakePaperStyle(info);
        }
        return MakePaperStyle(PaperPreset::Original);
    }

    // Generates the n-th (" 副本", " 副本 2", ...) candidate name for copying
    // a custom preset. The 40-character name limit is shared with the settings
    // UI and storage validator; truncation never leaves half a surrogate pair.
    inline std::wstring MakePaperCopyName(std::wstring const& baseName, int attempt)
    {
        const std::wstring suffix = attempt <= 0 ? std::wstring(L" 副本") :
            (std::wstring(L" 副本 ") + std::to_wstring(attempt + 1));
        const size_t maxStem = suffix.size() >= 40 ? 1 : 40 - suffix.size();
        std::wstring stem = baseName;
        if (stem.size() > maxStem)
        {
            stem.resize(maxStem);
            if (!stem.empty())
            {
                const wchar_t last = stem.back();
                if (last >= 0xD800 && last <= 0xDBFF) stem.pop_back();
            }
        }
        const auto trim = [](std::wstring text)
        {
            const auto isSpace = [](wchar_t c)
            {
                return c == L' ' || c == L'\t' || c == L'\r' || c == L'\n' || c == 0x3000;
            };
            size_t first = 0;
            size_t last = text.size();
            while (first < last && isSpace(text[first])) ++first;
            while (last > first && isSpace(text[last - 1])) --last;
            return text.substr(first, last - first);
        };
        stem = trim(stem);
        if (stem.empty()) stem = L"纸面";
        return trim(stem + suffix);
    }

    namespace paper_color
    {
        inline double Channel(uint32_t rgb, int shift)
        {
            return static_cast<double>((rgb >> shift) & 0xFFu) / 255.0;
        }

        inline uint32_t ChannelByte(double value)
        {
            return static_cast<uint32_t>(std::clamp(std::lround(value * 255.0), 0L, 255L));
        }

        inline double Linear(double value)
        {
            return value <= 0.04045 ? value / 12.92 : std::pow((value + 0.055) / 1.055, 2.4);
        }

        inline double Luminance(uint32_t rgb)
        {
            return 0.2126 * Linear(Channel(rgb, 16)) +
                0.7152 * Linear(Channel(rgb, 8)) +
                0.0722 * Linear(Channel(rgb, 0));
        }

        inline double Contrast(uint32_t a, uint32_t b)
        {
            const double x = Luminance(a);
            const double y = Luminance(b);
            return (std::max(x, y) + 0.05) / (std::min(x, y) + 0.05);
        }

        inline uint32_t OnColor(uint32_t background)
        {
            return Luminance(background) > 0.17912878 ? 0x000000u : 0xFFFFFFu;
        }

        inline uint32_t Mix(uint32_t from, uint32_t to, double amount)
        {
            const auto component = [amount](uint32_t x, uint32_t y, int shift)
            {
                const double start = Channel(x, shift);
                return ChannelByte(start + (Channel(y, shift) - start) * amount);
            };
            return (component(from, to, 16) << 16) |
                (component(from, to, 8) << 8) |
                component(from, to, 0);
        }

        // Only move from -> to when required to reach the contrast target.
        // Eight bisection steps mirror Asako View 1.12.0's tint_until().
        inline uint32_t TintUntil(uint32_t from, uint32_t to, uint32_t against, double minimum)
        {
            if (Contrast(from, against) >= minimum) return from;
            double low = 0.0;
            double high = 1.0;
            uint32_t best = to;
            for (int i = 0; i < 8; ++i)
            {
                const double weight = (low + high) * 0.5;
                const uint32_t color = Mix(from, to, weight);
                if (Contrast(color, against) >= minimum)
                {
                    high = weight;
                    best = color;
                }
                else
                {
                    low = weight;
                }
            }
            return best;
        }

        inline uint32_t AutomaticInk(uint32_t paper)
        {
            const uint32_t end = OnColor(paper);
            if (Contrast(end, paper) < 7.0) return end;
            const double r = Linear(Channel(paper, 16));
            const double g = Linear(Channel(paper, 8));
            const double b = Linear(Channel(paper, 0));
            const double l = std::cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
            const double m = std::cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
            const double s = std::cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
            const double oa = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
            const double ob = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
            double hue = std::atan2(ob, oa) * 180.0 / 3.14159265358979323846;
            if (hue < 0.0) hue += 360.0;
            const double chroma = std::hypot(oa, ob);
            uint32_t light = 0x20221Fu;
            uint32_t dark = 0xE2E4E9u;
            if (chroma >= 0.018)
            {
                if (hue >= 40.0 && hue < 105.0)
                {
                    light = 0x302419u;
                    dark = 0xF0E3C9u;
                }
                else if (hue >= 105.0 && hue < 175.0)
                {
                    light = 0x18221Bu;
                    dark = 0xDFEBD9u;
                }
                else
                {
                    light = 0x192430u;
                    dark = 0xDFE7F2u;
                }
            }
            return TintUntil(end == 0 ? light : dark, end, paper, 7.0);
        }
    }

    struct PaperOverlayColorResult
    {
        uint32_t argb = 0;
        bool underline = false;
    };

    // Port of PaperKey::overlay from Asako View 1.12.0. Translucent highlights
    // sit above both the paper background and the mapped ink glyphs; reduce
    // their alpha until that tinted pair still keeps 4.5:1 contrast. On
    // mid-tone paper (or very dark/light custom presets) no translucent fill
    // may be readable, so the caller draws an opaque underline in a paper-
    // readable tint instead. argb is 0xAARRGGBB; RGB bytes are preserved unless
    // the underline fallback replaces them with the readable line color.
    inline PaperOverlayColorResult PaperOverlayColor(PaperStyle const& style, uint32_t argb)
    {
        if (!style.active) return { argb, false };
        const uint32_t tint = argb & 0x00FFFFFFu;
        uint32_t alpha = (argb >> 24) & 0xFFu;
        while (alpha > 0)
        {
            const double weight = static_cast<double>(alpha) / 255.0;
            const uint32_t tintedPaper = paper_color::Mix(style.paperRgb, tint, weight);
            const uint32_t tintedInk = paper_color::Mix(style.inkRgb, tint, weight);
            if (paper_color::Contrast(tintedPaper, tintedInk) >= 4.5) break;
            alpha = alpha >= 8 ? alpha - 8 : 0;
        }
        if (alpha < 12)
        {
            const uint32_t line = paper_color::TintUntil(
                tint, paper_color::OnColor(style.paperRgb), style.paperRgb, 4.5);
            return { 0xFF000000u | (line & 0x00FFFFFFu), true };
        }
        return { (argb & 0x00FFFFFFu) | (alpha << 24), false };
    }

    // Maps tightly packed, premultiplied BGRA8 page pixels in place. This is a
    // direct port of upstream PaperKey::map: luminance drives the paper/ink LUT,
    // chroma >= 60 is untouched, and chroma 12..60 blends smoothly to original.
    inline void ApplyPaperMapRgb(
        std::vector<uint8_t>& bgra, int width, int height, uint32_t paperRgb, uint32_t inkRgb)
    {
        if (width <= 0 || height <= 0) return;
        const size_t pixels = static_cast<size_t>(width) * static_cast<size_t>(height);
        if (bgra.size() < pixels * 4) return;

        std::array<std::array<uint8_t, 3>, 256> table{};
        for (size_t y = 0; y < table.size(); ++y)
        {
            const uint32_t w = static_cast<uint32_t>(
                (std::min)(static_cast<size_t>(y > 8 ? y - 8 : 0), static_cast<size_t>(239)));
            for (size_t i = 0; i < 3; ++i)
            {
                const int shift = static_cast<int>((2 - i) * 8);
                table[y][i] = static_cast<uint8_t>(
                    (paper_color::ChannelByte(paper_color::Channel(inkRgb, shift)) * (239 - w) +
                     paper_color::ChannelByte(paper_color::Channel(paperRgb, shift)) * w + 119) / 239);
            }
        }

        for (size_t index = 0; index < pixels; ++index)
        {
            uint8_t* p = bgra.data() + index * 4;
            if (p[3] == 0) continue;
            const uint32_t r = p[2];
            const uint32_t g = p[1];
            const uint32_t b = p[0];
            const uint32_t d = (std::max)({ r, g, b }) - (std::min)({ r, g, b });
            if (d >= 60) continue;

            const size_t y = (54 * r + 183 * g + 19 * b + 128) >> 8;
            const auto& mapped = table[y];
            if (d <= 12)
            {
                p[0] = mapped[2];
                p[1] = mapped[1];
                p[2] = mapped[0];
                continue;
            }
            const uint32_t x = d - 12;
            const uint32_t w = (x * x * (144 - 2 * x) + 216) / 432;
            p[0] = static_cast<uint8_t>((mapped[2] * (256 - w) + b * w + 128) >> 8);
            p[1] = static_cast<uint8_t>((mapped[1] * (256 - w) + g * w + 128) >> 8);
            p[2] = static_cast<uint8_t>((mapped[0] * (256 - w) + r * w + 128) >> 8);
        }
    }

    inline void ApplyPaperMap(
        std::vector<uint8_t>& bgra, int width, int height, PaperPreset preset)
    {
        if (preset == PaperPreset::Original || !IsValidPaperPreset(preset)) return;
        const auto colors = PaperPresetColors(preset);
        const uint32_t paper = (static_cast<uint32_t>(colors.paper[0]) << 16) |
            (static_cast<uint32_t>(colors.paper[1]) << 8) | colors.paper[2];
        const uint32_t ink = (static_cast<uint32_t>(colors.ink[0]) << 16) |
            (static_cast<uint32_t>(colors.ink[1]) << 8) | colors.ink[2];
        ApplyPaperMapRgb(bgra, width, height, paper, ink);
    }

    inline void ApplyPaperMap(
        std::vector<uint8_t>& bgra, int width, int height, PaperStyle const& style)
    {
        if (!style.active) return;
        ApplyPaperMapRgb(bgra, width, height, style.paperRgb, style.inkRgb);
    }
}
