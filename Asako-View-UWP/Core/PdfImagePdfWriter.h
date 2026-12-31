#pragma once

#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <vector>

namespace asako
{
    // Must match rust-ffi/src/image_pdf.rs. The container is buffered in memory
    // because the Rust PDF builder returns the finished PDF as one buffer.
    inline constexpr size_t PdfImagePdfMaxPages = 200;
    inline constexpr size_t PdfImagePdfMaxContainerBytes = 256ull * 1024 * 1024;
    inline constexpr double PdfImagePdfMaxPagePt = 14400.0;

    // Serializes JPEG page images for asako_pdf_build_image_pdf:
    // "ASKOIMG1", u32 page count, then per page little-endian f64 width/height
    // in PDF points, u32 JPEG length, and the JPEG bytes.
    class PdfImagePdfWriter
    {
    public:
        explicit PdfImagePdfWriter(size_t expectedPages)
            : m_expected(expectedPages)
        {
            if (expectedPages == 0 || expectedPages > PdfImagePdfMaxPages)
            {
                m_failed = true;
                return;
            }
            static constexpr uint8_t kMagic[8] = { 'A', 'S', 'K', 'O', 'I', 'M', 'G', '1' };
            m_bytes.assign(kMagic, kMagic + 8);
            AppendU32(static_cast<uint32_t>(expectedPages));
        }

        // The page geometry is the rotated MediaBox in points. JPEG data is
        // embedded verbatim and must already be complete.
        bool AppendPage(double widthPt, double heightPt, std::vector<uint8_t> const& jpeg)
        {
            if (m_failed || m_written >= m_expected) return false;
            if (!std::isfinite(widthPt) || !std::isfinite(heightPt) ||
                widthPt <= 0.0 || heightPt <= 0.0 ||
                widthPt > PdfImagePdfMaxPagePt || heightPt > PdfImagePdfMaxPagePt)
            {
                return false;
            }
            if (jpeg.empty() || jpeg.size() > (std::numeric_limits<uint32_t>::max)()) return false;
            const size_t needed = 20 + jpeg.size();
            if (needed > PdfImagePdfMaxContainerBytes ||
                m_bytes.size() > PdfImagePdfMaxContainerBytes - needed)
            {
                return false;
            }
            AppendDouble(widthPt);
            AppendDouble(heightPt);
            AppendU32(static_cast<uint32_t>(jpeg.size()));
            m_bytes.insert(m_bytes.end(), jpeg.begin(), jpeg.end());
            ++m_written;
            return true;
        }

        bool Complete() const { return !m_failed && m_written == m_expected; }
        size_t WrittenPages() const { return m_written; }
        std::vector<uint8_t> const& Bytes() const { return m_bytes; }

    private:
        void AppendU32(uint32_t value)
        {
            for (int shift = 0; shift < 32; shift += 8)
            {
                m_bytes.push_back(static_cast<uint8_t>(value >> shift));
            }
        }

        void AppendDouble(double value)
        {
            const uint64_t bits = std::bit_cast<uint64_t>(value);
            for (int shift = 0; shift < 64; shift += 8)
            {
                m_bytes.push_back(static_cast<uint8_t>(bits >> shift));
            }
        }

        std::vector<uint8_t> m_bytes;
        size_t m_expected = 0;
        size_t m_written = 0;
        bool m_failed = false;
    };
}
