#include "pch.h"
#include "DocumentTypes.h"
#include "ImageFormats.h"

namespace asako
{
    namespace
    {
        bool InList(std::wstring_view ext, std::initializer_list<const wchar_t*> list)
        {
            for (const auto* item : list)
            {
                if (ext == item) return true;
            }
            return false;
        }

    }

    std::wstring DocumentTypes::LowerExt(std::wstring_view fileName)
    {
        auto dot = fileName.rfind(L'.');
        if (dot == std::wstring_view::npos || dot + 1 >= fileName.size())
            return {};
        std::wstring ext(fileName.substr(dot + 1));
        for (auto& ch : ext)
        {
            if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
        }
        return ext;
    }

    bool DocumentTypes::IsImageExtension(std::wstring_view fileName)
    {
        const auto ext = LowerExt(fileName);
        return imageformats::IsImageExtension(ext);
    }

    FormatInfo DocumentTypes::Classify(std::wstring_view fileName)
    {
        const auto ext = LowerExt(fileName);
        if (ext == L"pdf")
        {
            return { DocumentKind::Pdf, true, false, L"PDF 文档", L"asakoview-pdf (当前由内置 PDFium 驱动)" };
        }
        if (IsImageExtension(fileName))
        {
            if (imageformats::IsRustDecodedRaster(ext))
            {
                return { DocumentKind::Image, false, false, L"图像 / 专业图像", L"asakoview-image（Rust FFI，内建解码与格式兼容）" };
            }
            return { DocumentKind::Image, true, true, L"图像", L"asakoview-image (当前由 UWP WIC/XAML 驱动)" };
        }
        if (InList(ext, { L"md", L"mdx", L"mdown", L"markdown", L"mkd", L"mkdn", L"mdwn", L"rmd", L"qmd" }))
        {
            return { DocumentKind::Markdown, true, false, L"Markdown", L"asakoview-text (当前由内置预览/编辑驱动)" };
        }
        if (InList(ext, { L"txt", L"text", L"log", L"csv", L"tsv", L"srt", L"ass", L"vtt", L"lrc", L"nfo", L"ini", L"cfg", L"conf", L"diff", L"patch", L"tex", L"rst", L"org" }))
        {
            return { DocumentKind::PlainText, true, false, L"纯文本", L"asakoview-text" };
        }
        if (InList(ext, {
            L"rs", L"c", L"cc", L"cpp", L"cxx", L"h", L"hh", L"hpp", L"cs", L"java", L"kt",
            L"js", L"mjs", L"cjs", L"ts", L"tsx", L"jsx", L"py", L"go", L"rb", L"php", L"lua",
            L"rhai", L"sh", L"ps1", L"bat", L"cmd", L"json", L"jsonc", L"toml", L"yaml", L"yml",
            L"xml", L"html", L"htm", L"css", L"scss", L"sql", L"idl", L"xaml", L"vcxproj", L"props", L"targets"
        }))
        {
            return { DocumentKind::Code, true, false, L"代码与配置", L"asakoview-text" };
        }
        if (InList(ext, { L"cbz", L"cbr", L"cb7" }))
        {
            bool ready = (ext == L"cbz");
            return { DocumentKind::Comic, ready, false, L"漫画压缩包",
                ready ? L"Rust 原生 CBZ 漫画引擎" : L"CBR/CB7 需解包为 CBZ 或使用外部阅读器" };
        }
        if (InList(ext, { L"epub", L"kepub", L"mobi", L"azw", L"azw3", L"fb2", L"prc", L"odt", L"rtf", L"djvu", L"chm" }))
        {
            bool nativeReady = InList(ext, { L"epub", L"kepub", L"mobi", L"azw", L"azw3", L"fb2", L"prc" });
            return { DocumentKind::Epub, nativeReady, false, L"电子书", nativeReady ? L"Rust 原生电子书引擎（免 Calibre）" : L"此格式当前需 Calibre 或后续扩展" };
        }
        if (InList(ext, { L"docx", L"doc" }))
        {
            bool ready = (ext == L"docx");
            return { DocumentKind::Word, ready, false, L"Word 文档", ready ? L"asakoview-office (Rust FFI)" : L"旧版 .doc 请另存为 .docx" };
        }
        if (InList(ext, { L"xlsx", L"xls" }))
        {
            bool ready = (ext == L"xlsx");
            return { DocumentKind::Workbook, ready, false, L"Excel 工作簿", ready ? L"asakoview-office (Rust FFI)" : L"旧版 .xls 请另存为 .xlsx" };
        }
        if (InList(ext, { L"pptx", L"ppsx", L"potx", L"ppt", L"pps", L"pot", L"pptm", L"ppsm", L"potm" }))
        {
            return { DocumentKind::Presentation, false, false, L"演示文稿", L"asakoview-office (由 Rust FFI 离线排版)" };
        }

        // Known extensionless project files
        if (ext.empty())
        {
            std::wstring lower(fileName);
            for (auto& ch : lower)
            {
                if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
            }
            if (lower == L"readme" || lower == L"license" || lower == L"makefile" || lower == L"dockerfile" || lower == L"changelog")
            {
                return { DocumentKind::PlainText, true, false, L"纯文本", L"asakoview-text" };
            }
        }

        return { DocumentKind::Unknown, false, false, L"未适配格式", L"可尝试纯文本试读" };
    }

    bool DocumentTypes::IsSupportedExtension(std::wstring_view fileName)
    {
        return Classify(fileName).kind != DocumentKind::Unknown;
    }

    winrt::hstring DocumentTypes::KindGlyph(DocumentKind kind)
    {
        switch (kind)
        {
        case DocumentKind::Pdf: return L"\uEA90";          // PDF / Document
        case DocumentKind::Image: return L"\uEB9F";        // Photo
        case DocumentKind::Comic: return L"\uE8F1";        // Library
        case DocumentKind::Markdown: return L"\uE8A5";     // Document
        case DocumentKind::PlainText: return L"\uE8C4";    // AlignLeft
        case DocumentKind::Code: return L"\uE943";         // Code
        case DocumentKind::Epub: return L"\uE736";         // ReadingList
        case DocumentKind::Word: return L"\uE8A5";
        case DocumentKind::Workbook: return L"\uE80A";     // Grid
        case DocumentKind::Presentation: return L"\uE786"; // Slideshow
        default: return L"\uE7C3";                         // Page
        }
    }
}
