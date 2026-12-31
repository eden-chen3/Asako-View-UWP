#pragma once

// Pure page-text search used by PdfEngine::SearchText. It mirrors the UWP
// matching/snippet rules (ASCII query folding, Unicode codepoint lowering,
// 16/24-character context, max hits) and accepts a cancellation callback so a
// stale PDF search can stop between pages or inside a very large page scan.

#include <algorithm>
#include <cstdint>
#include <cwctype>
#include <string>
#include <utility>
#include <vector>

namespace asako::pdftext
{
    inline void AppendCodepoint(std::wstring& out, uint32_t cp)
    {
        if (cp == 0) return;
        if (cp <= 0xFFFF)
        {
            if (cp >= 0xD800 && cp <= 0xDFFF) return;
            out.push_back(static_cast<wchar_t>(cp));
        }
        else if (cp <= 0x10FFFF)
        {
            cp -= 0x10000;
            out.push_back(static_cast<wchar_t>(0xD800 + (cp >> 10)));
            out.push_back(static_cast<wchar_t>(0xDC00 + (cp & 0x3FF)));
        }
    }

    inline wchar_t LowerCodepoint(uint32_t cp)
    {
        if (cp >= 'A' && cp <= 'Z') return static_cast<wchar_t>(cp - 'A' + 'a');
        if (cp <= 0xFFFF) return static_cast<wchar_t>(towlower(static_cast<wint_t>(cp)));
        return 0;
    }

    inline std::wstring NormalizeQuery(std::wstring const& query)
    {
        std::wstring normalized;
        normalized.reserve(query.size());
        for (wchar_t ch : query)
        {
            if (ch == L'\r' || ch == L'\n') continue;
            if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
            normalized.push_back(ch);
        }
        return normalized;
    }

    // Scans one page's text characters. Chars must expose `.codepoint` and
    // size(); Hits must be a vector whose value_type has pageIndex, startChar,
    // charCount and snippet fields (PdfSearchHit in PdfEngine.h).
    // Returns false when cancelled, true when the page was scanned or the
    // maxHits limit was reached. Hits found before cancellation stay in the
    // container; callers that require an atomic result must check cancel.
    template <typename Chars, typename Hits, typename Cancelled>
    inline bool ScanPage(
        Chars const& chars,
        std::wstring const& normalizedQuery,
        int pageIndex,
        int maxHits,
        Hits& hits,
        Cancelled const& cancelled)
    {
        if (normalizedQuery.empty() || maxHits <= 0 ||
            static_cast<int>(hits.size()) >= maxHits)
        {
            return true;
        }
        if (cancelled()) return false;
        const int n = static_cast<int>(chars.size());
        const int qn = static_cast<int>(normalizedQuery.size());
        if (n < qn) return true;

        for (int i = 0; i <= n - qn && static_cast<int>(hits.size()) < maxHits; ++i)
        {
            if ((i & 0x3FFF) == 0 && cancelled()) return false;
            bool match = true;
            for (int j = 0; j < qn; ++j)
            {
                const uint32_t cp = chars[static_cast<size_t>(i + j)].codepoint;
                const wchar_t lc = (cp <= 0xFFFF) ? LowerCodepoint(cp) : 0;
                if (lc != normalizedQuery[static_cast<size_t>(j)])
                {
                    match = false;
                    break;
                }
            }
            if (!match) continue;

            typename Hits::value_type hit{};
            hit.pageIndex = pageIndex;
            hit.startChar = i;
            hit.charCount = qn;
            std::wstring snippet;
            const int from = (std::max)(0, i - 16);
            const int to = (std::min)(n, i + qn + 24);
            if (from > 0) snippet.push_back(L'…');
            for (int k = from; k < to; ++k)
            {
                const uint32_t cp = chars[static_cast<size_t>(k)].codepoint;
                if (cp == L'\r' || cp == L'\n') snippet.push_back(L' ');
                else AppendCodepoint(snippet, cp);
            }
            if (to < n) snippet.push_back(L'…');
            hit.snippet = std::move(snippet);
            hits.push_back(std::move(hit));
            i += qn - 1;
        }
        return true;
    }
}
