#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"
#include "Core/ReadingPalette.h"
#include "Core/PdfiumComponent.h"

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        constexpr int kSettingsPageCount = 8;
        const wchar_t* const kSettingsPageTitles[kSettingsPageCount] = {
            L"外观", L"阅读", L"系统", L"插件", L"关联", L"组件", L"关于", L"快捷键"
        };

        winrt::Windows::UI::Text::FontWeight SemiboldWeight()
        {
            return Windows::UI::Text::FontWeights::SemiBold();
        }

        Border MakeSettingsCard(asako::ThemePalette const& p)
        {
            Border card;
            card.Background(asako::ThemeManager::Brush(p.surface));
            card.BorderBrush(asako::ThemeManager::Brush(p.line));
            card.BorderThickness(ThicknessHelper::FromUniformLength(1));
            card.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
            card.Padding(ThicknessHelper::FromLengths(16, 12, 16, 12));
            card.HorizontalAlignment(HorizontalAlignment::Stretch);
            return card;
        }

        Border MakeSettingsCard(asako::ThemePalette const& p, UIElement const& content)
        {
            auto card = MakeSettingsCard(p);
            card.Child(content);
            return card;
        }

        Border MakeSettingsDivider(asako::ThemePalette const& p)
        {
            Border line;
            line.Height(1);
            line.Background(asako::ThemeManager::Brush(p.line));
            line.HorizontalAlignment(HorizontalAlignment::Stretch);
            return line;
        }

        TextBlock MakeSettingsText(std::wstring const& text, double fontSize, Color color, bool semiBold = false, bool wrap = true)
        {
            TextBlock tb;
            tb.Text(text);
            tb.FontSize(fontSize);
            tb.Foreground(asako::ThemeManager::Brush(color));
            tb.TextWrapping(wrap ? TextWrapping::Wrap : TextWrapping::NoWrap);
            if (semiBold) tb.FontWeight(SemiboldWeight());
            return tb;
        }

        TextBlock MakeSettingsHeading(asako::ThemePalette const& p, std::wstring const& text)
        {
            return MakeSettingsText(text, 12, p.muted, true, false);
        }

        Border MakeSettingsPill(asako::ThemePalette const& p, std::wstring const& text, bool accent = false)
        {
            Border pill;
            pill.Background(asako::ThemeManager::Brush(accent ? p.accent : p.soft));
            pill.CornerRadius(CornerRadiusHelper::FromUniformRadius(9));
            pill.Padding(ThicknessHelper::FromLengths(9, 3, 9, 3));
            pill.VerticalAlignment(VerticalAlignment::Center);
            pill.HorizontalAlignment(HorizontalAlignment::Right);
            pill.Child(MakeSettingsText(text, 11, accent ? p.OnAccent() : p.accent, true, false));
            return pill;
        }

        Border MakeSettingsMutedPill(asako::ThemePalette const& p, std::wstring const& text)
        {
            Border pill;
            pill.Background(asako::ThemeManager::Brush(p.chrome));
            pill.BorderBrush(asako::ThemeManager::Brush(p.line));
            pill.BorderThickness(ThicknessHelper::FromUniformLength(1));
            pill.CornerRadius(CornerRadiusHelper::FromUniformRadius(9));
            pill.Padding(ThicknessHelper::FromLengths(10, 5, 10, 5));
            pill.VerticalAlignment(VerticalAlignment::Center);
            pill.HorizontalAlignment(HorizontalAlignment::Right);
            pill.Child(MakeSettingsText(text, 11.5, p.muted, false, false));
            return pill;
        }

        Border MakeKeyCap(asako::ThemePalette const& p, std::wstring const& text)
        {
            Border cap;
            cap.Background(asako::ThemeManager::Brush(p.chrome));
            cap.BorderBrush(asako::ThemeManager::Brush(p.line));
            cap.BorderThickness(ThicknessHelper::FromUniformLength(1));
            cap.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
            cap.Padding(ThicknessHelper::FromLengths(8, 2, 8, 2));
            cap.VerticalAlignment(VerticalAlignment::Center);
            cap.Child(MakeSettingsText(text, 11.5, p.ink, true, false));
            return cap;
        }

        std::wstring TrimPresetInput(std::wstring text)
        {
            const auto isSpace = [](wchar_t c)
            {
                return c == L' ' || c == L'\t' || c == L'\r' || c == L'\n' || c == 0x3000;
            };
            size_t first = 0;
            size_t last = text.size();
            while (first < last && isSpace(text[first])) ++first;
            while (last > first && isSpace(text[last - 1])) --last;
            return text.substr(first, last - first);
        }

        std::optional<uint32_t> ParseRgbHex(winrt::hstring const& value)
        {
            const auto text = TrimPresetInput(std::wstring(value.c_str(), value.size()));
            const auto color = asako::ThemeManager::ParseHexString(text);
            if (!color) return std::nullopt;
            return (static_cast<uint32_t>(color->R) << 16) |
                (static_cast<uint32_t>(color->G) << 8) |
                static_cast<uint32_t>(color->B);
        }

        std::wstring FormatRgbHex(uint32_t rgb)
        {
            wchar_t buffer[8]{};
            swprintf_s(buffer, L"#%06X", rgb);
            return buffer;
        }

        Grid MakeSettingsRow(asako::ThemePalette const& p, std::wstring const& title, std::wstring const& caption, UIElement const& control)
        {
            Grid row;
            row.ColumnSpacing(16);
            ColumnDefinition c0;
            c0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            ColumnDefinition c1;
            c1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            row.ColumnDefinitions().Append(c0);
            row.ColumnDefinitions().Append(c1);

            StackPanel info;
            info.Spacing(3);
            info.VerticalAlignment(VerticalAlignment::Center);
            info.Children().Append(MakeSettingsText(title, 14, p.ink));
            if (!caption.empty())
            {
                info.Children().Append(MakeSettingsText(caption, 11.5, p.muted));
            }
            Grid::SetColumn(info, 0);
            row.Children().Append(info);

            if (control)
            {
                if (auto fe = control.try_as<FrameworkElement>())
                {
                    fe.VerticalAlignment(VerticalAlignment::Center);
                    fe.HorizontalAlignment(HorizontalAlignment::Right);
                    Grid::SetColumn(fe, 1);
                }
                row.Children().Append(control);
            }
            return row;
        }

        void AddSettingsRow(StackPanel const& stack, asako::ThemePalette const& p, std::wstring const& title, std::wstring const& caption, UIElement const& control)
        {
            if (stack.Children().Size() > 0) stack.Children().Append(MakeSettingsDivider(p));
            stack.Children().Append(MakeSettingsRow(p, title, caption, control));
        }

        void AddSettingsNote(StackPanel const& stack, asako::ThemePalette const& p, std::wstring const& text, bool beforeDivider = false)
        {
            if (beforeDivider && stack.Children().Size() > 0) stack.Children().Append(MakeSettingsDivider(p));
            auto note = MakeSettingsText(text, 11.5, p.muted);
            note.Margin(ThicknessHelper::FromLengths(0, 2, 0, 0));
            stack.Children().Append(note);
        }

        Button MakeSettingsLinkButton(asako::ThemePalette const& p, std::wstring const& text, std::function<void()> onClick)
        {
            Button btn;
            btn.Content(box_value(text));
            btn.MinWidth(0);
            btn.MinHeight(36);
            btn.Padding(ThicknessHelper::FromLengths(12, 6, 12, 6));
            btn.Background(asako::ThemeManager::Brush(Colors::Transparent()));
            btn.BorderThickness(ThicknessHelper::FromUniformLength(0));
            btn.Foreground(asako::ThemeManager::Brush(p.accent));
            btn.FontSize(13);
            btn.VerticalAlignment(VerticalAlignment::Center);
            btn.Click([onClick](IInspectable const&, RoutedEventArgs const&) { if (onClick) onClick(); });
            return btn;
        }

        Button MakeSettingsPrimaryButton(asako::ThemePalette const& p, std::wstring const& text, std::function<void()> onClick)
        {
            Button btn;
            btn.Content(box_value(text));
            btn.MinWidth(0);
            btn.MinHeight(38);
            btn.Padding(ThicknessHelper::FromLengths(16, 8, 16, 8));
            btn.Background(asako::ThemeManager::Brush(p.accent));
            btn.Foreground(asako::ThemeManager::Brush(p.OnAccent()));
            btn.BorderThickness(ThicknessHelper::FromUniformLength(0));
            btn.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
            btn.FontSize(13.5);
            btn.FontWeight(SemiboldWeight());
            btn.VerticalAlignment(VerticalAlignment::Center);
            btn.Click([onClick](IInspectable const&, RoutedEventArgs const&) { if (onClick) onClick(); });
            return btn;
        }

        Button MakeSettingsDefaultButton(std::wstring const& text, std::function<void()> onClick)
        {
            Button btn;
            btn.Content(box_value(text));
            btn.MinHeight(36);
            btn.MinWidth(84);
            btn.Padding(ThicknessHelper::FromLengths(14, 7, 14, 7));
            btn.FontSize(13.5);
            btn.VerticalAlignment(VerticalAlignment::Center);
            btn.Click([onClick](IInspectable const&, RoutedEventArgs const&) { if (onClick) onClick(); });
            return btn;
        }

        Border MakeSegmentedControl(
            asako::ThemePalette const& p,
            std::vector<std::wstring> const& labels,
            std::vector<bool> const& enabled,
            int selected,
            std::function<void(int)> onPick)
        {
            Border host;
            host.Background(asako::ThemeManager::Brush(p.chrome));
            host.CornerRadius(CornerRadiusHelper::FromUniformRadius(9));
            host.Padding(ThicknessHelper::FromUniformLength(3));
            host.VerticalAlignment(VerticalAlignment::Center);
            StackPanel row;
            row.Orientation(Orientation::Horizontal);
            row.Spacing(2);
            for (size_t i = 0; i < labels.size(); ++i)
            {
                const int index = static_cast<int>(i);
                const bool isSelected = index == selected;
                const bool isEnabled = i >= enabled.size() || enabled[i];
                Button btn;
                btn.Content(box_value(labels[i]));
                btn.MinWidth(0);
                btn.MinHeight(34);
                btn.Padding(ThicknessHelper::FromLengths(14, 6, 14, 6));
                btn.CornerRadius(CornerRadiusHelper::FromUniformRadius(7));
                btn.BorderThickness(ThicknessHelper::FromUniformLength(0));
                btn.Background(asako::ThemeManager::Brush(isSelected ? p.elevated : Colors::Transparent()));
                btn.Foreground(asako::ThemeManager::Brush(isSelected ? p.accent : p.muted));
                btn.FontSize(13);
                if (isSelected) btn.FontWeight(SemiboldWeight());
                btn.IsEnabled(isEnabled);
                btn.Opacity(isEnabled ? 1.0 : 0.45);
                btn.Click([onPick, index](IInspectable const&, RoutedEventArgs const&) { if (onPick) onPick(index); });
                row.Children().Append(btn);
            }
            host.Child(row);
            return host;
        }

        UIElement MakeStepper(
            asako::ThemePalette const& p,
            std::wstring const& valueText,
            std::function<void()> onMinus,
            std::function<void()> onPlus,
            std::function<void()> onReset)
        {
            Border host;
            host.Background(asako::ThemeManager::Brush(p.chrome));
            host.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
            host.Padding(ThicknessHelper::FromUniformLength(3));
            host.VerticalAlignment(VerticalAlignment::Center);
            StackPanel row;
            row.Orientation(Orientation::Horizontal);
            row.Spacing(2);
            auto makeStep = [&](std::wstring const& glyph, std::function<void()> cb) -> Button
            {
                Button btn;
                btn.Content(box_value(glyph));
                btn.MinWidth(36);
                btn.MinHeight(36);
                btn.Padding(ThicknessHelper::FromLengths(6, 2, 6, 2));
                btn.Background(asako::ThemeManager::Brush(Colors::Transparent()));
                btn.BorderThickness(ThicknessHelper::FromUniformLength(0));
                btn.Foreground(asako::ThemeManager::Brush(p.accent));
                btn.FontSize(16);
                btn.Click([cb](IInspectable const&, RoutedEventArgs const&) { if (cb) cb(); });
                return btn;
            };
            row.Children().Append(makeStep(L"−", onMinus));
            TextBlock value;
            value.Text(valueText);
            value.FontSize(13.5);
            value.Width(78);
            value.TextAlignment(TextAlignment::Center);
            value.VerticalAlignment(VerticalAlignment::Center);
            value.Foreground(asako::ThemeManager::Brush(p.ink));
            value.FontFamily(FontFamily(L"Cascadia Mono, Consolas, Courier New"));
            row.Children().Append(value);
            row.Children().Append(makeStep(L"+", onPlus));
            host.Child(row);

            StackPanel wrap;
            wrap.Orientation(Orientation::Horizontal);
            wrap.Spacing(4);
            wrap.VerticalAlignment(VerticalAlignment::Center);
            wrap.Children().Append(host);
            Button reset;
            reset.Content(box_value(L"重置"));
            reset.MinWidth(0);
            reset.MinHeight(36);
            reset.Padding(ThicknessHelper::FromLengths(10, 6, 10, 6));
            reset.Background(asako::ThemeManager::Brush(Colors::Transparent()));
            reset.BorderThickness(ThicknessHelper::FromUniformLength(0));
            reset.Foreground(asako::ThemeManager::Brush(p.muted));
            reset.FontSize(13);
            reset.Click([onReset](IInspectable const&, RoutedEventArgs const&) { if (onReset) onReset(); });
            wrap.Children().Append(reset);
            return wrap;
        }

        ToggleSwitch MakeToggle(asako::ThemePalette const& p, bool value, std::function<void(bool)> onChange)
        {
            (void)p;
            ToggleSwitch sw;
            sw.IsOn(value);
            sw.OnContent(box_value(L""));
            sw.OffContent(box_value(L""));
            sw.MinWidth(0);
            sw.Width(60);
            sw.Height(36);
            sw.HorizontalAlignment(HorizontalAlignment::Right);
            sw.VerticalAlignment(VerticalAlignment::Center);
            sw.Toggled([onChange](IInspectable const& sender, RoutedEventArgs const&)
            {
                if (auto toggle = sender.try_as<ToggleSwitch>())
                {
                    if (onChange) onChange(toggle.IsOn());
                }
            });
            return sw;
        }

        Button MakeThemeCard(
            asako::ThemeFamilyId family,
            bool selected,
            asako::ThemePalette const& p,
            std::function<void()> onPick)
        {
            Button btn;
            btn.MinWidth(0);
            btn.HorizontalAlignment(HorizontalAlignment::Stretch);
            btn.HorizontalContentAlignment(HorizontalAlignment::Stretch);
            btn.VerticalContentAlignment(VerticalAlignment::Top);
            btn.Padding(ThicknessHelper::FromLengths(8, 8, 8, 8));
            btn.Background(asako::ThemeManager::Brush(selected ? p.elevated : p.surface));
            btn.BorderBrush(asako::ThemeManager::Brush(selected ? p.accent : p.line));
            btn.BorderThickness(ThicknessHelper::FromUniformLength(selected ? 2 : 1));
            btn.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
            btn.Click([onPick](IInspectable const&, RoutedEventArgs const&) { if (onPick) onPick(); });

            StackPanel col;
            col.Spacing(6);
            Grid preview;
            preview.Height(64);
            Grid halves;
            halves.ColumnSpacing(2);
            ColumnDefinition l;
            l.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            ColumnDefinition r;
            r.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            halves.ColumnDefinitions().Append(l);
            halves.ColumnDefinitions().Append(r);
            auto makeHalf = [&](bool dark) -> Border
            {
                auto tp = asako::ThemeManager::GetPalette(family, dark);
                Border half;
                half.Background(asako::ThemeManager::Brush(tp.canvas));
                half.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
                StackPanel inner;
                inner.VerticalAlignment(VerticalAlignment::Center);
                inner.HorizontalAlignment(HorizontalAlignment::Center);
                inner.Spacing(4);
                TextBlock aa;
                aa.Text(L"Aa");
                aa.FontSize(20);
                aa.FontFamily(FontFamily(L"Segoe UI"));
                aa.Foreground(asako::ThemeManager::Brush(tp.ink));
                aa.HorizontalAlignment(HorizontalAlignment::Center);
                inner.Children().Append(aa);
                Border bar;
                bar.Width(26);
                bar.Height(3);
                bar.CornerRadius(CornerRadiusHelper::FromUniformRadius(2));
                bar.Background(asako::ThemeManager::Brush(tp.accent));
                bar.HorizontalAlignment(HorizontalAlignment::Center);
                inner.Children().Append(bar);
                half.Child(inner);
                return half;
            };
            auto lightHalf = makeHalf(false);
            Grid::SetColumn(lightHalf, 0);
            halves.Children().Append(lightHalf);
            auto darkHalf = makeHalf(true);
            Grid::SetColumn(darkHalf, 1);
            halves.Children().Append(darkHalf);
            preview.Children().Append(halves);
            if (selected)
            {
                Border check;
                check.Width(18);
                check.Height(18);
                check.CornerRadius(CornerRadiusHelper::FromUniformRadius(9));
                check.Background(asako::ThemeManager::Brush(p.accent));
                check.HorizontalAlignment(HorizontalAlignment::Right);
                check.VerticalAlignment(VerticalAlignment::Top);
                check.Margin(ThicknessHelper::FromLengths(0, 3, 3, 0));
                FontIcon glyph;
                glyph.Glyph(L"\uE73E");
                glyph.FontSize(9);
                glyph.Foreground(asako::ThemeManager::Brush(p.OnAccent()));
                check.Child(glyph);
                preview.Children().Append(check);
            }
            col.Children().Append(preview);

            TextBlock name;
            name.Text(asako::ThemeManager::FamilyDisplayName(family));
            name.FontSize(12.5);
            name.TextAlignment(TextAlignment::Center);
            name.TextTrimming(TextTrimming::CharacterEllipsis);
            name.Foreground(asako::ThemeManager::Brush(selected ? p.accent : p.ink));
            if (selected) name.FontWeight(SemiboldWeight());
            col.Children().Append(name);
            btn.Content(col);
            return btn;
        }

        Grid MakeFontRoleRow(
            asako::ThemePalette const& p,
            asako::FontSettings const& fonts,
            asako::FontRole role,
            std::function<void()> onChoose,
            std::function<void()> onReset)
        {
            Grid row;
            row.Padding(ThicknessHelper::FromLengths(0, 6, 0, 6));
            row.ColumnSpacing(8);
            ColumnDefinition c0;
            c0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            ColumnDefinition c1;
            c1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            ColumnDefinition c2;
            c2.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            row.ColumnDefinitions().Append(c0);
            row.ColumnDefinitions().Append(c1);
            row.ColumnDefinitions().Append(c2);

            StackPanel info;
            info.Spacing(3);
            StackPanel head;
            head.Orientation(Orientation::Horizontal);
            head.Spacing(8);
            TextBlock title;
            title.Text(asako::FontManager::RoleTitle(role));
            title.FontSize(13.5);
            title.FontWeight(SemiboldWeight());
            title.Foreground(asako::ThemeManager::Brush(p.ink));
            TextBlock name;
            name.Text(fonts.ResolvedName(role));
            name.FontSize(11.5);
            name.Foreground(asako::ThemeManager::Brush(p.muted));
            name.VerticalAlignment(VerticalAlignment::Center);
            name.TextTrimming(TextTrimming::CharacterEllipsis);
            head.Children().Append(title);
            head.Children().Append(name);
            TextBlock sample;
            sample.Text(asako::FontManager::PreviewSample(role));
            sample.FontFamily(fonts.ResolvedFamily(role));
            sample.FontSize(15);
            sample.Foreground(asako::ThemeManager::Brush(p.ink));
            sample.TextTrimming(TextTrimming::CharacterEllipsis);
            info.Children().Append(head);
            info.Children().Append(sample);
            Grid::SetColumn(info, 0);
            row.Children().Append(info);

            Button choose;
            choose.Content(box_value(L"选择字体"));
            choose.FontSize(13.5);
            choose.MinHeight(36);
            choose.MinWidth(88);
            choose.Padding(ThicknessHelper::FromLengths(14, 6, 14, 6));
            choose.VerticalAlignment(VerticalAlignment::Center);
            choose.Click([onChoose](IInspectable const&, RoutedEventArgs const&) { if (onChoose) onChoose(); });
            Grid::SetColumn(choose, 1);
            row.Children().Append(choose);

            Button reset;
            reset.Content(box_value(L"恢复默认"));
            reset.MinWidth(0);
            reset.MinHeight(36);
            reset.Padding(ThicknessHelper::FromLengths(10, 6, 10, 6));
            reset.Background(asako::ThemeManager::Brush(Colors::Transparent()));
            reset.BorderThickness(ThicknessHelper::FromUniformLength(0));
            reset.Foreground(asako::ThemeManager::Brush(p.muted));
            reset.FontSize(13);
            reset.VerticalAlignment(VerticalAlignment::Center);
            reset.Click([onReset](IInspectable const&, RoutedEventArgs const&) { if (onReset) onReset(); });
            Grid::SetColumn(reset, 2);
            row.Children().Append(reset);
            return row;
        }
    }

    void MainPage::ApplyFontRole(asako::FontRole role, std::wstring const& familyName)
    {
        switch (role)
        {
        case asako::FontRole::Ui: m_fonts.uiFont = familyName; break;
        case asako::FontRole::Reading: m_fonts.readingFont = familyName; break;
        case asako::FontRole::Heading: m_fonts.headingFont = familyName; break;
        case asako::FontRole::Mono: m_fonts.monoFont = familyName; break;
        }
        asako::FontManager::SaveRoleFont(role, familyName);
        ApplyTheme();
    }

    void MainPage::PopulateFontPickerList(
        StackPanel const& listPanel,
        TextBlock const& countLabel,
        asako::FontRole role,
        std::wstring const& query,
        std::function<void()> onDone)
    {
        listPanel.Children().Clear();
        auto found = asako::FontManager::Instance().Search(query);
        std::wstring current = m_fonts.ResolvedName(role);

        constexpr size_t kRenderCap = 80;
        if (found.size() > kRenderCap)
        {
            countLabel.Text(std::to_wstring(found.size()) + L" 个字体族（显示前 " + std::to_wstring(kRenderCap) + L" 项，输入中英文名可精确过滤）");
        }
        else
        {
            countLabel.Text(std::to_wstring(found.size()) + L" 个字体族");
        }

        if (found.empty())
        {
            TextBlock empty;
            empty.Text(L"没有找到匹配的字体，试试中文名（如 微软雅黑、宋体、霞鹜）或英文名（如 Segoe、Consolas）。");
            empty.TextWrapping(TextWrapping::Wrap);
            empty.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            empty.Margin(ThicknessHelper::FromUniformLength(8));
            listPanel.Children().Append(empty);
            return;
        }

        size_t limit = std::min(found.size(), kRenderCap);
        for (size_t i = 0; i < limit; ++i)
        {
            auto const& f = found[i];
            bool selected = (f.name == current);
            Button item;
            item.HorizontalAlignment(HorizontalAlignment::Stretch);
            item.HorizontalContentAlignment(HorizontalAlignment::Stretch);
            item.Background(asako::ThemeManager::Brush(selected ? m_palette.soft : m_palette.surface));
            item.BorderBrush(asako::ThemeManager::Brush(selected ? m_palette.accent : m_palette.line));
            item.BorderThickness(ThicknessHelper::FromUniformLength(1));
            item.CornerRadius(CornerRadiusHelper::FromUniformRadius(7));
            item.Padding(ThicknessHelper::FromLengths(12, 8, 12, 8));

            StackPanel sp;
            sp.Spacing(2);
            TextBlock lbl;
            lbl.Text((selected ? L"✓ " : L"") + f.label);
            lbl.FontSize(12);
            lbl.Foreground(asako::ThemeManager::Brush(selected ? m_palette.accent : m_palette.muted));
            if (selected) lbl.FontWeight(Windows::UI::Text::FontWeights::SemiBold());

            TextBlock preview;
            preview.Text(asako::FontManager::PreviewSample(role));
            preview.FontFamily(Media::FontFamily(f.name));
            preview.FontSize(14.5);
            preview.Foreground(asako::ThemeManager::Brush(m_palette.ink));
            preview.TextTrimming(TextTrimming::CharacterEllipsis);

            sp.Children().Append(lbl);
            sp.Children().Append(preview);
            item.Content(sp);

            std::wstring chosenName = f.name;
            item.Click([this, role, chosenName, onDone](IInspectable const&, RoutedEventArgs const&)
            {
                ApplyFontRole(role, chosenName);
                ShowToast(asako::FontManager::RoleTitle(role) + L" 已设为：" + hstring(chosenName));
                if (onDone) onDone();
            });
            listPanel.Children().Append(item);
        }
    }

    void MainPage::ResetSettingsDefaults()
    {
        m_themeFamily = asako::ThemeFamilyId::Obsidian;
        asako::ThemeManager::SaveFamily(m_themeFamily);
        m_appearance = asako::AppearanceMode::System;
        asako::ThemeManager::SaveAppearance(m_appearance);
        m_uiScale = 1.0;
        asako::ThemeManager::SaveUiScale(m_uiScale);

        m_fonts.uiFont.clear();
        m_fonts.readingFont.clear();
        m_fonts.headingFont.clear();
        m_fonts.monoFont.clear();
        for (int i = 0; i < 4; ++i)
        {
            asako::FontManager::SaveRoleFont(static_cast<asako::FontRole>(i), L"");
        }
        m_fonts.contentFontSize = 16.0;
        asako::FontManager::SaveContentFontSize(16.0);

        m_verticalTabs = false;
        m_verticalTabsWidth = 220.0;
        SaveVerticalTabsPreference();
        ApplyVerticalTabsMode();

        asako::PdfEngine::Instance().SetPreference(asako::PdfBackendPreference::Auto);
        asako::AppPreferences::ResetReaderDefaults();
        SyncImageZoomPreferenceToOpenImages(true);
        RefreshTopPageCounters();
        RefreshToolbarFoldButtons();
        for (auto& [id, tab] : m_tabs)
        {
            if (tab && tab->kind == TabKind::Text && tab->textEditorBox)
            {
                tab->textEditorBox.TextWrapping(TextWrapping::NoWrap);
            }
            else if (tab && tab->kind == TabKind::Image)
            {
                tab->imgBackground = asako::ImageBackgroundChoice::Transparent;
                tab->imgBackgroundPaperId.clear();
                RefreshImageBackgroundAppearance(tab);
            }
        }

        RebuildQuickThemeMenu();
        ApplyTheme();
        ShowToast(L"界面与阅读设置已恢复默认");
    }

    winrt::fire_and_forget MainPage::OpenAppDataFolderAsync()
    {
        auto lifetime = get_strong();
        try
        {
            co_await Launcher::LaunchFolderAsync(ApplicationData::Current().LocalFolder());
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"无法打开应用数据目录：" + ex.message());
        }
    }

    winrt::fire_and_forget MainPage::ShowSettingsDialogAsync()
    {
        auto lifetime = get_strong();
        LeavePluginFullscreenForHostAction();
        auto ui = std::make_shared<SettingsDialogState>();

        try
        {
            auto local = ApplicationData::Current().LocalFolder();
            ui->dataPath = local.Path();
            auto pFolder = co_await local.CreateFolderAsync(L"plugins", CreationCollisionOption::OpenIfExists);
            ui->pluginPath = pFolder.Path();
            auto subs = co_await pFolder.GetFoldersAsync();
            ui->pluginCount = subs.Size();
        }
        catch (...) {}

        auto dispatcher = Dispatcher();
        co_await winrt::resume_background();
        ui->fontCount = asako::FontManager::Instance().IndexedFontCount();
        co_await winrt::resume_foreground(dispatcher);

        ContentDialog dlg;
        dlg.Title(box_value(L"设置"));
        dlg.CloseButtonText(L"关闭");
        dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
        dlg.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Ui));
        dlg.Closed([ui](ContentDialog const&, ContentDialogClosedEventArgs const&)
        {
            ui->closed = true;
        });
        ui->dlg = dlg;
        SetWideDialogSizeResources(1040.0, 840.0);
        RebuildSettingsContent(ui);

        try
        {
            co_await dlg.ShowAsync();
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"打开设置窗口失败：" + ex.message());
        }
        ClearWideDialogSizeResources();
        ui->closed = true;
        if (ui->openPluginsAfterClose)
        {
            auto weak = get_weak();
            Dispatcher().RunAsync(CoreDispatcherPriority::Low, [weak]()
            {
                if (auto self = weak.get()) self->ShowPluginsDialogAsync();
            });
        }
    }

    void MainPage::RebuildSettingsContent(std::shared_ptr<SettingsDialogState> const& ui)
    {
        if (!ui || ui->closed || !ui->dlg) return;
        if (!ui->scrollOverride && ui->scrollViewer)
        {
            try { ui->scrollOffset = ui->scrollViewer.VerticalOffset(); } catch (...) {}
        }
        ui->scrollOverride = false;

        try
        {
            const auto p = m_palette;
            ui->dlg.RequestedTheme(p.isDark ? ElementTheme::Dark : ElementTheme::Light);
            ui->dlg.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Ui));

            StackPanel titleRow;
            titleRow.Orientation(Orientation::Horizontal);
            titleRow.Spacing(8);
            titleRow.VerticalAlignment(VerticalAlignment::Center);
            Image titleIcon;
            titleIcon.Width(20);
            titleIcon.Height(20);
            titleIcon.Stretch(Stretch::Uniform);
            BitmapImage titleBitmap;
            titleBitmap.UriSource(Uri(L"ms-appx:///Assets/icon.png"));
            titleIcon.Source(titleBitmap);
            TextBlock titleText;
            titleText.Text(L"设置");
            titleText.FontSize(18);
            titleText.FontWeight(SemiboldWeight());
            titleText.Foreground(asako::ThemeManager::Brush(p.ink));
            titleText.VerticalAlignment(VerticalAlignment::Center);
            titleRow.Children().Append(titleIcon);
            titleRow.Children().Append(titleText);
            ui->dlg.Title(titleRow);

            double width = 900.0;
            double height = 600.0;
            try
            {
                auto bounds = Window::Current().Bounds();
                width = std::clamp(bounds.Width - 140.0, 700.0, 980.0);
                height = std::clamp(bounds.Height - 190.0, 360.0, 640.0);
            }
            catch (...) {}

            Grid root;
            root.Width(width);
            root.Height(height);
            root.RowSpacing(10);
            RowDefinition rTabs;
            rTabs.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            RowDefinition rScope;
            rScope.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            RowDefinition rBanner;
            rBanner.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            RowDefinition rBody;
            rBody.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            root.RowDefinitions().Append(rTabs);
            root.RowDefinitions().Append(rScope);
            root.RowDefinitions().Append(rBanner);
            root.RowDefinitions().Append(rBody);

            Border tabHost;
            tabHost.Background(asako::ThemeManager::Brush(p.chrome));
            tabHost.CornerRadius(CornerRadiusHelper::FromUniformRadius(24));
            tabHost.Padding(ThicknessHelper::FromUniformLength(4));
            Grid tabs;
            for (int i = 0; i < kSettingsPageCount; ++i)
            {
                ColumnDefinition col;
                col.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
                tabs.ColumnDefinitions().Append(col);
            }
            for (int i = 0; i < kSettingsPageCount; ++i)
            {
                const bool selected = ui->page == i;
                Button tab;
                tab.Content(box_value(kSettingsPageTitles[i]));
                tab.MinWidth(0);
                tab.Height(40);
                tab.Padding(ThicknessHelper::FromUniformLength(0));
                tab.CornerRadius(CornerRadiusHelper::FromUniformRadius(20));
                tab.BorderThickness(ThicknessHelper::FromUniformLength(0));
                tab.Background(asako::ThemeManager::Brush(selected ? p.elevated : Colors::Transparent()));
                tab.Foreground(asako::ThemeManager::Brush(selected ? p.accent : p.muted));
                tab.FontSize(14);
                if (selected) tab.FontWeight(SemiboldWeight());
                tab.HorizontalAlignment(HorizontalAlignment::Stretch);
                tab.HorizontalContentAlignment(HorizontalAlignment::Center);
                tab.VerticalAlignment(VerticalAlignment::Stretch);
                tab.VerticalContentAlignment(VerticalAlignment::Center);
                tab.Click([this, ui, i](IInspectable const&, RoutedEventArgs const&)
                {
                ui->page = i;
                ui->fontPickerRole = -1;
                ui->editingPaperPresetId.clear();
                ui->confirmReset = false;
                    ui->scrollOffset = 0.0;
                    ui->scrollOverride = true;
                    RebuildSettingsContent(ui);
                });
                Grid::SetColumn(tab, i);
                tabs.Children().Append(tab);
            }
            tabHost.Child(tabs);
            Grid::SetRow(tabHost, 0);
            root.Children().Append(tabHost);

            Grid scopeRow;
            scopeRow.ColumnSpacing(8);
            ColumnDefinition sc0;
            sc0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            ColumnDefinition sc1;
            sc1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            scopeRow.ColumnDefinitions().Append(sc0);
            scopeRow.ColumnDefinitions().Append(sc1);

            Border scopePill;
            scopePill.Background(asako::ThemeManager::Brush(p.surface));
            scopePill.BorderBrush(asako::ThemeManager::Brush(p.line));
            scopePill.BorderThickness(ThicknessHelper::FromUniformLength(1));
            scopePill.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
            scopePill.Padding(ThicknessHelper::FromLengths(12, 7, 12, 7));
            scopePill.HorizontalAlignment(HorizontalAlignment::Left);
            scopePill.VerticalAlignment(VerticalAlignment::Center);
            StackPanel scopeInfo;
            scopeInfo.Orientation(Orientation::Horizontal);
            scopeInfo.Spacing(6);
            FontIcon homeIcon;
            homeIcon.Glyph(L"\uE80F");
            homeIcon.FontSize(12);
            homeIcon.VerticalAlignment(VerticalAlignment::Center);
            homeIcon.Foreground(asako::ThemeManager::Brush(p.ink));
            scopeInfo.Children().Append(homeIcon);
            TextBlock scopeText;
            scopeText.Text(L"默认窗口");
            scopeText.FontSize(13);
            scopeText.VerticalAlignment(VerticalAlignment::Center);
            scopeText.Foreground(asako::ThemeManager::Brush(p.ink));
            scopeInfo.Children().Append(scopeText);
            TextBlock scopeSub;
            scopeSub.Text(L"UWP 单窗口");
            scopeSub.FontSize(11);
            scopeSub.VerticalAlignment(VerticalAlignment::Center);
            scopeSub.Foreground(asako::ThemeManager::Brush(p.muted));
            scopeInfo.Children().Append(scopeSub);
            scopePill.Child(scopeInfo);
            ToolTipService::SetToolTip(scopePill, box_value(L"UWP 版为单窗口标签页应用；这里的设置应用于整个应用。"));
            Grid::SetColumn(scopePill, 0);
            scopeRow.Children().Append(scopePill);

            auto resetAll = MakeSettingsLinkButton(p, ui->confirmReset ? L"取消还原" : L"还原默认值", [this, ui]()
            {
                ui->confirmReset = !ui->confirmReset;
                RebuildSettingsContent(ui);
            });
            Grid::SetColumn(resetAll, 1);
            scopeRow.Children().Append(resetAll);
            Grid::SetRow(scopeRow, 1);
            root.Children().Append(scopeRow);

            if (ui->confirmReset)
            {
                Border banner;
                banner.Background(asako::ThemeManager::Brush(p.soft));
                banner.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                banner.Padding(ThicknessHelper::FromLengths(12, 8, 12, 8));
                Grid bannerRow;
                bannerRow.ColumnSpacing(12);
                ColumnDefinition b0;
                b0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
                ColumnDefinition b1;
                b1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                bannerRow.ColumnDefinitions().Append(b0);
                bannerRow.ColumnDefinitions().Append(b1);
                TextBlock bannerText;
                bannerText.Text(L"将恢复外观、字体、阅读、系统与组件相关设置。插件、最近文件和已打开的标签不受影响。");
                bannerText.FontSize(11.5);
                bannerText.TextWrapping(TextWrapping::Wrap);
                bannerText.VerticalAlignment(VerticalAlignment::Center);
                bannerText.Foreground(asako::ThemeManager::Brush(p.ink));
                Grid::SetColumn(bannerText, 0);
                bannerRow.Children().Append(bannerText);
                StackPanel bannerButtons;
                bannerButtons.Orientation(Orientation::Horizontal);
                bannerButtons.Spacing(6);
                bannerButtons.VerticalAlignment(VerticalAlignment::Center);
                auto cancelBtn = MakeSettingsDefaultButton(L"取消", [this, ui]()
                {
                    ui->confirmReset = false;
                    RebuildSettingsContent(ui);
                });
                auto confirmBtn = MakeSettingsPrimaryButton(p, L"恢复默认", [this, ui]()
                {
                ui->confirmReset = false;
                ui->fontPickerRole = -1;
                ui->editingPaperPresetId.clear();
                ResetSettingsDefaults();
                    ui->scrollOffset = 0.0;
                    ui->scrollOverride = true;
                    RebuildSettingsContent(ui);
                });
                bannerButtons.Children().Append(cancelBtn);
                bannerButtons.Children().Append(confirmBtn);
                Grid::SetColumn(bannerButtons, 1);
                bannerRow.Children().Append(bannerButtons);
                banner.Child(bannerRow);
                Grid::SetRow(banner, 2);
                root.Children().Append(banner);
            }

            FrameworkElement body = nullptr;
            if (ui->fontPickerRole >= 0 && ui->fontPickerRole < 4)
            {
                body = BuildSettingsFontPickerPage(ui);
            }
            else
            {
                switch (ui->page)
                {
                case 1: body = BuildSettingsReadingPage(ui); break;
                case 2: body = BuildSettingsSystemPage(ui); break;
                case 3: body = BuildSettingsPluginsPage(ui); break;
                case 4: body = BuildSettingsAssociationsPage(ui); break;
                case 5: body = BuildSettingsComponentsPage(ui); break;
                case 6: body = BuildSettingsAboutPage(ui); break;
                case 7: body = BuildSettingsShortcutsPage(ui); break;
                default: body = BuildSettingsAppearancePage(ui); break;
                }
            }
            if (body)
            {
                body.Margin(ThicknessHelper::FromLengths(0, 0, 6, 6));
            }

            ScrollViewer scroll;
            scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
            scroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
            scroll.Content(body);
            Grid::SetRow(scroll, 3);
            root.Children().Append(scroll);
            ui->scrollViewer = scroll;

            const double restore = ui->scrollOffset;
            scroll.Loaded([ui, restore](IInspectable const& sender, RoutedEventArgs const&)
            {
                if (!ui || !ui->scrollViewer) return;
                try
                {
                    if (auto sv = sender.try_as<ScrollViewer>())
                    {
                        if (sv == ui->scrollViewer) sv.ScrollToVerticalOffset(restore);
                    }
                }
                catch (...) {}
            });
            scroll.ViewChanged([ui](IInspectable const& sender, ScrollViewerViewChangedEventArgs const&)
            {
                if (!ui) return;
                try
                {
                    if (auto sv = sender.try_as<ScrollViewer>())
                    {
                        if (sv == ui->scrollViewer) ui->scrollOffset = sv.VerticalOffset();
                    }
                }
                catch (...) {}
            });

            ui->dlg.Content(root);
        }
        catch (...) {}
    }

    FrameworkElement MainPage::BuildSettingsAppearancePage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        const auto p = m_palette;
        StackPanel page;
        page.Spacing(12);

        // Theme gallery card
        StackPanel themeStack;
        themeStack.Spacing(12);
        Grid themeHead;
        themeHead.ColumnSpacing(12);
        ColumnDefinition h0;
        h0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition h1;
        h1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        themeHead.ColumnDefinitions().Append(h0);
        themeHead.ColumnDefinitions().Append(h1);

        StackPanel headInfo;
        headInfo.Spacing(2);
        headInfo.VerticalAlignment(VerticalAlignment::Center);
        std::wstring familyName = std::wstring(asako::ThemeManager::FamilyDisplayName(m_themeFamily));
        if (m_themeFamily == asako::ThemeFamilyId::PluginCustom && !asako::ThemeManager::HasPluginPalette())
        {
            familyName = L"曜石 Obsidian";
        }
        TextBlock themeTitle;
        themeTitle.Text(familyName + (p.isDark ? L"  ·  深色" : L"  ·  浅色"));
        themeTitle.FontSize(15);
        themeTitle.FontWeight(SemiboldWeight());
        themeTitle.Foreground(asako::ThemeManager::Brush(p.ink));
        headInfo.Children().Append(themeTitle);
        headInfo.Children().Append(MakeSettingsText(L"主题家族与明暗外观；点击主题卡片立即生效。", 11.5, p.muted));
        Grid::SetColumn(headInfo, 0);
        themeHead.Children().Append(headInfo);

        auto modeControl = MakeSegmentedControl(
            p,
            { L"跟随系统", L"浅色", L"深色" },
            { true, true, true },
            static_cast<int>(m_appearance),
            [this, ui](int index)
            {
                if (index < 0 || index > 2) return;
                m_appearance = static_cast<asako::AppearanceMode>(index);
                asako::ThemeManager::SaveAppearance(m_appearance);
                RebuildQuickThemeMenu();
                ApplyTheme();
                RebuildSettingsContent(ui);
            });
        Grid::SetColumn(modeControl, 1);
        themeHead.Children().Append(modeControl);
        themeStack.Children().Append(themeHead);

        Grid gallery;
        gallery.ColumnSpacing(10);
        for (int i = 0; i < 4; ++i)
        {
            ColumnDefinition col;
            col.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            gallery.ColumnDefinitions().Append(col);
            auto family = static_cast<asako::ThemeFamilyId>(i);
            auto card = MakeThemeCard(family, family == m_themeFamily, p, [this, ui, family]()
            {
                m_themeFamily = family;
                asako::ThemeManager::SaveFamily(family);
                RebuildQuickThemeMenu();
                ApplyTheme();
                RebuildSettingsContent(ui);
            });
            Grid::SetColumn(card, i);
            gallery.Children().Append(card);
        }
        themeStack.Children().Append(gallery);
        if (m_themeFamily == asako::ThemeFamilyId::PluginCustom && asako::ThemeManager::HasPluginPalette())
        {
            AddSettingsNote(themeStack, p, L"当前使用插件主题：" + std::wstring(asako::ThemeManager::PluginThemeName()) +
                L"。插件主题由插件管理应用，内置画廊只列出 4 套内置主题。", true);
        }
        AddSettingsNote(themeStack, p, L"主题工作室 / 新建自定义主题尚未移植到 UWP；插件自定义主题在 UWP 中仅本次运行有效，重启后需重新应用。", true);
        page.Children().Append(MakeSettingsCard(p, themeStack));

        StackPanel langStack;
        AddSettingsRow(langStack, p, L"界面语言", L"UWP 版当前仅内置简体中文；桌面版的多语言切换尚未移植。", MakeSettingsPill(p, L"简体中文"));
        page.Children().Append(MakeSettingsCard(p, langStack));

        StackPanel fontStack;
        auto fontHeading = MakeSettingsHeading(p, L"字体角色");
        fontHeading.Margin(ThicknessHelper::FromLengths(0, 0, 0, 4));
        fontStack.Children().Append(fontHeading);
        for (int i = 0; i < 4; ++i)
        {
            auto role = static_cast<asako::FontRole>(i);
            if (i > 0) fontStack.Children().Append(MakeSettingsDivider(p));
            fontStack.Children().Append(MakeFontRoleRow(p, m_fonts, role,
                [this, ui, role]()
                {
                    ui->savedPageOffset = ui->scrollViewer ? ui->scrollViewer.VerticalOffset() : ui->scrollOffset;
                    ui->fontPickerRole = static_cast<int>(role);
                    ui->page = 0;
                    ui->scrollOffset = 0.0;
                    ui->scrollOverride = true;
                    RebuildSettingsContent(ui);
                },
                [this, ui, role]()
                {
                    ApplyFontRole(role, L"");
                    ShowToast(asako::FontManager::RoleTitle(role) + L" 已恢复默认");
                    RebuildSettingsContent(ui);
                }));
        }
        page.Children().Append(MakeSettingsCard(p, fontStack));

        StackPanel scaleStack;
        auto changeScale = [this, ui](double next)
        {
            next = std::clamp(std::round(next * 100.0) / 100.0, 0.85, 1.40);
            if (std::abs(next - m_uiScale) < 0.001) return;
            m_uiScale = next;
            asako::ThemeManager::SaveUiScale(m_uiScale);
            RefreshActiveViewsTheme();
            RebuildSettingsContent(ui);
        };
        auto scaleStepper = MakeStepper(p, std::to_wstring(static_cast<int>(std::lround(m_uiScale * 100.0))) + L"%",
            [this, changeScale]() { changeScale(m_uiScale - 0.05); },
            [this, changeScale]() { changeScale(m_uiScale + 0.05); },
            [changeScale]() { changeScale(1.0); });
        AddSettingsRow(scaleStack, p, L"界面字号缩放", L"影响主页、阅读内容与编辑器文字；UWP 系统控件与设置窗口本身不会整体缩放。", scaleStepper);
        page.Children().Append(MakeSettingsCard(p, scaleStack));

        AddSettingsNote(page, p, L"桌面版的“无边框窗口阴影”和“减弱界面动效”由桌面窗口系统实现，UWP 版由系统管理，未移植这些开关。");
        return page;
    }

    FrameworkElement MainPage::BuildSettingsReadingPage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        const auto p = m_palette;
        StackPanel page;
        page.Spacing(12);

        StackPanel readStack;
        auto changeFontSize = [this, ui](double next)
        {
            next = std::clamp(next, 12.0, 28.0);
            if (std::abs(next - m_fonts.contentFontSize) < 0.001) return;
            m_fonts.contentFontSize = next;
            asako::FontManager::SaveContentFontSize(next);
            RefreshActiveViewsTheme();
            RebuildSettingsContent(ui);
        };
        auto sizeStepper = MakeStepper(p, std::to_wstring(static_cast<int>(std::lround(m_fonts.contentFontSize))) + L" px",
            [this, changeFontSize]() { changeFontSize(m_fonts.contentFontSize - 1.0); },
            [this, changeFontSize]() { changeFontSize(m_fonts.contentFontSize + 1.0); },
            [changeFontSize]() { changeFontSize(16.0); });
        AddSettingsRow(readStack, p, L"默认阅读字号", L"12–28 px；也可使用 Ctrl+Alt+= / Ctrl+Alt+- 调整，Ctrl+Alt+0 恢复 16 px。", sizeStepper);
        AddSettingsRow(readStack, p, L"源代码自动换行", L"Alt+Z。关闭时保留横向滚动；开启后按编辑框宽度折行，作用于所有源码/文本编辑视图。",
            MakeToggle(p, asako::AppPreferences::SourceWordWrap(), [this](bool on)
            {
                asako::AppPreferences::SaveSourceWordWrap(on);
                for (auto& [id, tab] : m_tabs)
                {
                    if (tab && tab->kind == TabKind::Text && tab->textEditorBox)
                    {
                        tab->textEditorBox.TextWrapping(on ? TextWrapping::Wrap : TextWrapping::NoWrap);
                        tab->textEditorBox.MaxWidth(on ? 840.0 : 1.0e9);
                    }
                }
            }));
        AddSettingsRow(readStack, p, L"按 Esc 时的行为", L"处于干净阅读/浏览态时按 Esc：关闭当前标签页（若为最后一个则关闭窗口），或直接关闭整个窗口。弹窗、查找、选区、编辑态与全屏优先处理，不会穿透；按住 Esc 不会连关多个标签；网页与扩展页面只有在没有输入焦点、弹层和 DOM 全屏时才把 Esc 交给宿主。",
            MakeSegmentedControl(p, { L"关闭标签（最后一个关窗）", L"直接关闭窗口" }, { true, true },
                static_cast<int>(asako::AppPreferences::ReaderEscapeAction()),
                [](int index)
                {
                    asako::AppPreferences::SaveReaderEscapeAction(
                        static_cast<asako::EscapeAction>(std::clamp(index, 0, 1)));
                }));
        AddSettingsRow(readStack, p, L"沉浸全屏鼠标靠近底部浮现下方栏", L"沉浸全屏（Ctrl+Shift+F11）下，鼠标靠近底边时浮现当前文档的下方阅读栏；关闭后沉浸全屏始终隐藏下方栏。左右边缘的翻页箭头与顶部退出胶囊不受此开关影响。",
            MakeToggle(p, asako::AppPreferences::ImmersiveBottomBarHover(), [](bool on)
            {
                asako::AppPreferences::SaveImmersiveBottomBarHover(on);
            }));
        AddSettingsRow(readStack, p, L"在顶部工具栏显示页码和翻页箭头", L"在左侧工具组后显示实时页数与 ‹/› 翻页箭头：PDF 物理页/双页、电子书估算页、图片与图集序号。点击原地输入页码、百分比或图片序号，滚轮翻页；窄窗自动缩略并在过窄时隐藏箭头。",
            MakeToggle(p, asako::AppPreferences::ShowToolbarPageCounter(), [this](bool on)
            {
                asako::AppPreferences::SaveShowToolbarPageCounter(on);
                RefreshTopPageCounters();
            }));
        AddSettingsRow(readStack, p, L"显示上方工具栏收起按钮", L"关闭后隐藏顶部工具栏与 Markdown 格式工具条的收起箭头；悬停标题栏正下方仍可通过展开把手恢复，沉浸全屏入口保留。",
            MakeToggle(p, asako::AppPreferences::ShowToolbarCollapseButton(), [this](bool on)
            {
                asako::AppPreferences::SaveShowToolbarCollapseButton(on);
                RefreshToolbarFoldButtons();
            }));
        AddSettingsRow(readStack, p, L"显示下方工具栏收起按钮", L"关闭后隐藏 PDF 与电子书底栏的收起按钮；靠近底边仍可通过展开把手恢复，锁定键与全屏入口保留。",
            MakeToggle(p, asako::AppPreferences::ShowBottomBarCollapseButton(), [this](bool on)
            {
                asako::AppPreferences::SaveShowBottomBarCollapseButton(on);
                RefreshToolbarFoldButtons();
            }));
        AddSettingsRow(readStack, p, L"翻页时自动显示底部栏", L"默认关闭：底栏只在鼠标靠近内容底边时浮现，锁定后常驻。开启后，翻页会在底部短暂唤醒底栏；手动收起时不打扰。",
            MakeToggle(p, asako::AppPreferences::ShowHudOnPageChange(), [](bool on)
            {
                asako::AppPreferences::SaveShowHudOnPageChange(on);
            }));
        page.Children().Append(MakeSettingsCard(p, readStack));

        StackPanel ebookStack;
        AddSettingsRow(ebookStack, p, L"电子书引擎", L"UWP 版使用内置的原生 Rust 引擎：EPUB / KEPUB / FB2 / CBZ / MOBI / AZW / AZW3 / PRC，不依赖 Calibre；桌面版的 Calibre 固定分页引擎未移植。", MakeSettingsPill(p, L"原生引擎", true));
        page.Children().Append(MakeSettingsCard(p, ebookStack));

        StackPanel pdfStack;
        AddSettingsRow(pdfStack, p, L"PDF 渲染引擎", L"新打开文档生效。自动模式优先 PDFium（需先在 设置 → 组件 下载安装），未安装或加载失败时回退系统原生；系统原生兼容 S 模式，但不提供书签目录。",
            MakeSegmentedControl(p, { L"自动", L"仅 PDFium", L"系统原生" }, { true, true, true }, static_cast<int>(asako::PdfEngine::Instance().GetPreference()),
                [this, ui](int index)
                {
                    index = std::clamp(index, 0, 2);
                    asako::PdfEngine::Instance().SetPreference(static_cast<asako::PdfBackendPreference>(index));
                    RefreshActiveViewsTheme();
                    RebuildSettingsContent(ui);
                }));
        AddSettingsRow(pdfStack, p, L"新建 PDF 的默认布局", L"仅影响之后打开的 PDF；已打开的标签可使用工具栏切换单页/双页。",
            MakeSegmentedControl(p, { L"单页", L"双页对开" }, { true, true }, asako::AppPreferences::PdfDefaultDoublePage() ? 1 : 0,
                [this, ui](int index)
                {
                    asako::AppPreferences::SavePdfDefaultDoublePage(index == 1);
                    RebuildSettingsContent(ui);
                }));
        AddSettingsRow(pdfStack, p, L"新建 PDF 默认缩放", L"新打开 PDF / 演示文稿的初始缩放：适应窗口 / 适应宽度 / 实际大小（100%）；打开后可用工具栏或 Ctrl+0/1/2 临时切换。", 
            MakeSegmentedControl(p, { L"适应窗口", L"适应宽度", L"实际大小" }, { true, true, true },
                static_cast<int>(asako::AppPreferences::PdfDefaultZoomMode()),
                [this, ui](int index)
                {
                    index = std::clamp(index, 0, 2);
                    asako::AppPreferences::SavePdfDefaultZoomMode(static_cast<asako::PictureZoomMode>(index));
                    RebuildSettingsContent(ui);
                }));
        const int pdfPageImageDpi = asako::AppPreferences::PdfPageImageDpi();
        AddSettingsRow(pdfStack, p, L"PDF 页面图片 DPI",
            L"影响 PDF 工具栏的“导出页图”“逐页导出”和“图片 PDF”：150 / 200 / 300 DPI。按此分辨率渲染；超过 4096 像素时拒绝导出，可降低 DPI 后重试。“逐页导出”和“图片 PDF”还可在窗口中临时选择 DPI。",
            MakeSegmentedControl(p, { L"150", L"200", L"300" }, { true, true, true },
                pdfPageImageDpi == 150 ? 0 : (pdfPageImageDpi == 300 ? 2 : 1),
                [this, ui](int index)
                {
                    index = std::clamp(index, 0, 2);
                    asako::AppPreferences::SavePdfPageImageDpi(index == 0 ? 150 : (index == 2 ? 300 : 200));
                    RebuildSettingsContent(ui);
                }));
        const int pdfPageImageQuality = asako::AppPreferences::PdfPageImageQuality();
        AddSettingsRow(pdfStack, p, L"PDF 页面图片质量",
            L"JPEG 与 WebP 的导出质量（1–100，步进 5）；PNG / BMP / TIFF 不受影响。“图片 PDF”的页面图片同样使用此 JPEG 质量。当前页导出、逐页导出和图片 PDF 共用，修改后对新的导出生效。",
            MakeStepper(p, std::to_wstring(pdfPageImageQuality),
                [this, ui, pdfPageImageQuality]()
                {
                    asako::AppPreferences::SavePdfPageImageQuality(std::max(1, pdfPageImageQuality - 5));
                    RebuildSettingsContent(ui);
                },
                [this, ui, pdfPageImageQuality]()
                {
                    asako::AppPreferences::SavePdfPageImageQuality(std::min(100, pdfPageImageQuality + 5));
                    RebuildSettingsContent(ui);
                },
                [this, ui]()
                {
                    asako::AppPreferences::SavePdfPageImageQuality(90);
                    RebuildSettingsContent(ui);
                }));
        page.Children().Append(MakeSettingsCard(p, pdfStack));

        StackPanel paperStack;
        {
            const auto presets = asako::AppPreferences::AllPaperPresets();
            const auto current = asako::AppPreferences::DefaultReadingPaper();
            ComboBox defaultBox;
            defaultBox.MinWidth(220);
            int selectedIndex = 0;
            for (int i = 0; i < static_cast<int>(presets.size()); ++i)
            {
                const auto& info = presets[static_cast<size_t>(i)];
                defaultBox.Items().Append(box_value(winrt::hstring(info.name)));
                if (info.id == current.id) selectedIndex = i;
            }
            defaultBox.SelectedIndex(selectedIndex);
            defaultBox.SelectionChanged([this, presets](IInspectable const& sender, SelectionChangedEventArgs const&)
            {
                auto box = sender.try_as<ComboBox>();
                if (!box) return;
                const int index = box.SelectedIndex();
                if (index < 0 || index >= static_cast<int>(presets.size())) return;
                const auto& info = presets[static_cast<size_t>(index)];
                asako::AppPreferences::SaveDefaultReadingPaper(info.id);
                ShowToast(winrt::hstring(std::wstring(L"新建阅读标签默认纸面：") + info.name));
            });
            AddSettingsRow(paperStack, p, L"新建阅读标签默认纸面",
                L"为之后打开的 PDF、内置电子书、Word 正文阅读/轻编辑视图、XLSX 只读与编辑表格，以及文本 / Markdown / 代码的原生阅读与源码视图选择纸面预设；下拉列表包含四个内置预设与全部自定义预设。PDF 仅映射中性纸墨，彩色插图与印章保持原色；电子书、Word、XLSX 网格、CSV/TSV 表格编辑器、文本视图与 Mermaid 预览使用对应的阅读调色板。本地 HTML 网页预览通过仅限屏幕的隔离样式重新着色，网页脚本、文件内容与打印保持原样；原生工具栏保持应用主题。当前标签可在工具栏“纸面”菜单随时切换。",
                defaultBox);
        }
        AddSettingsNote(paperStack, p, L"自定义预设保存在应用本地数据目录的 paper_presets.json，最多 32 个。可在列表中编辑、复制或删除；修改名称会保留同一预设 ID，默认纸面与图片背景的引用继续有效。纸色与手动文字色使用 #RRGGBB；自动文字色会按对比度推导，手动文字色需与纸色保持至少 1.5:1 的对比度，表单会实时显示对比度并对低于 4.5:1 给出提示。保存修改后会立即刷新引用该预设的阅读标签与图片背景；删除预设会让这些标签回退到原始显示、图片背景回退到透明棋盘。", true);

        StackPanel builtinCopyRow;
        builtinCopyRow.Orientation(Orientation::Horizontal);
        builtinCopyRow.Spacing(4);
        builtinCopyRow.VerticalAlignment(VerticalAlignment::Center);
        builtinCopyRow.Children().Append(MakeSettingsText(L"从内置预设复制后编辑：", 12, p.muted, false, false));
        for (const auto& info : asako::BuiltinPaperPresets())
        {
            if (info.id == L"original") continue;
            auto copyBuiltin = MakeSettingsLinkButton(p, std::wstring(L"复制") + info.name,
                [this, ui, id = info.id]()
                {
                    const auto result = asako::AppPreferences::CopyCustomPaperPreset(id);
                    if (!result.first)
                    {
                        ShowToast(winrt::hstring(std::wstring(L"复制纸面预设失败：") + result.second));
                        return;
                    }
                    ui->editingPaperPresetId = result.second;
                    ShowToast(L"已从内置预设创建副本，可在下方继续编辑");
                    RebuildSettingsContent(ui);
                });
            builtinCopyRow.Children().Append(copyBuiltin);
        }
        paperStack.Children().Append(builtinCopyRow);

        const auto customPresets = asako::AppPreferences::CustomPaperPresets();
        asako::PaperPresetInfo editingPreset;
        bool editingPresetFound = false;
        if (!ui->editingPaperPresetId.empty())
        {
            for (const auto& info : customPresets)
            {
                if (info.id == ui->editingPaperPresetId)
                {
                    editingPreset = info;
                    editingPresetFound = true;
                    break;
                }
            }
            if (!editingPresetFound) ui->editingPaperPresetId.clear();
        }
        if (customPresets.empty())
        {
            AddSettingsNote(paperStack, p, L"尚无自定义预设；可在下方新建。");
        }
        else
        {
            StackPanel customList;
            customList.Spacing(4);
            for (size_t i = 0; i < customPresets.size(); ++i)
            {
                const auto& info = customPresets[i];
                if (i > 0) customList.Children().Append(MakeSettingsDivider(p));
                Grid row;
                row.ColumnSpacing(12);
                ColumnDefinition c0;
                c0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
                ColumnDefinition c1;
                c1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                row.ColumnDefinitions().Append(c0);
                row.ColumnDefinitions().Append(c1);

                StackPanel infoRow;
                infoRow.Orientation(Orientation::Horizontal);
                infoRow.Spacing(10);
                infoRow.VerticalAlignment(VerticalAlignment::Center);

                Border swatch;
                swatch.Width(44);
                swatch.Height(28);
                swatch.CornerRadius(CornerRadiusHelper::FromUniformRadius(4));
                swatch.Background(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(info.paperRgb)));
                swatch.BorderBrush(asako::ThemeManager::Brush(p.line));
                swatch.BorderThickness(ThicknessHelper::FromUniformLength(1));
                TextBlock swatchText;
                swatchText.Text(L"Aa");
                swatchText.FontSize(12);
                swatchText.FontWeight(SemiboldWeight());
                swatchText.HorizontalAlignment(HorizontalAlignment::Center);
                swatchText.VerticalAlignment(VerticalAlignment::Center);
                swatchText.Foreground(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(info.inkRgb)));
                swatch.Child(swatchText);

                StackPanel textCol;
                textCol.Spacing(2);
                textCol.VerticalAlignment(VerticalAlignment::Center);
                TextBlock nameTb;
                nameTb.Text(info.name);
                nameTb.FontSize(13);
                nameTb.Foreground(asako::ThemeManager::Brush(p.ink));
                wchar_t meta[128]{};
                swprintf_s(meta, L"纸 #%06X · 文字 #%06X%s", info.paperRgb, info.inkRgb,
                    info.autoInk ? L"（自动）" : L"（手动）");
                TextBlock metaTb;
                metaTb.Text(meta);
                metaTb.FontSize(11);
                metaTb.Foreground(asako::ThemeManager::Brush(p.muted));
                textCol.Children().Append(nameTb);
                textCol.Children().Append(metaTb);

                infoRow.Children().Append(swatch);
                infoRow.Children().Append(textCol);
                Grid::SetColumn(infoRow, 0);
                row.Children().Append(infoRow);

                StackPanel actions;
                actions.Orientation(Orientation::Horizontal);
                actions.Spacing(6);
                actions.VerticalAlignment(VerticalAlignment::Center);
                const bool rowIsEditing = editingPresetFound && editingPreset.id == info.id;
                auto editBtn = MakeSettingsDefaultButton(rowIsEditing ? L"正在编辑" : L"编辑", [this, ui, id = info.id]()
                {
                    ui->editingPaperPresetId = id;
                    ShowToast(L"已在下方载入预设，可修改名称、纸色与文字色");
                    RebuildSettingsContent(ui);
                });
                auto copyBtn = MakeSettingsDefaultButton(L"复制", [this, ui, id = info.id]()
                {
                    const auto result = asako::AppPreferences::CopyCustomPaperPreset(id);
                    if (!result.first)
                    {
                        ShowToast(winrt::hstring(std::wstring(L"复制纸面预设失败：") + result.second));
                        return;
                    }
                    ui->editingPaperPresetId = result.second;
                    ShowToast(L"已复制自定义纸面预设，可在下方继续编辑");
                    RebuildSettingsContent(ui);
                });
                auto deleteBtn = MakeSettingsDefaultButton(L"删除", [this, ui, id = info.id]()
                {
                    if (ui->editingPaperPresetId == id) ui->editingPaperPresetId.clear();
                    if (asako::AppPreferences::DeleteCustomPaperPreset(id))
                    {
                        RefreshReadingPaperForOpenTabs(id);
                        ShowToast(L"已删除自定义纸面预设");
                        RebuildSettingsContent(ui);
                    }
                    else
                    {
                        ShowToast(L"删除纸面预设失败");
                    }
                });
                actions.Children().Append(editBtn);
                actions.Children().Append(copyBtn);
                actions.Children().Append(deleteBtn);
                Grid::SetColumn(actions, 1);
                row.Children().Append(actions);
                customList.Children().Append(row);
            }
            paperStack.Children().Append(customList);
        }

        paperStack.Children().Append(MakeSettingsDivider(p));
        auto addHeading = MakeSettingsHeading(p,
            editingPresetFound ? (std::wstring(L"编辑自定义预设：") + editingPreset.name)
                               : std::wstring(L"新建自定义预设"));
        addHeading.Margin(ThicknessHelper::FromLengths(0, 4, 0, 2));
        paperStack.Children().Append(addHeading);
        StackPanel form;
        form.Spacing(4);

        form.Children().Append(MakeSettingsText(L"名称（最多 40 个字符）", 12, p.muted, true, false));
        TextBox nameBox;
        nameBox.PlaceholderText(L"例如：暖米色");
        nameBox.MaxLength(40);
        nameBox.Width(280);
        nameBox.HorizontalAlignment(HorizontalAlignment::Left);
        if (editingPresetFound) nameBox.Text(winrt::hstring(editingPreset.name));
        form.Children().Append(nameBox);

        form.Children().Append(MakeSettingsText(L"纸色（#RRGGBB）", 12, p.muted, true, false));
        TextBox paperBox;
        paperBox.PlaceholderText(L"#F5EFE0");
        paperBox.MaxLength(7);
        paperBox.Width(280);
        paperBox.HorizontalAlignment(HorizontalAlignment::Left);
        if (editingPresetFound) paperBox.Text(winrt::hstring(FormatRgbHex(editingPreset.paperRgb)));
        form.Children().Append(paperBox);

        StackPanel inkHeader;
        inkHeader.Orientation(Orientation::Horizontal);
        inkHeader.Spacing(8);
        inkHeader.VerticalAlignment(VerticalAlignment::Center);
        CheckBox autoInkBox;
        autoInkBox.Content(box_value(L"自动文字色"));
        const bool initialAutoInk = editingPresetFound ? editingPreset.autoInk : true;
        autoInkBox.IsChecked(initialAutoInk);
        autoInkBox.MinWidth(0);
        autoInkBox.VerticalAlignment(VerticalAlignment::Center);
        TextBox inkBox;
        inkBox.PlaceholderText(L"#20221F");
        inkBox.MaxLength(7);
        inkBox.Width(130);
        inkBox.IsEnabled(!initialAutoInk);
        if (editingPresetFound) inkBox.Text(winrt::hstring(FormatRgbHex(editingPreset.inkRgb)));
        auto restoreAutoBtn = MakeSettingsLinkButton(p, L"改为自动", [autoInkBox]() { autoInkBox.IsChecked(true); });
        inkHeader.Children().Append(autoInkBox);
        inkHeader.Children().Append(inkBox);
        inkHeader.Children().Append(restoreAutoBtn);
        form.Children().Append(inkHeader);

        TextBlock ratioTb;
        ratioTb.FontSize(12);
        ratioTb.TextWrapping(TextWrapping::Wrap);
        form.Children().Append(ratioTb);

        form.Children().Append(MakeSettingsText(L"实时预览", 12, p.muted, true, false));
        Border previewCard;
        previewCard.BorderThickness(ThicknessHelper::FromUniformLength(1));
        previewCard.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
        previewCard.Padding(ThicknessHelper::FromLengths(12, 10, 12, 10));
        previewCard.HorizontalAlignment(HorizontalAlignment::Left);
        previewCard.Width(430);
        StackPanel previewStack;
        previewStack.Spacing(4);
        TextBlock previewTitle;
        previewTitle.Text(L"纸上有风，书中有光。");
        previewTitle.FontSize(16);
        previewTitle.FontWeight(SemiboldWeight());
        previewStack.Children().Append(previewTitle);
        TextBlock previewBody;
        previewBody.Text(L"正文示例：阅读并不急于抵达，而在于沿途看见。");
        previewBody.FontSize(12.5);
        previewBody.TextWrapping(TextWrapping::Wrap);
        previewStack.Children().Append(previewBody);
        StackPanel previewInline;
        previewInline.Orientation(Orientation::Horizontal);
        previewInline.Spacing(12);
        TextBlock previewMuted;
        previewMuted.Text(L"次文示例");
        previewMuted.FontSize(12);
        TextBlock previewLink;
        previewLink.Text(L"链接示例");
        previewLink.FontSize(12);
        Border previewCodeBox;
        previewCodeBox.CornerRadius(CornerRadiusHelper::FromUniformRadius(4));
        previewCodeBox.Padding(ThicknessHelper::FromLengths(6, 1, 6, 1));
        TextBlock previewCode;
        previewCode.Text(L"let paper = true;");
        previewCode.FontSize(11.5);
        previewCode.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Mono));
        previewCodeBox.Child(previewCode);
        previewInline.Children().Append(previewMuted);
        previewInline.Children().Append(previewLink);
        previewInline.Children().Append(previewCodeBox);
        previewStack.Children().Append(previewInline);
        TextBlock previewMeta;
        previewMeta.FontSize(11);
        previewStack.Children().Append(previewMeta);
        previewCard.Child(previewStack);
        form.Children().Append(previewCard);

        const uint32_t baseAccent = asako::ReadingRgb(p.accent);
        const auto updateFeedback = [paperBox, autoInkBox, inkBox, ratioTb, previewCard, previewTitle,
            previewBody, previewMuted, previewLink, previewCodeBox, previewCode, previewMeta, p, baseAccent]()
        {
            const auto resetPreview = [&]()
            {
                previewCard.Background(asako::ThemeManager::Brush(p.surface));
                previewCard.BorderBrush(asako::ThemeManager::Brush(p.line));
                previewTitle.Foreground(asako::ThemeManager::Brush(p.muted));
                previewBody.Foreground(asako::ThemeManager::Brush(p.muted));
                previewMuted.Foreground(asako::ThemeManager::Brush(p.muted));
                previewLink.Foreground(asako::ThemeManager::Brush(p.muted));
                previewCodeBox.Background(asako::ThemeManager::Brush(p.chrome));
                previewCode.Foreground(asako::ThemeManager::Brush(p.muted));
                previewMeta.Foreground(asako::ThemeManager::Brush(p.muted));
                previewMeta.Text(L"输入有效的纸色与文字色后显示预览");
            };
            const auto paper = ParseRgbHex(paperBox.Text());
            if (!paper)
            {
                ratioTb.Text(L"输入纸色后显示文字对比度");
                ratioTb.Foreground(asako::ThemeManager::Brush(p.muted));
                resetPreview();
                return;
            }
            const auto autoRef = autoInkBox.IsChecked();
            const bool autoInk = autoRef && autoRef.Value();
            uint32_t ink = 0;
            if (autoInk)
            {
                ink = asako::paper_color::AutomaticInk(*paper);
            }
            else
            {
                const auto manual = ParseRgbHex(inkBox.Text());
                if (!manual)
                {
                    ratioTb.Text(L"文字色格式无效，请输入 #RRGGBB");
                    ratioTb.Foreground(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(
                        p.isDark ? 0xFFB4ABu : 0xC42B1Cu)));
                    resetPreview();
                    return;
                }
                ink = *manual;
            }
            const double ratio = asako::paper_color::Contrast(*paper, ink);
            wchar_t buffer[96]{};
            swprintf_s(buffer, L"对比度 %.2f:1", ratio);
            std::wstring text = buffer;
            Color color = p.muted;
            if (ratio < 1.5)
            {
                text += L" · 低于 1.5:1，无法保存";
                color = asako::ThemeManager::ColorFromHex(p.isDark ? 0xFFB4ABu : 0xC42B1Cu);
            }
            else if (ratio < 4.5)
            {
                text += L" · 低于 4.5:1，正文阅读可能吃力";
                color = p.accent;
            }
            else
            {
                text += L" · 对比度良好";
            }
            ratioTb.Text(winrt::hstring(text));
            ratioTb.Foreground(asako::ThemeManager::Brush(color));

            asako::PaperStyle previewStyle;
            previewStyle.active = true;
            previewStyle.paperRgb = *paper;
            previewStyle.inkRgb = ink;
            const auto palette = asako::BuildReadingPaletteRgb(previewStyle, baseAccent);
            previewCard.Background(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.surface)));
            previewCard.BorderBrush(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.line)));
            previewTitle.Foreground(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.ink)));
            previewBody.Foreground(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.ink)));
            previewMuted.Foreground(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.muted)));
            previewLink.Foreground(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.accent)));
            previewCodeBox.Background(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.chrome)));
            previewCode.Foreground(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.ink)));
            previewMeta.Foreground(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(palette.muted)));
            previewMeta.Text(winrt::hstring(std::wstring(L"纸 ") + FormatRgbHex(*paper) +
                L" · 文字 " + FormatRgbHex(ink)));
        };
        paperBox.TextChanged([updateFeedback](IInspectable const&, TextChangedEventArgs const&) { updateFeedback(); });
        inkBox.TextChanged([updateFeedback](IInspectable const&, TextChangedEventArgs const&) { updateFeedback(); });
        autoInkBox.Checked([inkBox, updateFeedback](IInspectable const&, RoutedEventArgs const&)
        {
            inkBox.IsEnabled(false);
            updateFeedback();
        });
        autoInkBox.Unchecked([inkBox, updateFeedback](IInspectable const&, RoutedEventArgs const&)
        {
            inkBox.IsEnabled(true);
            updateFeedback();
        });
        updateFeedback();

        TextBlock errorTb;
        errorTb.FontSize(12);
        errorTb.TextWrapping(TextWrapping::Wrap);
        errorTb.Foreground(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(
            p.isDark ? 0xFFB4ABu : 0xC42B1Cu)));
        errorTb.Visibility(Visibility::Collapsed);
        form.Children().Append(errorTb);

        const auto submitPreset = [this, ui, nameBox, paperBox, autoInkBox, inkBox, errorTb,
            editingPresetFound, editingId = editingPreset.id]()
        {
            const auto showError = [errorTb](std::wstring const& text)
            {
                errorTb.Text(text);
                errorTb.Visibility(Visibility::Visible);
            };
            const auto name = TrimPresetInput(std::wstring(nameBox.Text()));
            const auto paper = ParseRgbHex(paperBox.Text());
            if (!paper)
            {
                const auto raw = TrimPresetInput(std::wstring(paperBox.Text()));
                showError(raw.empty() ? L"请输入纸色，例如 #F5EFE0" : L"纸色格式无效，请使用 #RRGGBB");
                return;
            }
            const auto autoRef = autoInkBox.IsChecked();
            const bool autoInk = autoRef && autoRef.Value();
            uint32_t ink = 0;
            if (!autoInk)
            {
                const auto manual = ParseRgbHex(inkBox.Text());
                if (!manual)
                {
                    const auto raw = TrimPresetInput(std::wstring(inkBox.Text()));
                    showError(raw.empty() ? L"请输入文字色，或勾选“自动文字色”" : L"文字色格式无效，请使用 #RRGGBB");
                    return;
                }
                ink = *manual;
            }
            const auto result = editingPresetFound
                ? asako::AppPreferences::UpdateCustomPaperPreset(editingId, name, *paper, autoInk, ink)
                : asako::AppPreferences::AddCustomPaperPreset(name, *paper, autoInk, ink);
            if (!result.first)
            {
                showError(result.second);
                return;
            }
            if (editingPresetFound) ui->editingPaperPresetId.clear();
            if (editingPresetFound) RefreshReadingPaperForOpenTabs(result.second);
            ShowToast(editingPresetFound ? L"已保存自定义纸面预设" : L"已添加自定义纸面预设");
            RebuildSettingsContent(ui);
        };
        auto addBtn = MakeSettingsPrimaryButton(p, editingPresetFound ? L"保存修改" : L"添加预设", submitPreset);
        StackPanel formActions;
        formActions.Orientation(Orientation::Horizontal);
        formActions.Spacing(8);
        formActions.VerticalAlignment(VerticalAlignment::Center);
        formActions.Margin(ThicknessHelper::FromLengths(0, 6, 0, 0));
        formActions.Children().Append(addBtn);
        if (editingPresetFound)
        {
            auto cancelBtn = MakeSettingsLinkButton(p, L"取消编辑", [this, ui]()
            {
                ui->editingPaperPresetId.clear();
                RebuildSettingsContent(ui);
            });
            formActions.Children().Append(cancelBtn);
        }
        form.Children().Append(formActions);
        paperStack.Children().Append(form);

        page.Children().Append(MakeSettingsCard(p, paperStack));

        StackPanel pictureStack;
        AddSettingsRow(pictureStack, p, L"默认缩放模式", L"看图缩放：适应窗口 / 适应宽度 / 实际大小（100%）。全局同步时也会应用到当前已打开的图片。",
            MakeSegmentedControl(p, { L"适应窗口", L"适应宽度", L"实际大小" }, { true, true, true },
                static_cast<int>(asako::AppPreferences::PictureDefaultZoomMode()),
                [this, ui](int index)
                {
                    index = std::clamp(index, 0, 2);
                    asako::AppPreferences::SavePictureDefaultZoomMode(static_cast<asako::PictureZoomMode>(index));
                    SyncImageZoomPreferenceToOpenImages(asako::AppPreferences::PictureZoomScopeValue() == asako::PictureZoomScope::Global);
                    RebuildSettingsContent(ui);
                }));
        AddSettingsRow(pictureStack, p, L"缩放模式切换范围", L"全局同步会同时修改默认模式和所有已打开图片；“单张图片独立记忆”只记录当前图片的模式，最多保留 512 条记录。",
            MakeSegmentedControl(p, { L"全局同步", L"单张独立" }, { true, true },
                asako::AppPreferences::PictureZoomScopeValue() == asako::PictureZoomScope::PerImage ? 1 : 0,
                [this, ui](int index)
                {
                    const bool perImage = index == 1;
                    asako::AppPreferences::SavePictureZoomScope(perImage ? asako::PictureZoomScope::PerImage : asako::PictureZoomScope::Global);
                    if (!perImage) SyncImageZoomPreferenceToOpenImages(true);
                    RebuildSettingsContent(ui);
                }));
        AddSettingsRow(pictureStack, p, L"记住每个文件的缩放大小", L"手动缩放比例（工具栏 ±、Ctrl+= / Ctrl+-、双击回到自由倍率）按文件与视图槽记忆，重开自动还原；主动选择适应窗口 / 适应宽度 / 实际大小会清除当前文件的手动倍率，不影响其他文件与 SVG 源码视图。",
            MakeToggle(p, asako::AppPreferences::RememberFileZoom(), [this](bool on)
            {
                asako::AppPreferences::SaveRememberFileZoom(on);
                SyncImageZoomPreferenceToOpenImages(asako::AppPreferences::PictureZoomScopeValue() == asako::PictureZoomScope::Global);
            }));
        AddSettingsRow(pictureStack, p, L"从实际大小双击返回", L"看图双击进入实际大小（100%）后，再次双击返回到哪里。双击只改变当前视图，不会改写默认缩放模式或单张模式记忆。",
            MakeSegmentedControl(p, { L"适应窗口", L"刚刚的缩放", L"适应宽度" }, { true, true, true },
                static_cast<int>(asako::AppPreferences::PictureDoubleClickReturn()),
                [](int index)
                {
                    asako::AppPreferences::SavePictureDoubleClickReturn(
                        static_cast<asako::DoubleClickReturn>(std::clamp(index, 0, 2)));
                }));
        AddSettingsRow(pictureStack, p, L"首尾图片边界提示", L"主动翻到第一张或最后一张时，在画布内浮现半透明胶囊提示（约 1 秒柔和淡出），不使用全局 Toast。",
            MakeToggle(p, asako::AppPreferences::PictureBoundaryHint(), [](bool on)
            {
                asako::AppPreferences::SavePictureBoundaryHint(on);
            }));
        AddSettingsRow(pictureStack, p, L"进度条悬停缩略图", L"鼠标悬停/拖动底部文件夹进度条时，以系统缩略图显示目标图片与序号；关闭后只显示进度与中间说明。",
            MakeToggle(p, asako::AppPreferences::ImageHoverThumbnail(), [](bool on)
            {
                asako::AppPreferences::SaveImageHoverThumbnail(on);
            }));
        StackPanel pictureActions;
        pictureActions.Orientation(Orientation::Horizontal);
        pictureActions.Spacing(8);
        pictureActions.Children().Append(MakeSettingsLinkButton(p, L"恢复看图默认值", [this, ui]()
        {
            asako::AppPreferences::SavePictureDefaultZoomMode(asako::PictureZoomMode::FitWindow);
            asako::AppPreferences::SavePictureZoomScope(asako::PictureZoomScope::Global);
            asako::AppPreferences::SavePictureDoubleClickReturn(asako::DoubleClickReturn::FitWindow);
            asako::AppPreferences::SavePictureBoundaryHint(true);
            SyncImageZoomPreferenceToOpenImages(true);
            RebuildSettingsContent(ui);
        }));
        AddSettingsRow(pictureStack, p, L"看图快捷方式", L"Ctrl+0 适应窗口 · Ctrl+1 适应宽度 · Ctrl+2 实际大小 · Ctrl+= / Ctrl+- 手动缩放 · 双击进入 / 退出实际大小。", UIElement{ nullptr });
        AddSettingsRow(pictureStack, p, L"恢复看图默认值", L"恢复为适应窗口、全局同步、默认双击返回与边界提示；不会删除已保存的单张图片缩放记忆，也不改动“记住每个文件的缩放大小”开关。", pictureActions);
        AddSettingsRow(pictureStack, p, L"行为说明", L"手动倍率按文件与视图槽记忆并优先于适配模式；双击只改变当前视图，不改写默认模式与单张模式记忆。PDF 页面槽同样记忆手动倍率；文本与电子书在 UWP 没有独立倍率，暂不记忆。",
            MakeSettingsPill(p, L"1.13 缩放记忆", true));
        page.Children().Append(MakeSettingsCard(p, pictureStack));

        AddSettingsNote(page, p, L"桌面版的阅读行号、Markdown 左右留白/图片限高、全局画笔颜色、GPU 采样算法与 PDF/电子书高级排版选项尚未完整移植到 UWP；这里只列出当前实际生效的设置。");
        return page;
    }

    FrameworkElement MainPage::BuildSettingsSystemPage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        const auto p = m_palette;
        StackPanel page;
        page.Spacing(12);

        StackPanel windowStack;
        AddSettingsRow(windowStack, p, L"新打开文档的默认方式", L"UWP 版是单窗口多标签应用；“新窗口独立打开”尚未移植。",
            MakeSegmentedControl(p, { L"标签页内打开", L"新窗口独立打开" }, { true, false }, 0, [](int) {}));
        AddSettingsRow(windowStack, p, L"垂直标签页", L"在左侧显示竖排标签列表并隐藏顶部标签条；状态会记住。",
            MakeToggle(p, m_verticalTabs, [this](bool on)
            {
                m_verticalTabs = on;
                SaveVerticalTabsPreference();
                ApplyVerticalTabsMode();
            }));
        auto changeWidth = [this, ui](double next)
        {
            next = std::clamp(next, 160.0, 400.0);
            if (std::abs(next - m_verticalTabsWidth) < 0.001) return;
            m_verticalTabsWidth = next;
            SaveVerticalTabsPreference();
            ApplyVerticalTabsMode();
            RebuildSettingsContent(ui);
        };
        AddSettingsRow(windowStack, p, L"标签栏宽度", L"160–400 px；仅影响左侧垂直标签栏。UWP 版竖排列表固定展开，不支持悬停临时展开、拖拽重排、分组或搜索。",
            MakeStepper(p, std::to_wstring(static_cast<int>(std::lround(m_verticalTabsWidth))) + L" px",
                [this, changeWidth]() { changeWidth(m_verticalTabsWidth - 10.0); },
                [this, changeWidth]() { changeWidth(m_verticalTabsWidth + 10.0); },
                [changeWidth]() { changeWidth(220.0); }));
        AddSettingsRow(windowStack, p, L"记住窗口大小", L"下次启动恢复上次关闭时的窗口宽×高（UWP 实际能力）。主窗口的位置和最大化状态由系统外壳管理，无法可靠保存，因此不记忆位置。",
            MakeToggle(p, asako::AppPreferences::RememberWindowSize(), [this](bool on)
            {
                asako::AppPreferences::SaveRememberWindowSize(on);
                if (on) SaveRememberedWindowSize();
            }));
        page.Children().Append(MakeSettingsCard(p, windowStack));

        StackPanel infoStack;
        infoStack.Children().Append(MakeSettingsHeading(p, L"UWP 版与桌面版的差异"));
        StackPanel infoNote;
        infoNote.Spacing(4);
        infoNote.Margin(ThicknessHelper::FromLengths(0, 4, 0, 0));
        infoNote.Children().Append(MakeSettingsText(L"• 单窗口多标签：新窗口、工作区、自动分流尚未移植；启动时始终打开书桌主页，不恢复上次会话。", 11.5, p.muted));
        infoNote.Children().Append(MakeSettingsText(L"• 系统托盘驻留、随 Windows 启动、双击关闭标签页、外部图片编辑器未移植。", 11.5, p.muted));
        infoNote.Children().Append(MakeSettingsText(L"• 垂直标签栏固定展开，可调宽度；不支持悬停临时展开、拖拽重排、分组或搜索。", 11.5, p.muted));
        infoStack.Children().Append(infoNote);
        page.Children().Append(MakeSettingsCard(p, infoStack));

        StackPanel dataStack;
        dataStack.Children().Append(MakeSettingsHeading(p, L"用户数据与目录"));
        AddSettingsRow(dataStack, p, L"应用数据目录", ui->dataPath, MakeSettingsLinkButton(p, L"打开数据目录", [this]() { OpenAppDataFolderAsync(); }));
        AddSettingsRow(dataStack, p, L"崩溃日志", L"位于应用数据目录的 crash.log。Rust panic 记录时间、线程、源码位置与固定分类摘要；Windows 原生未处理异常（SEH）记录异常码、模块基名与模块内 RVA；UWP 未处理异常仅记录时间与线程。均不写入异常文本、完整模块路径或文档内容。", MakeSettingsPill(p, L"crash.log", true));
        AddSettingsRow(dataStack, p, L"插件目录", ui->pluginPath + L"（" + std::to_wstring(ui->pluginCount) + L" 项）", MakeSettingsLinkButton(p, L"打开插件目录", [this]() { OpenPluginsFolderAsync(); }));
        AddSettingsNote(dataStack, p, L"UWP 设置、插件与缓存位于 LocalState。桌面版的 .asakoviewbackup 导出/导入与“还原全局设置”未移植；顶部的“还原默认值”会重置界面与阅读设置，不会卸载插件或删除文件。", true);
        page.Children().Append(MakeSettingsCard(p, dataStack));
        return page;
    }

    FrameworkElement MainPage::BuildSettingsPluginsPage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        const auto p = m_palette;
        StackPanel page;
        page.Spacing(12);

        StackPanel stack;
        stack.Children().Append(MakeSettingsHeading(p, L"插件管理"));
        StackPanel buttons;
        buttons.Orientation(Orientation::Horizontal);
        buttons.Spacing(8);
        buttons.Children().Append(MakeSettingsPrimaryButton(p, L"打开插件与市场", [this, ui]()
        {
            ui->openPluginsAfterClose = true;
            if (ui->dlg) ui->dlg.Hide();
        }));
        buttons.Children().Append(MakeSettingsLinkButton(p, L"打开插件目录", [this]() { OpenPluginsFolderAsync(); }));
        AddSettingsRow(stack, p, L"已安装与市场", L"安装/更新/卸载，以及为每个插件视图选择“跟随清单 / 侧栏 / 全屏标签”，都在插件管理弹窗中完成。关闭当前设置窗口后会打开它。", buttons);
        AddSettingsRow(stack, p, L"插件目录", ui->pluginPath + L"（" + std::to_wstring(ui->pluginCount) + L" 项）", MakeSettingsPill(p, std::to_wstring(ui->pluginCount) + L" 项"));
        AddSettingsNote(stack, p, L"插件运行在 UWP AppContainer 安全沙盒中；会话 Cookie 仅保存在本次进程内存，网络与下载限制见插件文档。UWP 版没有桌面式的 Mod 管理页。", true);
        page.Children().Append(MakeSettingsCard(p, stack));
        return page;
    }

    FrameworkElement MainPage::BuildSettingsAssociationsPage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        (void)ui;
        const auto p = m_palette;
        StackPanel page;
        page.Spacing(12);

        StackPanel modeStack;
        AddSettingsRow(modeStack, p, L"默认打开方式", L"UWP 的文件关联在安装包中声明，由 Windows 管理；应用内不能逐个修改。请在 Windows 设置 → 默认应用，或文件的“打开方式”中选择 AsakoView UWP。",
            MakeSettingsLinkButton(p, L"打开默认应用设置", []()
            {
                try
                {
                    auto op = Launcher::LaunchUriAsync(Uri(L"ms-settings:defaultapps"));
                    (void)op;
                }
                catch (...) {}
            }));
        page.Children().Append(MakeSettingsCard(p, modeStack));

        StackPanel listStack;
        listStack.Children().Append(MakeSettingsHeading(p, L"当前包声明的关联类型"));
        AddSettingsRow(listStack, p, L"文档与文本", L".pdf · .md · .markdown · .txt · .log · .json · .xml · .csv · .tsv", UIElement{ nullptr });
        AddSettingsRow(listStack, p, L"电子书与漫画", L".epub · .cbz · .fb2 · .mobi · .azw · .azw3 · .prc", UIElement{ nullptr });
        AddSettingsRow(listStack, p, L"Office", L".docx · .xlsx · .pptx", UIElement{ nullptr });
        AddSettingsRow(listStack, p, L"图像", L".png/.apng · .jpg/.jpeg/.jpe/.jfif · .gif · .webp · .bmp · .tif/.tiff · .ico · .psd/.psb · .tga · .qoi · .pnm/.ppm/.pgm/.pbm/.pam · .dds · .hdr · .ff/.farbfeld · .jif/.jfi · .mpo · .svg/.svgz · .exr · .heic/.heif/.hif · .avif · .jxl · .jp2/.j2k · .jxr/.wdp/.hdp · RAW（.dng/.arw/.cr2/.cr3/.crw/.nef/.nrw/.orf/.raf/.rw2/.pef/.srw/.rwl/.3fr/.iiq/.erf/.kdc/.mrw/.x3f）", UIElement{ nullptr });
        AddSettingsNote(listStack, p, L"未在包清单中声明的扩展名不会被系统自动关联，但仍可在应用内用“打开文件”或拖放尝试打开（部分格式会进入只读查看器或 HEX）。", true);
        page.Children().Append(MakeSettingsCard(p, listStack));

        AddSettingsNote(page, p, L"修改或移除关联需在 Windows 设置中操作；卸载 UWP 应用也会移除其关联。桌面版的关联管理页尚未移植。");
        return page;
    }

    void MainPage::StartPdfiumComponentInstall(std::shared_ptr<SettingsDialogState> const& ui)
    {
        if (m_pdfiumComponentBusy) return;
        m_pdfiumComponentBusy = true;
        m_pdfiumComponentBusyLabel = L"正在下载、校验并安装 PDFium…";
        m_pdfiumComponentError.clear();
        m_pdfiumComponentNotice.clear();
        RebuildSettingsContent(ui);
        InstallPdfiumComponentAsync(ui);
    }

    void MainPage::StartPdfiumComponentUninstall(std::shared_ptr<SettingsDialogState> const& ui)
    {
        if (m_pdfiumComponentBusy) return;
        if (!asako::PdfiumComponent::IsInstalled())
        {
            m_pdfiumComponentError = L"PDFium 组件当前未安装";
            m_pdfiumComponentNotice.clear();
            RebuildSettingsContent(ui);
            return;
        }
        if (asako::PdfEngine::Instance().HasOpenPdfiumDocuments())
        {
            m_pdfiumComponentError = L"请先关闭正在使用 PDFium 的 PDF 或演示文稿标签页，再卸载组件";
            m_pdfiumComponentNotice.clear();
            RebuildSettingsContent(ui);
            ShowToast(hstring(m_pdfiumComponentError));
            return;
        }
        m_pdfiumComponentBusy = true;
        m_pdfiumComponentBusyLabel = L"正在卸载 PDFium 组件…";
        m_pdfiumComponentError.clear();
        m_pdfiumComponentNotice.clear();
        RebuildSettingsContent(ui);
        UninstallPdfiumComponentAsync(ui);
    }

    winrt::fire_and_forget MainPage::InstallPdfiumComponentAsync(std::shared_ptr<SettingsDialogState> ui)
    {
        auto lifetime = get_strong();
        auto dispatcher = Dispatcher();
        const std::string rootUtf8 = WideToUtf8Str(asako::PdfiumComponent::ComponentsRootPath());
        co_await winrt::resume_background();
        const auto result = asako::RustFfi::Instance().InstallPdfiumComponent(rootUtf8);
        co_await winrt::resume_foreground(dispatcher);
        m_pdfiumComponentBusy = false;
        m_pdfiumComponentBusyLabel.clear();
        if (result.first && asako::PdfiumComponent::IsInstalled())
        {
            asako::PdfEngine::Instance().SetPreference(asako::PdfEngine::Instance().GetPreference());
            const auto pref = asako::PdfEngine::Instance().GetPreference();
            if (pref != asako::PdfBackendPreference::WinRtPdf &&
                asako::PdfEngine::Instance().ActiveBackend() != asako::PdfBackend::Pdfium)
            {
                m_pdfiumComponentNotice.clear();
                m_pdfiumComponentError = L"组件已下载，但 PDFium 未能加载：" +
                    std::wstring(asako::PdfEngine::Instance().StatusText());
                ShowToast(hstring(m_pdfiumComponentError));
            }
            else
            {
                m_pdfiumComponentError.clear();
                m_pdfiumComponentNotice = L"PDFium " + asako::PdfiumComponent::ExpectedVersion() + L" 已安装；";
                if (pref == asako::PdfBackendPreference::WinRtPdf)
                    m_pdfiumComponentNotice += L"当前“PDF 渲染引擎”选择的是系统原生后端，切换为自动/仅 PDFium 后生效。";
                else
                    m_pdfiumComponentNotice += L"新打开的 PDF 将使用该组件。";
                ShowToast(L"PDFium 组件已安装");
            }
        }
        else
        {
            m_pdfiumComponentNotice.clear();
            m_pdfiumComponentError = result.second.empty()
                ? L"PDFium 组件安装失败"
                : Utf8ToWideStr(result.second);
            ShowToast(hstring(L"PDFium 安装失败：" + m_pdfiumComponentError));
        }
        if (ui && !ui->closed) RebuildSettingsContent(ui);
    }

    winrt::fire_and_forget MainPage::UninstallPdfiumComponentAsync(std::shared_ptr<SettingsDialogState> ui)
    {
        auto lifetime = get_strong();
        auto dispatcher = Dispatcher();
        const std::string rootUtf8 = WideToUtf8Str(asako::PdfiumComponent::ComponentsRootPath());
        asako::PdfEngine::Instance().UnloadPdfiumForComponentRemoval();
        co_await winrt::resume_background();
        const auto result = asako::RustFfi::Instance().UninstallPdfiumComponent(rootUtf8);
        co_await winrt::resume_foreground(dispatcher);
        m_pdfiumComponentBusy = false;
        m_pdfiumComponentBusyLabel.clear();
        if (result.first && !asako::PdfiumComponent::IsInstalled())
        {
            m_pdfiumComponentError.clear();
            m_pdfiumComponentNotice = L"PDFium 组件已卸载；后续新打开的 PDF 将按当前后端策略回退到 Windows.Data.Pdf（系统原生）。";
            asako::PdfEngine::Instance().SetPreference(asako::PdfEngine::Instance().GetPreference());
            ShowToast(L"PDFium 组件已卸载");
        }
        else
        {
            m_pdfiumComponentNotice.clear();
            m_pdfiumComponentError = result.first
                ? L"卸载后仍检测到 PDFium 组件文件"
                : (result.second.empty() ? L"PDFium 组件卸载失败" : Utf8ToWideStr(result.second));
            asako::PdfEngine::Instance().SetPreference(asako::PdfEngine::Instance().GetPreference());
            ShowToast(hstring(L"PDFium 卸载失败：" + m_pdfiumComponentError));
        }
        if (ui && !ui->closed) RebuildSettingsContent(ui);
    }

    FrameworkElement MainPage::BuildSettingsComponentsPage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        const auto p = m_palette;
        StackPanel page;
        page.Spacing(12);

        std::wstring pdfStatus(asako::PdfEngine::Instance().StatusText());
        std::wstring rustStatus(asako::RustFfi::Instance().StatusText());
        const bool pdfiumInstalled = asako::PdfiumComponent::IsInstalled();
        const std::wstring pdfiumComponentLine = pdfiumInstalled
            ? (L"已安装 · v" + asako::PdfiumComponent::ExpectedVersion())
            : L"未安装（设置 → 组件）";
        std::wstring fontLine = L"DirectWrite 字体库：已索引 " + std::to_wstring(ui->fontCount) + L" 个系统字体族。";
        std::wstring pluginLine = L"UWP 插件目录：" + ui->pluginPath + L"（" + std::to_wstring(ui->pluginCount) + L" 项）";

        StackPanel diagStack;
        diagStack.Children().Append(MakeSettingsHeading(p, L"运行时诊断"));
        StackPanel lines;
        lines.Spacing(4);
        lines.Margin(ThicknessHelper::FromLengths(0, 4, 0, 0));
        lines.Children().Append(MakeSettingsText(L"• PDFium：" + pdfStatus, 11.5, p.muted));
        lines.Children().Append(MakeSettingsText(L"• PDFium 组件：" + pdfiumComponentLine, 11.5, p.muted));
        lines.Children().Append(MakeSettingsText(L"• Rust 核心 FFI：" + rustStatus, 11.5, p.muted));
        lines.Children().Append(MakeSettingsText(L"• " + fontLine, 11.5, p.muted));
        lines.Children().Append(MakeSettingsText(L"• " + pluginLine, 11.5, p.muted));
        diagStack.Children().Append(lines);
        std::wstring diagText = L"AsakoView UWP 运行时诊断\nPDFium：" + pdfStatus +
            L"\nPDFium 组件：" + pdfiumComponentLine + L"\nRust FFI：" + rustStatus + L"\n" + fontLine + L"\n" + pluginLine;
        diagStack.Children().Append(MakeSettingsDivider(p));
        diagStack.Children().Append(MakeSettingsLinkButton(p, L"复制诊断信息", [this, diagText]()
        {
            try
            {
                DataPackage dp;
                dp.SetText(hstring(diagText));
                Clipboard::SetContent(dp);
                ShowToast(L"运行时诊断信息已复制");
            }
            catch (...)
            {
                ShowToast(L"复制诊断信息失败");
            }
        }));
        page.Children().Append(MakeSettingsCard(p, diagStack));

        StackPanel pdfiumStack;
        pdfiumStack.Children().Append(MakeSettingsHeading(p, L"PDF 渲染组件"));
        const bool pdfiumHasDocs = asako::PdfEngine::Instance().HasOpenPdfiumDocuments();
        StackPanel pdfiumControls;
        pdfiumControls.Orientation(Orientation::Horizontal);
        pdfiumControls.Spacing(8);
        pdfiumControls.VerticalAlignment(VerticalAlignment::Center);
        if (m_pdfiumComponentBusy)
        {
            ProgressRing ring;
            ring.IsActive(true);
            ring.Width(18);
            ring.Height(18);
            ring.VerticalAlignment(VerticalAlignment::Center);
            pdfiumControls.Children().Append(ring);
            TextBlock busy;
            busy.Text(m_pdfiumComponentBusyLabel.empty() ? L"正在处理…" : m_pdfiumComponentBusyLabel);
            busy.FontSize(12.5);
            busy.Foreground(asako::ThemeManager::Brush(p.muted));
            busy.VerticalAlignment(VerticalAlignment::Center);
            pdfiumControls.Children().Append(busy);
        }
        else if (pdfiumInstalled)
        {
            pdfiumControls.Children().Append(MakeSettingsPill(p, L"已安装", true));
            auto uninstallBtn = MakeSettingsDefaultButton(L"卸载组件",
                [this, ui]() { StartPdfiumComponentUninstall(ui); });
            uninstallBtn.IsEnabled(!pdfiumHasDocs);
            ToolTipService::SetToolTip(uninstallBtn, box_value(pdfiumHasDocs
                ? L"请先关闭正在使用 PDFium 的 PDF / 演示文稿标签页"
                : L"从应用本地数据目录删除 PDFium 组件"));
            pdfiumControls.Children().Append(uninstallBtn);
        }
        else
        {
            pdfiumControls.Children().Append(MakeSettingsPill(p, L"未安装"));
            auto installBtn = MakeSettingsPrimaryButton(p, L"下载并安装",
                [this, ui]() { StartPdfiumComponentInstall(ui); });
            pdfiumControls.Children().Append(installBtn);
        }
        pdfiumControls.Children().Append(MakeSettingsLinkButton(p, L"打开来源页",
            [this]() { OpenPluginExternalUrlAsync(asako::PdfiumComponent::SourcePageUrl()); }));
        pdfiumStack.Children().Append(MakeSettingsRow(p,
            L"PDFium x64 · v" + asako::PdfiumComponent::ExpectedVersion(),
            pdfiumInstalled
                ? L"已安装到应用本地数据目录 components\\pdfium；卸载后新打开的 PDF 回退到 Windows.Data.Pdf（无文字层与书签）。正在使用 PDFium 的标签页关闭后才能卸载。"
                : L"不随应用包分发。安装时自动选择下载线路，下载约 4.0 MiB 压缩包，校验压缩包与 pdfium.dll 的 SHA-256 后解压二进制和许可证；系统 PDF 后端始终可用。",
            pdfiumControls));
        if (!m_pdfiumComponentError.empty())
        {
            AddSettingsNote(pdfiumStack, p, L"上次操作失败：" + m_pdfiumComponentError);
        }
        else if (!m_pdfiumComponentNotice.empty())
        {
            AddSettingsNote(pdfiumStack, p, L"提示：" + m_pdfiumComponentNotice);
        }
        AddSettingsNote(pdfiumStack, p,
            L"来源：bblanchon/pdfium-binaries chromium/8218（与 AsakoView 1.15.0 使用相同版本与 SHA-256）。下载需要网络；安装完成后可在 设置 → 阅读 → PDF 渲染引擎 选择后端。");
        page.Children().Append(MakeSettingsCard(p, pdfiumStack));

        StackPanel compStack;
        compStack.Children().Append(MakeSettingsHeading(p, L"内容与编辑组件"));
        AddSettingsRow(compStack, p, L"电子书引擎", L"内置原生 Rust 引擎（无需 Calibre）：EPUB / KEPUB / FB2 / CBZ / MOBI / AZW / AZW3 / PRC。", MakeSettingsPill(p, L"已就绪"));
        AddSettingsRow(compStack, p, L"演示文稿", L"PPTX / PPT 等经 Rust Office 引擎离线排版为 PDF 副本；复杂旧版版式可能降级。", MakeSettingsPill(p, L"内置引擎"));
        AddSettingsRow(compStack, p, L"表格与图片编辑器", L"离线 WebView2 编辑器：CSV / TSV / XLSX 表格编辑，图片画笔/图形/橡皮擦/文字，以及矩形/椭圆/套索/多边形选区的移动、填充、复制、取消与删除、裁至选区、裁剪、90°/自由角度旋转、水平/垂直翻转、区域与画笔式马赛克/高斯模糊、亮度/对比度/饱和度/色相/色温调色、像素擦除和边框；图片导出支持 PNG/JPEG/WebP/TIFF/BMP/GIF/ICO 副本及单页纯图片 PDF，表格写回经校验。", MakeSettingsPill(p, L"WebView2", true));
        AddSettingsRow(compStack, p, L"扩展视图协议", L"标签页扩展可接收 view_controls 与 tab_style 能力：通过 view_bars 收起或展开宿主标签栏、view_fullscreen / exit_fullscreen 同步 DOM 全屏，并通过 setTabStyle / tab_style 动态更新标题、图标、徽标、状态点与强调/底色；侧栏扩展保持原行为。", MakeSettingsPill(p, L"1.12 协议", true));
        AddSettingsRow(compStack, p, L"图像解码", L"常见位图优先由 XAML / WIC 解码，失败时回退到 asakoview-image 1.15.0；HEIC / AVIF / JPEG XL、HIF、PAM、farbfeld、MPO/JIF 与更多 RAW 变体等由 Rust 内建解码或受控 WIC 回退处理，WebP / EXR / JP2 等亦同；图集同样回退 Rust 引擎。", MakeSettingsPill(p, L"WIC + Rust"));
        AddSettingsRow(compStack, p, L"PSD / PSB 图层", L"在看图器中后台探测图层树；多图层时显示“图层”按钮，切换眼睛后由 Rust 重新合成不超过 4096 px 的预览，含调整层或特殊特效时会标注近似合成。", MakeSettingsPill(p, L"Rust 图层合成", true));
        AddSettingsRow(compStack, p, L"图片格式诊断", L"加载失败时区分 XAML/WIC 与 Rust asakoview-image 两个阶段，提示可选编解码器、空文件、权限、占用、大小或伪装成图片的网页文件，并支持复制已隐藏本地路径的脱敏诊断。", MakeSettingsPill(p, L"分阶段诊断", true));
        page.Children().Append(MakeSettingsCard(p, compStack));

        AddSettingsNote(page, p, L"桌面版组件页中的 Calibre 排版器、Windows 图像扩展商店入口与旧版 .doc/.xls 转换未移植；UWP 版不解析 .doc/.xls，请先另存为 .docx/.xlsx。");
        return page;
    }

    FrameworkElement MainPage::BuildSettingsAboutPage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        (void)ui;
        const auto p = m_palette;
        StackPanel page;
        page.Spacing(12);

        std::wstring version = L"0.3.0.0";
        try
        {
            auto v = Windows::ApplicationModel::Package::Current().Id().Version();
            version = std::to_wstring(v.Major) + L"." + std::to_wstring(v.Minor) + L"." +
                std::to_wstring(v.Build) + L"." + std::to_wstring(v.Revision);
        }
        catch (...) {}

        Grid brand;
        brand.ColumnSpacing(14);
        ColumnDefinition bc0;
        bc0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        ColumnDefinition bc1;
        bc1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        brand.ColumnDefinitions().Append(bc0);
        brand.ColumnDefinitions().Append(bc1);
        Image icon;
        icon.Width(64);
        icon.Height(64);
        icon.Stretch(Stretch::Uniform);
        icon.VerticalAlignment(VerticalAlignment::Top);
        BitmapImage bmp;
        bmp.UriSource(Uri(L"ms-appx:///Assets/icon.png"));
        icon.Source(bmp);
        Grid::SetColumn(icon, 0);
        brand.Children().Append(icon);
        StackPanel info;
        info.Spacing(5);
        info.VerticalAlignment(VerticalAlignment::Center);
        TextBlock appName;
        appName.Text(L"AsakoView UWP");
        appName.FontSize(20);
        appName.FontWeight(SemiboldWeight());
        appName.Foreground(asako::ThemeManager::Brush(p.ink));
        TextBlock ver;
        ver.Text(L"版本 v" + version + L"  ·  上游 AsakoView 1.15.0");
        ver.FontSize(12);
        ver.TextWrapping(TextWrapping::Wrap);
        ver.Foreground(asako::ThemeManager::Brush(p.muted));
        TextBlock desc;
        desc.Text(L"轻快、安静、顺手的 UWP 多格式阅读与编辑工具：PDF、图片、电子书、Markdown、文本、Office 与插件视图。");
        desc.FontSize(12.5);
        desc.TextWrapping(TextWrapping::Wrap);
        desc.Foreground(asako::ThemeManager::Brush(p.ink));
        TextBlock meta;
        meta.Text(L"Rust + WinUI 2 (UWP) · PDFium 按需组件  ·  Windows x64");
        meta.FontSize(11.5);
        meta.TextWrapping(TextWrapping::Wrap);
        meta.Foreground(asako::ThemeManager::Brush(p.muted));
        info.Children().Append(appName);
        info.Children().Append(ver);
        info.Children().Append(desc);
        info.Children().Append(meta);
        Grid::SetColumn(info, 1);
        brand.Children().Append(info);
        page.Children().Append(MakeSettingsCard(p, brand));

        StackPanel authorStack;
        authorStack.Children().Append(MakeSettingsHeading(p, L"作者"));
        StackPanel originalLinks;
        originalLinks.Orientation(Orientation::Horizontal);
        originalLinks.Spacing(6);
        originalLinks.Children().Append(MakeSettingsLinkButton(p, L"B站空间", [this]() { OpenPluginExternalUrlAsync(L"https://space.bilibili.com/315312"); }));
        originalLinks.Children().Append(MakeSettingsLinkButton(p, L"GitHub 仓库", [this]() { OpenPluginExternalUrlAsync(L"https://github.com/AsaMisogi/Asako-View"); }));
        AddSettingsRow(authorStack, p, L"原作者", L"朝禊ASOGI", originalLinks);
        StackPanel uwpLinks;
        uwpLinks.Orientation(Orientation::Horizontal);
        uwpLinks.Spacing(6);
        uwpLinks.Children().Append(MakeSettingsMutedPill(p, L"B站链接 · 暂未填写"));
        uwpLinks.Children().Append(MakeSettingsLinkButton(p, L"GitHub 仓库",
            [this]() { OpenPluginExternalUrlAsync(L"https://github.com/eden-chen3/Asako-View-UWP"); }));
        AddSettingsRow(authorStack, p, L"UWP 作者", L"毅董梦华Eden Chen", uwpLinks);
        page.Children().Append(MakeSettingsCard(p, authorStack));

        StackPanel licStack;
        licStack.Children().Append(MakeSettingsHeading(p, L"开源许可"));
        StackPanel licLines;
        licLines.Spacing(4);
        licLines.Margin(ThicknessHelper::FromLengths(0, 4, 0, 0));
        licLines.Children().Append(MakeSettingsText(L"AsakoView 1.15.0 — MIT License · Copyright (c) 2026 朝禊ASOGI (AsaMisogi)", 12, p.ink));
        licLines.Children().Append(MakeSettingsText(L"UWP 版复用上游 1.15.0 的 Rust 核心 crate（core/text/office/image）、图片编辑引擎、插件网络/会话语义与设计系统；上游仅保留构建所需组件。", 11.5, p.muted));
        licLines.Children().Append(MakeSettingsText(L"第三方组件包括 PDFium（设置 → 组件 按需下载安装，随组件附带许可证声明）、RaTeX、resvg、rustybuzz、ureq 等；完整许可见上游 LICENSE 与各依赖发行说明。", 11.5, p.muted));
        licStack.Children().Append(licLines);
        page.Children().Append(MakeSettingsCard(p, licStack));

        StackPanel upStack;
        upStack.Children().Append(MakeSettingsHeading(p, L"更新与支持"));
        StackPanel upLines;
        upLines.Spacing(4);
        upLines.Margin(ThicknessHelper::FromLengths(0, 4, 0, 0));
        upLines.Children().Append(MakeSettingsText(L"UWP 版目前不内置自动更新或签名校验更新流程；请通过发布渠道或 Visual Studio 重新部署。", 11.5, p.muted));
        upLines.Children().Append(MakeSettingsText(L"此构建基于 AsakoView 1.15.0 的核心依赖；插件市场与上游 GitHub topic 同步，但插件运行时是 UWP 专用的 AppContainer 安全实现。", 11.5, p.muted));
        upStack.Children().Append(upLines);
        page.Children().Append(MakeSettingsCard(p, upStack));
        return page;
    }

    FrameworkElement MainPage::BuildSettingsShortcutsPage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        (void)ui;
        const auto p = m_palette;
        StackPanel page;
        page.Spacing(12);
        AddSettingsNote(page, p, L"UWP 版暂不支持自定义键位与冲突检测；以下为当前生效的快捷键（文本编辑等系统控件自带的快捷键未列出）。");
        auto addCard = [&](std::wstring const& heading, std::vector<std::pair<std::wstring, std::wstring>> const& rows)
        {
            StackPanel stack;
            stack.Children().Append(MakeSettingsHeading(p, heading));
            for (auto const& [action, key] : rows)
            {
                AddSettingsRow(stack, p, action, L"", MakeKeyCap(p, key));
            }
            page.Children().Append(MakeSettingsCard(p, stack));
        };
        addCard(L"文件与标签", {
            { L"新建书桌主页标签", L"Ctrl+T" },
            { L"打开文件", L"Ctrl+O" },
            { L"打开文件夹", L"Ctrl+Shift+O" },
            { L"关闭当前标签", L"Ctrl+W" },
            { L"重命名当前本地文件", L"F2" },
            { L"打开设置", L"Ctrl+," }
        });
        addCard(L"阅读与查找", {
            { L"当前文档/电子书页内查找", L"Ctrl+F" },
            { L"下一个查找结果", L"F3" },
            { L"上一个查找结果", L"Shift+F3" },
            { L"PDF、图片与图集上一页/下一页", L"← / →" },
            { L"复制 PDF 选区", L"Ctrl+C" },
            { L"清除 PDF 选区 / 关闭查找栏；干净阅读态按策略关闭标签或窗口", L"Esc" },
            { L"电子书：跳页（页码或百分比，底栏收起时用独立浮框）", L"Ctrl+G" },
            { L"电子书标注：撤销 / 重做（焦点不在输入框时）", L"Ctrl+Z / Ctrl+Y" },
            { L"增大正文阅读字号", L"Ctrl+Alt+=" },
            { L"减小正文阅读字号", L"Ctrl+Alt+-" },
            { L"重置正文阅读字号（16 px）", L"Ctrl+Alt+0" }
        });
        addCard(L"缩放与视图", {
            { L"放大 PDF / 图片", L"Ctrl+=" },
            { L"缩小 PDF / 图片", L"Ctrl+-" },
            { L"适应窗口", L"Ctrl+0" },
            { L"图片适应宽度", L"Ctrl+1" },
            { L"图片实际大小（100%）", L"Ctrl+2" },
            { L"切换文件树侧栏", L"Ctrl+Shift+E" },
            { L"进入 / 退出沉浸全屏", L"Ctrl+Shift+F11" },
            { L"沉浸全屏：先关浮层，再按 Esc 退出", L"Esc" }
        });
        addCard(L"扩展标签视图", {
            { L"扩展页接入工具栏联动后：收起/展开标签栏", L"Ctrl+Shift+B / F11" },
            { L"扩展标签处于 DOM 全屏：退出全屏", L"Esc / F10" },
            { L"插件标签内：关闭当前标签", L"Ctrl+W" },
            { L"插件标签内：新建主页 / 切换标签", L"Ctrl+T / Ctrl+Tab" },
            { L"插件标签内：反向切换标签", L"Ctrl+Shift+Tab" },
            { L"插件标签内：打开文件 / 打开文件夹", L"Ctrl+O / Ctrl+Shift+O" },
            { L"插件标签内：文件树 / 设置", L"Ctrl+Shift+E / Ctrl+," },
            { L"插件标签内：切换垂直标签页", L"Ctrl+Shift+," },
            { L"侧栏扩展内：关闭扩展侧栏", L"Ctrl+W" }
        });
        addCard(L"编辑与保存", {
            { L"图片编辑；Markdown / 代码 / 表格的源码与预览切换", L"Ctrl+E" },
            { L"SVG 源码/预览切换（图片编辑改用工具栏“编辑”）", L"Ctrl+E" },
            { L"保存文本、表格与 Office；图片编辑时导出副本", L"Ctrl+S" },
            { L"文本、表格与 Office 另存为", L"Ctrl+Shift+S" },
            { L"切换源代码自动换行", L"Alt+Z" }
        });
        return page;
    }

    FrameworkElement MainPage::BuildSettingsFontPickerPage(std::shared_ptr<SettingsDialogState> const& ui)
    {
        const auto p = m_palette;
        const auto role = static_cast<asako::FontRole>(std::clamp(ui->fontPickerRole, 0, 3));
        StackPanel page;
        page.Spacing(10);

        Grid header;
        header.ColumnSpacing(8);
        ColumnDefinition h0;
        h0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        ColumnDefinition h1;
        h1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition h2;
        h2.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        header.ColumnDefinitions().Append(h0);
        header.ColumnDefinitions().Append(h1);
        header.ColumnDefinitions().Append(h2);
        auto backBtn = MakeSettingsLinkButton(p, L"← 返回", [this, ui]()
        {
            ui->fontPickerRole = -1;
            ui->scrollOffset = ui->savedPageOffset;
            ui->scrollOverride = true;
            RebuildSettingsContent(ui);
        });
        Grid::SetColumn(backBtn, 0);
        header.Children().Append(backBtn);
        TextBlock title;
        title.Text(L"选择字体 · " + std::wstring(asako::FontManager::RoleTitle(role)));
        title.FontSize(15);
        title.FontWeight(SemiboldWeight());
        title.VerticalAlignment(VerticalAlignment::Center);
        title.Foreground(asako::ThemeManager::Brush(p.ink));
        Grid::SetColumn(title, 1);
        header.Children().Append(title);
        TextBlock count;
        count.FontSize(11.5);
        count.Foreground(asako::ThemeManager::Brush(p.muted));
        count.VerticalAlignment(VerticalAlignment::Center);
        count.TextAlignment(TextAlignment::Right);
        Grid::SetColumn(count, 2);
        header.Children().Append(count);
        page.Children().Append(header);

        TextBox search;
        search.PlaceholderText(L"按中英文名搜索本机字体（如 微软雅黑 / 宋体 / Cascadia / Segoe）");
        page.Children().Append(search);

        StackPanel list;
        list.Spacing(6);
        page.Children().Append(list);

        ui->fontList = list;
        ui->fontCountText = count;
        ui->fontSearchBox = search;
        std::function<void()> done = [this, ui]()
        {
            ui->fontPickerRole = -1;
            ui->scrollOffset = ui->savedPageOffset;
            ui->scrollOverride = true;
            RebuildSettingsContent(ui);
        };
        search.TextChanged([this, ui, role, done](IInspectable const& sender, TextChangedEventArgs const&)
        {
            if (!ui || !ui->fontList || !ui->fontCountText) return;
            auto box = sender.try_as<TextBox>();
            if (!box) return;
            PopulateFontPickerList(ui->fontList, ui->fontCountText, role, std::wstring(box.Text()), done);
        });
        PopulateFontPickerList(list, count, role, L"", done);
        return page;
    }

    void MainPage::RefreshReadingPaperForOpenTabs(std::wstring const& presetId)
    {
        if (presetId.empty()) return;
        const auto presets = asako::AppPreferences::AllPaperPresets();
        bool found = false;
        for (const auto& info : presets)
        {
            if (info.id == presetId) { found = true; break; }
        }
        for (auto& entry : m_tabs)
        {
            auto s = entry.second;
            if (!s) continue;
            if (!s->imgBackgroundPaperId.empty() && s->imgBackgroundPaperId == presetId)
            {
                if (!found)
                {
                    s->imgBackgroundPaperId.clear();
                    s->imgBackground = asako::ImageBackgroundChoice::Transparent;
                }
                RefreshImageBackgroundAppearance(s);
            }
            if (s->readingPaper.id != presetId) continue;
            s->readingPaper = asako::ResolvePaperPresetById(presetId, presets);
            if (s->kind == TabKind::Pdf)
            {
                s->view = BuildPdfView(s);
                if (s->pdfDocId != 0 && s->pdfPageCount > 0) RenderPdfSessionAsync(s);
            }
            else if (s->kind == TabKind::Ebook)
            {
                s->view = BuildEbookView(s);
                RenderEbookChapter(s);
            }
            else if (s->kind == TabKind::Word)
            {
                s->view = BuildWordView(s);
            }
            else if (s->kind == TabKind::Workbook)
            {
                if (s->officeEditing)
                {
                    if (s->officePaperBtnLabel)
                    {
                        s->officePaperBtnLabel.Text(hstring(
                            std::wstring(L"纸面：") + s->readingPaper.name));
                    }
                    ApplyTableEditorPaperTheme(s);
                }
                else
                {
                    s->view = BuildWorkbookView(s);
                    RenderWorkbookSheet(s);
                }
            }
            else if (s->kind == TabKind::Text)
            {
                RefreshTextViewPaper(s);
            }
            else
            {
                continue;
            }
            if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
        }
    }
}
