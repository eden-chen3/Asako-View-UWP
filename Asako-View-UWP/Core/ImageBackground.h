#pragma once

// Picture-viewer background choices following Asako View 1.12.0: the five
// original grounds plus the built-in paper-color presets appended separately.
// Only the viewer stage changes; image pixels and exports are never tinted.

#include "Paper.h"

#include <cstdint>
#include <string>

namespace asako
{
    enum class ImageBackgroundChoice : int
    {
        White = 0,
        Black = 1,
        Theme = 2,
        Transparent = 3,
        DarkTransparent = 4,
        PaperWhite = 5,
        PaperDark = 6,
        PaperXuan = 7,
        PaperGreen = 8,
    };

    enum class ImageBackgroundKind
    {
        Solid,
        Theme,
        Checker,
    };

    struct ImageBackgroundAppearance
    {
        ImageBackgroundKind kind = ImageBackgroundKind::Solid;
        uint32_t rgb = 0xFFFFFFu;
        bool darkChecker = false;
    };

    // Persisted picture-viewer background preference. It is independent from
    // the reading paper preference; a user preset is referenced by its stable
    // ID and falls back to the transparent light checker when it no longer
    // exists.
    struct ImageBackgroundPreference
    {
        ImageBackgroundChoice choice = ImageBackgroundChoice::Transparent;
        std::wstring paperId;
    };

    inline bool IsValidImageBackground(ImageBackgroundChoice choice)
    {
        const int value = static_cast<int>(choice);
        return value >= static_cast<int>(ImageBackgroundChoice::White) &&
            value <= static_cast<int>(ImageBackgroundChoice::PaperGreen);
    }

    inline ImageBackgroundAppearance ImageBackgroundAppearanceFor(ImageBackgroundChoice choice)
    {
        switch (choice)
        {
        case ImageBackgroundChoice::White: return { ImageBackgroundKind::Solid, 0xFFFFFFu, false };
        case ImageBackgroundChoice::Black: return { ImageBackgroundKind::Solid, 0x000000u, false };
        case ImageBackgroundChoice::Theme: return { ImageBackgroundKind::Theme, 0u, false };
        case ImageBackgroundChoice::Transparent: return { ImageBackgroundKind::Checker, 0u, false };
        case ImageBackgroundChoice::DarkTransparent: return { ImageBackgroundKind::Checker, 0u, true };
        case ImageBackgroundChoice::PaperWhite:
            return { ImageBackgroundKind::Solid, PaperPresetRgb(PaperPreset::White), false };
        case ImageBackgroundChoice::PaperDark:
            return { ImageBackgroundKind::Solid, PaperPresetRgb(PaperPreset::Dark), false };
        case ImageBackgroundChoice::PaperXuan:
            return { ImageBackgroundKind::Solid, PaperPresetRgb(PaperPreset::Xuan), false };
        case ImageBackgroundChoice::PaperGreen:
            return { ImageBackgroundKind::Solid, PaperPresetRgb(PaperPreset::Green), false };
        default: return { ImageBackgroundKind::Solid, 0xFFFFFFu, false };
        }
    }

    inline ImageBackgroundAppearance ImageBackgroundAppearanceForPaper(uint32_t paperRgb)
    {
        return { ImageBackgroundKind::Solid, paperRgb, false };
    }

    // A user preset may be deleted while an image tab still references it;
    // fall back to the transparent checker instead of leaking a stale color.
    inline ImageBackgroundAppearance ImageBackgroundAppearanceForPaperPreset(bool found, uint32_t paperRgb)
    {
        if (!found) return ImageBackgroundAppearanceFor(ImageBackgroundChoice::Transparent);
        return ImageBackgroundAppearanceForPaper(paperRgb);
    }

    inline ImageBackgroundPreference NormalizeImageBackgroundPreference(
        int choiceValue, std::wstring const& paperId, bool paperFound)
    {
        ImageBackgroundPreference pref;
        if (choiceValue >= static_cast<int>(ImageBackgroundChoice::White) &&
            choiceValue <= static_cast<int>(ImageBackgroundChoice::PaperGreen))
        {
            pref.choice = static_cast<ImageBackgroundChoice>(choiceValue);
        }
        if (!paperId.empty())
        {
            if (paperFound)
            {
                pref.paperId = paperId;
            }
            else
            {
                pref.choice = ImageBackgroundChoice::Transparent;
            }
        }
        return pref;
    }

    inline wchar_t const* ImageBackgroundName(ImageBackgroundChoice choice)
    {
        switch (choice)
        {
        case ImageBackgroundChoice::White: return L"纯白";
        case ImageBackgroundChoice::Black: return L"纯黑";
        case ImageBackgroundChoice::Theme: return L"主题色";
        case ImageBackgroundChoice::Transparent: return L"透明底";
        case ImageBackgroundChoice::DarkTransparent: return L"暗色透明底";
        case ImageBackgroundChoice::PaperWhite: return L"纸面 · 纯白";
        case ImageBackgroundChoice::PaperDark: return L"纸面 · 暗夜";
        case ImageBackgroundChoice::PaperXuan: return L"纸面 · 宣纸";
        case ImageBackgroundChoice::PaperGreen: return L"纸面 · 护眼绿";
        default: return L"透明底";
        }
    }
}
