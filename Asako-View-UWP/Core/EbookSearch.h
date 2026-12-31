#pragma once

// Pure text-search helper for the native ebook reader. It keeps the original
// UWP matching rules (ASCII case folding, bounded snippets, skipping synthetic
// epub:// image links) while scanning in a single pass without creating a
// whole-chapter lowercase copy.

#include <algorithm>
#include <cstddef>
#include <functional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace asako
{
    struct EbookTextHit
    {
        size_t offset = 0;
        std::wstring snippet;
    };

    inline std::wstring LowerAsciiWide(std::wstring_view text)
    {
        std::wstring out(text);
        for (wchar_t& ch : out)
        {
            if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
        }
        return out;
    }

    // queryLower must be produced by LowerAsciiWide. maxHits == 0 returns no
    // hits. Each result contains up to 16 preceding and 24 following UTF-16
    // code units, with ellipses on clipped sides. If cancelled is supplied it
    // is polled every 16,384 compared positions inside a chapter; wasCancelled
    // (when non-null) reports whether the returned hits are a partial result.
    inline std::vector<EbookTextHit> FindEbookTextHits(
        std::wstring_view text,
        std::wstring_view queryLower,
        size_t maxHits,
        std::function<bool()> const& cancelled = {},
        bool* wasCancelled = nullptr)
    {
        if (wasCancelled) *wasCancelled = false;
        std::vector<EbookTextHit> hits;
        if (text.empty() || queryLower.empty() || maxHits == 0) return hits;
        const size_t n = text.size();
        const size_t m = queryLower.size();
        if (m > n) return hits;
        const auto folded = [](wchar_t ch) -> wchar_t
        {
            return (ch >= L'A' && ch <= L'Z') ? static_cast<wchar_t>(ch - L'A' + L'a') : ch;
        };
        const wchar_t first = folded(queryLower[0]);
        size_t position = 0;
        size_t comparedSincePoll = 0;
        while (position <= n && n - position >= m && hits.size() < maxHits)
        {
            size_t hit = std::wstring_view::npos;
            for (size_t i = position; i <= n - m; ++i)
            {
                if (cancelled && ++comparedSincePoll >= 16384)
                {
                    comparedSincePoll = 0;
                    if (cancelled())
                    {
                        if (wasCancelled) *wasCancelled = true;
                        return hits;
                    }
                }
                if (folded(text[i]) != first) continue;
                size_t j = 1;
                for (; j < m; ++j)
                {
                    if (folded(text[i + j]) != folded(queryLower[j])) break;
                }
                if (j == m)
                {
                    hit = i;
                    break;
                }
            }
            if (hit == std::wstring_view::npos) break;

            // Ignore query text embedded in synthetic `epub://` asset URLs on
            // Markdown image lines, matching the previous reader behavior.
            size_t lineStart = text.rfind(L'\n', hit);
            lineStart = lineStart == std::wstring_view::npos ? 0 : lineStart + 1;
            if (lineStart + 2 <= n && text.compare(lineStart, 2, L"![") == 0 &&
                text.find(L"(epub://", lineStart) < hit + m)
            {
                position = hit + m;
                continue;
            }

            const size_t snippetStart = hit > 16 ? hit - 16 : 0;
            const size_t snippetEnd = (std::min)(n, hit + m + 24);
            std::wstring snippet(text.substr(snippetStart, snippetEnd - snippetStart));
            for (wchar_t& ch : snippet)
            {
                if (ch == L'\n' || ch == L'\r') ch = L' ';
            }
            if (snippetStart > 0) snippet = L"…" + snippet;
            if (snippetEnd < n) snippet += L"…";
            hits.push_back(EbookTextHit{ hit, std::move(snippet) });
            position = hit + (std::max)(size_t{ 1 }, m);
        }
        return hits;
    }
}
