#pragma once

// Pure RGB derivation of a reading palette from a paper/ink pair and one base
// accent color. ReadingPalette.h converts this into the WinRT ThemePalette.
// Keeping the math independent makes contrast invariants testable.

#include "Paper.h"

#include <cstdint>

namespace asako
{
    struct ReadingPaletteRgb
    {
        bool isDark = false;
        uint32_t canvas = 0xFFFFFFu;
        uint32_t surface = 0xFFFFFFu;
        uint32_t elevated = 0xF6F7F8u;
        uint32_t chrome = 0xF0F1F3u;
        uint32_t line = 0xD9DCE0u;
        uint32_t ink = 0x20221Fu;
        uint32_t muted = 0x5F6368u;
        uint32_t accent = 0x0B57D0u;
        uint32_t soft = 0xE5E9F0u;
    };

    inline ReadingPaletteRgb BuildReadingPaletteRgbFromColors(
        uint32_t bg, uint32_t fg, uint32_t baseAccent)
    {
        ReadingPaletteRgb out;
        const uint32_t end = paper_color::OnColor(bg);
        const uint32_t muted = paper_color::TintUntil(
            paper_color::Mix(bg, fg, 0.65),
            paper_color::Contrast(bg, fg) >= 5.3 ? fg : end,
            bg,
            5.3);
        auto back = [&](uint32_t tone, double amount) -> uint32_t
        {
            for (int i = 16; i >= 1; --i)
            {
                const uint32_t mixed = paper_color::Mix(bg, tone, amount * static_cast<double>(i) / 16.0);
                if (paper_color::Contrast(fg, mixed) >= 4.52 &&
                    paper_color::Contrast(muted, mixed) >= 4.52)
                {
                    return mixed;
                }
            }
            return bg;
        };

        const uint32_t elevated = back(fg, 0.035);
        const uint32_t chrome = back(fg, 0.065);
        const uint32_t soft = back(baseAccent, 0.20);

        out.isDark = paper_color::Luminance(bg) <= 0.17912878;
        out.canvas = bg;
        out.surface = bg;
        out.elevated = elevated;
        out.chrome = chrome;
        out.soft = soft;
        out.line = paper_color::Mix(bg, fg, 0.18);
        out.ink = fg;
        out.muted = muted;

        out.accent = fg;
        for (int i = 0; i <= 16; ++i)
        {
            const uint32_t candidate = paper_color::Mix(
                baseAccent, end, static_cast<double>(i) / 16.0);
            if (paper_color::Contrast(candidate, bg) >= 4.5 &&
                paper_color::Contrast(candidate, elevated) >= 4.5 &&
                paper_color::Contrast(candidate, chrome) >= 4.5 &&
                paper_color::Contrast(candidate, soft) >= 4.5)
            {
                out.accent = candidate;
                break;
            }
        }
        return out;
    }

    inline ReadingPaletteRgb BuildReadingPaletteRgb(PaperPreset preset, uint32_t baseAccent)
    {
        if (preset == PaperPreset::Original) return {};
        const auto colors = PaperPresetColors(preset);
        const uint32_t bg = (static_cast<uint32_t>(colors.paper[0]) << 16) |
            (static_cast<uint32_t>(colors.paper[1]) << 8) | colors.paper[2];
        const uint32_t fg = (static_cast<uint32_t>(colors.ink[0]) << 16) |
            (static_cast<uint32_t>(colors.ink[1]) << 8) | colors.ink[2];
        return BuildReadingPaletteRgbFromColors(bg, fg, baseAccent);
    }

    inline ReadingPaletteRgb BuildReadingPaletteRgb(PaperStyle const& style, uint32_t baseAccent)
    {
        if (!style.active) return {};
        return BuildReadingPaletteRgbFromColors(style.paperRgb, style.inkRgb, baseAccent);
    }
}
