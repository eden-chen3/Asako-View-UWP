#pragma once

// Text-layer-only Markdown reflow for PDF export. It mirrors the block rules
// of Asako View 1.11.0's PDF export (median text size, heading ratios, aligned
// table rows, paragraph joins and Markdown escaping), but UWP only has glyph
// boxes: font weight and extractable images are not available.

#include "PdfTextLayout.h"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cwctype>
#include <string>
#include <utility>
#include <vector>

namespace asako
{
    struct PdfMarkdownBlock
    {
        enum class Kind
        {
            Paragraph,
            Heading,
            Table,
        };

        Kind kind = Kind::Paragraph;
        int headingLevel = 0;
        std::wstring text;
        std::vector<std::vector<std::wstring>> rows;
    };

    inline std::wstring EscapePdfMarkdown(std::wstring const& text)
    {
        std::wstring escaped;
        escaped.reserve(text.size());
        for (wchar_t ch : text)
        {
            switch (ch)
            {
            case L'<': escaped += L"&lt;"; break;
            case L'>': escaped += L"&gt;"; break;
            case L'&': escaped += L"&amp;"; break;
            case L'\\':
            case L'[':
            case L']':
            case L'*':
            case L'_':
            case L'#':
            case L'~':
            case L'|':
            case L'`':
            case L'!':
                escaped.push_back(L'\\');
                escaped.push_back(ch);
                break;
            default:
                escaped.push_back(ch);
                break;
            }
        }
        return escaped;
    }

    namespace pdf_markdown_layout
    {
        struct Anchor
        {
            std::wstring text;
            double x = 0.0;
            double y = 0.0;
            double width = 0.0;
            double height = 0.0;
            double fontSize = 0.0;
        };

        struct Row
        {
            std::vector<Anchor> cells;
        };

        struct Glyph
        {
            uint32_t codepoint = 0;
            double left = 0.0;
            double right = 0.0;
            double top = 0.0;      // top-down, in points
            double bottom = 0.0;   // top-down, in points
            double height = 0.0;
            double baseline = 0.0;
            bool whitespace = false;
        };

        inline double Median(std::vector<double> values)
        {
            if (values.empty()) return 0.0;
            std::sort(values.begin(), values.end());
            return values[(values.size() - 1) / 2];
        }

        inline std::wstring Trim(std::wstring text)
        {
            size_t first = 0;
            while (first < text.size() && std::iswspace(static_cast<wint_t>(text[first])) != 0)
            {
                ++first;
            }
            size_t last = text.size();
            while (last > first && std::iswspace(static_cast<wint_t>(text[last - 1])) != 0)
            {
                --last;
            }
            return text.substr(first, last - first);
        }

        inline bool IsWhitespace(uint32_t cp)
        {
            if (cp == 0 || cp > 0xFFFF) return false;
            return std::iswspace(static_cast<wint_t>(cp)) != 0;
        }

        inline bool IsAsciiGraphic(wchar_t ch)
        {
            return ch > 0x20 && ch <= 0x7E;
        }

        inline bool IsAsciiAlphanumeric(wchar_t ch)
        {
            return (ch >= L'0' && ch <= L'9') || (ch >= L'A' && ch <= L'Z') ||
                (ch >= L'a' && ch <= L'z');
        }

        // Mirrors upstream blocks::join. The caller has already trimmed both
        // sides. Markdown escaping happens later, after block construction.
        inline void Join(std::wstring& first, std::wstring const& second)
        {
            if (!first.empty() && !second.empty())
            {
                if (first.back() == L'-' && second.front() >= L'a' && second.front() <= L'z')
                {
                    first.pop_back();
                }
                else if (IsAsciiGraphic(first.back()) && IsAsciiAlphanumeric(second.front()))
                {
                    first.push_back(L' ');
                }
            }
            first += second;
        }

        inline Anchor FinishCell(std::wstring& text, double x, double right, double top, double bottom,
            std::vector<double> const& heights)
        {
            Anchor anchor;
            anchor.text = Trim(std::move(text));
            anchor.x = x;
            anchor.y = top;
            anchor.width = right - x;
            anchor.height = bottom - top;
            anchor.fontSize = Median(heights);
            return anchor;
        }

        // Group glyph boxes into visual rows by baseline, split each row into
        // text cells at wide horizontal gaps, and preserve backend character
        // values inside a cell (Insert space only for explicit whitespace or
        // a gap larger than 0.32 em, matching the TXT layout threshold).
        inline std::vector<Row> BuildRows(std::vector<PdfLayoutGlyph> const& glyphs, double pageHeight)
        {
            std::vector<Glyph> collected;
            collected.reserve(glyphs.size());
            Glyph lastValid{};
            bool haveLastValid = false;
            for (auto const& source : glyphs)
            {
                const uint32_t cp = source.codepoint;
                if (cp == 0 || cp == '\r' || cp == '\n') continue;
                const bool whitespace = IsWhitespace(cp);
                Glyph glyph;
                glyph.codepoint = cp;
                glyph.whitespace = whitespace;
                glyph.left = source.left;
                glyph.right = source.right;
                glyph.top = pageHeight - source.top;
                glyph.bottom = pageHeight - source.bottom;
                glyph.height = source.top - source.bottom;
                glyph.baseline = glyph.bottom;
                const bool valid = std::isfinite(glyph.left) && std::isfinite(glyph.right) &&
                    std::isfinite(glyph.top) && std::isfinite(glyph.bottom) &&
                    glyph.right > glyph.left && glyph.bottom > glyph.top && glyph.height > 0.0;
                if (!valid)
                {
                    if (whitespace || !haveLastValid) continue;
                    // Keep unusual glyphs without usable boxes adjacent to the
                    // previous glyph rather than silently dropping their text.
                    glyph.left = lastValid.right;
                    glyph.right = glyph.left + (std::max)(1.0, lastValid.height * 0.5);
                    glyph.top = lastValid.top;
                    glyph.bottom = lastValid.bottom;
                    glyph.height = lastValid.height;
                    glyph.baseline = lastValid.baseline;
                }
                else
                {
                    lastValid = glyph;
                    haveLastValid = true;
                }
                collected.push_back(glyph);
            }
            if (collected.empty()) return {};

            // Group by vertical overlap rather than baseline equality. Glyphs
            // such as '*' sit higher and have a smaller box than adjacent
            // letters, but still belong to the same visual row.
            std::sort(collected.begin(), collected.end(), [](Glyph const& a, Glyph const& b)
            {
                if (a.top != b.top) return a.top < b.top;
                return a.left < b.left;
            });

            struct RowGroup
            {
                double top = 0.0;
                double bottom = 0.0;
                double height = 0.0;
                std::vector<Glyph> glyphs;
            };
            std::vector<RowGroup> groups;
            for (auto const& glyph : collected)
            {
                RowGroup* best = nullptr;
                double bestOverlap = 0.0;
                for (auto& group : groups)
                {
                    const double overlap = (std::min)(glyph.bottom, group.bottom) -
                        (std::max)(glyph.top, group.top);
                    if (overlap > 0.2 * (std::min)(glyph.height, group.height) && overlap > bestOverlap)
                    {
                        best = &group;
                        bestOverlap = overlap;
                    }
                }
                if (!best)
                {
                    RowGroup group;
                    group.top = glyph.top;
                    group.bottom = glyph.bottom;
                    group.height = glyph.height;
                    group.glyphs.push_back(glyph);
                    groups.push_back(std::move(group));
                    continue;
                }
                best->top = (std::min)(best->top, glyph.top);
                best->bottom = (std::max)(best->bottom, glyph.bottom);
                best->glyphs.push_back(glyph);
                std::vector<double> heights;
                heights.reserve(best->glyphs.size());
                for (auto const& item : best->glyphs) heights.push_back(item.height);
                best->height = Median(std::move(heights));
            }

            std::vector<Row> rows;
            rows.reserve(groups.size());
            for (auto& group : groups)
            {
                std::sort(group.glyphs.begin(), group.glyphs.end(), [](Glyph const& a, Glyph const& b)
                {
                    return a.left < b.left;
                });
                std::vector<double> rowHeights;
                rowHeights.reserve(group.glyphs.size());
                for (auto const& glyph : group.glyphs) rowHeights.push_back(glyph.height);
                const double rowSize = (std::max)(1.0, Median(std::move(rowHeights)));

                Row row;
                std::wstring text;
                std::vector<double> heights;
                double cellX = 0.0;
                double cellRight = 0.0;
                double cellTop = 0.0;
                double cellBottom = 0.0;
                bool cellStarted = false;
                const Glyph* previous = nullptr;
                auto finish = [&]()
                {
                    if (!cellStarted) return;
                    Anchor anchor = FinishCell(text, cellX, cellRight, cellTop, cellBottom, heights);
                    if (!anchor.text.empty()) row.cells.push_back(std::move(anchor));
                    text.clear();
                    heights.clear();
                    cellStarted = false;
                    previous = nullptr;
                };

                for (auto const& glyph : group.glyphs)
                {
                    if (cellStarted && previous && glyph.left - previous->right > 1.5 * rowSize)
                    {
                        finish();
                    }
                    if (!cellStarted)
                    {
                        cellStarted = true;
                        cellX = glyph.left;
                        cellRight = glyph.right;
                        cellTop = glyph.top;
                        cellBottom = glyph.bottom;
                        if (glyph.whitespace)
                        {
                            previous = &glyph;
                            continue;
                        }
                    }
                    if (glyph.whitespace)
                    {
                        if (!text.empty() && text.back() != L' ') text.push_back(L' ');
                    }
                    else
                    {
                        if (!text.empty() && text.back() != L' ' && previous &&
                            glyph.left - previous->right > 0.32 * (std::max)(previous->height, glyph.height))
                        {
                            text.push_back(L' ');
                        }
                        pdf_text_layout::AppendCodepoint(text, glyph.codepoint);
                    }
                    cellRight = (std::max)(cellRight, glyph.right);
                    cellTop = (std::min)(cellTop, glyph.top);
                    cellBottom = (std::max)(cellBottom, glyph.bottom);
                    heights.push_back(glyph.height);
                    previous = &glyph;
                }
                finish();
                if (!row.cells.empty()) rows.push_back(std::move(row));
            }

            std::sort(rows.begin(), rows.end(), [](Row const& a, Row const& b)
            {
                return a.cells.front().y < b.cells.front().y;
            });
            return rows;
        }
    }

    inline std::vector<PdfMarkdownBlock> BuildPdfMarkdownBlocks(
        std::vector<PdfLayoutGlyph> const& glyphs,
        double pageHeight)
    {
        using namespace pdf_markdown_layout;
        auto rows = BuildRows(glyphs, pageHeight);
        if (rows.empty()) return {};

        std::vector<double> sizes;
        for (auto const& row : rows)
        {
            for (auto const& cell : row.cells)
            {
                if (cell.fontSize > 0.0) sizes.push_back(cell.fontSize);
            }
        }
        double em = Median(std::move(sizes));
        if (!(em > 0.0) || !std::isfinite(em)) em = 12.0;

        std::vector<PdfMarkdownBlock> blocks;
        Anchor previous;
        bool havePrevious = false;
        size_t i = 0;
        while (i < rows.size())
        {
            auto const& row = rows[i];
            size_t end = i + 1;
            while (row.cells.size() > 1 && end < rows.size() &&
                rows[end].cells.size() == row.cells.size() &&
                rows[end].cells.front().y - rows[end - 1].cells.front().y < em * 3.0)
            {
                bool aligned = true;
                for (size_t c = 0; c < row.cells.size(); ++c)
                {
                    if (std::abs(row.cells[c].x - rows[end].cells[c].x) >= em)
                    {
                        aligned = false;
                        break;
                    }
                }
                if (!aligned) break;
                ++end;
            }

            if (end > i + 1)
            {
                PdfMarkdownBlock table;
                table.kind = PdfMarkdownBlock::Kind::Table;
                for (size_t r = i; r < end; ++r)
                {
                    std::vector<std::wstring> cells;
                    cells.reserve(rows[r].cells.size());
                    for (auto const& cell : rows[r].cells) cells.push_back(Trim(cell.text));
                    table.rows.push_back(std::move(cells));
                }
                blocks.push_back(std::move(table));
                havePrevious = false;
            }
            else
            {
                for (auto const& anchor : row.cells)
                {
                    const std::wstring text = Trim(anchor.text);
                    if (text.empty()) continue;
                    const double ratio = anchor.fontSize / em;
                    int headingLevel = 0;
                    if (ratio >= 1.75) headingLevel = 1;
                    else if (ratio >= 1.4) headingLevel = 2;
                    else if (ratio >= 1.18) headingLevel = 3;

                    const bool canJoin = havePrevious && anchor.y > previous.y &&
                        anchor.y - previous.y - previous.height < em * 0.85 &&
                        std::abs(anchor.x - previous.x) < em * 1.5;
                    if (headingLevel > 0 && text.size() <= 100)
                    {
                        PdfMarkdownBlock heading;
                        heading.kind = PdfMarkdownBlock::Kind::Heading;
                        heading.headingLevel = headingLevel;
                        heading.text = text;
                        blocks.push_back(std::move(heading));
                    }
                    else if (canJoin && !blocks.empty() &&
                        blocks.back().kind == PdfMarkdownBlock::Kind::Paragraph)
                    {
                        Join(blocks.back().text, text);
                    }
                    else
                    {
                        PdfMarkdownBlock paragraph;
                        paragraph.kind = PdfMarkdownBlock::Kind::Paragraph;
                        paragraph.text = text;
                        blocks.push_back(std::move(paragraph));
                    }
                    previous = anchor;
                    havePrevious = true;
                }
            }
            i = end;
        }
        return blocks;
    }

    inline std::wstring FormatPdfMarkdownBlocks(std::vector<PdfMarkdownBlock> const& blocks)
    {
        std::wstring out;
        for (auto const& block : blocks)
        {
            switch (block.kind)
            {
            case PdfMarkdownBlock::Kind::Heading:
            {
                const int level = std::clamp(block.headingLevel, 1, 6);
                out.append(static_cast<size_t>(level), L'#');
                out.push_back(L' ');
                out += EscapePdfMarkdown(block.text);
                out += L"\n\n";
                break;
            }
            case PdfMarkdownBlock::Kind::Paragraph:
                out += EscapePdfMarkdown(block.text);
                out += L"\n\n";
                break;
            case PdfMarkdownBlock::Kind::Table:
                for (size_t row = 0; row < block.rows.size(); ++row)
                {
                    out.push_back(L'|');
                    for (auto const& cell : block.rows[row])
                    {
                        out += L" ";
                        out += EscapePdfMarkdown(cell);
                        out += L" |";
                    }
                    out.push_back(L'\n');
                    if (row == 0)
                    {
                        out.push_back(L'|');
                        for (size_t c = 0; c < block.rows[row].size(); ++c)
                        {
                            out += L" --- |";
                        }
                        out.push_back(L'\n');
                    }
                }
                out.push_back(L'\n');
                break;
            }
        }
        return out;
    }

    inline std::wstring FormatPdfPageMarkdown(
        std::vector<PdfLayoutGlyph> const& glyphs,
        double pageHeight)
    {
        return FormatPdfMarkdownBlocks(BuildPdfMarkdownBlocks(glyphs, pageHeight));
    }
}
