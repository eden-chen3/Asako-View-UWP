#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cwctype>
#include <string>
#include <utility>
#include <vector>

namespace asako
{
    struct PdfLayoutGlyph
    {
        uint32_t codepoint = 0;
        double left = 0.0;
        double bottom = 0.0;
        double right = 0.0;
        double top = 0.0;
    };

    namespace pdf_text_layout
    {
        struct Rect
        {
            double x = 0.0;
            double y = 0.0;
            double width = 0.0;
            double height = 0.0;
            bool valid = false;
        };

        struct Line
        {
            std::wstring text;
            bool paragraphStart = false;
        };

        inline bool IsWhitespace(uint32_t cp)
        {
            if (cp == 0 || cp > 0xFFFF) return false;
            return std::iswspace(static_cast<wint_t>(cp)) != 0;
        }

        inline void AppendCodepoint(std::wstring& out, uint32_t cp)
        {
            if (cp == 0) return;
            if (cp <= 0xFFFF)
            {
                if (cp >= 0xD800 && cp <= 0xDFFF) return;
                out.push_back(static_cast<wchar_t>(cp));
            }
            else if (cp <= 0x10FFFF)
            {
                cp -= 0x10000;
                out.push_back(static_cast<wchar_t>(0xD800 + (cp >> 10)));
                out.push_back(static_cast<wchar_t>(0xDC00 + (cp & 0x3FF)));
            }
        }
    }

    // Mirrors asakoview-text's PdfSourcePage::formatted_text: keep the backend
    // character order, split only on glyph geometry, and join paragraphs with
    // a blank line. PDFium coordinates are bottom-up; the layout uses top-down.
    inline std::wstring FormatPdfPageText(
        std::vector<PdfLayoutGlyph> const& glyphs,
        double pageHeight)
    {
        using namespace pdf_text_layout;

        std::vector<Line> lines;
        std::wstring text;
        Rect last;
        int breaks = 0;
        bool paragraph = true;
        auto finish = [&]()
        {
            while (!text.empty() && text.back() == L' ') text.pop_back();
            if (!text.empty()) lines.push_back(Line{ std::move(text), paragraph });
            text.clear();
        };

        for (size_t i = 0; i < glyphs.size(); ++i)
        {
            const uint32_t cp = glyphs[i].codepoint;
            if (cp == '\r' || cp == '\n')
            {
                if (cp != '\n' || i == 0 || glyphs[i - 1].codepoint != '\r') ++breaks;
                if (!text.empty()) finish();
                continue;
            }
            if (IsWhitespace(cp))
            {
                if (!text.empty() && text.back() != L' ') text.push_back(L' ');
                continue;
            }

            Rect bounds;
            const double width = glyphs[i].right - glyphs[i].left;
            const double height = glyphs[i].top - glyphs[i].bottom;
            if (width > 0.0 && height > 0.0)
            {
                bounds.x = glyphs[i].left;
                bounds.y = pageHeight - glyphs[i].top;
                bounds.width = width;
                bounds.height = height;
                bounds.valid = true;
            }

            bool wrap = false;
            bool gap = false;
            bool largeGap = false;
            if (last.valid && bounds.valid)
            {
                const double em = (std::max)(last.height, bounds.height);
                const double overlap = (std::min)(last.y + last.height, bounds.y + bounds.height) -
                    (std::max)(last.y, bounds.y);
                const double dx = bounds.x - last.x - last.width;
                const bool reset = bounds.x <= last.x &&
                    overlap < 0.2 * (std::min)(last.height, bounds.height);
                wrap = reset || overlap < -0.12 * em || bounds.x + em < last.x || dx > 3.0 * em;
                largeGap = bounds.y - (last.y + last.height) > em || bounds.y + em < last.y;
                gap = dx > 0.32 * em;
            }
            if (wrap && !text.empty()) finish();
            if (text.empty())
            {
                paragraph = lines.empty() || breaks >= 2 || largeGap;
            }
            else if (gap && text.back() != L' ')
            {
                text.push_back(L' ');
            }
            AppendCodepoint(text, cp);
            last = bounds;
            breaks = 0;
        }
        finish();

        std::wstring formatted;
        for (size_t i = 0; i < lines.size(); ++i)
        {
            if (i > 0) formatted += lines[i].paragraphStart ? L"\n\n" : L"\n";
            formatted += lines[i].text;
        }
        return formatted;
    }
}
