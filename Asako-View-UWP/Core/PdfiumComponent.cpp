#include "pch.h"
#include "Core/PdfiumComponent.h"

namespace asako
{
    namespace
    {
        constexpr uint64_t kPdfiumDllBytes = 7904768ull;
    }

    std::wstring PdfiumComponent::ComponentsRootPath()
    {
        try
        {
            const auto local = winrt::Windows::Storage::ApplicationData::Current().LocalFolder();
            std::wstring path(local.Path().c_str());
            if (path.empty()) return {};
            return path + L"\\components";
        }
        catch (...) {}
        return {};
    }

    std::wstring PdfiumComponent::DirectoryPath()
    {
        const auto root = ComponentsRootPath();
        return root.empty() ? std::wstring{} : root + L"\\pdfium";
    }

    std::wstring PdfiumComponent::DllPath()
    {
        const auto dir = DirectoryPath();
        return dir.empty() ? std::wstring{} : dir + L"\\pdfium.dll";
    }

    PdfiumComponentInfo PdfiumComponent::Info()
    {
        PdfiumComponentInfo info{};
        info.version = ExpectedVersion();
        info.directory = DirectoryPath();
        info.dllPath = DllPath();
        if (info.dllPath.empty()) return info;
        WIN32_FILE_ATTRIBUTE_DATA data{};
        if (!GetFileAttributesExW(info.dllPath.c_str(), GetFileExInfoStandard, &data)) return info;
        if (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) return info;
        LARGE_INTEGER size{};
        size.HighPart = data.nFileSizeHigh;
        size.LowPart = data.nFileSizeLow;
        if (size.QuadPart <= 0) return info;
        info.bytes = static_cast<uint64_t>(size.QuadPart);
        info.installed = size.QuadPart == static_cast<LONGLONG>(kPdfiumDllBytes);
        return info;
    }

    bool PdfiumComponent::IsInstalled()
    {
        return Info().installed;
    }

    std::wstring PdfiumComponent::ExpectedVersion()
    {
        return L"161.0.8218.0";
    }

    uint64_t PdfiumComponent::ExpectedBytes()
    {
        return kPdfiumDllBytes;
    }

    std::wstring PdfiumComponent::SourcePageUrl()
    {
        return L"https://github.com/bblanchon/pdfium-binaries/releases/tag/chromium%2F8218";
    }

    std::wstring PdfiumComponent::SourceArchiveUrl()
    {
        return L"https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/8218/pdfium-win-x64.tgz";
    }
}
