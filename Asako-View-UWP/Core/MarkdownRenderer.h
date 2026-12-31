#pragma once

#include "pch.h"
#include "ThemeManager.h"
#include "FontManager.h"

namespace asako
{
    struct MarkdownRenderOptions
    {
        double fontScale = 1.0;
        FontSettings fonts{};
        std::wstring highlightQuery;
        // Optional source offset (in the markdown passed to BuildViewEx) whose
        // containing rendered block should be reported through onFocusSource.
        size_t focusSourceOffset = static_cast<size_t>(-1);
        std::function<void(winrt::Windows::UI::Xaml::FrameworkElement const&)> onFocusSource;
        // Optional resolver for embedded assets such as `epub://OEBPS/Images/fig1.jpg`.
        std::function<std::optional<std::vector<uint8_t>>(std::wstring_view uri)> imageResolver;
    };

    // Lightweight native XAML block renderer for Markdown & native EPUB reading views.
    // Supports headings, fenced code, blockquotes, lists, LaTeX math (via Rust RaTeX),
    // inline/standalone embedded images (`epub://...`), and search keyword highlighting.
    class MarkdownRenderer
    {
    public:
        static winrt::Windows::UI::Xaml::FrameworkElement BuildView(
            std::wstring_view markdown,
            const ThemePalette& palette,
            double fontScale = 1.0);

        static winrt::Windows::UI::Xaml::FrameworkElement BuildViewEx(
            std::wstring_view markdown,
            const ThemePalette& palette,
            MarkdownRenderOptions const& options);

        // Read-only syntax-highlighted code view (uses asakoview-text::highlight through Rust FFI).
        static winrt::Windows::UI::Xaml::FrameworkElement BuildCodeView(
            std::wstring_view code,
            std::wstring_view language,
            const ThemePalette& palette,
            MarkdownRenderOptions const& options);
    };
}
