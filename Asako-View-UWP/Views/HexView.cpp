#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        std::wstring TrimHexInput(std::wstring_view input)
        {
            while (!input.empty() && (input.front() == L' ' || input.front() == L'\t' || input.front() == L'\r' || input.front() == L'\n'))
                input.remove_prefix(1);
            while (!input.empty() && (input.back() == L' ' || input.back() == L'\t' || input.back() == L'\r' || input.back() == L'\n'))
                input.remove_suffix(1);
            return std::wstring(input);
        }

        bool ParseHexOffset(std::wstring_view raw, uint64_t& value)
        {
            std::wstring text = TrimHexInput(raw);
            if (text.size() >= 2 && text[0] == L'0' && (text[1] == L'x' || text[1] == L'X'))
                text.erase(0, 2);
            if (text.empty()) return false;
            uint64_t parsed = 0;
            for (wchar_t ch : text)
            {
                uint64_t digit = 0;
                if (ch >= L'0' && ch <= L'9') digit = static_cast<uint64_t>(ch - L'0');
                else if (ch >= L'a' && ch <= L'f') digit = static_cast<uint64_t>(ch - L'a' + 10);
                else if (ch >= L'A' && ch <= L'F') digit = static_cast<uint64_t>(ch - L'A' + 10);
                else return false;
                if (parsed > (UINT64_MAX - digit) / 16) return false;
                parsed = parsed * 16 + digit;
            }
            value = parsed;
            return true;
        }

        std::wstring FormatHexBytes(std::vector<uint8_t> const& bytes, uint64_t baseOffset)
        {
            std::wstring out;
            out.reserve(bytes.size() * 5 + bytes.size() / 16 * 24);
            for (size_t line = 0; line < bytes.size(); line += 16)
            {
                size_t count = std::min<size_t>(16, bytes.size() - line);
                wchar_t addr[32]{};
                swprintf_s(addr, L"%08llX  ", static_cast<unsigned long long>(baseOffset + line));
                out += addr;
                for (size_t i = 0; i < 16; ++i)
                {
                    if (i < count)
                    {
                        wchar_t hex[4]{};
                        swprintf_s(hex, L"%02X ", static_cast<unsigned>(bytes[line + i]));
                        out += hex;
                    }
                    else
                    {
                        out += L"   ";
                    }
                }
                out.push_back(L' ');
                for (size_t i = 0; i < count; ++i)
                {
                    uint8_t b = bytes[line + i];
                    out.push_back((b >= 32 && b <= 126) ? static_cast<wchar_t>(b) : L'.');
                }
                if (line + 16 < bytes.size()) out.push_back(L'\n');
            }
            return out;
        }

        Button MakeHexButton(std::wstring_view label, std::wstring_view tooltip, asako::ThemePalette const& palette, bool primary = false)
        {
            Button btn;
            btn.Background(asako::ThemeManager::Brush(primary ? palette.accent : palette.surface));
            btn.Foreground(asako::ThemeManager::Brush(primary ? palette.OnAccent() : palette.ink));
            btn.BorderBrush(asako::ThemeManager::Brush(primary ? palette.accent : palette.line));
            btn.BorderThickness(ThicknessHelper::FromUniformLength(1));
            btn.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
            btn.Padding(ThicknessHelper::FromLengths(11, 5, 11, 5));
            btn.VerticalAlignment(VerticalAlignment::Center);

            TextBlock text;
            text.Text(winrt::hstring(std::wstring(label)));
            text.FontSize(12.5);
            text.Foreground(asako::ThemeManager::Brush(primary ? palette.OnAccent() : palette.ink));
            text.VerticalAlignment(VerticalAlignment::Center);
            btn.Content(text);
            if (!tooltip.empty())
            {
                ToolTipService::SetToolTip(btn, box_value(winrt::hstring(std::wstring(tooltip))));
            }
            return btn;
        }
    }

    FrameworkElement MainPage::BuildHexView(std::shared_ptr<TabSession> const& s)
    {
        Grid layout;
        RowDefinition r0; r0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r1; r1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r2; r2.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        RowDefinition r3; r3.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        layout.RowDefinitions().Append(r0);
        layout.RowDefinitions().Append(r1);
        layout.RowDefinitions().Append(r2);
        layout.RowDefinitions().Append(r3);

        Border toolbar;
        toolbar.Background(asako::ThemeManager::Brush(m_palette.surface));
        toolbar.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        toolbar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        toolbar.Padding(ThicknessHelper::FromLengths(10, 5, 10, 5));

        StackPanel bar;
        bar.Orientation(Orientation::Horizontal);
        bar.Spacing(4);
        std::weak_ptr<TabSession> ws = s;

        Border badge;
        badge.Background(asako::ThemeManager::Brush(m_palette.soft));
        badge.CornerRadius(CornerRadiusHelper::FromUniformRadius(5));
        badge.Padding(ThicknessHelper::FromLengths(8, 4, 8, 4));
        badge.VerticalAlignment(VerticalAlignment::Center);
        TextBlock badgeText;
        badgeText.Text(L"只读 HEX");
        badgeText.FontSize(12);
        badgeText.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        badge.Child(badgeText);
        bar.Children().Append(badge);

        auto firstBtn = MakeHexButton(L"首段", L"跳到第一段", m_palette);
        firstBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock())
            {
                s->hexPendingFocus = UINT64_MAX;
                LoadHexPageAsync(s, 0);
            }
        });
        auto prevBtn = MakeHexButton(L"上一段", L"查看前一个 16 KiB 分段", m_palette);
        prevBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock())
            {
                s->hexPendingFocus = UINT64_MAX;
                LoadHexPageAsync(s, s->hexPageIndex > 0 ? s->hexPageIndex - 1 : 0);
            }
        });
        auto nextBtn = MakeHexButton(L"下一段", L"查看后一个 16 KiB 分段", m_palette);
        nextBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock())
            {
                uint64_t count = HexPageCountForSize(s->hexFileSize);
                if (s->hexPageIndex + 1 < count)
                {
                    s->hexPendingFocus = UINT64_MAX;
                    LoadHexPageAsync(s, s->hexPageIndex + 1);
                }
            }
        });
        auto lastBtn = MakeHexButton(L"末段", L"跳到最后一个分段", m_palette);
        lastBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock())
            {
                s->hexPendingFocus = UINT64_MAX;
                LoadHexPageAsync(s, HexPageCountForSize(s->hexFileSize) - 1);
            }
        });
        bar.Children().Append(firstBtn);
        bar.Children().Append(prevBtn);
        bar.Children().Append(nextBtn);
        bar.Children().Append(lastBtn);

        Border sep;
        sep.Width(1);
        sep.Height(18);
        sep.Background(asako::ThemeManager::Brush(m_palette.line));
        sep.Margin(ThicknessHelper::FromLengths(5, 0, 5, 0));
        bar.Children().Append(sep);

        TextBlock jumpLabel;
        jumpLabel.Text(L"跳转偏移(Hex)");
        jumpLabel.FontSize(12.5);
        jumpLabel.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        jumpLabel.VerticalAlignment(VerticalAlignment::Center);
        bar.Children().Append(jumpLabel);

        TextBox jumpBox;
        jumpBox.Width(150);
        jumpBox.PlaceholderText(L"如 1A2F0 或 0x1A2F0");
        jumpBox.KeyDown([this, ws](IInspectable const& sender, KeyRoutedEventArgs const& e)
        {
            if (e.Key() != VirtualKey::Enter) return;
            if (auto s = ws.lock())
            {
                auto box = sender.try_as<TextBox>();
                if (box) JumpHexToOffset(s, box.Text());
            }
            e.Handled(true);
        });
        s->hexJumpBox = jumpBox;
        bar.Children().Append(jumpBox);

        auto jumpBtn = MakeHexButton(L"跳转", L"跳到指定十六进制字节偏移所在的分段", m_palette, true);
        jumpBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) JumpHexToOffset(s, s->hexJumpBox ? s->hexJumpBox.Text() : hstring(L""));
        });
        bar.Children().Append(jumpBtn);

        Border sep2;
        sep2.Width(1);
        sep2.Height(18);
        sep2.Background(asako::ThemeManager::Brush(m_palette.line));
        sep2.Margin(ThicknessHelper::FromLengths(5, 0, 5, 0));
        bar.Children().Append(sep2);

        auto textBtn = MakeHexButton(L"纯文本试读", L"尝试以文本编码试读（最多 2 MiB），原文件不会被修改", m_palette);
        textBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) TryReadAsPlainTextAsync(s);
        });
        bar.Children().Append(textBtn);
        auto saveAsBtn = MakeHexButton(L"另存为", L"按原字节另存当前文件副本 (Ctrl+Shift+S)", m_palette);
        saveAsBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) SaveTabCopyAsync(s);
        });
        bar.Children().Append(saveAsBtn);

        ScrollViewer barScroll;
        barScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        barScroll.VerticalScrollBarVisibility(ScrollBarVisibility::Disabled);
        barScroll.Content(bar);
        toolbar.Child(barScroll);
        Grid::SetRow(toolbar, 0);
        layout.Children().Append(toolbar);

        Border notice;
        notice.Background(asako::ThemeManager::Brush(m_palette.soft));
        notice.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        notice.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        notice.Padding(ThicknessHelper::FromLengths(14, 7, 14, 7));
        TextBlock noticeText;
        noticeText.TextWrapping(TextWrapping::Wrap);
        noticeText.FontSize(12);
        noticeText.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        noticeText.Text(L"只读十六进制视图：仅显示当前分段，原文件已保护，不会被修改。行首为十六进制地址，右侧为可打印 ASCII（0x20–0x7E），其他字节显示为 .。");
        notice.Child(noticeText);
        Grid::SetRow(notice, 1);
        layout.Children().Append(notice);

        Border host;
        host.Background(asako::ThemeManager::Brush(m_palette.canvas));
        ScrollViewer scroller;
        scroller.Background(asako::ThemeManager::Brush(m_palette.surface));
        scroller.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.Padding(ThicknessHelper::FromLengths(18, 14, 18, 26));

        TextBlock content;
        const double fontSize = std::max(12.0, m_fonts.contentFontSize - 1.0) * m_uiScale;
        const double lineHeight = fontSize * 1.55;
        content.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Mono));
        content.FontSize(fontSize);
        content.LineHeight(lineHeight);
        content.LineStackingStrategy(LineStackingStrategy::BlockLineHeight);
        content.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        content.TextWrapping(TextWrapping::NoWrap);
        content.IsTextSelectionEnabled(true);
        content.Text(L"");
        s->hexLineHeight = lineHeight;
        s->hexContentText = content;
        s->hexScroller = scroller;
        scroller.Content(content);
        host.Child(scroller);
        Grid::SetRow(host, 2);
        layout.Children().Append(host);

        Border bottom;
        bottom.Background(asako::ThemeManager::Brush(m_palette.chrome));
        bottom.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        bottom.BorderThickness(ThicknessHelper::FromLengths(0, 1, 0, 0));
        bottom.Padding(ThicknessHelper::FromLengths(14, 5, 14, 5));
        TextBlock info;
        info.FontSize(12);
        info.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        if (s->hexPageCount > 0)
        {
            wchar_t buf[160]{};
            swprintf_s(buf, L"正在读取第 %llu / %llu 段…",
                static_cast<unsigned long long>(s->hexPageIndex + 1),
                static_cast<unsigned long long>(s->hexPageCount));
            info.Text(buf);
        }
        else
        {
            info.Text(L"正在读取文件大小…");
        }
        s->hexInfoText = info;
        bottom.Child(info);
        Grid::SetRow(bottom, 3);
        layout.Children().Append(bottom);

        return layout;
    }

    void MainPage::JumpHexToOffset(std::shared_ptr<TabSession> const& s, winrt::hstring const& input)
    {
        if (!s) return;
        uint64_t offset = 0;
        if (!ParseHexOffset(std::wstring(input), offset))
        {
            ShowToast(L"请输入有效的十六进制偏移，例如 1A2F0 或 0x1A2F0");
            return;
        }
        if (s->hexPageCount == 0)
        {
            ShowToast(L"文件仍在读取中，请稍候再试");
            return;
        }
        if (s->hexFileSize == 0)
        {
            if (offset != 0)
            {
                ShowToast(L"空文件只有偏移 0");
                return;
            }
        }
        else if (offset >= s->hexFileSize)
        {
            ShowToast(L"偏移超出当前文件大小");
            return;
        }
        s->hexPendingFocus = offset;
        if (s->hexJumpBox)
        {
            wchar_t buf[40]{};
            swprintf_s(buf, L"0x%08llX", static_cast<unsigned long long>(offset));
            s->hexJumpBox.Text(buf);
        }
        LoadHexPageAsync(s, offset / kHexPageBytes);
    }

    winrt::fire_and_forget MainPage::LoadHexPageAsync(std::shared_ptr<TabSession> s, uint64_t pageIndex)
    {
        auto lifetime = get_strong();
        if (!s || !s->file) co_return;
        uint64_t seq = ++s->hexLoadSeq;
        try
        {
            auto stream = co_await s->file.OpenAsync(FileAccessMode::Read);
            if (seq != s->hexLoadSeq) co_return;

            uint64_t size = stream.Size();
            uint64_t pageCount = HexPageCountForSize(size);
            pageIndex = std::min(pageIndex, pageCount - 1);
            uint64_t pageStart = pageIndex * kHexPageBytes;
            uint64_t remaining = pageStart < size ? size - pageStart : 0;
            uint32_t want = static_cast<uint32_t>(std::min<uint64_t>(kHexPageBytes, remaining));

            std::vector<uint8_t> bytes;
            if (want > 0)
            {
                DataReader reader(stream.GetInputStreamAt(pageStart));
                uint32_t got = co_await reader.LoadAsync(want);
                if (seq != s->hexLoadSeq) co_return;
                bytes.resize(got);
                if (got > 0) reader.ReadBytes(bytes);
            }
            if (seq != s->hexLoadSeq || !s->hexContentText) co_return;

            s->hexFileSize = size;
            s->hexPageCount = pageCount;
            s->hexPageIndex = pageIndex;
            s->hexOffset = pageStart;

            std::wstring body;
            if (size == 0) body = L"（空文件）";
            else if (bytes.empty()) body = L"（当前分段无可读数据）";
            else body = FormatHexBytes(bytes, pageStart);
            s->hexContentText.Text(winrt::hstring(body));

            uint64_t lastAddr = pageStart + (bytes.empty() ? 0 : static_cast<uint64_t>(bytes.size()) - 1);
            wchar_t infoBuf[320]{};
            swprintf_s(infoBuf,
                L"第 %llu / %llu 段  ·  偏移 0x%08llX – 0x%08llX  ·  文件 %llu 字节（%s）  ·  每段 16 KiB  ·  只读",
                static_cast<unsigned long long>(pageIndex + 1),
                static_cast<unsigned long long>(pageCount),
                static_cast<unsigned long long>(pageStart),
                static_cast<unsigned long long>(lastAddr),
                static_cast<unsigned long long>(size),
                FormatBytes(size).c_str());
            if (s->hexInfoText) s->hexInfoText.Text(infoBuf);

            if (s->hexScroller)
            {
                s->hexScroller.UpdateLayout();
                double top = 0.0;
                if (s->hexPendingFocus != UINT64_MAX && s->hexPendingFocus >= pageStart &&
                    s->hexPendingFocus < pageStart + static_cast<uint64_t>(bytes.size()))
                {
                    uint64_t line = (s->hexPendingFocus - pageStart) / 16;
                    top = std::max(0.0, static_cast<double>(line) * s->hexLineHeight - 2.0 * s->hexLineHeight);
                }
                s->hexPendingFocus = UINT64_MAX;
                s->hexScroller.ScrollToHorizontalOffset(0.0);
                s->hexScroller.ScrollToVerticalOffset(top);
            }
        }
        catch (hresult_error const& ex)
        {
            if (seq == s->hexLoadSeq)
            {
                if (s->hexInfoText) s->hexInfoText.Text(L"读取失败");
                s->hexPendingFocus = UINT64_MAX;
                ShowToast(hstring(L"读取十六进制分段失败：") + ex.message());
            }
        }
        catch (...)
        {
            if (seq == s->hexLoadSeq)
            {
                if (s->hexInfoText) s->hexInfoText.Text(L"读取失败");
                s->hexPendingFocus = UINT64_MAX;
                ShowToast(L"读取十六进制分段失败（未知错误）");
            }
        }
    }
}
