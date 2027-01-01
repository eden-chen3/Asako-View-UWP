#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"
#include "Core/ReadingPalette.h"
#include "Core/EbookSearch.h"
#include <cwctype>
#include <fstream>
#include <iterator>

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        using namespace winrt::Windows::UI::Xaml::Documents;

        constexpr wchar_t const* kEbookNoteColorNames[4] = { L"琥珀", L"鼠尾草", L"天青", L"蔷薇" };

        uint32_t EbookNoteColorArgb(int color)
        {
            switch (color)
            {
            case 1: return 0x6611C68A; // Sage
            case 2: return 0x6610B2E8; // Sky
            case 3: return 0x66EB8692; // Rose
            default: return 0x66F5C84C; // Amber
            }
        }

        // Per-book annotation file in LocalFolder\flow-notes, named by an FNV-1a
        // hash of the lower-cased book path so it never depends on invalid file
        // name characters.
        std::wstring EbookNotesPathFor(std::wstring const& bookPath)
        {
            uint64_t hash = 1469598103934665603ULL;
            for (wchar_t c : bookPath)
            {
                const wchar_t low = static_cast<wchar_t>(std::towlower(c));
                hash ^= static_cast<uint8_t>(low & 0xFF);
                hash *= 1099511628211ULL;
                hash ^= static_cast<uint8_t>((low >> 8) & 0xFF);
                hash *= 1099511628211ULL;
            }
            try
            {
                std::wstring dir = std::wstring(
                    Windows::Storage::ApplicationData::Current().LocalFolder().Path().c_str()) + L"\\flow-notes";
                ::CreateDirectoryW(dir.c_str(), nullptr);
                wchar_t name[32]{};
                swprintf_s(name, L"%016llx.json", static_cast<unsigned long long>(hash));
                return dir + L"\\" + name;
            }
            catch (...) {}
            return {};
        }

        // Rendered UTF-16 length of a RichTextBlock, matching how UWP counts
        // text offsets (an inline UI container occupies one position).
        int EbookBlockTextLength(RichTextBlock const& rtb)
        {
            int total = 0;
            std::function<void(InlineCollection const&)> countInlines = [&](InlineCollection const& inlines)
            {
                try
                {
                    for (auto const& inl : inlines)
                    {
                        if (auto run = inl.try_as<Run>())
                        {
                            total += static_cast<int>(run.Text().size());
                        }
                        else if (auto span = inl.try_as<Span>())
                        {
                            countInlines(span.Inlines());
                        }
                        else if (inl.try_as<InlineUIContainer>())
                        {
                            total += 1;
                        }
                    }
                }
                catch (...) {}
            };
            try
            {
                for (auto const& block : rtb.Blocks())
                {
                    if (auto para = block.try_as<Paragraph>()) countInlines(para.Inlines());
                }
            }
            catch (...) {}
            return total;
        }

        void PushEbookAnnotationUndo(TabSession& s)
        {
            s.ebookUndoStack.push_back(s.ebookAnnotations);
            if (s.ebookUndoStack.size() > 64) s.ebookUndoStack.erase(s.ebookUndoStack.begin());
            s.ebookRedoStack.clear();
        }
    }

    // ------------------------------------------------------------------------
    // Word (.docx) / Workbook (.xlsx) / Ebook (.epub, .kepub, .fb2) Views
    // ------------------------------------------------------------------------
    FrameworkElement MainPage::BuildWordView(std::shared_ptr<TabSession> const& s)
    {
        if (s->officeEditing && s->officeEditBox) s->officeRawText = NormalizeEditorNewlines(s->officeEditBox.Text());
        s->immersiveTopBars.clear();
        s->immersiveBottomBars.clear();
        s->hostHidTopBars = false;
        s->hostHidBottomBars = false;
        s->readingBottomBar = nullptr;
        s->bottomPageButton = nullptr;
        s->bottomPageInfoText = nullptr;
        s->bottomPageInput = nullptr;
        s->bottomBarLockButton = nullptr;
        s->bottomBarFoldButton = nullptr;
        s->bottomBarExpandHandle = nullptr;
        s->topPagePrevButton = nullptr;
        s->topPageButton = nullptr;
        s->topPageText = nullptr;
        s->topPageInput = nullptr;
        s->topPageNextButton = nullptr;
        s->topBarFoldButton = nullptr;
        const auto readingPalette = asako::BuildReadingPalette(m_palette, s->readingPaper);

        Grid layout;
        RowDefinition r0; r0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r1; r1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        layout.RowDefinitions().Append(r0);
        layout.RowDefinitions().Append(r1);

        Border toolbar;
        toolbar.Background(asako::ThemeManager::Brush(m_palette.surface));
        toolbar.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        toolbar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        toolbar.Padding(ThicknessHelper::FromLengths(12, 6, 12, 6));

        StackPanel bar;
        bar.Orientation(Orientation::Horizontal);
        bar.Spacing(4);
        std::weak_ptr<TabSession> ws = s;

        auto editBtn = MakeToolbarButton(
            L"\uE70F",
            s->officeEditing ? L"退出编辑" : L"编辑正文",
            s->officeEditing ? L"退出轻编辑（未保存修改会先确认）" : L"进入 Word 正文轻编辑模式",
            m_palette);
        editBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->officeEditing)
            {
                ExitOfficeEditingAsync(s);
            }
            else
            {
                EnsureOfficeRawText(s);
                s->officeEditing = true;
                s->officeDirty = false;
                s->officeEditBox = nullptr;
                RebuildOfficeView(s);
            }
        });

        auto saveBtn = MakeToolbarButton(L"\uE74E", s->officeSigned ? L"另存副本" : L"保存", s->officeSigned
            ? L"签名文档不能原地修改，将另存为不含签名的副本"
            : L"安全回写当前文档 (保留未修改的样式与图片)", m_palette);
        saveBtn.IsEnabled(s->officeEditing);
        saveBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) SaveOfficeSessionAsync(s, false);
        });
        auto saveAsBtn = MakeToolbarButton(L"\uE792", L"另存为", L"另存当前 DOCX 副本或编辑结果 (Ctrl+Shift+S)", m_palette);
        saveAsBtn.IsEnabled(s->file != nullptr);
        saveAsBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->officeEditing) SaveOfficeSessionAsync(s, true);
            else SaveTabCopyAsync(s);
        });
        const std::wstring paperLabel = std::wstring(L"纸面：") + s->readingPaper.name;
        auto paperBtn = MakeToolbarButton(L"\uE790", paperLabel.c_str(),
            L"选择 Word 正文阅读 / 轻编辑视图的纸面颜色预设；工具栏保持当前主题，不修改文档", m_palette);
        paperBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            MenuFlyout fly;
            for (const auto& info : asako::AppPreferences::AllPaperPresets())
            {
                ToggleMenuFlyoutItem item;
                item.Text(winrt::hstring(info.name));
                item.IsChecked(s->readingPaper.id == info.id);
                item.Click([this, ws, info](IInspectable const&, RoutedEventArgs const&)
                {
                    auto live = ws.lock();
                    if (!live) return;
                    live->readingPaper = asako::MakePaperStyle(info);
                    live->view = BuildWordView(live);
                    if (GetActiveSession() == live) TabContentPresenter().Content(live->view);
                });
                fly.Items().Append(item);
            }
            fly.ShowAt(anchor);
        });

        TextBlock dirtyTb;
        dirtyTb.Text(s->officeDirty ? L"未保存" : L"");
        dirtyTb.FontSize(12);
        dirtyTb.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        dirtyTb.VerticalAlignment(VerticalAlignment::Center);
        dirtyTb.Margin(ThicknessHelper::FromLengths(6, 0, 0, 0));
        s->officeDirtyText = dirtyTb;

        TextBlock formatInfo;
        formatInfo.Text(s->officeSigned ? L"Word 轻编辑 · 签名文档只读原件（保存时另存副本）" : L"Word 轻编辑 · 每行一个段落");
        formatInfo.FontSize(12);
        formatInfo.VerticalAlignment(VerticalAlignment::Center);
        formatInfo.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        formatInfo.Margin(ThicknessHelper::FromLengths(10, 0, 0, 0));

        bar.Children().Append(editBtn);
        bar.Children().Append(saveBtn);
        bar.Children().Append(saveAsBtn);
        bar.Children().Append(paperBtn);
        bar.Children().Append(dirtyTb);
        bar.Children().Append(formatInfo);
        toolbar.Child(bar);
        Grid::SetRow(toolbar, 0);
        layout.Children().Append(toolbar);

        Border host;
        host.Background(asako::ThemeManager::Brush(readingPalette.canvas));
        s->docHostContainer = host;
        Grid::SetRow(host, 1);
        layout.Children().Append(host);
        RenderWordView(s);
        auto immersiveBtn = MakeToolbarButton(L"", L"沉浸", L"沉浸全屏 (Ctrl+Shift+F11)", m_palette);
        immersiveBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { ToggleImmersiveFullscreen(); });
        bar.Children().Append(immersiveBtn);
        auto foldBtn = MakeToolbarButton(L"\uE70E", L"", L"收起顶部工具栏（鼠标移至标题栏正下方即可展开）", m_palette);
        foldBtn.Visibility(asako::AppPreferences::ShowToolbarCollapseButton() ? Visibility::Visible : Visibility::Collapsed);
        foldBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { SetDocumentToolbarFolded(true); });
        s->topBarFoldButton = foldBtn;
        bar.Children().Append(foldBtn);
        s->immersiveTopBars.push_back(toolbar);
        ApplyImmersiveBarsAndOverlays();
        return layout;
    }

    void MainPage::RenderWordView(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->docHostContainer) return;
        s->pluginSelectionCache.clear();
        const auto readingPalette = asako::BuildReadingPalette(m_palette, s->readingPaper);
        s->docHostContainer.Background(asako::ThemeManager::Brush(readingPalette.canvas));
        if (s->officeEditing)
        {
            Grid editRoot;
            RowDefinition er0; er0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            RowDefinition er1; er1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            editRoot.RowDefinitions().Append(er0);
            editRoot.RowDefinitions().Append(er1);

            Border hintBar;
            hintBar.Background(asako::ThemeManager::Brush(readingPalette.chrome));
            hintBar.BorderBrush(asako::ThemeManager::Brush(readingPalette.line));
            hintBar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
            hintBar.Padding(ThicknessHelper::FromLengths(18, 8, 18, 8));
            TextBlock hint;
            hint.TextWrapping(TextWrapping::Wrap);
            hint.FontSize(12);
            hint.Foreground(asako::ThemeManager::Brush(readingPalette.muted));
            hint.Text(L"轻编辑：每行对应一个 Word 段落。保存时仅回写改动过的段落，图片、表格、样式等其他 OOXML 部件保持原样；此模式不支持插入图片或表格。");
            hintBar.Child(hint);
            Grid::SetRow(hintBar, 0);
            editRoot.Children().Append(hintBar);

            TextBox box;
            box.AcceptsReturn(true);
            box.TextWrapping(TextWrapping::Wrap);
            box.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Reading));
            box.FontSize(m_fonts.contentFontSize * m_uiScale);
            box.Background(asako::ThemeManager::Brush(readingPalette.surface));
            box.Foreground(asako::ThemeManager::Brush(readingPalette.ink));
            box.BorderThickness(ThicknessHelper::FromUniformLength(0));
            box.Padding(ThicknessHelper::FromLengths(32, 22, 32, 30));
            ScrollViewer::SetHorizontalScrollBarVisibility(box, ScrollBarVisibility::Disabled);
            ScrollViewer::SetVerticalScrollBarVisibility(box, ScrollBarVisibility::Auto);
            box.Text(s->officeRawText);
            std::weak_ptr<TabSession> ws = s;
            box.TextChanged([this, ws](IInspectable const&, TextChangedEventArgs const&)
            {
                auto s = ws.lock();
                if (!s || !s->officeEditBox) return;
                s->officeRawText = NormalizeEditorNewlines(s->officeEditBox.Text());
                if (!s->officeDirty)
                {
                    s->officeDirty = true;
                    if (s->officeDirtyText) s->officeDirtyText.Text(L"未保存");
                }
            });
            s->officeEditBox = box;
            Grid::SetRow(box, 1);
            editRoot.Children().Append(box);
            s->docHostContainer.Child(editRoot);
            return;
        }

        s->officeEditBox = nullptr;
        ScrollViewer scroller;
        scroller.Background(asako::ThemeManager::Brush(readingPalette.canvas));
        scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);

        Border paper;
        paper.Background(asako::ThemeManager::Brush(readingPalette.surface));
        paper.BorderBrush(asako::ThemeManager::Brush(readingPalette.line));
        paper.BorderThickness(ThicknessHelper::FromUniformLength(1));
        paper.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
        paper.Margin(ThicknessHelper::FromLengths(24, 18, 24, 28));
        paper.MaxWidth(860);
        paper.HorizontalAlignment(HorizontalAlignment::Center);

        StackPanel body;
        body.Spacing(8);
        body.Padding(ThicknessHelper::FromLengths(32, 28, 32, 40));

        try
        {
            auto root = JsonObject::Parse(s->docJsonWide);
            if (root.GetNamedBoolean(L"signed", false))
            {
                TextBlock sigNote;
                sigNote.Text(L"此文档包含数字签名（当前只读保护）。");
                sigNote.FontSize(12);
                sigNote.Foreground(asako::ThemeManager::Brush(readingPalette.accent));
                body.Children().Append(sigNote);
            }
            if (root.HasKey(L"paragraphs"))
            {
                for (auto const& pv : root.GetNamedArray(L"paragraphs"))
                {
                    auto p = pv.GetObject();
                    int level = static_cast<int>(p.GetNamedNumber(L"level", 0));
                    std::wstring text(p.GetNamedString(L"text", L""));
                    TextBlock tb;
                    tb.Text(text);
                    tb.TextWrapping(TextWrapping::Wrap);
                    tb.IsTextSelectionEnabled(true);
                    tb.Foreground(asako::ThemeManager::Brush(readingPalette.ink));
                    if (level >= 1 && level <= 3)
                    {
                        static constexpr double kScales[3] = { 1.65, 1.35, 1.15 };
                        tb.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Heading));
                        tb.FontSize(m_fonts.contentFontSize * m_uiScale * kScales[level - 1]);
                        tb.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
                        tb.Margin(ThicknessHelper::FromLengths(0, 10, 0, 2));
                    }
                    else
                    {
                        tb.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Reading));
                        tb.FontSize(m_fonts.contentFontSize * m_uiScale);
                        tb.LineHeight(m_fonts.contentFontSize * 1.65 * m_uiScale);
                    }
                    body.Children().Append(tb);
                }
            }
        }
        catch (...)
        {
            TextBlock err;
            err.Text(L"Word 文档内容解析失败。");
            err.Foreground(asako::ThemeManager::Brush(readingPalette.muted));
            body.Children().Append(err);
        }

        paper.Child(body);
        scroller.Content(paper);
        s->docHostContainer.Child(scroller);
    }

    FrameworkElement MainPage::BuildWorkbookView(std::shared_ptr<TabSession> const& s)
    {
        if (s->officeEditing && s->officeEditBox) s->officeRawText = NormalizeEditorNewlines(s->officeEditBox.Text());
        s->immersiveTopBars.clear();
        s->immersiveBottomBars.clear();
        s->hostHidTopBars = false;
        s->hostHidBottomBars = false;
        const auto readingPalette = asako::BuildReadingPalette(m_palette, s->readingPaper);

        Grid layout;
        RowDefinition r0; r0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r1; r1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        layout.RowDefinitions().Append(r0);
        layout.RowDefinitions().Append(r1);

        Border toolbar;
        toolbar.Background(asako::ThemeManager::Brush(m_palette.surface));
        toolbar.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        toolbar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        toolbar.Padding(ThicknessHelper::FromLengths(12, 6, 12, 6));

        StackPanel bar;
        bar.Orientation(Orientation::Horizontal);
        bar.Spacing(10);
        TextBlock lbl;
        lbl.Text(L"工作表：");
        lbl.VerticalAlignment(VerticalAlignment::Center);
        lbl.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        bar.Children().Append(lbl);

        ComboBox sheetBox;
        sheetBox.MinWidth(180);
        try
        {
            auto root = JsonObject::Parse(s->docJsonWide);
            if (root.HasKey(L"sheets"))
            {
                for (auto const& sv : root.GetNamedArray(L"sheets"))
                {
                    sheetBox.Items().Append(box_value(sv.GetObject().GetNamedString(L"name", L"Sheet")));
                }
            }
        }
        catch (...) {}
        sheetBox.IsEnabled(!s->officeEditing);
        if (sheetBox.Items().Size() > 0)
        {
            s->sheetIndex = std::clamp(s->sheetIndex, 0, static_cast<int>(sheetBox.Items().Size()) - 1);
            sheetBox.SelectedIndex(s->sheetIndex);
        }
        std::weak_ptr<TabSession> ws = s;
        sheetBox.SelectionChanged([this, ws](IInspectable const& sender, SelectionChangedEventArgs const&)
        {
            auto s = ws.lock();
            auto cb = sender.try_as<ComboBox>();
            if (!s || !cb || cb.SelectedIndex() < 0) return;
            s->sheetIndex = cb.SelectedIndex();
            RenderWorkbookSheet(s);
        });
        bar.Children().Append(sheetBox);

        auto editBtn = MakeToolbarButton(L"\uE70F", s->officeEditing ? L"退出编辑" : L"编辑表格", s->officeEditing
            ? L"退出轻编辑（未保存修改会先确认）"
            : L"在表格网格中编辑单元格（保留行列数与未修改的公式/样式）", m_palette);
        editBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->officeEditing)
            {
                if (s->tableWebView) RequestTableEditorAction(s, L"exitEdit");
                else ExitOfficeEditingAsync(s);
            }
            else
            {
                EnsureOfficeRawText(s);
                s->officeEditing = true;
                s->officeDirty = false;
                s->officeEditBox = nullptr;
                RebuildOfficeView(s);
            }
        });
        auto saveBtn = MakeToolbarButton(L"\uE74E", s->officeSigned ? L"另存副本" : L"保存", s->officeSigned
            ? L"签名文档不能原地修改，将另存为不含签名的副本"
            : L"安全回写当前 XLSX 文件", m_palette);
        saveBtn.IsEnabled(s->officeEditing);
        saveBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock())
            {
                if (s->tableWebView) RequestTableEditorSave(s, false);
                else SaveOfficeSessionAsync(s, false);
            }
        });
        auto saveAsBtn = MakeToolbarButton(L"\uE792", L"另存为", L"另存当前 XLSX 副本或编辑结果 (Ctrl+Shift+S)", m_palette);
        saveAsBtn.IsEnabled(s->file != nullptr);
        saveAsBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (!s->officeEditing)
            {
                SaveTabCopyAsync(s);
                return;
            }
            if (s->tableWebView) RequestTableEditorSave(s, true);
            else SaveOfficeSessionAsync(s, true);
        });
        const std::wstring paperLabel = std::wstring(L"纸面：") + s->readingPaper.name;
        auto paperBtn = MakeToolbarButton(L"\uE790", paperLabel.c_str(),
            L"选择 XLSX 阅读网格与表格编辑器的纸面颜色预设；原生工具栏保持当前主题，切换时不会重载正在编辑的表格", m_palette);
        if (auto sp = paperBtn.Content().try_as<StackPanel>(); sp && sp.Children().Size() >= 2)
        {
            s->officePaperBtnLabel = sp.Children().GetAt(1).try_as<TextBlock>();
        }
        paperBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            MenuFlyout fly;
            for (const auto& info : asako::AppPreferences::AllPaperPresets())
            {
                ToggleMenuFlyoutItem item;
                item.Text(winrt::hstring(info.name));
                item.IsChecked(s->readingPaper.id == info.id);
                item.Click([this, ws, info](IInspectable const&, RoutedEventArgs const&)
                {
                    auto live = ws.lock();
                    if (!live) return;
                    live->readingPaper = asako::MakePaperStyle(info);
                    if (live->officePaperBtnLabel)
                    {
                        live->officePaperBtnLabel.Text(hstring(
                            std::wstring(L"纸面：") + info.name));
                    }
                    if (live->officeEditing)
                    {
                        // Keep the running WebView table editor, its undo stack
                        // and unsaved cell edits; only its theme colors change.
                        ApplyTableEditorPaperTheme(live);
                        return;
                    }
                    live->view = BuildWorkbookView(live);
                    if (GetActiveSession() == live) TabContentPresenter().Content(live->view);
                    RenderWorkbookSheet(live);
                });
                fly.Items().Append(item);
            }
            fly.ShowAt(anchor);
        });
        TextBlock dirtyTb;
        dirtyTb.Text(s->officeDirty ? L"未保存" : L"");
        dirtyTb.FontSize(12);
        dirtyTb.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        dirtyTb.VerticalAlignment(VerticalAlignment::Center);
        dirtyTb.Margin(ThicknessHelper::FromLengths(6, 0, 0, 0));
        s->officeDirtyText = dirtyTb;
        TextBlock formatInfo;
        formatInfo.Text(s->officeSigned ? L"Excel 表格编辑 · 签名原件保护" : L"Excel 表格编辑 · 保留公式，不自动重算");
        formatInfo.FontSize(12);
        formatInfo.VerticalAlignment(VerticalAlignment::Center);
        formatInfo.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        formatInfo.Margin(ThicknessHelper::FromLengths(10, 0, 0, 0));
        bar.Children().Append(editBtn);
        bar.Children().Append(saveBtn);
        bar.Children().Append(saveAsBtn);
        bar.Children().Append(paperBtn);
        bar.Children().Append(dirtyTb);
        bar.Children().Append(formatInfo);

        toolbar.Child(bar);
        Grid::SetRow(toolbar, 0);
        layout.Children().Append(toolbar);

        Border host;
        host.Background(asako::ThemeManager::Brush(readingPalette.canvas));
        s->docHostContainer = host;
        Grid::SetRow(host, 1);
        layout.Children().Append(host);
        auto immersiveBtn = MakeToolbarButton(L"", L"沉浸", L"沉浸全屏 (Ctrl+Shift+F11)", m_palette);
        immersiveBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { ToggleImmersiveFullscreen(); });
        bar.Children().Append(immersiveBtn);
        auto foldBtn = MakeToolbarButton(L"\uE70E", L"", L"收起顶部工具栏（鼠标移至标题栏正下方即可展开）", m_palette);
        foldBtn.Visibility(asako::AppPreferences::ShowToolbarCollapseButton() ? Visibility::Visible : Visibility::Collapsed);
        foldBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { SetDocumentToolbarFolded(true); });
        s->topBarFoldButton = foldBtn;
        bar.Children().Append(foldBtn);
        s->immersiveTopBars.push_back(toolbar);
        ApplyImmersiveBarsAndOverlays();
        return layout;
    }

    void MainPage::RenderWorkbookSheet(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->docHostContainer) return;
        ResetTableEditor(s);
        const auto readingPalette = asako::BuildReadingPalette(m_palette, s->readingPaper);
        s->docHostContainer.Background(asako::ThemeManager::Brush(readingPalette.canvas));
        if (s->officeEditing)
        {
            StartTableEditorAsync(s, true);
            return;
        }
        s->officeEditBox = nullptr;

        ScrollViewer scroller;
        scroller.Background(asako::ThemeManager::Brush(readingPalette.canvas));
        scroller.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.Padding(ThicknessHelper::FromUniformLength(12));

        Grid table;
        try
        {
            auto root = JsonObject::Parse(s->docJsonWide);
            auto sheets = root.GetNamedArray(L"sheets");
            if (sheets.Size() == 0) return;
            int idx = std::clamp(s->sheetIndex, 0, static_cast<int>(sheets.Size()) - 1);
            auto sheet = sheets.GetAt(idx).GetObject();
            auto cols = sheet.GetNamedArray(L"cols");
            auto rows = sheet.GetNamedArray(L"rows");
            auto rowNums = sheet.GetNamedArray(L"rowNumbers");

            uint32_t maxCols = std::min<uint32_t>(cols.Size(), 26);
            uint32_t maxRows = std::min<uint32_t>(rows.Size(), 160);

            ColumnDefinition rnCol; rnCol.Width(GridLengthHelper::FromPixels(44));
            table.ColumnDefinitions().Append(rnCol);
            for (uint32_t c = 0; c < maxCols; ++c)
            {
                ColumnDefinition cd; cd.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                table.ColumnDefinitions().Append(cd);
            }
            for (uint32_t r = 0; r <= maxRows; ++r)
            {
                RowDefinition rd; rd.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                table.RowDefinitions().Append(rd);
            }

            auto addCell = [&](uint32_t r, uint32_t c, hstring const& text, bool isHeader)
            {
                Border cell;
                cell.Background(asako::ThemeManager::Brush(isHeader ? readingPalette.chrome : readingPalette.surface));
                cell.BorderBrush(asako::ThemeManager::Brush(readingPalette.line));
                cell.BorderThickness(ThicknessHelper::FromUniformLength(0.5));
                cell.Padding(ThicknessHelper::FromLengths(8, 5, 8, 5));
                cell.MinWidth(isHeader ? 44 : 84);
                TextBlock tb;
                tb.Text(text);
                tb.FontFamily(m_fonts.ResolvedFamily(isHeader ? asako::FontRole::Ui : asako::FontRole::Reading));
                tb.FontSize(std::max(11.0, (m_fonts.contentFontSize - 3.0)) * m_uiScale);
                tb.Foreground(asako::ThemeManager::Brush(isHeader ? readingPalette.muted : readingPalette.ink));
                if (isHeader) tb.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
                tb.IsTextSelectionEnabled(true);
                cell.Child(tb);
                Grid::SetRow(cell, r);
                Grid::SetColumn(cell, c);
                table.Children().Append(cell);
            };

            addCell(0, 0, L"#", true);
            for (uint32_t c = 0; c < maxCols; ++c) addCell(0, c + 1, cols.GetAt(c).GetString(), true);
            for (uint32_t r = 0; r < maxRows; ++r)
            {
                wchar_t rbuf[24]{};
                int rn = (r < rowNums.Size()) ? static_cast<int>(rowNums.GetAt(r).GetNumber()) : static_cast<int>(r + 1);
                swprintf_s(rbuf, L"%d", rn);
                addCell(r + 1, 0, rbuf, true);
                auto rowArr = rows.GetAt(r).GetArray();
                for (uint32_t c = 0; c < maxCols && c < rowArr.Size(); ++c)
                {
                    addCell(r + 1, c + 1, rowArr.GetAt(c).GetString(), false);
                }
            }
        }
        catch (...) {}
        scroller.Content(table);
        s->docHostContainer.Child(scroller);
    }

    void MainPage::EnsureOfficeRawText(std::shared_ptr<TabSession> const& s) const
    {
        if (!s || !s->officeRawText.empty()) return;
        try
        {
            auto root = JsonObject::Parse(s->docJsonWide);
            if (root.HasKey(L"text"))
            {
                s->officeRawText = std::wstring(root.GetNamedString(L"text", L"").c_str());
                return;
            }
            std::wstring raw;
            if (root.HasKey(L"paragraphs"))
            {
                auto paragraphs = root.GetNamedArray(L"paragraphs");
                for (uint32_t i = 0; i < paragraphs.Size(); ++i)
                {
                    if (i > 0) raw.push_back(L'\n');
                    raw += std::wstring(paragraphs.GetAt(i).GetObject().GetNamedString(L"text", L"").c_str());
                }
            }
            else if (root.HasKey(L"sheets"))
            {
                bool firstLine = true;
                for (auto const& sheetValue : root.GetNamedArray(L"sheets"))
                {
                    auto sheet = sheetValue.GetObject();
                    if (!sheet.HasKey(L"rows")) continue;
                    for (auto const& rowValue : sheet.GetNamedArray(L"rows"))
                    {
                        if (!firstLine) raw.push_back(L'\n');
                        firstLine = false;
                        auto row = rowValue.GetArray();
                        for (uint32_t c = 0; c < row.Size(); ++c)
                        {
                            if (c > 0) raw.push_back(L'\t');
                            raw += row.GetAt(c).GetString();
                        }
                    }
                }
            }
            s->officeRawText = std::move(raw);
        }
        catch (...) {}
    }

    void MainPage::RebuildOfficeView(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        if (s->kind == TabKind::Word)
        {
            s->view = BuildWordView(s);
        }
        else if (s->kind == TabKind::Workbook)
        {
            s->view = BuildWorkbookView(s);
            RenderWorkbookSheet(s);
        }
        else
        {
            return;
        }
        if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
    }

    winrt::fire_and_forget MainPage::ExitOfficeEditingAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->officeEditing) co_return;
        if (s->officeEditBox) s->officeRawText = NormalizeEditorNewlines(s->officeEditBox.Text());
        if (s->officeDirty)
        {
            ContentDialog dlg;
            dlg.Title(box_value(L"放弃未保存修改？"));
            dlg.PrimaryButtonText(L"退出编辑");
            dlg.CloseButtonText(L"继续编辑");
            dlg.DefaultButton(ContentDialogButton::Primary);
            dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
            TextBlock body;
            body.TextWrapping(TextWrapping::Wrap);
            body.Text(L"退出编辑会丢弃尚未保存的修改，原文件不会被改动。");
            dlg.Content(body);
            auto result = co_await dlg.ShowAsync();
            if (result != ContentDialogResult::Primary) co_return;
        }
        if (m_tabs.find(s->id) == m_tabs.end()) co_return;
        s->officeEditing = false;
        s->officeDirty = false;
        s->officeEditBox = nullptr;
        s->officeRawText.clear();
        EnsureOfficeRawText(s);
        RebuildOfficeView(s);
        ShowToast(L"已退出编辑，未保存的修改已丢弃");
    }

    winrt::fire_and_forget MainPage::SaveOfficeSessionAsync(std::shared_ptr<TabSession> s, bool saveAs)
    {
        auto lifetime = get_strong();
        if (!s || (s->kind != TabKind::Word && s->kind != TabKind::Workbook)) co_return;
        auto dispatcher = Dispatcher();
        if (!s->officeEditing)
        {
            ShowToast(L"请先进入编辑模式再保存");
            co_return;
        }
        if (s->officeEditBox) s->officeRawText = NormalizeEditorNewlines(s->officeEditBox.Text());
        if (s->officeSigned) saveAs = true;
        if (!s->file)
        {
            ShowToast(L"当前 Office 文档没有可回写的源文件，请使用另存为");
            co_return;
        }

        StorageFile target{ nullptr };
        if (!saveAs) target = s->file;
        try
        {
            if (saveAs)
            {
                FileSavePicker picker;
                picker.SuggestedFileName(s->title);
                std::wstring ext = asako::DocumentTypes::LowerExt(s->title);
                if (ext.empty()) ext = s->kind == TabKind::Word ? L"docx" : L"xlsx";
                picker.FileTypeChoices().Insert(L"当前格式",
                    winrt::single_threaded_vector<hstring>({ hstring(L"." + ext) }));
                target = co_await picker.PickSaveFileAsync();
                if (!target) co_return;
            }

            auto sourceFile = s->file;
            auto srcBuf = co_await FileIO::ReadBufferAsync(sourceFile);
            std::vector<uint8_t> sourceBytes(srcBuf.Length());
            if (!sourceBytes.empty())
            {
                auto reader = DataReader::FromBuffer(srcBuf);
                reader.ReadBytes(sourceBytes);
            }
            if (sourceBytes.size() != s->officeBaseSize ||
                Fnv1a64(sourceBytes.data(), sourceBytes.size()) != s->officeBaseHash)
            {
                ShowToast(L"源 Office 文档已在外部修改；为避免混合内容，请重新打开后再编辑保存");
                co_return;
            }

            std::wstring targetPath(target.Path());
            bool sameTarget = ToLowerWide(targetPath) == ToLowerWide(s->path);
            if (s->officeSigned && sameTarget)
            {
                ShowToast(L"签名文档不能原地覆盖，请选择新的文件名保存副本");
                co_return;
            }

            std::string ext = WideToUtf8Str(asako::DocumentTypes::LowerExt(std::wstring(target.Name())));
            std::wstring editedText = s->officeRawText;
            asako::FfiBytesResult saved;
            std::pair<bool, std::string> reopened{ false, {} };
            co_await winrt::resume_background();
            saved = asako::RustFfi::Instance().SaveOfficeBytes(sourceBytes, ext, WideToUtf8Str(editedText));
            if (saved.ok) reopened = asako::RustFfi::Instance().OpenOfficeJson(saved.bytes, ext);
            co_await winrt::resume_foreground(dispatcher);

            if (!saved.ok)
            {
                ShowToast(winrt::hstring(L"Office 保存失败：" + Utf8ToWideStr(saved.error)));
                co_return;
            }
            if (!reopened.first)
            {
                ShowToast(winrt::hstring(L"Office 保存回读失败，文件未写入：" + Utf8ToWideStr(reopened.second)));
                co_return;
            }

            // Check the source once more before committing, so an external edit
            // during our background round-trip cannot be silently overwritten.
            auto verifyBuf = co_await FileIO::ReadBufferAsync(sourceFile);
            std::vector<uint8_t> verifyBytes(verifyBuf.Length());
            if (!verifyBytes.empty())
            {
                auto reader = DataReader::FromBuffer(verifyBuf);
                reader.ReadBytes(verifyBytes);
            }
            if (verifyBytes.size() != s->officeBaseSize ||
                Fnv1a64(verifyBytes.data(), verifyBytes.size()) != s->officeBaseHash)
            {
                ShowToast(L"保存期间源文档发生外部修改，已取消写入；请重新打开后再试");
                co_return;
            }

            // Write to a temporary file and replace the target as a single step.
            // If the provider does not support MoveAndReplace, fall back to a
            // validated direct write (the OOXML package was already re-read).
            auto local = ApplicationData::Current().LocalFolder();
            auto tempFile = co_await local.CreateFileAsync(
                L"office_save_" + std::to_wstring(s->id) + L".tmp",
                CreationCollisionOption::ReplaceExisting);
            co_await FileIO::WriteBytesAsync(tempFile, winrt::array_view<const uint8_t>(saved.bytes));
            bool moved = false;
            try
            {
                co_await tempFile.MoveAndReplaceAsync(target);
                moved = true;
            }
            catch (...) {}
            if (!moved)
            {
                co_await FileIO::WriteBytesAsync(target, winrt::array_view<const uint8_t>(saved.bytes));
            }

            s->file = target;
            s->title = std::wstring(target.Name());
            s->path = std::wstring(target.Path());
            s->officeBaseHash = Fnv1a64(saved.bytes.data(), saved.bytes.size());
            s->officeBaseSize = saved.bytes.size();
            s->officeSigned = false;
            s->officeDirty = false;
            s->officeEditBox = nullptr;
            s->docJsonWide = Utf8ToWideStr(reopened.second);
            try
            {
                auto root = JsonObject::Parse(s->docJsonWide);
                s->officeRawText = std::wstring(root.GetNamedString(L"text", winrt::hstring(editedText)).c_str());
            }
            catch (...)
            {
                s->officeRawText = editedText;
            }
            UpdateTabHeader(s);
            AddRecentFile(target, asako::DocumentTypes::Classify(s->title));
            RebuildOfficeView(s);
            ShowToast(L"已保存：" + hstring(s->title));
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"Office 保存失败：" + ex.message());
        }
        catch (std::exception const& ex)
        {
            ShowToast(winrt::hstring(L"Office 保存失败：" + Utf8ToWideStr(ex.what())));
        }
        catch (...)
        {
            ShowToast(L"Office 保存失败（未知错误）");
        }
    }

    FrameworkElement MainPage::BuildEbookView(std::shared_ptr<TabSession> const& s)
    {
        s->immersiveTopBars.clear();
        s->immersiveBottomBars.clear();
        s->hostHidTopBars = false;
        s->hostHidBottomBars = false;
        if (!s->bottomBarFoldInitialized)
        {
            s->bottomBarFolded = asako::AppPreferences::EbookHudFolded();
            s->bottomBarFoldInitialized = true;
        }
        s->readingBottomBar = nullptr;
        s->bottomPageButton = nullptr;
        s->bottomPageInfoText = nullptr;
        s->bottomPageInput = nullptr;
        s->bottomBarLockButton = nullptr;
        s->bottomBarFoldButton = nullptr;
        s->bottomBarExpandHandle = nullptr;
        s->topPagePrevButton = nullptr;
        s->topPageButton = nullptr;
        s->topPageText = nullptr;
        s->topPageInput = nullptr;
        s->topPageNextButton = nullptr;
        s->topBarFoldButton = nullptr;
        const auto readingPalette = asako::BuildReadingPalette(m_palette, s->readingPaper);
        Grid layout;
        RowDefinition r0; r0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r1; r1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        RowDefinition r2; r2.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        layout.RowDefinitions().Append(r0);
        layout.RowDefinitions().Append(r1);
        layout.RowDefinitions().Append(r2);

        Border toolbar;
        toolbar.Background(asako::ThemeManager::Brush(m_palette.surface));
        toolbar.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        toolbar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        toolbar.Padding(ThicknessHelper::FromLengths(10, 5, 10, 5));

        ScrollViewer barScroll;
        barScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        barScroll.VerticalScrollBarVisibility(ScrollBarVisibility::Disabled);
        StackPanel bar;
        bar.Orientation(Orientation::Horizontal);
        bar.Spacing(6);

        std::weak_ptr<TabSession> ws = s;
        auto prevBtn = MakeToolbarButton(L"\uE76B", L"上一章", L"上一章", m_palette);
        prevBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || s->ebookChapterIndex <= 0) return;
            s->ebookChapterIndex--;
            RenderEbookChapter(s);
        });
        auto nextBtn = MakeToolbarButton(L"\uE76C", L"下一章", L"下一章", m_palette);
        nextBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            s->ebookChapterIndex++;
            RenderEbookChapter(s);
        });
        const std::wstring paperLabel = std::wstring(L"纸面：") + s->readingPaper.name;
        auto paperBtn = MakeToolbarButton(L"\uE790", paperLabel.c_str(),
            L"选择电子书纸面颜色预设（内置或自定义）；只影响阅读内容，不修改书籍文件", m_palette);
        paperBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            MenuFlyout fly;
            for (const auto& info : asako::AppPreferences::AllPaperPresets())
            {
                ToggleMenuFlyoutItem item;
                item.Text(winrt::hstring(info.name));
                item.IsChecked(s->readingPaper.id == info.id);
                item.Click([this, ws, info](IInspectable const&, RoutedEventArgs const&)
                {
                    auto live = ws.lock();
                    if (!live) return;
                    live->readingPaper = asako::MakePaperStyle(info);
                    live->view = BuildEbookView(live);
                    if (GetActiveSession() == live) TabContentPresenter().Content(live->view);
                    RenderEbookChapter(live);
                });
                fly.Items().Append(item);
            }
            fly.ShowAt(anchor);
        });

        ComboBox tocBox;
        tocBox.MinWidth(180);
        tocBox.MaxWidth(300);
        int chapCount = 0;
        if (s->ebookChapters)
        {
            chapCount = static_cast<int>(s->ebookChapters->size());
            for (const auto& ch : *s->ebookChapters)
            {
                const std::wstring title = ch.title.empty() ? std::wstring(L"章节") : ch.title;
                tocBox.Items().Append(box_value(winrt::hstring(title)));
            }
        }
        if (chapCount > 0)
        {
            s->ebookChapterIndex = std::clamp(s->ebookChapterIndex, 0, chapCount - 1);
            tocBox.SelectedIndex(s->ebookChapterIndex);
        }
        tocBox.SelectionChanged([this, ws](IInspectable const& sender, SelectionChangedEventArgs const&)
        {
            auto s = ws.lock();
            auto cb = sender.try_as<ComboBox>();
            if (!s || !cb || s->ebookSuppressTocChange || cb.SelectedIndex() < 0) return;
            s->ebookChapterIndex = cb.SelectedIndex();
            RenderEbookChapter(s);
        });
        s->ebookTocBox = tocBox;

        // Full-book search bar
        Border sep1;
        sep1.Width(1);
        sep1.Height(18);
        sep1.Background(asako::ThemeManager::Brush(m_palette.line));
        sep1.Margin(ThicknessHelper::FromLengths(4, 0, 4, 0));

        TextBox searchBox;
        searchBox.PlaceholderText(L"全书查找 (Ctrl+F)");
        searchBox.Width(185);
        searchBox.Text(s->ebookSearchQuery);
        searchBox.KeyDown([this, ws](IInspectable const& sender, KeyRoutedEventArgs const& e)
        {
            if (e.Key() == VirtualKey::Enter)
            {
                auto s = ws.lock();
                auto tb = sender.try_as<TextBox>();
                if (!s || !tb) return;
                std::wstring q(tb.Text());
                if (!q.empty() && q == s->ebookSearchQuery && !s->ebookSearchHits.empty())
                {
                    int next = (s->ebookSearchHitIndex + 1) % static_cast<int>(s->ebookSearchHits.size());
                    JumpToEbookSearchHit(s, next);
                }
                else
                {
                    RunEbookSearch(s, q, true);
                }
                e.Handled(true);
            }
        });
        s->ebookSearchBox = searchBox;

        auto findBtn = MakeToolbarButton(L"\uE721", L"查找", L"全书检索（Enter 跳下一处）", m_palette);
        findBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || !s->ebookSearchBox) return;
            RunEbookSearch(s, std::wstring(s->ebookSearchBox.Text()), true);
        });

        auto prevHitBtn = MakeToolbarButton(L"\uE74A", L"", L"上一处命中 (Shift+F3)", m_palette);
        prevHitBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || s->ebookSearchHits.empty()) return;
            int n = static_cast<int>(s->ebookSearchHits.size());
            int prev = ((s->ebookSearchHitIndex <= 0 ? n : s->ebookSearchHitIndex) - 1) % n;
            JumpToEbookSearchHit(s, prev);
        });

        auto nextHitBtn = MakeToolbarButton(L"\uE74B", L"", L"下一处命中 (F3)", m_palette);
        nextHitBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || s->ebookSearchHits.empty()) return;
            int n = static_cast<int>(s->ebookSearchHits.size());
            int next = (s->ebookSearchHitIndex + 1) % n;
            JumpToEbookSearchHit(s, next);
        });

        auto hitsListBtn = MakeToolbarButton(L"\uE8FD", L"命中", L"展开全书检索结果列表", m_palette);
        hitsListBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            MenuFlyout fly;
            if (s->ebookSearchHits.empty())
            {
                MenuFlyoutItem empty;
                empty.Text(s->ebookSearchQuery.empty() ? L"输入关键词后按 Enter 开始全书查找" : L"全书未找到匹配项");
                empty.IsEnabled(false);
                fly.Items().Append(empty);
            }
            else
            {
                size_t cap = std::min<size_t>(s->ebookSearchHits.size(), 40);
                for (size_t i = 0; i < cap; ++i)
                {
                    auto const& h = s->ebookSearchHits[i];
                    MenuFlyoutItem mi;
                    mi.Text(L"[" + h.chapterTitle + L"]  " + h.snippet);
                    mi.Click([this, ws, idx = static_cast<int>(i)](IInspectable const&, RoutedEventArgs const&)
                    {
                        if (auto inner = ws.lock()) JumpToEbookSearchHit(inner, idx);
                    });
                    fly.Items().Append(mi);
                }
            }
            fly.ShowAt(anchor);
        });
        s->ebookHitsListBtn = hitsListBtn;

        auto clearFindBtn = MakeToolbarButton(L"\uE711", L"", L"清除查找高亮", m_palette);
        clearFindBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->ebookSearchBox) s->ebookSearchBox.Text(L"");
            RunEbookSearch(s, L"", false);
        });

        TextBlock searchStatus;
        searchStatus.FontSize(12);
        searchStatus.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        searchStatus.VerticalAlignment(VerticalAlignment::Center);
        if (!s->ebookSearchHits.empty() && s->ebookSearchHitIndex >= 0)
        {
            wchar_t sb[48]{};
            swprintf_s(sb, L"%d / %zu", s->ebookSearchHitIndex + 1, s->ebookSearchHits.size());
            searchStatus.Text(sb);
        }
        else if (!s->ebookSearchQuery.empty())
        {
            searchStatus.Text(L"0 命中");
        }
        s->ebookSearchStatusText = searchStatus;

        Border sep2;
        sep2.Width(1);
        sep2.Height(18);
        sep2.Background(asako::ThemeManager::Brush(m_palette.line));
        sep2.Margin(ThicknessHelper::FromLengths(4, 0, 4, 0));

        auto externalBtn = MakeToolbarButton(
            L"\uE8A7",
            L"外部/Calibre",
            L"唤起系统打开方式（可选择本机已安装的 Calibre 查看器；纯 UWP 沙盒无法后台静默启动 ebook-convert.exe）",
            m_palette);
        externalBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (s && s->file) OpenFileInExternalAppAsync(s->file);
        });
        auto saveAsBtn = MakeToolbarButton(L"\uE792", L"另存为", L"另存电子书或演示文稿的原始副本 (Ctrl+Shift+S)", m_palette);
        saveAsBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) SaveTabCopyAsync(s);
        });

        bar.Children().Append(prevBtn);
        bar.Children().Append(tocBox);
        bar.Children().Append(nextBtn);
        bar.Children().Append(BuildTopPageCounter(s));
        bar.Children().Append(paperBtn);
        bar.Children().Append(sep1);
        bar.Children().Append(searchBox);
        bar.Children().Append(findBtn);
        bar.Children().Append(prevHitBtn);
        bar.Children().Append(nextHitBtn);
        bar.Children().Append(hitsListBtn);
        bar.Children().Append(clearFindBtn);
        bar.Children().Append(searchStatus);
        bar.Children().Append(sep2);
        bar.Children().Append(externalBtn);
        bar.Children().Append(saveAsBtn);
        auto annotBtn = MakeToolbarButton(L"\uE70B", L"标注", L"高亮选中的文字、添加批注、撤销重做与标注列表", m_palette);
        annotBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto live = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (live && anchor) ShowEbookAnnotationMenu(live, anchor);
        });
        bar.Children().Append(annotBtn);
        barScroll.Content(bar);
        toolbar.Child(barScroll);
        Grid::SetRow(toolbar, 0);
        layout.Children().Append(toolbar);

        Border host;
        host.Background(asako::ThemeManager::Brush(readingPalette.canvas));
        s->docHostContainer = host;
        Grid::SetRow(host, 1);
        layout.Children().Append(host);

        // 1.14 floating reading HUD: estimated pages, jump box, zoom, pin and fold.
        Border bottom;
        bottom.Background(asako::ThemeManager::Brush(m_palette.elevated));
        bottom.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        bottom.BorderThickness(ThicknessHelper::FromUniformLength(1));
        bottom.CornerRadius(CornerRadiusHelper::FromUniformRadius(12));
        bottom.Padding(ThicknessHelper::FromLengths(14, 4, 14, 4));
        bottom.Margin(ThicknessHelper::FromLengths(10, 0, 10, 8));
        bottom.HorizontalAlignment(HorizontalAlignment::Stretch);
        bottom.VerticalAlignment(VerticalAlignment::Bottom);

        Grid bottomGrid;
        ColumnDefinition bc0; bc0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition bc1; bc1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        ColumnDefinition bc2; bc2.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        bottomGrid.ColumnDefinitions().Append(bc0);
        bottomGrid.ColumnDefinitions().Append(bc1);
        bottomGrid.ColumnDefinitions().Append(bc2);

        StackPanel centerStack;
        centerStack.Orientation(Orientation::Horizontal);
        centerStack.Spacing(8);
        centerStack.VerticalAlignment(VerticalAlignment::Center);
        Grid::SetColumn(centerStack, 1);

        Button pageButton;
        pageButton.Background(asako::ThemeManager::Brush(Colors::Transparent()));
        pageButton.BorderThickness(ThicknessHelper::FromUniformLength(0));
        pageButton.Padding(ThicknessHelper::FromLengths(8, 2, 8, 2));
        pageButton.MinWidth(0);
        TextBlock pageText;
        pageText.FontSize(12.5);
        pageText.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        pageText.Text(L"‹ 1 / 约 1 ›");
        pageButton.Content(pageText);
        ToolTipService::SetToolTip(pageButton, box_value(L"点击输入页码或百分比（如 120 或 35%）；滚轮翻页"));
        pageButton.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) ShowEbookPageInput(live, true);
        });
        pageButton.PointerWheelChanged([this, ws](IInspectable const&, PointerRoutedEventArgs const& e)
        {
            auto live = ws.lock();
            if (!live) return;
            const int delta = e.GetCurrentPoint(nullptr).Properties().MouseWheelDelta();
            if (delta == 0) return;
            StepEbookPage(live, delta < 0 ? 1 : -1);
            e.Handled(true);
        });
        s->bottomPageInfoText = pageText;
        s->bottomPageButton = pageButton;
        centerStack.Children().Append(pageButton);

        TextBox pageInput;
        pageInput.Width(120);
        pageInput.FontSize(12.5);
        pageInput.Visibility(Visibility::Collapsed);
        pageInput.PlaceholderText(L"页码或 35%");
        pageInput.KeyDown([this, ws](IInspectable const& sender, KeyRoutedEventArgs const& e)
        {
            auto live = ws.lock();
            auto box = sender.try_as<TextBox>();
            if (!live || !box) return;
            if (e.Key() == VirtualKey::Enter)
            {
                CommitEbookPageInput(live, std::wstring(box.Text()));
                e.Handled(true);
            }
            else if (e.Key() == VirtualKey::Escape)
            {
                ShowEbookPageInput(live, false);
                e.Handled(true);
            }
        });
        s->bottomPageInput = pageInput;
        centerStack.Children().Append(pageInput);

        auto zoomOutBtn = MakeToolbarButton(L"\uE738", L"", L"减小电子书倍率", m_palette);
        zoomOutBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) SetEbookZoom(live, live->ebookZoom - 0.1);
        });
        centerStack.Children().Append(zoomOutBtn);

        Button zoomButton;
        zoomButton.Background(asako::ThemeManager::Brush(Colors::Transparent()));
        zoomButton.BorderThickness(ThicknessHelper::FromUniformLength(0));
        zoomButton.Padding(ThicknessHelper::FromLengths(6, 2, 6, 2));
        zoomButton.MinWidth(0);
        TextBlock zoomText;
        zoomText.FontSize(12.5);
        zoomText.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        zoomText.Text(L"100%");
        zoomButton.Content(zoomText);
        s->ebookZoomText = zoomText;
        MenuFlyout zoomFlyout;
        for (int percent : { 50, 75, 100, 125, 150, 200 })
        {
            MenuFlyoutItem item;
            item.Text(std::to_wstring(percent) + L"%");
            item.Click([this, ws, percent](IInspectable const&, RoutedEventArgs const&)
            {
                if (auto live = ws.lock()) SetEbookZoom(live, percent / 100.0);
            });
            zoomFlyout.Items().Append(item);
        }
        zoomButton.Flyout(zoomFlyout);
        zoomFlyout.Opening([this, ws](IInspectable const&, IInspectable const&)
        {
            if (auto live = ws.lock())
            {
                live->bottomBarMenuHeld = true;
                ApplyReaderBottomBarState(live);
            }
        });
        zoomFlyout.Closed([this, ws](IInspectable const&, IInspectable const&)
        {
            if (auto live = ws.lock())
            {
                live->bottomBarMenuHeld = false;
                ApplyReaderBottomBarState(live);
            }
        });
        ToolTipService::SetToolTip(zoomButton, box_value(L"常用倍率"));
        centerStack.Children().Append(zoomButton);

        auto zoomInBtn = MakeToolbarButton(L"\uE710", L"", L"增大电子书倍率", m_palette);
        zoomInBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) SetEbookZoom(live, live->ebookZoom + 0.1);
        });
        centerStack.Children().Append(zoomInBtn);
        bottomGrid.Children().Append(centerStack);

        StackPanel rightStack;
        rightStack.Orientation(Orientation::Horizontal);
        rightStack.Spacing(2);
        rightStack.HorizontalAlignment(HorizontalAlignment::Right);
        rightStack.VerticalAlignment(VerticalAlignment::Center);
        Grid::SetColumn(rightStack, 2);

        Button lockBtn = MakeToolbarButton(L"\uE72E", L"", L"", m_palette);
        s->bottomBarLockButton = lockBtn;
        UpdateReaderHudLockButton(s);
        lockBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) ToggleReaderHudPin(live);
        });
        rightStack.Children().Append(lockBtn);
        auto bottomFoldBtn = MakeToolbarButton(L"\uE70D", L"", L"收起底栏（鼠标移至底部任意位置可展开）", m_palette);
        bottomFoldBtn.Visibility(asako::AppPreferences::ShowBottomBarCollapseButton() ? Visibility::Visible : Visibility::Collapsed);
        bottomFoldBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) SetReaderBottomFolded(live, true);
        });
        s->bottomBarFoldButton = bottomFoldBtn;
        rightStack.Children().Append(bottomFoldBtn);
        bottomGrid.Children().Append(rightStack);

        bottom.Child(bottomGrid);
        Grid::SetRow(bottom, 1);
        Canvas::SetZIndex(bottom, 20);
        layout.Children().Append(bottom);
        s->readingBottomBar = bottom;
        s->immersiveBottomBars.push_back(bottom);

        // Independent jump box used while the bottom bar is folded (Ctrl+G).
        Border jumpHost;
        jumpHost.Visibility(Visibility::Collapsed);
        jumpHost.Background(asako::ThemeManager::Brush(m_palette.elevated));
        jumpHost.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        jumpHost.BorderThickness(ThicknessHelper::FromUniformLength(1));
        jumpHost.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
        jumpHost.Padding(ThicknessHelper::FromLengths(12, 8, 12, 8));
        jumpHost.HorizontalAlignment(HorizontalAlignment::Center);
        jumpHost.VerticalAlignment(VerticalAlignment::Bottom);
        jumpHost.Margin(ThicknessHelper::FromLengths(0, 0, 0, 40));
        StackPanel jumpStack;
        jumpStack.Orientation(Orientation::Horizontal);
        jumpStack.Spacing(8);
        TextBlock jumpLabel;
        jumpLabel.Text(L"跳页");
        jumpLabel.FontSize(12.5);
        jumpLabel.VerticalAlignment(VerticalAlignment::Center);
        jumpLabel.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        TextBox jumpInput;
        jumpInput.Width(140);
        jumpInput.FontSize(12.5);
        jumpInput.PlaceholderText(L"页码或 35%");
        jumpInput.KeyDown([this, ws](IInspectable const& sender, KeyRoutedEventArgs const& e)
        {
            auto live = ws.lock();
            auto box = sender.try_as<TextBox>();
            if (!live || !box) return;
            if (e.Key() == VirtualKey::Enter)
            {
                CommitEbookPageInput(live, std::wstring(box.Text()));
                e.Handled(true);
            }
            else if (e.Key() == VirtualKey::Escape)
            {
                ShowEbookPageInput(live, false);
                e.Handled(true);
            }
        });
        TextBlock jumpHint;
        jumpHint.Text(L"Enter 跳转 · Esc 取消");
        jumpHint.FontSize(11.5);
        jumpHint.VerticalAlignment(VerticalAlignment::Center);
        jumpHint.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        jumpStack.Children().Append(jumpLabel);
        jumpStack.Children().Append(jumpInput);
        jumpStack.Children().Append(jumpHint);
        jumpHost.Child(jumpStack);
        Canvas::SetZIndex(jumpHost, 30);
        Grid::SetRow(jumpHost, 1);
        layout.Children().Append(jumpHost);
        s->ebookJumpHost = jumpHost;
        s->ebookJumpInput = jumpInput;

        Button expandHandle;
        expandHandle.Visibility(Visibility::Collapsed);
        expandHandle.Width(68);
        expandHandle.Height(26);
        expandHandle.MinWidth(0);
        expandHandle.MinHeight(0);
        expandHandle.Padding(ThicknessHelper::FromUniformLength(0));
        expandHandle.Background(asako::ThemeManager::Brush(m_palette.elevated));
        expandHandle.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        expandHandle.BorderThickness(ThicknessHelper::FromUniformLength(1));
        expandHandle.CornerRadius(CornerRadiusHelper::FromUniformRadius(13));
        expandHandle.HorizontalAlignment(HorizontalAlignment::Center);
        expandHandle.VerticalAlignment(VerticalAlignment::Bottom);
        expandHandle.Margin(ThicknessHelper::FromLengths(0, 0, 0, 6));
        FontIcon expandIcon;
        expandIcon.Glyph(L"\uE70E");
        expandIcon.FontSize(15);
        expandIcon.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        expandHandle.Content(expandIcon);
        Canvas::SetZIndex(expandHandle, 29);
        ToolTipService::SetToolTip(expandHandle, box_value(L"展开底栏"));
        expandHandle.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) SetReaderBottomFolded(live, false);
        });
        Grid::SetRow(expandHandle, 1);
        layout.Children().Append(expandHandle);
        s->bottomBarExpandHandle = expandHandle;

        auto immersiveBtn = MakeToolbarButton(L"", L"沉浸", L"沉浸全屏 (Ctrl+Shift+F11)", m_palette);
        immersiveBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { ToggleImmersiveFullscreen(); });
        bar.Children().Append(immersiveBtn);
        auto foldBtn = MakeToolbarButton(L"\uE70E", L"", L"收起顶部工具栏（鼠标移至标题栏正下方即可展开）", m_palette);
        foldBtn.Visibility(asako::AppPreferences::ShowToolbarCollapseButton() ? Visibility::Visible : Visibility::Collapsed);
        foldBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { SetDocumentToolbarFolded(true); });
        s->topBarFoldButton = foldBtn;
        bar.Children().Append(foldBtn);
        s->immersiveTopBars.push_back(toolbar);
        ApplyImmersiveBarsAndOverlays();
        return layout;
    }

    void MainPage::RenderEbookChapter(std::shared_ptr<TabSession> const& s, bool focusCurrentHit, size_t jumpOffset)
    {
        if (!s || !s->docHostContainer) return;
        s->pluginSelectionCache.clear();
        const auto readingPalette = asako::BuildReadingPalette(m_palette, s->readingPaper);
        ScrollViewer scroller;
        scroller.Background(asako::ThemeManager::Brush(readingPalette.canvas));
        scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        s->ebookScroller = scroller;
        std::weak_ptr<TabSession> wsScroll = s;
        scroller.ViewChanged([weak = get_weak(), wsScroll](IInspectable const&, ScrollViewerViewChangedEventArgs const&)
        {
            auto self = weak.get();
            auto live = wsScroll.lock();
            if (self && live) self->UpdateEbookBottomBar(live);
        });
        FrameworkElement focusTarget{ nullptr };
        try
        {
            if (!s->ebookChapters || s->ebookChapters->empty()) return;
            int idx = std::clamp(s->ebookChapterIndex, 0, static_cast<int>(s->ebookChapters->size()) - 1);
            s->ebookChapterIndex = idx;
            if (s->ebookTocBox && s->ebookTocBox.SelectedIndex() != idx)
            {
                s->ebookSuppressTocChange = true;
                s->ebookTocBox.SelectedIndex(idx);
                s->ebookSuppressTocChange = false;
            }
            const auto& chapter = (*s->ebookChapters)[static_cast<size_t>(idx)];
            std::wstring prefix = L"# " + chapter.title + L"\n\n";
            std::wstring md = prefix + chapter.text;

            asako::MarkdownRenderOptions opts{};
            opts.fontScale = m_uiScale * std::clamp(s->ebookZoom, 0.5, 3.0);
            opts.fonts = m_fonts;
            opts.highlightQuery = s->ebookSearchQuery;
            size_t focusOffset = static_cast<size_t>(-1);
            if (jumpOffset != static_cast<size_t>(-1))
            {
                // 1.13 estimated-page jump: focus the block that owns the offset.
                focusOffset = prefix.size() + std::min(jumpOffset, chapter.text.size());
                opts.onFocusSource = [&focusTarget](FrameworkElement const& element)
                {
                    focusTarget = element;
                };
            }
            else if (focusCurrentHit && s->ebookSearchHitIndex >= 0 &&
                s->ebookSearchHitIndex < static_cast<int>(s->ebookSearchHits.size()))
            {
                const auto& hit = s->ebookSearchHits[static_cast<size_t>(s->ebookSearchHitIndex)];
                if (hit.chapterIndex == idx && hit.offset < chapter.text.size())
                {
                    focusOffset = prefix.size() + hit.offset;
                    opts.onFocusSource = [&focusTarget](FrameworkElement const& element)
                    {
                        focusTarget = element;
                    };
                }
            }
            opts.focusSourceOffset = focusOffset;
            if (!s->ebookBytes.empty())
            {
                std::weak_ptr<TabSession> ws = s;
                opts.imageResolver = [ws](std::wstring_view uri) -> std::optional<std::vector<uint8_t>>
                {
                    auto locked = ws.lock();
                    if (!locked || locked->ebookBytes.empty()) return std::nullopt;
                    return asako::RustFfi::Instance().ExtractEbookAsset(locked->ebookBytes, WideToUtf8Str(uri));
                };
            }
            auto content = asako::MarkdownRenderer::BuildViewEx(md, readingPalette, opts);
            scroller.Content(content);
            WireEbookAnnotations(s, content);
        }
        catch (...) {}
        s->docHostContainer.Child(scroller);
        if (focusTarget)
        {
            try
            {
                // Mark the block that owns the current search hit so it stays
                // distinguishable from every other highlighted occurrence.
                if (auto rtb = focusTarget.try_as<RichTextBlock>())
                {
                    const int32_t length = rtb.ContentEnd().Offset() - rtb.ContentStart().Offset();
                    if (length > 0)
                    {
                        winrt::Windows::UI::Xaml::Documents::TextRange range;
                        range.StartIndex = 0;
                        range.Length = length;
                        winrt::Windows::UI::Xaml::Documents::TextHighlighter highlighter;
                        highlighter.Background(asako::ThemeManager::Brush(readingPalette.soft));
                        highlighter.Ranges().Append(range);
                        rtb.TextHighlighters().Append(highlighter);
                    }
                }
                else if (auto border = focusTarget.try_as<Border>())
                {
                    const auto thickness = border.BorderThickness();
                    if (thickness.Left > 0 || thickness.Top > 0 ||
                        thickness.Right > 0 || thickness.Bottom > 0)
                    {
                        border.BorderBrush(asako::ThemeManager::Brush(readingPalette.accent));
                    }
                    else
                    {
                        border.Background(asako::ThemeManager::Brush(readingPalette.accent));
                    }
                }
                else if (auto grid = focusTarget.try_as<Grid>())
                {
                    grid.Background(asako::ThemeManager::Brush(readingPalette.soft));
                }
                else if (auto text = focusTarget.try_as<TextBlock>())
                {
                    text.Foreground(asako::ThemeManager::Brush(readingPalette.accent));
                }
            }
            catch (...) {}
            try
            {
                s->docHostContainer.UpdateLayout();
                BringIntoViewOptions bringOptions;
                bringOptions.VerticalAlignmentRatio(0.25);
                bringOptions.AnimationDesired(false);
                focusTarget.StartBringIntoView(bringOptions);
            }
            catch (...) {}
        }
        // Applied after the search-focus emphasis so annotation colors stay visible.
        ApplyEbookAnnotations(s);
        EnsureEbookPageIndex(s);
        UpdateEbookBottomBar(s);
    }

    void MainPage::EnsureEbookPageIndex(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->ebookChapters) return;
        const auto& chapters = *s->ebookChapters;
        if (s->ebookPagesBefore.size() == chapters.size() && s->ebookTotalPages > 0) return;
        s->ebookPagesBefore.assign(chapters.size(), 0);
        uint32_t pages = 0;
        for (size_t i = 0; i < chapters.size(); ++i)
        {
            s->ebookPagesBefore[i] = pages;
            const size_t chars = chapters[i].text.size();
            // About 600 body characters per estimated page, stable across font
            // size and window size, exactly like the desktop index.
            pages += static_cast<uint32_t>(std::max<size_t>(1, (chars + 599) / 600));
        }
        s->ebookTotalPages = std::max<uint32_t>(1, pages);
    }

    uint32_t MainPage::CurrentEbookPage(std::shared_ptr<TabSession> const& s) const
    {
        if (!s || !s->ebookChapters || s->ebookChapters->empty()) return 1;
        const size_t idx = std::min(static_cast<size_t>(std::max(s->ebookChapterIndex, 0)), s->ebookChapters->size() - 1);
        const uint32_t before = idx < s->ebookPagesBefore.size() ? s->ebookPagesBefore[idx] : 0;
        const size_t chars = (*s->ebookChapters)[idx].text.size();
        const uint32_t chapterPages = static_cast<uint32_t>(std::max<size_t>(1, (chars + 599) / 600));
        double fraction = 0.0;
        if (s->ebookScroller && s->ebookScroller.ScrollableHeight() > 0.0)
        {
            fraction = std::clamp(s->ebookScroller.VerticalOffset() / s->ebookScroller.ScrollableHeight(), 0.0, 1.0);
        }
        const uint32_t within = static_cast<uint32_t>(std::min<double>(chapterPages - 1, std::floor(fraction * chapterPages)));
        return before + within + 1;
    }

    void MainPage::JumpToEbookPage(std::shared_ptr<TabSession> const& s, uint32_t page)
    {
        if (!s || !s->ebookChapters || s->ebookChapters->empty()) return;
        EnsureEbookPageIndex(s);
        const uint32_t total = std::max<uint32_t>(1, s->ebookTotalPages);
        page = std::clamp(page, 1u, total);
        size_t idx = 0;
        for (size_t i = 0; i < s->ebookPagesBefore.size(); ++i)
        {
            if (s->ebookPagesBefore[i] < page) idx = i;
            else break;
        }
        const uint32_t before = s->ebookPagesBefore[idx];
        const auto& chapter = (*s->ebookChapters)[idx];
        const size_t chars = chapter.text.size();
        const uint32_t chapterPages = static_cast<uint32_t>(std::max<size_t>(1, (chars + 599) / 600));
        const uint32_t within = page - 1 - before;
        const double ratio = chapterPages > 0 ? static_cast<double>(within) / chapterPages : 0.0;
        const size_t offset = static_cast<size_t>(std::min<double>(static_cast<double>(chars), std::floor(ratio * chars)));
        s->ebookChapterIndex = static_cast<int>(idx);
        RenderEbookChapter(s, false, offset);
    }

    void MainPage::StepEbookPage(std::shared_ptr<TabSession> const& s, int delta)
    {
        if (!s) return;
        EnsureEbookPageIndex(s);
        const uint32_t current = CurrentEbookPage(s);
        const uint32_t total = std::max<uint32_t>(1, s->ebookTotalPages);
        const int64_t next = static_cast<int64_t>(current) + delta;
        JumpToEbookPage(s, static_cast<uint32_t>(std::clamp<int64_t>(next, 1, total)));
    }

    void MainPage::UpdateEbookBottomBar(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        EnsureEbookPageIndex(s);
        const uint32_t current = CurrentEbookPage(s);
        const uint32_t total = std::max<uint32_t>(1, s->ebookTotalPages);
        if (s->bottomPageInfoText)
        {
            s->bottomPageInfoText.Text(L"‹ " + std::to_wstring(current) + L" / 约 " + std::to_wstring(total) + L" ›");
        }
        if (s->ebookZoomText)
        {
            s->ebookZoomText.Text(std::to_wstring(static_cast<int>(std::lround(s->ebookZoom * 100.0))) + L"%");
        }
        UpdateTopPageCounter(s);
        const int pageKey = static_cast<int>(current);
        if (s->bottomBarPulsePageKey >= 0 && s->bottomBarPulsePageKey != pageKey)
            PulseReaderBottomBar(s);
        s->bottomBarPulsePageKey = pageKey;
    }

    void MainPage::ShowEbookPageInput(std::shared_ptr<TabSession> const& s, bool show)
    {
        if (!s) return;
        if (s->topPageInput) s->topPageInput.Visibility(Visibility::Collapsed);
        UpdateTopPageCounter(s);
        // A folded bottom bar never pops back; Ctrl+G then uses the floating box.
        const bool floating = s->bottomBarFolded;
        if (s->bottomPageInput)
        {
            s->bottomPageInput.Visibility(show && !floating ? Visibility::Visible : Visibility::Collapsed);
        }
        if (s->bottomPageButton)
        {
            s->bottomPageButton.Visibility(show && !floating ? Visibility::Collapsed : Visibility::Visible);
        }
        if (s->ebookJumpHost)
        {
            s->ebookJumpHost.Visibility(show && floating ? Visibility::Visible : Visibility::Collapsed);
        }
        const bool hold = show && !floating;
        if (s->bottomBarPageHeld != hold)
        {
            s->bottomBarPageHeld = hold;
            ApplyReaderBottomBarState(s);
        }
        auto input = floating ? s->ebookJumpInput : s->bottomPageInput;
        if (!input || !show) return;
        input.Text(L"");
        try
        {
            input.Focus(FocusState::Programmatic);
            input.SelectAll();
        }
        catch (...) {}
    }

    void MainPage::CommitEbookPageInput(std::shared_ptr<TabSession> const& s, std::wstring const& text)
    {
        if (!s) return;
        if (s->topPageInput) s->topPageInput.Visibility(Visibility::Collapsed);
        ShowEbookPageInput(s, false);
        UpdateTopPageCounter(s);
        std::wstring trimmed;
        for (wchar_t c : text)
        {
            if (c == L' ' || c == L'\t') continue;
            trimmed.push_back(c);
        }
        if (trimmed.empty()) return;
        EnsureEbookPageIndex(s);
        const uint32_t total = std::max<uint32_t>(1, s->ebookTotalPages);
        bool percent = false;
        if (trimmed.back() == L'%')
        {
            percent = true;
            trimmed.pop_back();
        }
        if (trimmed.empty())
        {
            ShowToast(L"请输入页码或百分比（如 120 或 35%）");
            return;
        }
        double value = 0.0;
        try
        {
            size_t used = 0;
            value = std::stod(trimmed, &used);
            if (used != trimmed.size())
            {
                ShowToast(L"请输入页码或百分比（如 120 或 35%）");
                return;
            }
        }
        catch (...)
        {
            ShowToast(L"请输入页码或百分比（如 120 或 35%）");
            return;
        }
        if (!std::isfinite(value) || value < 0.0)
        {
            ShowToast(L"请输入页码或百分比（如 120 或 35%）");
            return;
        }
        uint32_t page = 1;
        if (percent)
        {
            const double clamped = std::clamp(value, 0.0, 100.0);
            const long target = std::lround(clamped / 100.0 * static_cast<double>(total));
            page = static_cast<uint32_t>(std::clamp(target, 1L, static_cast<long>(total)));
        }
        else
        {
            const long long target = std::llround(value);
            page = static_cast<uint32_t>(std::clamp(target, 1LL, static_cast<long long>(total)));
        }
        JumpToEbookPage(s, page);
    }

    void MainPage::SetEbookZoom(std::shared_ptr<TabSession> const& s, double zoom)
    {
        if (!s) return;
        const double next = std::clamp(zoom, 0.5, 3.0);
        if (std::abs(next - s->ebookZoom) < 0.001) return;
        s->ebookZoom = next;
        RecordEbookZoom(s);
        RenderEbookChapter(s);
    }

    void MainPage::RecordEbookZoom(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->path.empty()) return;
        if (!asako::AppPreferences::RememberFileZoom()) return;
        asako::AppPreferences::RememberFileZoom(s->path, asako::ZoomSlot::Reading, s->ebookZoom);
    }

    void MainPage::CollectEbookTextBlocks(std::shared_ptr<TabSession> const& s, Windows::UI::Xaml::DependencyObject const& node, int depth)
    {
        if (!s || !node || depth > 40) return;
        if (auto rtb = node.try_as<RichTextBlock>())
        {
            s->ebookTextBlocks.push_back(rtb);
            const int blockIndex = static_cast<int>(s->ebookTextBlocks.size()) - 1;
            std::weak_ptr<TabSession> ws = s;
            rtb.SelectionChanged([weak = get_weak(), ws, blockIndex](IInspectable const& sender, RoutedEventArgs const&)
            {
                auto self = weak.get();
                auto live = ws.lock();
                if (!self || !live) return;
                auto block = sender.try_as<RichTextBlock>();
                if (!block) return;
                const int startOffset = block.SelectionStart().Offset() - block.ContentStart().Offset();
                const int endOffset = block.SelectionEnd().Offset() - block.ContentStart().Offset();
                const int length = endOffset - startOffset;
                // Keep the last real selection: opening the annotation menu may
                // collapse the visible selection before an item is clicked.
                if (length <= 0) return;
                live->ebookSelBlock = blockIndex;
                live->ebookSelStart = std::max(0, startOffset);
                live->ebookSelLength = length;
                live->ebookSelText = std::wstring(block.SelectedText().c_str());
            });
        }
        int count = 0;
        try { count = VisualTreeHelper::GetChildrenCount(node); } catch (...) { count = 0; }
        for (int i = 0; i < count; ++i)
        {
            Windows::UI::Xaml::DependencyObject child{ nullptr };
            try { child = VisualTreeHelper::GetChild(node, i); } catch (...) {}
            if (child) CollectEbookTextBlocks(s, child, depth + 1);
        }
    }

    void MainPage::WireEbookAnnotations(std::shared_ptr<TabSession> const& s, Windows::UI::Xaml::FrameworkElement const& root)
    {
        if (!s) return;
        s->ebookTextBlocks.clear();
        s->ebookSelBlock = -1;
        s->ebookSelStart = 0;
        s->ebookSelLength = 0;
        s->ebookSelText.clear();
        if (root) CollectEbookTextBlocks(s, root, 0);
    }

    void MainPage::ApplyEbookAnnotations(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        for (auto const& a : s->ebookAnnotations)
        {
            if (a.chapterIndex != s->ebookChapterIndex) continue;
            if (a.blockIndex < 0 || a.blockIndex >= static_cast<int>(s->ebookTextBlocks.size())) continue;
            auto block = s->ebookTextBlocks[static_cast<size_t>(a.blockIndex)];
            if (!block) continue;
            const int blockLength = EbookBlockTextLength(block);
            if (blockLength <= 0) continue;
            const int start = std::clamp(a.start, 0, blockLength);
            const int length = std::min(a.length, blockLength - start);
            if (length <= 0) continue;
            try
            {
                const uint32_t argb = EbookNoteColorArgb(a.color);
                winrt::Windows::UI::Xaml::Documents::TextRange range;
                range.StartIndex = start;
                range.Length = length;
                winrt::Windows::UI::Xaml::Documents::TextHighlighter highlighter;
                highlighter.Background(SolidColorBrush(ColorHelper::FromArgb(
                    static_cast<uint8_t>((argb >> 24) & 0xFF),
                    static_cast<uint8_t>((argb >> 16) & 0xFF),
                    static_cast<uint8_t>((argb >> 8) & 0xFF),
                    static_cast<uint8_t>(argb & 0xFF))));
                highlighter.Ranges().Append(range);
                block.TextHighlighters().Append(highlighter);
            }
            catch (...) {}
        }
    }

    void MainPage::LoadEbookAnnotations(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        s->ebookAnnotations.clear();
        s->ebookUndoStack.clear();
        s->ebookRedoStack.clear();
        s->ebookNextAnnotationId = 1;
        s->ebookAnnotationsLoaded = true;
        const auto path = EbookNotesPathFor(s->path);
        if (path.empty()) return;
        try
        {
            std::ifstream input(path, std::ios::binary);
            if (!input) return;
            const std::string text((std::istreambuf_iterator<char>(input)), std::istreambuf_iterator<char>());
            if (text.empty()) return;
            auto root = JsonObject::Parse(hstring(Utf8ToWideStr(text)));
            if (!root.HasKey(L"annotations")) return;
            auto array = root.GetNamedArray(L"annotations");
            for (uint32_t i = 0; i < array.Size(); ++i)
            {
                try
                {
                    auto item = array.GetObjectAt(i);
                    EbookAnnotation a;
                    a.id = static_cast<uint64_t>(item.GetNamedNumber(L"id", 0));
                    a.chapterIndex = static_cast<int>(item.GetNamedNumber(L"chapter", 0));
                    a.blockIndex = static_cast<int>(item.GetNamedNumber(L"block", 0));
                    a.start = static_cast<int>(item.GetNamedNumber(L"start", 0));
                    a.length = static_cast<int>(item.GetNamedNumber(L"length", 0));
                    a.color = std::clamp(static_cast<int>(item.GetNamedNumber(L"color", 0)), 0, 3);
                    a.text = std::wstring(item.GetNamedString(L"text", L""));
                    a.note = std::wstring(item.GetNamedString(L"note", L""));
                    if (a.chapterIndex < 0 || a.blockIndex < 0 || a.start < 0 || a.length <= 0) continue;
                    if (a.id == 0) a.id = s->ebookNextAnnotationId;
                    s->ebookNextAnnotationId = std::max(s->ebookNextAnnotationId, a.id + 1);
                    s->ebookAnnotations.push_back(std::move(a));
                }
                catch (...) {}
            }
        }
        catch (...) {}
    }

    void MainPage::SaveEbookAnnotations(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->path.empty()) return;
        const auto path = EbookNotesPathFor(s->path);
        if (path.empty()) return;
        try
        {
            JsonArray array;
            for (auto const& a : s->ebookAnnotations)
            {
                JsonObject item;
                item.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(a.id)));
                item.Insert(L"chapter", JsonValue::CreateNumberValue(a.chapterIndex));
                item.Insert(L"block", JsonValue::CreateNumberValue(a.blockIndex));
                item.Insert(L"start", JsonValue::CreateNumberValue(a.start));
                item.Insert(L"length", JsonValue::CreateNumberValue(a.length));
                item.Insert(L"color", JsonValue::CreateNumberValue(a.color));
                item.Insert(L"text", JsonValue::CreateStringValue(hstring(a.text)));
                item.Insert(L"note", JsonValue::CreateStringValue(hstring(a.note)));
                array.Append(item);
            }
            JsonObject root;
            root.Insert(L"version", JsonValue::CreateNumberValue(1));
            root.Insert(L"path", JsonValue::CreateStringValue(hstring(s->path)));
            root.Insert(L"annotations", array);
            const std::wstring json(root.Stringify().c_str());
            const auto utf8 = WideToUtf8Str(json);
            std::ofstream output(path, std::ios::binary | std::ios::trunc);
            if (!output) return;
            output.write(utf8.data(), static_cast<std::streamsize>(utf8.size()));
        }
        catch (...) {}
    }

    void MainPage::RenameEbookAnnotations(std::wstring const& oldPath, std::wstring const& newPath)
    {
        if (oldPath.empty() || newPath.empty() || oldPath == newPath) return;
        const auto oldFile = EbookNotesPathFor(oldPath);
        const auto newFile = EbookNotesPathFor(newPath);
        if (oldFile.empty() || newFile.empty() || oldFile == newFile) return;
        try
        {
            std::ifstream input(oldFile, std::ios::binary);
            if (!input) return;
            const std::string text((std::istreambuf_iterator<char>(input)), std::istreambuf_iterator<char>());
            input.close();
            if (text.empty()) return;
            auto root = JsonObject::Parse(hstring(Utf8ToWideStr(text)));
            root.Insert(L"path", JsonValue::CreateStringValue(hstring(newPath)));
            const auto utf8 = WideToUtf8Str(std::wstring(root.Stringify().c_str()));
            std::ofstream output(newFile, std::ios::binary | std::ios::trunc);
            if (!output) return;
            output.write(utf8.data(), static_cast<std::streamsize>(utf8.size()));
            output.close();
            ::DeleteFileW(oldFile.c_str());
        }
        catch (...) {}
    }

    void MainPage::CommitEbookAnnotationChange(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        SaveEbookAnnotations(s);
        const double offset = s->ebookScroller ? s->ebookScroller.VerticalOffset() : 0.0;
        RenderEbookChapter(s, false);
        if (offset > 0.0 && s->ebookScroller)
        {
            auto scroller = s->ebookScroller;
            const double target = offset;
            try
            {
                Dispatcher().RunAsync(CoreDispatcherPriority::Low, [scroller, target]()
                {
                    try
                    {
                        scroller.UpdateLayout();
                        scroller.ChangeView(nullptr, std::min(target, scroller.ScrollableHeight()), nullptr, true);
                    }
                    catch (...) {}
                });
            }
            catch (...) {}
        }
    }

    void MainPage::UndoEbookAnnotation(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        if (s->ebookUndoStack.empty())
        {
            ShowToast(L"没有可撤销的标注");
            return;
        }
        s->ebookRedoStack.push_back(s->ebookAnnotations);
        s->ebookAnnotations = std::move(s->ebookUndoStack.back());
        s->ebookUndoStack.pop_back();
        CommitEbookAnnotationChange(s);
    }

    void MainPage::RedoEbookAnnotation(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        if (s->ebookRedoStack.empty())
        {
            ShowToast(L"没有可重做的标注");
            return;
        }
        s->ebookUndoStack.push_back(s->ebookAnnotations);
        s->ebookAnnotations = std::move(s->ebookRedoStack.back());
        s->ebookRedoStack.pop_back();
        CommitEbookAnnotationChange(s);
    }

    int MainPage::FindEbookAnnotationAtSelection(std::shared_ptr<TabSession> const& s) const
    {
        if (!s || s->ebookSelBlock < 0 || s->ebookSelLength <= 0) return -1;
        const int selStart = s->ebookSelStart;
        const int selEnd = selStart + s->ebookSelLength;
        for (int i = static_cast<int>(s->ebookAnnotations.size()) - 1; i >= 0; --i)
        {
            auto const& a = s->ebookAnnotations[static_cast<size_t>(i)];
            if (a.chapterIndex != s->ebookChapterIndex || a.blockIndex != s->ebookSelBlock) continue;
            if (selStart < a.start + a.length && a.start < selEnd) return i;
        }
        return -1;
    }

    void MainPage::AddEbookHighlight(std::shared_ptr<TabSession> const& s, int color)
    {
        if (!s) return;
        if (s->ebookSelBlock < 0 || s->ebookSelLength <= 0)
        {
            ShowToast(L"请先在正文中选中要标注的文字");
            return;
        }
        color = std::clamp(color, 0, 3);
        const int existing = FindEbookAnnotationAtSelection(s);
        if (existing >= 0)
        {
            auto& a = s->ebookAnnotations[static_cast<size_t>(existing)];
            if (a.color == color) return;
            PushEbookAnnotationUndo(*s);
            a.color = color;
            CommitEbookAnnotationChange(s);
            return;
        }
        PushEbookAnnotationUndo(*s);
        EbookAnnotation a;
        a.id = s->ebookNextAnnotationId++;
        a.chapterIndex = s->ebookChapterIndex;
        a.blockIndex = s->ebookSelBlock;
        a.start = s->ebookSelStart;
        a.length = s->ebookSelLength;
        a.color = color;
        a.text = s->ebookSelText;
        s->ebookAnnotations.push_back(std::move(a));
        CommitEbookAnnotationChange(s);
    }

    winrt::fire_and_forget MainPage::EditEbookNoteAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s) co_return;
        const int existing = FindEbookAnnotationAtSelection(s);
        if (existing < 0 && (s->ebookSelLength <= 0 || s->ebookSelBlock < 0))
        {
            ShowToast(L"请先在正文中选中要批注的文字");
            co_return;
        }
        std::wstring initial;
        if (existing >= 0) initial = s->ebookAnnotations[static_cast<size_t>(existing)].note;
        ContentDialog dlg;
        dlg.Title(box_value(L"电子书批注"));
        dlg.PrimaryButtonText(L"保存批注");
        dlg.CloseButtonText(L"取消");
        dlg.DefaultButton(ContentDialogButton::Primary);
        dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
        TextBox box;
        box.AcceptsReturn(true);
        box.TextWrapping(TextWrapping::Wrap);
        box.Height(120);
        box.Text(hstring(initial));
        box.PlaceholderText(L"输入批注内容");
        dlg.Content(box);
        dlg.Opened([box](ContentDialog const&, ContentDialogOpenedEventArgs const&) mutable
        {
            try
            {
                box.Focus(FocusState::Programmatic);
                box.SelectAll();
            }
            catch (...) {}
        });
        ContentDialogResult result = ContentDialogResult::None;
        try
        {
            result = co_await dlg.ShowAsync();
        }
        catch (...)
        {
            co_return;
        }
        if (result != ContentDialogResult::Primary) co_return;
        if (m_tabs.find(s->id) == m_tabs.end()) co_return;
        const std::wstring note(box.Text().c_str());
        PushEbookAnnotationUndo(*s);
        if (existing >= 0)
        {
            s->ebookAnnotations[static_cast<size_t>(existing)].note = note;
        }
        else
        {
            EbookAnnotation a;
            a.id = s->ebookNextAnnotationId++;
            a.chapterIndex = s->ebookChapterIndex;
            a.blockIndex = s->ebookSelBlock;
            a.start = s->ebookSelStart;
            a.length = s->ebookSelLength;
            a.color = 0;
            a.text = s->ebookSelText;
            a.note = note;
            s->ebookAnnotations.push_back(std::move(a));
        }
        CommitEbookAnnotationChange(s);
    }

    void MainPage::RemoveEbookAnnotation(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        const int existing = FindEbookAnnotationAtSelection(s);
        if (existing < 0)
        {
            ShowToast(L"请先选中已标注的文字");
            return;
        }
        PushEbookAnnotationUndo(*s);
        s->ebookAnnotations.erase(s->ebookAnnotations.begin() + existing);
        CommitEbookAnnotationChange(s);
    }

    void MainPage::ShowEbookAnnotationMenu(std::shared_ptr<TabSession> const& s, Windows::UI::Xaml::FrameworkElement const& anchor)
    {
        if (!s || !anchor) return;
        MenuFlyout fly;
        MenuFlyoutSubItem highlightMenu;
        highlightMenu.Text(L"高亮选中的文字");
        for (int color = 0; color < 4; ++color)
        {
            MenuFlyoutItem item;
            item.Text(kEbookNoteColorNames[color]);
            item.Click([this, s, color](IInspectable const&, RoutedEventArgs const&) { AddEbookHighlight(s, color); });
            highlightMenu.Items().Append(item);
        }
        fly.Items().Append(highlightMenu);

        MenuFlyoutItem noteItem;
        noteItem.Text(L"添加 / 编辑批注…");
        noteItem.Click([this, s](IInspectable const&, RoutedEventArgs const&) { EditEbookNoteAsync(s); });
        fly.Items().Append(noteItem);

        MenuFlyoutItem removeItem;
        removeItem.Text(L"移除当前标注");
        removeItem.Click([this, s](IInspectable const&, RoutedEventArgs const&) { RemoveEbookAnnotation(s); });
        fly.Items().Append(removeItem);
        fly.Items().Append(MenuFlyoutSeparator());

        MenuFlyoutItem undoItem;
        undoItem.Text(L"撤销标注    Ctrl+Z");
        undoItem.Click([this, s](IInspectable const&, RoutedEventArgs const&) { UndoEbookAnnotation(s); });
        fly.Items().Append(undoItem);

        MenuFlyoutItem redoItem;
        redoItem.Text(L"重做标注    Ctrl+Y");
        redoItem.Click([this, s](IInspectable const&, RoutedEventArgs const&) { RedoEbookAnnotation(s); });
        fly.Items().Append(redoItem);
        fly.Items().Append(MenuFlyoutSeparator());

        MenuFlyoutSubItem listMenu;
        listMenu.Text(hstring(std::wstring(L"标注列表 (") + std::to_wstring(s->ebookAnnotations.size()) + L")"));
        if (s->ebookAnnotations.empty())
        {
            MenuFlyoutItem empty;
            empty.Text(L"本书还没有标注");
            empty.IsEnabled(false);
            listMenu.Items().Append(empty);
        }
        else
        {
            for (int i = 0; i < static_cast<int>(s->ebookAnnotations.size()); ++i)
            {
                const auto& a = s->ebookAnnotations[static_cast<size_t>(i)];
                std::wstring label = L"第 " + std::to_wstring(a.chapterIndex + 1) + L" 章 · ";
                label += a.note.empty() ? std::wstring(kEbookNoteColorNames[std::clamp(a.color, 0, 3)]) : std::wstring(L"批注");
                std::wstring snippet = a.text;
                if (snippet.size() > 18) snippet = snippet.substr(0, 18) + L"…";
                if (!snippet.empty()) label += L" · " + snippet;
                MenuFlyoutItem item;
                item.Text(hstring(label));
                item.Click([this, s, i](IInspectable const&, RoutedEventArgs const&) { JumpToEbookAnnotation(s, i); });
                listMenu.Items().Append(item);
            }
        }
        fly.Items().Append(listMenu);
        fly.ShowAt(anchor);
    }

    void MainPage::JumpToEbookAnnotation(std::shared_ptr<TabSession> const& s, int annotationIndex)
    {
        if (!s || annotationIndex < 0 || annotationIndex >= static_cast<int>(s->ebookAnnotations.size())) return;
        const auto a = s->ebookAnnotations[static_cast<size_t>(annotationIndex)];
        if (a.chapterIndex != s->ebookChapterIndex)
        {
            if (!s->ebookChapters || s->ebookChapters->empty()) return;
            s->ebookChapterIndex = std::clamp(a.chapterIndex, 0, static_cast<int>(s->ebookChapters->size()) - 1);
            RenderEbookChapter(s, false);
        }
        BringEbookBlockIntoView(s, a.blockIndex);
    }

    void MainPage::BringEbookBlockIntoView(std::shared_ptr<TabSession> const& s, int blockIndex)
    {
        if (!s || blockIndex < 0 || blockIndex >= static_cast<int>(s->ebookTextBlocks.size())) return;
        auto block = s->ebookTextBlocks[static_cast<size_t>(blockIndex)];
        if (!block) return;
        try
        {
            if (s->docHostContainer) s->docHostContainer.UpdateLayout();
            BringIntoViewOptions opts;
            opts.VerticalAlignmentRatio(0.25);
            opts.AnimationDesired(false);
            block.StartBringIntoView(opts);
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::RunEbookSearch(std::shared_ptr<TabSession> s, std::wstring query, bool jumpFirst)
    {
        auto lifetime = get_strong();
        if (!s || s->kind != TabKind::Ebook) co_return;
        const uint64_t token = ++s->ebookSearchToken;
        auto cancel = std::make_shared<std::atomic_bool>(false);
        if (s->ebookSearchCancel) s->ebookSearchCancel->store(true, std::memory_order_relaxed);
        s->ebookSearchCancel = cancel;
        s->ebookSearchQuery = query;
        s->ebookSearchHits.clear();
        s->ebookSearchHitIndex = -1;

        if (query.empty())
        {
            if (s->ebookSearchStatusText) s->ebookSearchStatusText.Text(L"");
            RenderEbookChapter(s);
            co_return;
        }

        if (s->ebookSearchStatusText) s->ebookSearchStatusText.Text(L"正在全书查找…");
        auto dispatcher = Dispatcher();
        std::vector<EbookSearchHit> found;
        const std::wstring qLower = asako::LowerAsciiWide(query);
        const auto chapters = s->ebookChapters;
        try
        {
            co_await winrt::resume_background();
            if (!cancel->load(std::memory_order_relaxed) && chapters)
            {
                auto chapterHits = asako::FindEbookChapterHits(
                    *chapters, qLower, 200,
                    [&cancel]() { return cancel->load(std::memory_order_relaxed); });
                found.reserve(chapterHits.size());
                for (auto& hit : chapterHits)
                {
                    found.push_back({ hit.chapterIndex,
                        hit.offset,
                        std::move(hit.chapterTitle), std::move(hit.snippet) });
                }
            }
        }
        catch (...) {}
        co_await winrt::resume_foreground(dispatcher);
        if (m_tabs.find(s->id) == m_tabs.end() || token != s->ebookSearchToken ||
            cancel->load(std::memory_order_relaxed))
        {
            co_return;
        }
        s->ebookSearchHits = std::move(found);

        if (s->ebookSearchHits.empty())
        {
            if (s->ebookSearchStatusText) s->ebookSearchStatusText.Text(L"0 命中");
            RenderEbookChapter(s);
            ShowToast(L"全书未找到：" + hstring(query));
            co_return;
        }

        if (jumpFirst)
        {
            int best = 0;
            for (size_t i = 0; i < s->ebookSearchHits.size(); ++i)
            {
                if (s->ebookSearchHits[i].chapterIndex >= s->ebookChapterIndex)
                {
                    best = static_cast<int>(i);
                    break;
                }
            }
            JumpToEbookSearchHit(s, best);
        }
        else
        {
            RenderEbookChapter(s);
            if (s->ebookSearchStatusText)
            {
                s->ebookSearchStatusText.Text(hstring(
                    std::to_wstring(s->ebookSearchHits.size()) + L" 处命中"));
            }
        }
    }

    void MainPage::JumpToEbookSearchHit(std::shared_ptr<TabSession> const& s, int hitIndex)
    {
        if (!s || s->ebookSearchHits.empty()) return;
        int n = static_cast<int>(s->ebookSearchHits.size());
        hitIndex = ((hitIndex % n) + n) % n;
        s->ebookSearchHitIndex = hitIndex;
        s->ebookChapterIndex = s->ebookSearchHits[hitIndex].chapterIndex;
        if (s->ebookSearchStatusText)
        {
            wchar_t sb[64]{};
            swprintf_s(sb, L"%d / %d", hitIndex + 1, n);
            s->ebookSearchStatusText.Text(sb);
        }
        RenderEbookChapter(s, true);
    }

    winrt::fire_and_forget MainPage::OpenFileInExternalAppAsync(StorageFile file)
    {
        auto lifetime = get_strong();
        if (!file) co_return;
        try
        {
            LauncherOptions opts;
            opts.DisplayApplicationPicker(true);
            bool launched = co_await Launcher::LaunchFileAsync(file, opts);
            if (!launched) ShowToast(L"未选择外部阅读器");
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"无法唤起外部阅读器：" + ex.message());
        }
    }

}
