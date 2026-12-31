#include "pch.h"
#include "TextEncoding.h"

namespace asako
{
    namespace
    {
        UINT CodePageFor(TextEncodingId enc)
        {
            switch (enc)
            {
            case TextEncodingId::Utf8:
            case TextEncodingId::Utf8Bom: return CP_UTF8;
            case TextEncodingId::Gb18030: return 54936; // GB18030 (superset of GBK/GB2312)
            case TextEncodingId::Big5: return 950;
            case TextEncodingId::ShiftJis: return 932;
            case TextEncodingId::EucKr: return 949;
            case TextEncodingId::Windows1252: return 1252;
            default: return CP_UTF8;
            }
        }

        bool IsValidUtf8(const uint8_t* data, size_t len)
        {
            size_t i = 0;
            while (i < len)
            {
                const uint8_t b = data[i];
                if (b <= 0x7F) { i += 1; continue; }
                if ((b & 0xE0) == 0xC0 && i + 1 < len && (data[i + 1] & 0xC0) == 0x80 && b >= 0xC2)
                {
                    i += 2;
                    continue;
                }
                if ((b & 0xF0) == 0xE0 && i + 2 < len && (data[i + 1] & 0xC0) == 0x80 && (data[i + 2] & 0xC0) == 0x80)
                {
                    uint32_t cp = ((b & 0x0F) << 12) | ((data[i + 1] & 0x3F) << 6) | (data[i + 2] & 0x3F);
                    if (cp >= 0x800 && !(cp >= 0xD800 && cp <= 0xDFFF)) { i += 3; continue; }
                    return false;
                }
                if ((b & 0xF8) == 0xF0 && i + 3 < len && (data[i + 1] & 0xC0) == 0x80 && (data[i + 2] & 0xC0) == 0x80 && (data[i + 3] & 0xC0) == 0x80)
                {
                    uint32_t cp = ((b & 0x07) << 18) | ((data[i + 1] & 0x3F) << 12) | ((data[i + 2] & 0x3F) << 6) | (data[i + 3] & 0x3F);
                    if (cp >= 0x10000 && cp <= 0x10FFFF) { i += 4; continue; }
                    return false;
                }
                return false;
            }
            return true;
        }

        std::wstring NormalizeNewlines(std::wstring_view raw, LineEnding& outEol)
        {
            size_t crlfCount = 0;
            size_t lfOnlyCount = 0;
            std::wstring out;
            out.reserve(raw.size());
            for (size_t i = 0; i < raw.size(); ++i)
            {
                if (raw[i] == L'\r')
                {
                    if (i + 1 < raw.size() && raw[i + 1] == L'\n')
                    {
                        ++crlfCount;
                        ++i;
                    }
                    out.push_back(L'\n');
                }
                else if (raw[i] == L'\n')
                {
                    ++lfOnlyCount;
                    out.push_back(L'\n');
                }
                else
                {
                    out.push_back(raw[i]);
                }
            }
            outEol = (crlfCount > lfOnlyCount) ? LineEnding::CRLF : LineEnding::LF;
            return out;
        }
    }

    TextEncodingId TextEncoding::Detect(const std::vector<uint8_t>& bytes)
    {
        if (bytes.size() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF)
            return TextEncodingId::Utf8Bom;
        if (bytes.size() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE)
            return TextEncodingId::Utf16Le;
        if (bytes.size() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF)
            return TextEncodingId::Utf16Be;

        const size_t sampleLen = std::min<size_t>(bytes.size(), 256 * 1024);
        if (IsValidUtf8(bytes.data(), sampleLen))
            return TextEncodingId::Utf8;

        // Default fallback for non-UTF8 Chinese Windows files
        return TextEncodingId::Gb18030;
    }

    DecodedText TextEncoding::Decode(const std::vector<uint8_t>& bytes, std::optional<TextEncodingId> overrideEncoding)
    {
        DecodedText result{};
        result.encoding = overrideEncoding.has_value() ? *overrideEncoding : Detect(bytes);

        if (bytes.empty()) return result;

        size_t offset = 0;
        if (result.encoding == TextEncodingId::Utf8Bom && bytes.size() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF)
            offset = 3;
        else if (result.encoding == TextEncodingId::Utf16Le && bytes.size() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE)
            offset = 2;
        else if (result.encoding == TextEncodingId::Utf16Be && bytes.size() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF)
            offset = 2;

        const uint8_t* ptr = bytes.data() + offset;
        const size_t len = bytes.size() - offset;

        std::wstring raw;
        if (result.encoding == TextEncodingId::Utf16Le)
        {
            raw.resize(len / 2);
            for (size_t i = 0; i + 1 < len; i += 2)
                raw[i / 2] = static_cast<wchar_t>(ptr[i] | (ptr[i + 1] << 8));
        }
        else if (result.encoding == TextEncodingId::Utf16Be)
        {
            raw.resize(len / 2);
            for (size_t i = 0; i + 1 < len; i += 2)
                raw[i / 2] = static_cast<wchar_t>((ptr[i] << 8) | ptr[i + 1]);
        }
        else if (len > 0)
        {
            const UINT cp = CodePageFor(result.encoding);
            const int needed = MultiByteToWideChar(cp, 0, reinterpret_cast<const char*>(ptr), static_cast<int>(len), nullptr, 0);
            if (needed > 0)
            {
                raw.resize(needed);
                MultiByteToWideChar(cp, 0, reinterpret_cast<const char*>(ptr), static_cast<int>(len), raw.data(), needed);
            }
            else
            {
                result.lossy = true;
            }
        }

        result.content = NormalizeNewlines(raw, result.lineEnding);
        return result;
    }

    std::vector<uint8_t> TextEncoding::Encode(std::wstring_view text, TextEncodingId encoding, LineEnding eol)
    {
        std::wstring prepared;
        prepared.reserve(text.size() + 64);
        for (size_t i = 0; i < text.size(); ++i)
        {
            if (text[i] == L'\n')
            {
                if (eol == LineEnding::CRLF) prepared.push_back(L'\r');
                prepared.push_back(L'\n');
            }
            else if (text[i] != L'\r')
            {
                prepared.push_back(text[i]);
            }
        }

        std::vector<uint8_t> out;
        if (encoding == TextEncodingId::Utf8Bom)
        {
            out.push_back(0xEF); out.push_back(0xBB); out.push_back(0xBF);
        }
        else if (encoding == TextEncodingId::Utf16Le)
        {
            out.push_back(0xFF); out.push_back(0xFE);
            for (wchar_t ch : prepared)
            {
                out.push_back(static_cast<uint8_t>(ch & 0xFF));
                out.push_back(static_cast<uint8_t>((ch >> 8) & 0xFF));
            }
            return out;
        }
        else if (encoding == TextEncodingId::Utf16Be)
        {
            out.push_back(0xFE); out.push_back(0xFF);
            for (wchar_t ch : prepared)
            {
                out.push_back(static_cast<uint8_t>((ch >> 8) & 0xFF));
                out.push_back(static_cast<uint8_t>(ch & 0xFF));
            }
            return out;
        }

        if (!prepared.empty())
        {
            const UINT cp = CodePageFor(encoding);
            const int needed = WideCharToMultiByte(cp, 0, prepared.data(), static_cast<int>(prepared.size()), nullptr, 0, nullptr, nullptr);
            if (needed > 0)
            {
                const size_t base = out.size();
                out.resize(base + needed);
                WideCharToMultiByte(cp, 0, prepared.data(), static_cast<int>(prepared.size()), reinterpret_cast<char*>(out.data() + base), needed, nullptr, nullptr);
            }
        }
        return out;
    }

    winrt::hstring TextEncoding::DisplayName(TextEncodingId encoding)
    {
        switch (encoding)
        {
        case TextEncodingId::Utf8: return L"UTF-8";
        case TextEncodingId::Utf8Bom: return L"UTF-8 BOM";
        case TextEncodingId::Utf16Le: return L"UTF-16 LE";
        case TextEncodingId::Utf16Be: return L"UTF-16 BE";
        case TextEncodingId::Gb18030: return L"GB18030 / GBK";
        case TextEncodingId::Big5: return L"Big5";
        case TextEncodingId::ShiftJis: return L"Shift-JIS";
        case TextEncodingId::EucKr: return L"EUC-KR";
        case TextEncodingId::Windows1252: return L"Windows-1252";
        default: return L"UTF-8";
        }
    }

    std::vector<TextEncodingId> TextEncoding::AllEncodings()
    {
        return {
            TextEncodingId::Utf8,
            TextEncodingId::Utf8Bom,
            TextEncodingId::Utf16Le,
            TextEncodingId::Utf16Be,
            TextEncodingId::Gb18030,
            TextEncodingId::Big5,
            TextEncodingId::ShiftJis,
            TextEncodingId::EucKr,
            TextEncodingId::Windows1252,
        };
    }
}
