#pragma once

// Serializes the PDF text-layer semantic blocks into the ASKODOC1 container
// consumed by rust-ffi/src/pdf_docx.rs. Text is stored as little-endian UTF-16
// so no lossy conversion is needed before Rust creates the OOXML package.

#include "PdfMarkdownLayout.h"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <string>
#include <vector>

namespace asako
{
    inline constexpr size_t PdfDocxMaxPages = 10'000;
    inline constexpr size_t PdfDocxMaxBlocks = 1'000'000;
    inline constexpr size_t PdfDocxMaxContainerBytes = 128ull * 1024 * 1024;
    inline constexpr size_t PdfDocxMaxTableRows = 100'000;
    inline constexpr size_t PdfDocxMaxTableColumns = 1'000;

    class PdfDocxContainerWriter
    {
    public:
        explicit PdfDocxContainerWriter(size_t expectedPages)
            : m_expectedPages(expectedPages)
        {
            if (expectedPages == 0 || expectedPages > PdfDocxMaxPages)
            {
                m_failed = true;
                return;
            }
            static constexpr uint8_t kMagic[8] = { 'A', 'S', 'K', 'O', 'D', 'O', 'C', '1' };
            m_bytes.assign(kMagic, kMagic + 8);
            AppendU32Unchecked(static_cast<uint32_t>(expectedPages));
        }

        bool BeginPage(size_t blockCount)
        {
            if (m_failed || m_inPage || m_pagesWritten >= m_expectedPages) return false;
            if (blockCount > PdfDocxMaxBlocks || m_totalBlocks > PdfDocxMaxBlocks - blockCount)
            {
                m_failed = true;
                return false;
            }
            if (!Reserve(4)) return false;
            AppendU32Unchecked(static_cast<uint32_t>(blockCount));
            m_expectedBlocks = blockCount;
            m_writtenBlocks = 0;
            m_inPage = true;
            return true;
        }

        bool AppendBlock(PdfMarkdownBlock const& block)
        {
            if (m_failed || !m_inPage || m_writtenBlocks >= m_expectedBlocks) return false;
            if (m_totalBlocks >= PdfDocxMaxBlocks) return false;

            if (block.kind == PdfMarkdownBlock::Kind::Table)
            {
                if (block.rows.empty() || block.rows.size() > PdfDocxMaxTableRows) return Fail();
                size_t columns = 0;
                for (auto const& row : block.rows)
                {
                    if (row.empty()) return Fail();
                    columns = (std::max)(columns, row.size());
                }
                if (columns == 0 || columns > PdfDocxMaxTableColumns) return Fail();
                if (!Reserve(8 + 4 + 4)) return false;
                m_bytes.push_back(2);
                m_bytes.push_back(0);
                m_bytes.push_back(0);
                m_bytes.push_back(0);
                AppendU32Unchecked(static_cast<uint32_t>(block.rows.size()));
                AppendU32Unchecked(static_cast<uint32_t>(columns));
                for (auto const& row : block.rows)
                {
                    if (row.size() > columns) return Fail();
                    if (!Reserve(4)) return false;
                    AppendU32Unchecked(static_cast<uint32_t>(row.size()));
                    for (auto const& cell : row)
                    {
                        if (!AppendText(cell)) return false;
                    }
                }
            }
            else
            {
                const bool heading = block.kind == PdfMarkdownBlock::Kind::Heading;
                if (heading && (block.headingLevel < 1 || block.headingLevel > 3)) return Fail();
                if (!Reserve(8)) return false;
                m_bytes.push_back(heading ? 1 : 0);
                m_bytes.push_back(static_cast<uint8_t>(heading ? block.headingLevel : 0));
                m_bytes.push_back(0);
                m_bytes.push_back(0);
                if (!AppendText(block.text)) return false;
            }

            ++m_writtenBlocks;
            ++m_totalBlocks;
            return true;
        }

        bool EndPage()
        {
            if (m_failed || !m_inPage || m_writtenBlocks != m_expectedBlocks) return false;
            m_inPage = false;
            ++m_pagesWritten;
            return true;
        }

        bool Complete() const
        {
            return !m_failed && !m_inPage && m_writtenBlocks == m_expectedBlocks &&
                m_pagesWritten == m_expectedPages &&
                m_bytes.size() <= PdfDocxMaxContainerBytes;
        }

        size_t WrittenPages() const { return m_pagesWritten; }
        std::vector<uint8_t> const& Bytes() const { return m_bytes; }

    private:
        bool Fail()
        {
            m_failed = true;
            return false;
        }

        bool Reserve(size_t additional)
        {
            if (m_failed) return false;
            if (additional > PdfDocxMaxContainerBytes ||
                m_bytes.size() > PdfDocxMaxContainerBytes - additional)
            {
                return Fail();
            }
            return true;
        }

        void AppendU32Unchecked(uint32_t value)
        {
            for (int shift = 0; shift < 32; shift += 8)
            {
                m_bytes.push_back(static_cast<uint8_t>(value >> shift));
            }
        }

        bool AppendText(std::wstring const& text)
        {
            if (text.size() > (std::numeric_limits<uint32_t>::max)() / 2) return Fail();
            if (!Reserve(4 + text.size() * 2)) return false;
            AppendU32Unchecked(static_cast<uint32_t>(text.size()));
            for (wchar_t ch : text)
            {
                const uint16_t unit = static_cast<uint16_t>(ch);
                m_bytes.push_back(static_cast<uint8_t>(unit & 0xFF));
                m_bytes.push_back(static_cast<uint8_t>(unit >> 8));
            }
            return true;
        }

        std::vector<uint8_t> m_bytes;
        size_t m_expectedPages = 0;
        size_t m_pagesWritten = 0;
        size_t m_expectedBlocks = 0;
        size_t m_writtenBlocks = 0;
        size_t m_totalBlocks = 0;
        bool m_inPage = false;
        bool m_failed = false;
    };
}
