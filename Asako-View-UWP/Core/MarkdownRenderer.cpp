#include "pch.h"
#include "MarkdownRenderer.h"
#include "RustFfi.h"
#include <robuffer.h>

using namespace winrt::Windows::Data::Json;
using namespace winrt::Windows::Storage::Streams;
using namespace winrt::Windows::UI::Text;
using namespace winrt::Windows::UI::Xaml;
using namespace winrt::Windows::UI::Xaml::Controls;
using namespace winrt::Windows::UI::Xaml::Documents;
using namespace winrt::Windows::UI::Xaml::Media;
using namespace winrt::Windows::UI::Xaml::Media::Imaging;

namespace asako
{
    namespace
    {
        std::wstring Trim(std::wstring_view s)
        {
            while (!s.empty() && (s.front() == L' ' || s.front() == L'\t' || s.front() == L'\r')) s.remove_prefix(1);
            while (!s.empty() && (s.back() == L' ' || s.back() == L'\t' || s.back() == L'\r')) s.remove_suffix(1);
            return std::wstring(s);
        }

        std::wstring ToLowerCopy(std::wstring_view s)
        {
            std::wstring out(s);
            for (auto& ch : out)
            {
                if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
            }
            return out;
        }

        std::string WideToUtf8(std::wstring_view w)
        {
            if (w.empty()) return {};
            int len = WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), nullptr, 0, nullptr, nullptr);
            if (len <= 0) return {};
            std::string out(len, '\0');
            WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), out.data(), len, nullptr, nullptr);
            return out;
        }

        std::wstring Utf8ToWide(std::string_view s)
        {
            if (s.empty()) return {};
            int len = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
            if (len <= 0) return {};
            std::wstring out(static_cast<size_t>(len), L'\0');
            MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), out.data(), len);
            return out;
        }

        uint32_t ColorToRgb(winrt::Windows::UI::Color c)
        {
            return (static_cast<uint32_t>(c.R) << 16) | (static_cast<uint32_t>(c.G) << 8) | c.B;
        }

        WriteableBitmap FfiBitmapToWriteableBitmap(FfiBitmap const& bmp)
        {
            WriteableBitmap wb(static_cast<int>(bmp.width), static_cast<int>(bmp.height));
            auto access = wb.PixelBuffer().as<::Windows::Storage::Streams::IBufferByteAccess>();
            byte* dst = nullptr;
            winrt::check_hresult(access->Buffer(&dst));
            std::memcpy(dst, bmp.bgra.data(), bmp.bgra.size());
            wb.Invalidate();
            return wb;
        }

        // Plain coroutine helper (parameters copied by value — never a capturing lambda!).
        winrt::fire_and_forget DecodeEmbeddedImageAsync(Image targetImg, std::vector<uint8_t> bytes, std::wstring uri)
        {
            try
            {
                std::wstring lowerUri = ToLowerCopy(uri);
                bool looksSvg = (lowerUri.size() >= 4 && lowerUri.rfind(L".svg") == lowerUri.size() - 4) ||
                    (lowerUri.size() >= 5 && lowerUri.rfind(L".svgz") == lowerUri.size() - 5);

                if (looksSvg)
                {
                    if (auto decoded = RustFfi::Instance().DecodeImagePreviewBgra(bytes, 1400))
                    {
                        targetImg.Source(FfiBitmapToWriteableBitmap(*decoded));
                        targetImg.MaxWidth(760);
                        targetImg.MaxHeight(920);
                        co_return;
                    }
                }

                InMemoryRandomAccessStream stream;
                DataWriter writer(stream);
                writer.WriteBytes(winrt::array_view<const uint8_t>(bytes));
                co_await writer.StoreAsync();
                co_await writer.FlushAsync();
                writer.DetachStream();
                stream.Seek(0);

                BitmapImage bmp;
                co_await bmp.SetSourceAsync(stream);
                targetImg.Source(bmp);
                targetImg.MaxWidth(760);
                targetImg.MaxHeight(920);
            }
            catch (...) {}
        }

        void AppendPlainWithHighlight(
            Paragraph const& para,
            std::wstring_view chunk,
            const ThemePalette& palette,
            bool forceBold,
            std::wstring_view queryLower)
        {
            if (chunk.empty()) return;
            if (queryLower.empty())
            {
                Run run;
                run.Text(winrt::hstring(chunk));
                if (forceBold) run.FontWeight(FontWeights::SemiBold());
                para.Inlines().Append(run);
                return;
            }

            std::wstring chunkLower = ToLowerCopy(chunk);
            size_t pos = 0;
            while (pos < chunk.size())
            {
                size_t hit = chunkLower.find(queryLower, pos);
                if (hit == std::wstring::npos)
                {
                    Run tail;
                    tail.Text(winrt::hstring(chunk.substr(pos)));
                    if (forceBold) tail.FontWeight(FontWeights::SemiBold());
                    para.Inlines().Append(tail);
                    break;
                }
                if (hit > pos)
                {
                    Run before;
                    before.Text(winrt::hstring(chunk.substr(pos, hit - pos)));
                    if (forceBold) before.FontWeight(FontWeights::SemiBold());
                    para.Inlines().Append(before);
                }
                Run match;
                match.Text(winrt::hstring(chunk.substr(hit, queryLower.size())));
                match.Foreground(ThemeManager::Brush(palette.accent));
                match.FontWeight(FontWeights::Bold());
                match.TextDecorations(TextDecorations::Underline);
                para.Inlines().Append(match);
                pos = hit + queryLower.size();
            }
        }

        void AppendInlineFormatted(
            Paragraph const& para,
            std::wstring_view text,
            const ThemePalette& palette,
            double fontSize,
            std::wstring_view queryLower,
            FontFamily const& monoFamily,
            bool forceBold = false)
        {
            size_t i = 0;
            std::wstring plain;
            auto flushPlain = [&]() {
                if (plain.empty()) return;
                AppendPlainWithHighlight(para, plain, palette, forceBold, queryLower);
                plain.clear();
            };

            while (i < text.size())
            {
                // Inline LaTeX math: $...$
                if (text[i] == L'$' && (i + 1 < text.size() && text[i + 1] != L'$' && text[i + 1] != L' '))
                {
                    auto end = text.find(L'$', i + 1);
                    if (end != std::wstring_view::npos && end > i + 1 && text[end - 1] != L' ')
                    {
                        std::wstring_view texWide = text.substr(i + 1, end - i - 1);
                        if (auto math = RustFfi::Instance().RenderMathBgra(WideToUtf8(texWide), false, ColorToRgb(palette.ink), static_cast<float>(fontSize * 1.45)))
                        {
                            flushPlain();
                            Image img;
                            img.Source(FfiBitmapToWriteableBitmap(*math));
                            img.Width(math->width / 1.45);
                            img.Height(math->height / 1.45);
                            img.VerticalAlignment(VerticalAlignment::Center);
                            InlineUIContainer container;
                            container.Child(img);
                            para.Inlines().Append(container);
                            i = end + 1;
                            continue;
                        }
                    }
                }
                // Inline code: `...`
                if (text[i] == L'`')
                {
                    auto end = text.find(L'`', i + 1);
                    if (end != std::wstring_view::npos)
                    {
                        flushPlain();
                        Run codeRun;
                        codeRun.Text(winrt::hstring(text.substr(i + 1, end - i - 1)));
                        codeRun.FontFamily(monoFamily);
                        codeRun.Foreground(ThemeManager::Brush(palette.accent));
                        para.Inlines().Append(codeRun);
                        i = end + 1;
                        continue;
                    }
                }
                // Bold: **...**
                if (i + 1 < text.size() && text[i] == L'*' && text[i + 1] == L'*')
                {
                    auto end = text.find(L"**", i + 2);
                    if (end != std::wstring_view::npos)
                    {
                        flushPlain();
                        Run boldRun;
                        boldRun.Text(winrt::hstring(text.substr(i + 2, end - i - 2)));
                        boldRun.FontWeight(FontWeights::Bold());
                        para.Inlines().Append(boldRun);
                        i = end + 2;
                        continue;
                    }
                }
                // Italic: *...*
                if (text[i] == L'*' && (i + 1 >= text.size() || text[i + 1] != L' '))
                {
                    auto end = text.find(L'*', i + 1);
                    if (end != std::wstring_view::npos && end > i + 1)
                    {
                        flushPlain();
                        Run itRun;
                        itRun.Text(winrt::hstring(text.substr(i + 1, end - i - 1)));
                        itRun.FontStyle(FontStyle::Italic);
                        para.Inlines().Append(itRun);
                        i = end + 1;
                        continue;
                    }
                }
                plain.push_back(text[i]);
                ++i;
            }
            flushPlain();
        }

        RichTextBlock MakeRichText(
            std::wstring_view text,
            double fontSize,
            const ThemePalette& palette,
            winrt::Windows::UI::Color fg,
            std::wstring_view queryLower,
            FontFamily const& textFamily,
            FontFamily const& monoFamily,
            bool bold = false)
        {
            RichTextBlock rtb;
            rtb.FontSize(fontSize);
            rtb.FontFamily(textFamily);
            rtb.Foreground(ThemeManager::Brush(fg));
            rtb.IsTextSelectionEnabled(true);
            rtb.TextWrapping(TextWrapping::Wrap);
            rtb.LineHeight(fontSize * 1.65);

            Paragraph p;
            AppendInlineFormatted(p, text, palette, fontSize, queryLower, monoFamily, bold);
            rtb.Blocks().Append(p);
            return rtb;
        }

        bool ParseImageLine(std::wstring_view trimmed, std::wstring& outAlt, std::wstring& outUri)
        {
            if (trimmed.size() < 5 || trimmed[0] != L'!' || trimmed[1] != L'[') return false;
            auto mid = trimmed.find(L"](");
            if (mid == std::wstring_view::npos || trimmed.back() != L')') return false;
            outAlt.assign(trimmed.substr(2, mid - 2));
            outUri.assign(trimmed.substr(mid + 2, trimmed.size() - mid - 3));
            return !outUri.empty();
        }

        winrt::Windows::UI::Color SyntaxKindColor(std::wstring_view kind, ThemePalette const& palette)
        {
            if (kind == L"Comment") return palette.muted;
            if (kind == L"Keyword" || kind == L"Tag" || kind == L"Heading" || kind == L"Key") return palette.accent;
            if (kind == L"Function") return ThemeManager::ColorFromHex(palette.isDark ? 0x8CC8FF : 0x005A9E);
            if (kind == L"Type") return ThemeManager::ColorFromHex(palette.isDark ? 0xEBCB8B : 0x7A4F00);
            if (kind == L"String") return ThemeManager::ColorFromHex(palette.isDark ? 0xA6D189 : 0x2E7D32);
            if (kind == L"Number" || kind == L"Constant") return ThemeManager::ColorFromHex(palette.isDark ? 0xF5A97F : 0xB45309);
            if (kind == L"Operator" || kind == L"Punctuation") return palette.muted;
            if (kind == L"Link" || kind == L"Markup" || kind == L"Code") return palette.accent;
            return palette.ink;
        }

        void AppendCodeSpan(Paragraph& para, std::wstring_view text, winrt::Windows::UI::Color color, FontFamily const& monoFam)
        {
            if (text.empty()) return;
            size_t start = 0;
            while (start <= text.size())
            {
                size_t nl = text.find(L'\n', start);
                size_t end = (nl == std::wstring_view::npos) ? text.size() : nl;
                if (end > start)
                {
                    Run run;
                    run.Text(winrt::hstring(std::wstring(text.substr(start, end - start))));
                    run.Foreground(ThemeManager::Brush(color));
                    run.FontFamily(monoFam);
                    para.Inlines().Append(run);
                }
                if (nl == std::wstring_view::npos) break;
                para.Inlines().Append(LineBreak());
                start = nl + 1;
            }
        }

        RichTextBlock BuildCodeRichText(
            std::wstring_view code,
            std::wstring_view lang,
            ThemePalette const& palette,
            double fontSize,
            FontFamily const& monoFam)
        {
            RichTextBlock rtb;
            rtb.FontFamily(monoFam);
            rtb.FontSize(fontSize);
            rtb.Foreground(ThemeManager::Brush(palette.ink));
            rtb.IsTextSelectionEnabled(true);
            rtb.TextWrapping(TextWrapping::NoWrap);
            rtb.LineHeight(fontSize * 1.55);

            Paragraph para;
            bool rendered = false;
            if (auto json = RustFfi::Instance().HighlightCodeJson(WideToUtf8(lang), WideToUtf8(code)))
            {
                try
                {
                    auto root = JsonObject::Parse(winrt::hstring(Utf8ToWide(*json)));
                    auto spans = root.GetNamedArray(L"spans");
                    for (uint32_t i = 0; i < spans.Size(); ++i)
                    {
                        auto item = spans.GetObjectAt(i);
                        std::wstring text = std::wstring(item.GetNamedString(L"text", L"").c_str());
                        std::wstring kind = std::wstring(item.GetNamedString(L"kind", L"Plain").c_str());
                        AppendCodeSpan(para, text, SyntaxKindColor(kind, palette), monoFam);
                    }
                    rendered = true;
                }
                catch (...)
                {
                    rendered = false;
                }
            }
            if (!rendered)
            {
                AppendCodeSpan(para, code, palette.ink, monoFam);
            }
            rtb.Blocks().Append(para);
            return rtb;
        }
    }

    FrameworkElement MarkdownRenderer::BuildView(std::wstring_view markdown, const ThemePalette& palette, double fontScale)
    {
        MarkdownRenderOptions opts{};
        opts.fontScale = fontScale;
        return BuildViewEx(markdown, palette, opts);
    }

    FrameworkElement MarkdownRenderer::BuildCodeView(
        std::wstring_view code,
        std::wstring_view language,
        const ThemePalette& palette,
        MarkdownRenderOptions const& options)
    {
        const double fontScale = options.fontScale;
        const FontFamily monoFam = options.fonts.ResolvedFamily(FontRole::Mono);

        ScrollViewer outer;
        outer.Background(ThemeManager::Brush(palette.canvas));
        outer.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        outer.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);

        Border card;
        card.Background(ThemeManager::Brush(palette.surface));
        card.BorderBrush(ThemeManager::Brush(palette.line));
        card.BorderThickness(ThicknessHelper::FromUniformLength(1));
        card.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
        card.Padding(ThicknessHelper::FromLengths(16, 12, 16, 16));
        card.Margin(ThicknessHelper::FromLengths(18, 16, 18, 24));

        StackPanel stack;
        stack.Spacing(8);
        if (!language.empty())
        {
            TextBlock label;
            label.Text(language);
            label.FontSize(11.5 * fontScale);
            label.Foreground(ThemeManager::Brush(palette.muted));
            stack.Children().Append(label);
        }

        ScrollViewer horizontal;
        horizontal.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        horizontal.VerticalScrollBarVisibility(ScrollBarVisibility::Disabled);
        horizontal.Content(BuildCodeRichText(code, language, palette, 13.5 * fontScale, monoFam));
        stack.Children().Append(horizontal);
        card.Child(stack);
        outer.Content(card);
        return outer;
    }

    FrameworkElement MarkdownRenderer::BuildViewEx(std::wstring_view markdown, const ThemePalette& palette, MarkdownRenderOptions const& options)
    {
        const double fontScale = options.fontScale;
        const std::wstring queryLower = ToLowerCopy(options.highlightQuery);
        const FontFamily readingFam = options.fonts.ResolvedFamily(FontRole::Reading);
        const FontFamily headingFam = options.fonts.ResolvedFamily(FontRole::Heading);
        const FontFamily monoFam = options.fonts.ResolvedFamily(FontRole::Mono);

        StackPanel root;
        root.Spacing(10);
        root.MaxWidth(820);
        root.HorizontalAlignment(HorizontalAlignment::Center);
        root.Padding(ThicknessHelper::FromLengths(28, 28, 28, 48));

        const double baseSize = options.fonts.contentFontSize * fontScale;
        std::vector<std::wstring_view> lines;
        std::vector<size_t> lineStarts;
        size_t pos = 0;
        while (pos <= markdown.size())
        {
            lineStarts.push_back(pos);
            auto nl = markdown.find(L'\n', pos);
            if (nl == std::wstring_view::npos)
            {
                lines.push_back(markdown.substr(pos));
                break;
            }
            lines.push_back(markdown.substr(pos, nl - pos));
            pos = nl + 1;
        }

        auto sourceEndFor = [&](size_t nextLine) -> size_t
        {
            return nextLine < lineStarts.size() ? lineStarts[nextLine] : markdown.size();
        };
        auto notifyFocus = [&](size_t firstLine, size_t nextLine, FrameworkElement const& element)
        {
            if (options.focusSourceOffset == static_cast<size_t>(-1) || !options.onFocusSource) return;
            const size_t start = lineStarts[firstLine];
            const size_t end = sourceEndFor(nextLine);
            if (options.focusSourceOffset < start || options.focusSourceOffset >= end) return;
            try { options.onFocusSource(element); } catch (...) {}
        };

        size_t i = 0;
        while (i < lines.size())
        {
            const size_t blockStartLine = i;
            std::wstring_view line = lines[i];
            std::wstring trimmed = Trim(line);

            if (trimmed.empty())
            {
                ++i;
                continue;
            }

            // Standalone embedded image: ![alt](epub://...)
            std::wstring imgAlt, imgUri;
            if (ParseImageLine(trimmed, imgAlt, imgUri) && options.imageResolver)
            {
                FrameworkElement imageBlock{ nullptr };
                if (auto bytes = options.imageResolver(imgUri))
                {
                    Border frame;
                    frame.Background(ThemeManager::Brush(palette.chrome));
                    frame.BorderBrush(ThemeManager::Brush(palette.line));
                    frame.BorderThickness(ThicknessHelper::FromUniformLength(1));
                    frame.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                    frame.Padding(ThicknessHelper::FromUniformLength(8));
                    frame.HorizontalAlignment(HorizontalAlignment::Center);
                    frame.Margin(ThicknessHelper::FromLengths(0, 6, 0, 6));

                    Image img;
                    img.Stretch(Stretch::Uniform);
                    img.HorizontalAlignment(HorizontalAlignment::Center);
                    frame.Child(img);
                    DecodeEmbeddedImageAsync(img, std::move(*bytes), imgUri);
                    root.Children().Append(frame);
                    imageBlock = frame;
                }
                else
                {
                    TextBlock missing;
                    missing.Text(L"[图片无法读取：" + imgAlt + L"]");
                    missing.FontSize(12 * fontScale);
                    missing.Foreground(ThemeManager::Brush(palette.muted));
                    missing.HorizontalAlignment(HorizontalAlignment::Center);
                    root.Children().Append(missing);
                    imageBlock = missing;
                }
                ++i;
                notifyFocus(blockStartLine, i, imageBlock);
                continue;
            }

            // Display LaTeX math block: $$ ... $$
            if (trimmed.rfind(L"$$", 0) == 0)
            {
                std::wstring tex;
                if (trimmed.size() > 4 && trimmed.rfind(L"$$") == trimmed.size() - 2)
                {
                    tex = Trim(std::wstring_view(trimmed).substr(2, trimmed.size() - 4));
                    ++i;
                }
                else
                {
                    std::wstring_view firstRest = std::wstring_view(trimmed).substr(2);
                    if (!firstRest.empty()) tex.append(firstRest);
                    ++i;
                    while (i < lines.size())
                    {
                        std::wstring ml = Trim(lines[i]);
                        if (ml == L"$$")
                        {
                            ++i;
                            break;
                        }
                        if (!tex.empty()) tex.push_back(L'\n');
                        auto closePos = ml.find(L"$$");
                        if (closePos != std::wstring::npos)
                        {
                            tex.append(ml.substr(0, closePos));
                            ++i;
                            break;
                        }
                        tex.append(lines[i]);
                        ++i;
                    }
                }

                Border mathCard;
                mathCard.Background(ThemeManager::Brush(palette.chrome));
                mathCard.BorderBrush(ThemeManager::Brush(palette.line));
                mathCard.BorderThickness(ThicknessHelper::FromUniformLength(1));
                mathCard.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                mathCard.Padding(ThicknessHelper::FromLengths(16, 12, 16, 12));

                if (auto math = RustFfi::Instance().RenderMathBgra(WideToUtf8(tex), true, ColorToRgb(palette.ink), static_cast<float>(baseSize * 1.85)))
                {
                    Image img;
                    img.Source(FfiBitmapToWriteableBitmap(*math));
                    img.Width(math->width / 1.45);
                    img.Height(math->height / 1.45);
                    img.HorizontalAlignment(HorizontalAlignment::Center);
                    mathCard.Child(img);
                }
                else
                {
                    TextBlock fallback;
                    fallback.Text(L"$$\n" + tex + L"\n$$");
                    fallback.FontFamily(monoFam);
                    fallback.FontSize(13.5 * fontScale);
                    fallback.Foreground(ThemeManager::Brush(palette.muted));
                    fallback.TextWrapping(TextWrapping::Wrap);
                    fallback.IsTextSelectionEnabled(true);
                    mathCard.Child(fallback);
                }
                root.Children().Append(mathCard);
                notifyFocus(blockStartLine, i, mathCard);
                continue;
            }

            // Fenced code block
            if (trimmed.rfind(L"```", 0) == 0)
            {
                std::wstring lang = Trim(std::wstring_view(trimmed).substr(3));
                std::wstring code;
                ++i;
                while (i < lines.size())
                {
                    if (Trim(lines[i]).rfind(L"```", 0) == 0)
                    {
                        ++i;
                        break;
                    }
                    if (!code.empty()) code.push_back(L'\n');
                    code.append(lines[i]);
                    ++i;
                }

                Border card;
                card.Background(ThemeManager::Brush(palette.chrome));
                card.BorderBrush(ThemeManager::Brush(palette.line));
                card.BorderThickness(ThicknessHelper::FromUniformLength(1));
                card.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                card.Padding(ThicknessHelper::FromLengths(14, 10, 14, 12));

                StackPanel codeStack;
                codeStack.Spacing(4);
                if (!lang.empty())
                {
                    TextBlock langLabel;
                    langLabel.Text(lang);
                    langLabel.FontSize(11 * fontScale);
                    langLabel.Foreground(ThemeManager::Brush(palette.muted));
                    codeStack.Children().Append(langLabel);
                }

                ScrollViewer scroller;
                scroller.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
                scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Disabled);

                RichTextBlock codeTb = BuildCodeRichText(code, lang, palette, 13.5 * fontScale, monoFam);
                scroller.Content(codeTb);
                codeStack.Children().Append(scroller);
                card.Child(codeStack);
                root.Children().Append(card);
                notifyFocus(blockStartLine, i, card);
                continue;
            }

            // Horizontal rule
            if (trimmed == L"---" || trimmed == L"***" || trimmed == L"___")
            {
                Border hr;
                hr.Height(1);
                hr.Background(ThemeManager::Brush(palette.line));
                hr.Margin(ThicknessHelper::FromLengths(0, 8, 0, 8));
                root.Children().Append(hr);
                ++i;
                notifyFocus(blockStartLine, i, hr);
                continue;
            }

            // Headings H1 - H6
            size_t hashCount = 0;
            while (hashCount < trimmed.size() && hashCount < 6 && trimmed[hashCount] == L'#') ++hashCount;
            if (hashCount > 0 && hashCount < trimmed.size() && trimmed[hashCount] == L' ')
            {
                static constexpr double kHeadingScale[6] = { 1.85, 1.50, 1.28, 1.12, 1.02, 0.94 };
                double hSize = baseSize * kHeadingScale[hashCount - 1];
                std::wstring_view headingText = std::wstring_view(trimmed).substr(hashCount + 1);
                auto h = MakeRichText(headingText, hSize, palette, palette.ink, queryLower, headingFam, monoFam, true);
                h.Margin(ThicknessHelper::FromLengths(0, hashCount <= 2 ? 14.0 : 8.0, 0, 2));
                root.Children().Append(h);
                if (hashCount <= 2)
                {
                    Border underline;
                    underline.Height(1);
                    underline.Background(ThemeManager::Brush(palette.line));
                    underline.Margin(ThicknessHelper::FromLengths(0, 0, 0, 4));
                    root.Children().Append(underline);
                }
                ++i;
                notifyFocus(blockStartLine, i, h);
                continue;
            }

            // Blockquote
            if (trimmed.rfind(L">", 0) == 0)
            {
                std::wstring quote;
                while (i < lines.size())
                {
                    std::wstring qt = Trim(lines[i]);
                    if (qt.rfind(L">", 0) != 0) break;
                    std::wstring_view inner = std::wstring_view(qt).substr(1);
                    if (!inner.empty() && inner.front() == L' ') inner.remove_prefix(1);
                    if (!quote.empty()) quote.push_back(L'\n');
                    quote.append(inner);
                    ++i;
                }
                Border bq;
                bq.Background(ThemeManager::Brush(palette.soft));
                bq.BorderBrush(ThemeManager::Brush(palette.accent));
                bq.BorderThickness(ThicknessHelper::FromLengths(3, 0, 0, 0));
                bq.CornerRadius(CornerRadiusHelper::FromUniformRadius(4));
                bq.Padding(ThicknessHelper::FromLengths(14, 10, 14, 10));
                bq.Child(MakeRichText(quote, baseSize * 0.96, palette, palette.ink, queryLower, readingFam, monoFam));
                root.Children().Append(bq);
                notifyFocus(blockStartLine, i, bq);
                continue;
            }

            // Task list item or bullet list item
            if (trimmed.size() >= 2 && (trimmed[0] == L'-' || trimmed[0] == L'*' || trimmed[0] == L'+') && trimmed[1] == L' ')
            {
                std::wstring_view body = std::wstring_view(trimmed).substr(2);
                std::wstring bullet = L"•";
                auto bulletColor = palette.accent;
                if (body.size() >= 4 && body[0] == L'[' && body[2] == L']' && body[3] == L' ')
                {
                    bool done = (body[1] == L'x' || body[1] == L'X');
                    bullet = done ? L"☑" : L"☐";
                    body.remove_prefix(4);
                }

                Grid row;
                ColumnDefinition c0; c0.Width(GridLengthHelper::FromPixels(22));
                ColumnDefinition c1; c1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
                row.ColumnDefinitions().Append(c0);
                row.ColumnDefinitions().Append(c1);

                TextBlock marker;
                marker.Text(bullet);
                marker.FontSize(baseSize);
                marker.Foreground(ThemeManager::Brush(bulletColor));
                marker.Margin(ThicknessHelper::FromLengths(4, 2, 0, 0));
                Grid::SetColumn(marker, 0);
                row.Children().Append(marker);

                auto itemText = MakeRichText(body, baseSize, palette, palette.ink, queryLower, readingFam, monoFam);
                Grid::SetColumn(itemText, 1);
                row.Children().Append(itemText);
                root.Children().Append(row);
                ++i;
                notifyFocus(blockStartLine, i, row);
                continue;
            }

            // Regular paragraph
            std::wstring para;
            para.append(trimmed);
            ++i;
            while (i < lines.size())
            {
                std::wstring next = Trim(lines[i]);
                std::wstring dummyAlt, dummyUri;
                if (next.empty() || next.rfind(L"```", 0) == 0 || next.rfind(L"$$", 0) == 0 ||
                    next.rfind(L"#", 0) == 0 || next.rfind(L">", 0) == 0 ||
                    next == L"---" || next == L"***" ||
                    ParseImageLine(next, dummyAlt, dummyUri) ||
                    (next.size() >= 2 && (next[0] == L'-' || next[0] == L'*') && next[1] == L' '))
                {
                    break;
                }
                para.push_back(L' ');
                para.append(next);
                ++i;
            }
            auto paraBlock = MakeRichText(para, baseSize, palette, palette.ink, queryLower, readingFam, monoFam);
            root.Children().Append(paraBlock);
            notifyFocus(blockStartLine, i, paraBlock);
        }

        Border paper;
        paper.Background(ThemeManager::Brush(palette.surface));
        paper.BorderBrush(ThemeManager::Brush(palette.line));
        paper.BorderThickness(ThicknessHelper::FromUniformLength(1));
        paper.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
        paper.Margin(ThicknessHelper::FromLengths(24, 18, 24, 28));
        paper.MaxWidth(920);
        paper.HorizontalAlignment(HorizontalAlignment::Center);
        paper.Child(root);
        return paper;
    }
}
