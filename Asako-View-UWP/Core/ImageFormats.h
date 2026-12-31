#pragma once

// Image extension tables aligned with Asako View 1.12.0's DocumentKind::Image
// list (built-in formats plus the optional/system decoder set). DocumentTypes.cpp
// and the decode-failure diagnostics share these tables so an extension cannot
// be accepted by one path and rejected by the other.

#include <initializer_list>
#include <string_view>

namespace asako::imageformats
{
    inline bool InList(std::wstring_view ext, std::initializer_list<const wchar_t*> list)
    {
        for (const auto* item : list)
        {
            if (ext == item) return true;
        }
        return false;
    }

    // Caller passes DocumentTypes::LowerExt(fileName).
    inline bool IsImageExtension(std::wstring_view ext)
    {
        return InList(ext, {
            L"png", L"apng", L"jpg", L"jpeg", L"jpe", L"jfif", L"gif", L"webp",
            L"bmp", L"tif", L"tiff", L"ico", L"psd", L"psb", L"tga", L"qoi",
            L"pnm", L"ppm", L"pgm", L"pbm", L"pam", L"dds", L"hdr", L"ff",
            L"farbfeld", L"jif", L"jfi", L"mpo", L"svg", L"svgz", L"exr",
            L"heic", L"heif", L"hif", L"avif", L"jxl",
            L"jxr", L"wdp", L"hdp", L"dng", L"arw", L"cr2", L"cr3", L"crw",
            L"nef", L"nrw", L"orf", L"raf", L"rw2", L"pef", L"srw", L"rwl",
            L"3fr", L"iiq", L"erf", L"kdc", L"mrw", L"x3f", L"jp2", L"j2k"
        });
    }

    // Formats routed to asakoview-image directly (built-in decoders with a
    // controlled WIC fallback in Rust FFI), rather than XAML/WIC first.
    inline bool IsRustDecodedRaster(std::wstring_view ext)
    {
        return InList(ext, {
            L"webp", L"heic", L"heif", L"hif", L"avif", L"jxl",
            L"jxr", L"wdp", L"hdp", L"dng", L"arw", L"cr2", L"cr3", L"crw",
            L"nef", L"nrw", L"orf", L"raf", L"rw2", L"pef", L"srw", L"rwl",
            L"3fr", L"iiq", L"erf", L"kdc", L"mrw", L"x3f", L"jp2", L"j2k",
            L"exr", L"hdr", L"tga", L"qoi", L"pnm", L"ppm", L"pgm", L"pbm",
            L"pam", L"dds", L"ff", L"farbfeld", L"jif", L"jfi", L"mpo",
            L"psd", L"psb", L"svg", L"svgz"
        });
    }
}
