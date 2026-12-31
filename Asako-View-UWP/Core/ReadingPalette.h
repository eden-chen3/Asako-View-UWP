#pragma once

// Converts the pure RGB reading palette into the WinRT theme palette used by
// MarkdownRenderer. The surrounding application chrome keeps the active UI
// theme; only document content uses these colors.

#include "ReadingPaletteData.h"
#include "ThemeManager.h"

#include <cstdint>

namespace asako
{
    inline uint32_t ReadingRgb(winrt::Windows::UI::Color const& color)
    {
        return (static_cast<uint32_t>(color.R) << 16) |
            (static_cast<uint32_t>(color.G) << 8) |
            static_cast<uint32_t>(color.B);
    }

    inline ThemePalette BuildReadingPaletteFromRgb(
        ThemePalette const& base, ReadingPaletteRgb const& data)
    {
        ThemePalette out = base;
        out.isDark = data.isDark;
        out.canvas = ThemeManager::ColorFromHex(data.canvas);
        out.surface = ThemeManager::ColorFromHex(data.surface);
        out.elevated = ThemeManager::ColorFromHex(data.elevated);
        out.chrome = ThemeManager::ColorFromHex(data.chrome);
        out.soft = ThemeManager::ColorFromHex(data.soft);
        out.line = ThemeManager::ColorFromHex(data.line);
        out.ink = ThemeManager::ColorFromHex(data.ink);
        out.muted = ThemeManager::ColorFromHex(data.muted);
        out.accent = ThemeManager::ColorFromHex(data.accent);
        return out;
    }

    inline ThemePalette BuildReadingPalette(ThemePalette const& base, PaperPreset preset)
    {
        if (preset == PaperPreset::Original) return base;
        return BuildReadingPaletteFromRgb(base, BuildReadingPaletteRgb(preset, ReadingRgb(base.accent)));
    }

    inline ThemePalette BuildReadingPalette(ThemePalette const& base, PaperStyle const& style)
    {
        if (!style.active) return base;
        return BuildReadingPaletteFromRgb(base, BuildReadingPaletteRgb(style, ReadingRgb(base.accent)));
    }
}
