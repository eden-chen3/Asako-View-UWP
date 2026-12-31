#pragma once

#include "pch.h"

namespace asako
{
    enum class DocumentKind
    {
        Unknown,
        Pdf,
        Image,
        Comic,
        Markdown,
        PlainText,
        Code,
        Epub,
        Word,
        Workbook,
        Presentation,
    };

    struct FormatInfo
    {
        DocumentKind kind = DocumentKind::Unknown;
        bool isBuiltInViewerReady = false;
        bool isImageDirect = false;
        winrt::hstring categoryLabel;
        winrt::hstring rustCrateHint;
    };

    class DocumentTypes
    {
    public:
        static std::wstring LowerExt(std::wstring_view fileName);
        static FormatInfo Classify(std::wstring_view fileName);
        static bool IsSupportedExtension(std::wstring_view fileName);
        static bool IsImageExtension(std::wstring_view fileName);
        static winrt::hstring KindGlyph(DocumentKind kind);
    };
}
