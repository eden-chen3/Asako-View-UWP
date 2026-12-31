#pragma once

#include "pch.h"

namespace asako
{
    enum class TextEncodingId : int
    {
        Utf8 = 0,
        Utf8Bom = 1,
        Utf16Le = 2,
        Utf16Be = 3,
        Gb18030 = 4,
        Big5 = 5,
        ShiftJis = 6,
        EucKr = 7,
        Windows1252 = 8,
    };

    enum class LineEnding
    {
        LF,
        CRLF,
    };

    struct DecodedText
    {
        std::wstring content; // Normalized to \n for internal UI editing/preview
        TextEncodingId encoding = TextEncodingId::Utf8;
        LineEnding lineEnding = LineEnding::LF;
        bool lossy = false;
    };

    class TextEncoding
    {
    public:
        static TextEncodingId Detect(const std::vector<uint8_t>& bytes);
        static DecodedText Decode(const std::vector<uint8_t>& bytes, std::optional<TextEncodingId> overrideEncoding = std::nullopt);
        static std::vector<uint8_t> Encode(std::wstring_view text, TextEncodingId encoding, LineEnding eol);
        static winrt::hstring DisplayName(TextEncodingId encoding);
        static std::vector<TextEncodingId> AllEncodings();
    };
}
