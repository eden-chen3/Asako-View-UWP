#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"

namespace winrt::Asako_View_UWP::implementation
{
    void MainPage::ResetImageEditor(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        s->imgEditToken++;
        s->imgEditWebView = nullptr;
        s->imgEditHostContainer = nullptr;
        s->imgEditPreviewName.clear();
        s->imgEditReady = false;
        s->imgPendingExport = false;
        s->imgPendingExit = false;
    }

    FrameworkElement MainPage::BuildImageEditorView(std::shared_ptr<TabSession> const& s)
    {
        s->imgControl = nullptr;
        s->imgCanvasBg = nullptr;
        s->imgScroller = nullptr;
        s->imgInfoText = nullptr;
        s->imgZoomText = nullptr;

        Grid layout;
        RowDefinition r0;
        r0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r1;
        r1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        layout.RowDefinitions().Append(r0);
        layout.RowDefinitions().Append(r1);

        Border toolbar;
        toolbar.Background(asako::ThemeManager::Brush(m_palette.surface));
        toolbar.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        toolbar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        toolbar.Padding(ThicknessHelper::FromLengths(10, 5, 10, 5));
        StackPanel bar;
        bar.Orientation(Orientation::Horizontal);
        bar.Spacing(6);

        std::weak_ptr<TabSession> ws = s;
        auto finishBtn = MakeToolbarButton(L"\uE72B", L"完成编辑", L"返回图片查看（未导出的编辑会先确认）", m_palette);
        finishBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->imgEditWebView) RequestImageEditorAction(s, L"exitEdit");
            else ExitImageEditingAsync(s);
        });
        auto exportBtn = MakeToolbarButton(L"\uE74E", L"导出副本…", L"将当前编辑导出为新的图片或单页 PDF（不会覆盖原图）", m_palette);
        exportBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) RequestImageEditorExport(s);
        });
        TextBlock hint;
        hint.Text(L"图片编辑 · 标注 / 裁剪 / 旋转翻转 / 打码模糊 / 调色 / 像素擦除 / 边框");
        hint.FontSize(12);
        hint.VerticalAlignment(VerticalAlignment::Center);
        hint.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        hint.Margin(ThicknessHelper::FromLengths(8, 0, 0, 0));
        bar.Children().Append(finishBtn);
        bar.Children().Append(exportBtn);
        bar.Children().Append(hint);
        toolbar.Child(bar);
        Grid::SetRow(toolbar, 0);
        layout.Children().Append(toolbar);

        Border host;
        host.Background(asako::ThemeManager::Brush(m_palette.canvas));
        s->imgEditHostContainer = host;
        Grid::SetRow(host, 1);
        layout.Children().Append(host);
        StartImageEditorAsync(s);
        return layout;
    }

    void MainPage::RestoreImageViewAfterEdit(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        s->imgEditing = false;
        s->imgEditDirty = false;
        s->imgEditExporting = false;
        s->imgEditOpsJson = L"[]";
        ResetImageEditor(s);
        s->view = BuildImageView(s);
        if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
        if (s->imgViewerSource && s->imgControl)
        {
            s->imgControl.Source(s->imgViewerSource);
            if (s->imgInfoText && !s->imgViewerInfo.empty())
                s->imgInfoText.Text(winrt::hstring(s->imgViewerInfo));
            UpdateImageLayout(s);
        }
        else if (s->file)
        {
            LoadImageIntoSessionAsync(s, s->file);
        }
    }

    winrt::fire_and_forget MainPage::ExitImageEditingAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->imgEditing) co_return;
        if (s->imgEditDirty)
        {
            ContentDialog dlg;
            dlg.Title(box_value(L"放弃未导出的图片编辑？"));
            dlg.PrimaryButtonText(L"退出编辑");
            dlg.CloseButtonText(L"继续编辑");
            dlg.DefaultButton(ContentDialogButton::Close);
            dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
            TextBlock body;
            body.TextWrapping(TextWrapping::Wrap);
            body.Text(L"退出编辑会丢弃尚未导出的标注、裁剪、旋转翻转、马赛克、高斯模糊、调色、像素擦除与边框修改；原图不会被改动。");
            dlg.Content(body);
            auto result = co_await dlg.ShowAsync();
            if (result != ContentDialogResult::Primary) co_return;
        }
        if (m_tabs.find(s->id) == m_tabs.end()) co_return;
        RestoreImageViewAfterEdit(s);
        ShowToast(L"已返回图片查看");
    }

    winrt::fire_and_forget MainPage::StartImageEditorAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->imgEditing || !s->file || !s->imgEditHostContainer) co_return;
        auto dispatcher = Dispatcher();
        auto web = muxc::WebView2();
        web.HorizontalAlignment(HorizontalAlignment::Stretch);
        web.VerticalAlignment(VerticalAlignment::Stretch);
        const uint64_t token = ++s->imgEditToken;
        s->imgEditReady = false;
        s->imgPendingExport = false;
        s->imgPendingExit = false;
        s->imgEditWebView = web;
        s->imgEditHostContainer.Child(web);

        bool failed = false;
        std::wstring errorText;
        try
        {
            auto buf = co_await FileIO::ReadBufferAsync(s->file);
            std::vector<uint8_t> bytes(buf.Length());
            if (!bytes.empty())
            {
                DataReader reader = DataReader::FromBuffer(buf);
                reader.ReadBytes(bytes);
            }
            std::wstring extW = asako::DocumentTypes::LowerExt(std::wstring(s->file.Name()));
            std::string extUtf8 = WideToUtf8Str(extW);
            std::optional<std::vector<uint8_t>> preview;
            co_await winrt::resume_background();
            preview = asako::RustFfi::Instance().PreviewImageEditPng(bytes, extUtf8);
            co_await winrt::resume_foreground(dispatcher);
            if (m_tabs.find(s->id) == m_tabs.end() || s->imgEditToken != token) co_return;
            if (!preview || preview->empty())
                throw winrt::hresult_error(E_FAIL, L"无法生成图片编辑预览（该格式可能不受编辑引擎支持）");

            auto local = ApplicationData::Current().LocalFolder();
            auto previews = co_await local.CreateFolderAsync(L"previews", CreationCollisionOption::OpenIfExists);
            auto editors = co_await previews.CreateFolderAsync(L"editors", CreationCollisionOption::OpenIfExists);
            auto asset = co_await Windows::ApplicationModel::Package::Current()
                             .InstalledLocation()
                             .GetFileAsync(L"Assets\\Editors\\image_editor.html");
            co_await asset.CopyAsync(editors, L"image_editor.html", NameCollisionOption::ReplaceExisting);
            std::wstring previewName = L"image_preview_" + std::to_wstring(s->id) + L".png";
            auto previewFile = co_await editors.CreateFileAsync(previewName, CreationCollisionOption::ReplaceExisting);
            co_await FileIO::WriteBytesAsync(previewFile, winrt::array_view<const uint8_t>(*preview));
            if (m_tabs.find(s->id) == m_tabs.end() || s->imgEditToken != token) co_return;
            s->imgEditPreviewName = previewName;

            co_await web.EnsureCoreWebView2Async();
            if (m_tabs.find(s->id) == m_tabs.end() || s->imgEditToken != token) co_return;
            auto core = web.CoreWebView2();
            if (!core)
                throw winrt::hresult_error(E_FAIL, L"WebView2 运行时不可用");
            try
            {
                core.Settings().AreDefaultContextMenusEnabled(false);
                core.Settings().IsZoomControlEnabled(false);
            }
            catch (...) {}
            core.WebMessageReceived(
                [weak = get_weak(), ws = std::weak_ptr<TabSession>(s), token](
                    wv2::CoreWebView2 const&,
                    wv2::CoreWebView2WebMessageReceivedEventArgs const& args)
                {
                    auto self = weak.get();
                    auto s = ws.lock();
                    if (!self || !s || s->imgEditToken != token || !s->imgEditWebView) return;
                    try
                    {
                        self->HandleImageEditorMessage(s, token, args);
                    }
                    catch (...) {}
                });
            core.SetVirtualHostNameToFolderMapping(
                L"asako-editor.invalid",
                editors.Path(),
                wv2::CoreWebView2HostResourceAccessKind::Allow);
            std::wstring url = L"https://asako-editor.invalid/image_editor.html?v=" + std::to_wstring(token);
            core.Navigate(winrt::hstring(url));
        }
        catch (hresult_error const& ex)
        {
            failed = true;
            errorText = std::wstring(ex.message().c_str());
        }
        catch (...)
        {
            failed = true;
            errorText = L"未知错误";
        }
        if (failed && s && s->imgEditToken == token && m_tabs.find(s->id) != m_tabs.end())
        {
            ShowToast(hstring(L"图片编辑器初始化失败：" + errorText));
            RestoreImageViewAfterEdit(s);
        }
    }

    void MainPage::SendImageEditorInit(std::shared_ptr<TabSession> const& s, uint64_t token)
    {
        if (!s || s->imgEditToken != token || !s->imgEditWebView || s->imgEditPreviewName.empty()) return;
        auto core = s->imgEditWebView.CoreWebView2();
        if (!core) return;
        JsonObject init;
        init.Insert(L"type", JsonValue::CreateStringValue(L"init"));
        init.Insert(L"imageUrl", JsonValue::CreateStringValue(winrt::hstring(
            L"https://asako-editor.invalid/" + s->imgEditPreviewName + L"?v=" + std::to_wstring(token))));
        init.Insert(L"fileName", JsonValue::CreateStringValue(winrt::hstring(s->title)));
        init.Insert(L"theme", BuildEditorThemeJson());
        init.Insert(L"dirty", JsonValue::CreateBooleanValue(s->imgEditDirty));
        try
        {
            init.Insert(L"ops", JsonValue::Parse(s->imgEditOpsJson));
        }
        catch (...)
        {
            init.Insert(L"ops", JsonArray());
        }
        try
        {
            core.PostWebMessageAsJson(init.Stringify());
        }
        catch (...) {}
    }

    void MainPage::HandleImageEditorMessage(std::shared_ptr<TabSession> s, uint64_t token, wv2::CoreWebView2WebMessageReceivedEventArgs const& args)
    {
        if (!s || s->imgEditToken != token || !s->imgEditWebView) return;
        auto msg = JsonObject::Parse(args.WebMessageAsJson());
        std::wstring type(msg.GetNamedString(L"type", L""));
        if (type == L"ready")
        {
            SendImageEditorInit(s, token);
            return;
        }
        if (type == L"state")
        {
            if (msg.HasKey(L"ops"))
                s->imgEditOpsJson = std::wstring(msg.Lookup(L"ops").Stringify());
            s->imgEditDirty = msg.GetNamedBoolean(L"dirty", s->imgEditDirty);
            if (!s->imgEditReady)
            {
                s->imgEditReady = true;
                if (s->imgPendingExit)
                {
                    s->imgPendingExit = false;
                    s->imgPendingExport = false;
                    RequestImageEditorAction(s, L"exitEdit");
                }
                else if (s->imgPendingExport)
                {
                    s->imgPendingExport = false;
                    RequestImageEditorExport(s);
                }
            }
            return;
        }
        if (type == L"export")
        {
            std::wstring opsJson = msg.HasKey(L"ops") ? std::wstring(msg.Lookup(L"ops").Stringify()) : L"[]";
            s->imgEditOpsJson = opsJson;
            ExportImageEditorCopyAsync(s, opsJson);
            return;
        }
        if (type == L"copyImage")
        {
            std::wstring opsJson = msg.HasKey(L"ops") ? std::wstring(msg.Lookup(L"ops").Stringify()) : L"[]";
            CopyImageEditorSelectionAsync(s, opsJson);
            return;
        }
        if (type == L"clipboardSet")
        {
            std::wstring text(msg.GetNamedString(L"text", L""));
            if (!text.empty() && text.size() <= 4096)
            {
                DataPackage package;
                package.SetText(winrt::hstring(text));
                Clipboard::SetContent(package);
            }
            return;
        }
        if (type == L"action")
        {
            std::wstring action(msg.GetNamedString(L"action", L""));
            if (action == L"exitEdit") ExitImageEditingAsync(s);
            return;
        }
        if (type == L"error")
        {
            std::wstring message(msg.GetNamedString(L"message", L"图片编辑器发生错误"));
            ShowToast(hstring(L"图片编辑器：" + message));
            s->imgEditReady = true;
            if (s->imgPendingExit)
            {
                s->imgPendingExit = false;
                s->imgPendingExport = false;
                ExitImageEditingAsync(s);
            }
            s->imgPendingExport = false;
            return;
        }
    }

    void MainPage::RequestImageEditorExport(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->imgEditWebView) return;
        if (!s->imgEditReady)
        {
            s->imgPendingExport = true;
            s->imgPendingExit = false;
            return;
        }
        auto core = s->imgEditWebView.CoreWebView2();
        if (!core) return;
        try
        {
            JsonObject msg;
            msg.Insert(L"type", JsonValue::CreateStringValue(L"requestExport"));
            core.PostWebMessageAsJson(msg.Stringify());
        }
        catch (...) {}
    }

    void MainPage::RequestImageEditorAction(std::shared_ptr<TabSession> const& s, std::wstring const& action)
    {
        if (!s || !s->imgEditWebView) return;
        if (action == L"exitEdit" && !s->imgEditReady)
        {
            s->imgPendingExit = true;
            s->imgPendingExport = false;
            return;
        }
        auto core = s->imgEditWebView.CoreWebView2();
        if (!core) return;
        try
        {
            JsonObject msg;
            msg.Insert(L"type", JsonValue::CreateStringValue(L"requestAction"));
            msg.Insert(L"action", JsonValue::CreateStringValue(winrt::hstring(action)));
            core.PostWebMessageAsJson(msg.Stringify());
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::ExportImageEditorCopyAsync(std::shared_ptr<TabSession> s, std::wstring opsJson)
    {
        auto lifetime = get_strong();
        struct ExportGuard
        {
            std::shared_ptr<TabSession> tab;
            ~ExportGuard()
            {
                if (tab) tab->imgEditExporting = false;
            }
        };
        if (!s || s->imgEditExporting) co_return;
        if (!s->file)
        {
            ShowToast(L"当前图片没有源文件，无法导出编辑副本");
            co_return;
        }
        s->imgEditExporting = true;
        ExportGuard guard{ s };
        const uint64_t token = s->imgEditToken;
        auto dispatcher = Dispatcher();
        try
        {
            FileSavePicker picker;
            std::wstring suggested = s->title;
            auto dot = suggested.find_last_of(L'.');
            if (dot != std::wstring::npos && dot > 0) suggested.resize(dot);
            suggested += L"-副本";
            picker.SuggestedFileName(winrt::hstring(suggested));
            picker.FileTypeChoices().Insert(L"PNG 图片", winrt::single_threaded_vector<hstring>({ hstring(L".png") }));
            picker.FileTypeChoices().Insert(L"JPEG 图片", winrt::single_threaded_vector<hstring>({ hstring(L".jpg") }));
            picker.FileTypeChoices().Insert(L"WebP 图片", winrt::single_threaded_vector<hstring>({ hstring(L".webp") }));
            picker.FileTypeChoices().Insert(L"TIFF 图片", winrt::single_threaded_vector<hstring>({ hstring(L".tif") }));
            picker.FileTypeChoices().Insert(L"BMP 图片", winrt::single_threaded_vector<hstring>({ hstring(L".bmp") }));
            picker.FileTypeChoices().Insert(L"GIF 图片", winrt::single_threaded_vector<hstring>({ hstring(L".gif") }));
            picker.FileTypeChoices().Insert(L"ICO 图标", winrt::single_threaded_vector<hstring>({ hstring(L".ico") }));
            picker.FileTypeChoices().Insert(L"PDF 文档", winrt::single_threaded_vector<hstring>({ hstring(L".pdf") }));
            auto target = co_await picker.PickSaveFileAsync();
            if (!target) co_return;
            if (ToLowerWide(std::wstring(target.Path())) == ToLowerWide(s->path))
            {
                ShowToast(L"图片编辑器只导出副本，请选择新的文件名");
                co_return;
            }

            auto buf = co_await FileIO::ReadBufferAsync(s->file);
            std::vector<uint8_t> bytes(buf.Length());
            if (!bytes.empty())
            {
                DataReader reader = DataReader::FromBuffer(buf);
                reader.ReadBytes(bytes);
            }
            std::string extUtf8 = WideToUtf8Str(asako::DocumentTypes::LowerExt(std::wstring(s->file.Name())));
            std::wstring targetExt = asako::DocumentTypes::LowerExt(std::wstring(target.Name()));
            uint32_t quality = (targetExt == L"jpg" || targetExt == L"jpeg" || targetExt == L"webp" || targetExt == L"pdf") ? 90u : 0u;
            std::string formatUtf8 = WideToUtf8Str(targetExt);
            std::string opsUtf8 = WideToUtf8Str(opsJson);

            asako::FfiBytesResult exported;
            co_await winrt::resume_background();
            exported = asako::RustFfi::Instance().ExportImageEditCopy(bytes, extUtf8, opsUtf8, formatUtf8, quality);
            co_await winrt::resume_foreground(dispatcher);
            if (!exported.ok)
            {
                ShowToast(winrt::hstring(L"图片导出失败：" + Utf8ToWideStr(exported.error)));
                co_return;
            }
            co_await FileIO::WriteBytesAsync(target, winrt::array_view<const uint8_t>(exported.bytes));
            const bool sameEditor = s->imgEditToken == token && s->imgEditWebView != nullptr;
            const bool sameOps = s->imgEditOpsJson == opsJson;
            const bool markSaved = sameEditor && sameOps;
            if (markSaved) s->imgEditDirty = false;
            AddRecentFile(target, asako::DocumentTypes::Classify(target.Name().c_str()));
            std::wstring exportedMessage = L"已导出副本：" + std::wstring(target.Name().c_str());
            if (sameEditor && !sameOps)
                exportedMessage += L"（导出期间的修改尚未包含，请再次导出）";
            ShowToast(winrt::hstring(exportedMessage));
            if (markSaved)
            {
                try
                {
                    if (auto core = s->imgEditWebView.CoreWebView2())
                    {
                        JsonObject msg;
                        msg.Insert(L"type", JsonValue::CreateStringValue(L"saved"));
                        core.PostWebMessageAsJson(msg.Stringify());
                    }
                }
                catch (...) {}
            }
        }
        catch (hresult_error const& ex)
        {
            ShowToast(winrt::hstring(L"图片导出失败：" + std::wstring(ex.message().c_str())));
        }
        catch (std::exception const& ex)
        {
            ShowToast(winrt::hstring(L"图片导出失败：" + Utf8ToWideStr(ex.what())));
        }
        catch (...)
        {
            ShowToast(L"图片导出失败（未知错误）");
        }
    }

    winrt::fire_and_forget MainPage::CopyImageEditorSelectionAsync(std::shared_ptr<TabSession> s, std::wstring opsJson)
    {
        auto lifetime = get_strong();
        struct ExportGuard
        {
            std::shared_ptr<TabSession> tab;
            ~ExportGuard()
            {
                if (tab) tab->imgEditExporting = false;
            }
        };
        if (!s) co_return;
        if (s->imgEditExporting)
        {
            ShowToast(L"正在导出或复制图片，请稍候");
            co_return;
        }
        if (!s->file)
        {
            ShowToast(L"当前图片没有源文件，无法复制选区");
            co_return;
        }
        s->imgEditExporting = true;
        ExportGuard guard{ s };
        auto dispatcher = Dispatcher();
        try
        {
            auto buf = co_await FileIO::ReadBufferAsync(s->file);
            std::vector<uint8_t> bytes(buf.Length());
            if (!bytes.empty())
            {
                DataReader reader = DataReader::FromBuffer(buf);
                reader.ReadBytes(bytes);
            }
            const std::string extUtf8 = WideToUtf8Str(
                asako::DocumentTypes::LowerExt(std::wstring(s->file.Name())));
            const std::string opsUtf8 = WideToUtf8Str(opsJson);
            asako::FfiBytesResult exported;
            bool encodeThrew = false;
            co_await winrt::resume_background();
            try
            {
                exported = asako::RustFfi::Instance().ExportImageEditCopy(
                    bytes, extUtf8, opsUtf8, "png", 0);
            }
            catch (...)
            {
                encodeThrew = true;
            }
            co_await winrt::resume_foreground(dispatcher);
            if (encodeThrew)
            {
                ShowToast(L"复制选区失败（编码异常）");
                co_return;
            }
            if (!exported.ok || exported.bytes.empty())
            {
                ShowToast(winrt::hstring(L"复制选区失败：" + Utf8ToWideStr(exported.error)));
                co_return;
            }

            // Keep the in-memory PNG stream referenced both by the clipboard
            // package and by this page so a later paste can still render it.
            auto stream = InMemoryRandomAccessStream();
            auto buffer = CryptographicBuffer::CreateFromByteArray(
                winrt::array_view<const uint8_t>(exported.bytes));
            co_await stream.WriteAsync(buffer);
            stream.Seek(0);
            DataPackage package;
            package.SetBitmap(RandomAccessStreamReference::CreateFromStream(stream));
            Clipboard::SetContent(package);
            try { Clipboard::Flush(); } catch (...) {}
            m_clipboardImageStream = stream;
            ShowToast(L"已复制选区到剪贴板");
        }
        catch (hresult_error const& ex)
        {
            ShowToast(winrt::hstring(L"复制选区失败：" + std::wstring(ex.message().c_str())));
        }
        catch (std::exception const& ex)
        {
            ShowToast(winrt::hstring(L"复制选区失败：" + Utf8ToWideStr(ex.what())));
        }
        catch (...)
        {
            ShowToast(L"复制选区失败（未知错误）");
        }
    }
}
