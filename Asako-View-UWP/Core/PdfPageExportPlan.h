#pragma once

#include <algorithm>
#include <cstdint>
#include <cwctype>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace asako
{
    // The UWP batch exporter writes one image per page. Keep a generous cap so a
    // malformed PDF cannot turn a single range string into an unbounded queue.
    inline constexpr size_t PdfPageExportMaxPages = 100000;

    struct PdfPageSelection
    {
        std::vector<int> pages; // zero-based, sorted, unique
        std::wstring error;
    };

    namespace pdf_page_export_detail
    {
        inline bool IsPageSeparator(wchar_t ch)
        {
            return ch == L',' || ch == L'，' || ch == L';' || ch == L'；' ||
                std::iswspace(static_cast<wint_t>(ch)) != 0;
        }

        inline bool IsPageDash(wchar_t ch)
        {
            return ch == L'-' || ch == L'–' || ch == L'—' || ch == L'~' || ch == L'～';
        }

        inline void SkipSpaces(std::wstring_view text, size_t& pos)
        {
            while (pos < text.size() && std::iswspace(static_cast<wint_t>(text[pos])) != 0) ++pos;
        }

        inline bool ParsePageNumber(std::wstring_view text, size_t& pos, int& value)
        {
            const size_t start = pos;
            uint64_t value64 = 0;
            while (pos < text.size() && text[pos] >= L'0' && text[pos] <= L'9')
            {
                value64 = value64 * 10 + static_cast<uint64_t>(text[pos] - L'0');
                if (value64 > 1000000000ull) return false;
                ++pos;
            }
            if (pos == start) return false;
            value = static_cast<int>(value64);
            return true;
        }

        inline bool IsInvalidFileNameChar(wchar_t ch)
        {
            if (ch < 0x20 || ch == 0x7F) return true;
            switch (ch)
            {
            case L'<': case L'>': case L':': case L'"': case L'/': case L'\\':
            case L'|': case L'?': case L'*':
                return true;
            default:
                return false;
            }
        }

        inline bool IsReservedDeviceName(std::wstring const& name)
        {
            std::wstring upper;
            upper.reserve(name.size());
            for (wchar_t ch : name) upper.push_back(static_cast<wchar_t>(std::towupper(ch)));
            if (upper == L"CON" || upper == L"PRN" || upper == L"AUX" || upper == L"NUL") return true;
            if (upper.size() == 4 && (upper.rfind(L"COM", 0) == 0 || upper.rfind(L"LPT", 0) == 0) &&
                upper[3] >= L'1' && upper[3] <= L'9')
            {
                return true;
            }
            return false;
        }
    }

    // Parses user-entered 1-based pages such as "1-3, 5" or "2 4-6" and returns
    // sorted, de-duplicated zero-based page indices. Spaces may surround dashes.
    inline PdfPageSelection ParsePdfPageSelection(std::wstring_view text, int pageCount)
    {
        PdfPageSelection result;
        if (pageCount <= 0)
        {
            result.error = L"PDF 没有可导出的页面";
            return result;
        }
        if (text.size() > 4096)
        {
            result.error = L"页码输入过长，请使用如 1-3,5 的简短范围";
            return result;
        }

        std::vector<int> pages;
        const size_t length = text.size();
        size_t pos = 0;
        while (true)
        {
            while (pos < length && pdf_page_export_detail::IsPageSeparator(text[pos])) ++pos;
            if (pos >= length) break;

            int start = 0;
            if (!pdf_page_export_detail::ParsePageNumber(text, pos, start))
            {
                result.error = L"页码格式无效，请使用如 1-3,5 的格式";
                return result;
            }
            pdf_page_export_detail::SkipSpaces(text, pos);
            int end = start;
            if (pos < length && pdf_page_export_detail::IsPageDash(text[pos]))
            {
                ++pos;
                pdf_page_export_detail::SkipSpaces(text, pos);
                if (!pdf_page_export_detail::ParsePageNumber(text, pos, end))
                {
                    result.error = L"页码范围缺少结束页，请使用如 1-3 的格式";
                    return result;
                }
            }
            if (start < 1 || start > pageCount || end < 1 || end > pageCount)
            {
                result.error = L"页码超出范围（可用 1-" + std::to_wstring(pageCount) + L"）";
                return result;
            }
            if (end < start)
            {
                result.error = L"页码范围的起始页不能大于结束页";
                return result;
            }
            const size_t rangeCount = static_cast<size_t>(static_cast<int64_t>(end) - start + 1);
            if (pages.size() + rangeCount > PdfPageExportMaxPages)
            {
                result.error = L"一次最多导出 " + std::to_wstring(PdfPageExportMaxPages) + L" 页，请缩小页码范围";
                return result;
            }
            for (int64_t page = start; page <= static_cast<int64_t>(end); ++page)
            {
                pages.push_back(static_cast<int>(page) - 1);
            }
        }
        if (pages.empty())
        {
            result.error = L"请输入要导出的页码，例如 1-3,5";
            return result;
        }
        std::sort(pages.begin(), pages.end());
        pages.erase(std::unique(pages.begin(), pages.end()), pages.end());
        result.pages = std::move(pages);
        return result;
    }

    // Keeps a batch export from producing names that WinRT file creation will
    // reject. The page suffix is appended later, so this only prepares the stem.
    inline std::wstring SanitizePdfExportStem(std::wstring_view title)
    {
        constexpr size_t kMaxStem = 80;
        std::wstring stem;
        stem.reserve(std::min(title.size(), kMaxStem));
        for (wchar_t ch : title)
        {
            if (stem.size() >= kMaxStem) break;
            stem.push_back(pdf_page_export_detail::IsInvalidFileNameChar(ch) ? L'_' : ch);
        }
        // Do not split a UTF-16 surrogate pair at the length limit.
        if (!stem.empty() && stem.back() >= 0xD800 && stem.back() <= 0xDBFF) stem.pop_back();

        size_t begin = 0;
        while (begin < stem.size() && std::iswspace(static_cast<wint_t>(stem[begin])) != 0) ++begin;
        stem.erase(0, begin);
        while (!stem.empty())
        {
            const wchar_t ch = stem.back();
            if (ch == L'.' || std::iswspace(static_cast<wint_t>(ch)) != 0) stem.pop_back();
            else break;
        }
        if (stem.empty()) stem = L"PDF";
        if (pdf_page_export_detail::IsReservedDeviceName(stem)) stem.insert(stem.begin(), L'_');
        return stem;
    }

    inline std::wstring PdfPageImageFileName(
        std::wstring_view stem,
        int pageIndex,
        std::wstring_view extension)
    {
        std::wstring number = std::to_wstring(static_cast<int64_t>(pageIndex) + 1);
        while (number.size() < 3) number.insert(number.begin(), L'0');
        return std::wstring(stem) + L"-第" + number + L"页." + std::wstring(extension);
    }
}
