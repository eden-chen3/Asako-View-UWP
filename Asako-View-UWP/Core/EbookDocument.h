#pragma once

// Parses the Rust ebook engine's JSON once, off the UI thread, into the shared
// immutable chapter cache. Ebook tabs no longer keep the full JSON string or
// re-parse it for the TOC, chapter rendering and every Ctrl+F query.

#include "pch.h"
#include "EbookChapters.h"

#include <memory>
#include <string>
#include <utility>
#include <vector>

namespace asako
{
    inline std::shared_ptr<const std::vector<EbookChapter>> ParseEbookChapters(std::wstring const& json)
    {
        auto chapters = std::make_shared<std::vector<EbookChapter>>();
        auto root = winrt::Windows::Data::Json::JsonObject::Parse(winrt::hstring(json));
        auto array = root.GetNamedArray(L"chapters");
        chapters->reserve(array.Size());
        for (uint32_t i = 0; i < array.Size(); ++i)
        {
            auto obj = array.GetAt(i).GetObject();
            EbookChapter chapter;
            const auto title = obj.GetNamedString(L"title", L"");
            chapter.title.assign(title.c_str(), title.size());
            const auto text = obj.GetNamedString(L"text", L"");
            chapter.text.assign(text.c_str(), text.size());
            chapters->push_back(std::move(chapter));
        }
        return chapters;
    }
}
