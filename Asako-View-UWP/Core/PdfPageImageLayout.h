#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <limits>
#include <utility>

namespace asako
{
    struct PdfImageDimensions
    {
        int width = 1;
        int height = 1;
        bool valid = false;
    };

    inline constexpr uint64_t PdfPageImageMaxPixels = 64ull * 1024 * 1024;
    // PdfEngine::RenderPage clamps each requested edge to 4096 pixels. Reject
    // larger targets here instead of silently exporting a smaller image.
    inline constexpr int PdfPageImageMaxEdge = 4096;

    // PDF page sizes are in points (72 per inch). The UWP exporter draws the
    // requested page at a fixed DPI and optionally swaps width/height for the
    // current quarter-turn rotation. Reject oversized target buffers before
    // asking the renderer to allocate them.
    inline PdfImageDimensions PdfPageImageDimensions(
        float widthPt,
        float heightPt,
        int dpi,
        int rotationQuarter)
    {
        PdfImageDimensions result;
        if (!std::isfinite(widthPt) || !std::isfinite(heightPt) ||
            widthPt <= 0.0f || heightPt <= 0.0f || dpi <= 0 || dpi > 1200)
        {
            return result;
        }
        double width = static_cast<double>(widthPt) / 72.0 * dpi;
        double height = static_cast<double>(heightPt) / 72.0 * dpi;
        if ((rotationQuarter & 1) != 0) std::swap(width, height);
        const double pixelLimit = static_cast<double>(std::numeric_limits<int>::max() - 1);
        if (!std::isfinite(width) || !std::isfinite(height) ||
            width > pixelLimit || height > pixelLimit)
        {
            return result;
        }
        const int widthPx = std::max(1, static_cast<int>(std::lround(width)));
        const int heightPx = std::max(1, static_cast<int>(std::lround(height)));
        result.width = widthPx;
        result.height = heightPx;
        result.valid = widthPx <= PdfPageImageMaxEdge && heightPx <= PdfPageImageMaxEdge &&
            static_cast<uint64_t>(widthPx) * static_cast<uint64_t>(heightPx) <= PdfPageImageMaxPixels;
        return result;
    }
}
