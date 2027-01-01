#pragma once

#include "pch.h"
#include <string>

namespace asako
{
    struct PdfiumComponentInfo
    {
        bool installed = false;
        uint64_t bytes = 0;
        std::wstring version;
        std::wstring directory;
        std::wstring dllPath;
    };

    // 1.14 on-demand PDFium component. The app package no longer contains
    // pdfium.dll; Settings -> Components installs the pinned upstream build
    // into LocalState\components\pdfium through the Rust FFI (download,
    // archive/DLL SHA-256 verification and licence extraction).
    class PdfiumComponent
    {
    public:
        static std::wstring ComponentsRootPath();
        static std::wstring DirectoryPath();
        static std::wstring DllPath();
        static PdfiumComponentInfo Info();
        static bool IsInstalled();
        static std::wstring ExpectedVersion();
        static uint64_t ExpectedBytes();
        static std::wstring SourcePageUrl();
        static std::wstring SourceArchiveUrl();
    };
}
