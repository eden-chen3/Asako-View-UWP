#pragma once

// In-memory chapter cache shared by the native ebook TOC, chapter renderer and
// full-book search. It is immutable once the book is opened, so background
// search can read it without touching the UI thread. This header stays free of
// WinRT so the search-across-chapters logic can be tested independently.

#include "EbookSearch.h"

#include <functional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace asako
{
    struct EbookChapter
    {
        std::wstring title;
        std::wstring text;
    };

    struct EbookChapterHit
    {
        int chapterIndex = 0;
        size_t offset = 0; // UTF-16 index within the chapter text
        std::wstring chapterTitle;
        std::wstring snippet;
    };

    // Mirrors the old search loop exactly: chapters are scanned in order, an
    // empty title is displayed as "章节", and at most maxHits results are
    // returned. cancelled (if provided) is polled before each chapter and
    // periodically inside large chapters; cancelling mid-chapter drops that
    // chapter's partial hits and returns only previously completed chapters.
    inline std::vector<EbookChapterHit> FindEbookChapterHits(
        std::vector<EbookChapter> const& chapters,
        std::wstring_view queryLower,
        size_t maxHits,
        std::function<bool()> const& cancelled = {})
    {
        std::vector<EbookChapterHit> out;
        if (queryLower.empty() || maxHits == 0) return out;
        for (size_t ci = 0; ci < chapters.size() && out.size() < maxHits; ++ci)
        {
            if (cancelled && cancelled()) break;
            bool wasCancelled = false;
            auto hits = FindEbookTextHits(
                chapters[ci].text, queryLower, maxHits - out.size(), cancelled, &wasCancelled);
            if (wasCancelled) break;
            for (auto& hit : hits)
            {
                EbookChapterHit item;
                item.chapterIndex = static_cast<int>(ci);
                item.offset = hit.offset;
                item.chapterTitle = chapters[ci].title.empty() ? std::wstring(L"章节") : chapters[ci].title;
                item.snippet = std::move(hit.snippet);
                out.push_back(std::move(item));
            }
        }
        return out;
    }
}
