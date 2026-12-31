#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"
#include "Core/ReadingPalette.h"

namespace winrt::Asako_View_UWP::implementation
{
    void MainPage::ResetTableEditor(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        s->tableEditorToken++;
        s->tableWebView = nullptr;
        s->tableEditorReady = false;
        s->tablePendingSave = false;
        s->tablePendingSaveAs = false;
        s->tablePendingAction.clear();
    }

    JsonObject MainPage::BuildEditorThemeJson()
    {
        return BuildEditorThemeJson(m_palette);
    }

    JsonObject MainPage::BuildEditorThemeJson(asako::ThemePalette const& palette)
    {
        JsonObject colors;
        colors.Insert(L"canvas", JsonValue::CreateStringValue(ColorToHexStr(palette.canvas)));
        colors.Insert(L"chrome", JsonValue::CreateStringValue(ColorToHexStr(palette.chrome)));
        colors.Insert(L"surface", JsonValue::CreateStringValue(ColorToHexStr(palette.surface)));
        colors.Insert(L"elevated", JsonValue::CreateStringValue(ColorToHexStr(palette.elevated)));
        colors.Insert(L"line", JsonValue::CreateStringValue(ColorToHexStr(palette.line)));
        colors.Insert(L"ink", JsonValue::CreateStringValue(ColorToHexStr(palette.ink)));
        colors.Insert(L"muted", JsonValue::CreateStringValue(ColorToHexStr(palette.muted)));
        colors.Insert(L"accent", JsonValue::CreateStringValue(ColorToHexStr(palette.accent)));
        colors.Insert(L"soft", JsonValue::CreateStringValue(ColorToHexStr(palette.soft)));

        JsonObject theme;
        theme.Insert(L"dark", JsonValue::CreateBooleanValue(palette.isDark));
        theme.Insert(L"colors", colors);
        theme.Insert(L"fontFamily", JsonValue::CreateStringValue(std::wstring(m_fonts.ResolvedFamily(asako::FontRole::Reading).Source())));
        theme.Insert(L"monoFamily", JsonValue::CreateStringValue(std::wstring(m_fonts.ResolvedFamily(asako::FontRole::Mono).Source())));
        theme.Insert(L"fontSize", JsonValue::CreateNumberValue(m_fonts.contentFontSize * m_uiScale));
        return theme;
    }

    winrt::fire_and_forget MainPage::StartTableEditorAsync(std::shared_ptr<TabSession> s, bool workbook)
    {
        auto lifetime = get_strong();
        if (!s) co_return;
        const bool validMode = workbook
            ? (s->kind == TabKind::Workbook && s->officeEditing)
            : (s->kind == TabKind::Text && s->isDelimited && !s->isSourceMode);
        if (!validMode) co_return;

        auto web = muxc::WebView2();
        web.HorizontalAlignment(HorizontalAlignment::Stretch);
        web.VerticalAlignment(VerticalAlignment::Stretch);
        s->tableEditorToken++;
        s->tableEditorReady = false;
        s->tablePendingSave = false;
        s->tablePendingSaveAs = false;
        s->tablePendingAction.clear();
        const uint64_t token = s->tableEditorToken;
        s->tableWebView = web;
        if (workbook)
        {
            if (s->docHostContainer) s->docHostContainer.Child(web);
            else co_return;
        }
        else
        {
            if (s->textHostContainer) s->textHostContainer.Child(web);
            else co_return;
        }

        try
        {
            co_await web.EnsureCoreWebView2Async();
            if (m_tabs.find(s->id) == m_tabs.end() || s->tableEditorToken != token) co_return;
            auto core = web.CoreWebView2();
            if (!core)
            {
                ShowToast(L"WebView2 运行时不可用，无法打开表格编辑器");
                co_return;
            }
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
                    if (!self || !s || s->tableEditorToken != token || !s->tableWebView) return;
                    try
                    {
                        self->HandleTableEditorMessage(s, token, args);
                    }
                    catch (...) {}
                });

            auto local = ApplicationData::Current().LocalFolder();
            auto previews = co_await local.CreateFolderAsync(L"previews", CreationCollisionOption::OpenIfExists);
            auto editors = co_await previews.CreateFolderAsync(L"editors", CreationCollisionOption::OpenIfExists);
            auto source = co_await Windows::ApplicationModel::Package::Current()
                              .InstalledLocation()
                              .GetFileAsync(L"Assets\\Editors\\table_editor.html");
            co_await source.CopyAsync(editors, L"table_editor.html", NameCollisionOption::ReplaceExisting);
            if (m_tabs.find(s->id) == m_tabs.end() || s->tableEditorToken != token) co_return;

            core.SetVirtualHostNameToFolderMapping(
                L"asako-editor.invalid",
                editors.Path(),
                wv2::CoreWebView2HostResourceAccessKind::Allow);
            std::wstring url = L"https://asako-editor.invalid/table_editor.html?v=" + std::to_wstring(token);
            core.Navigate(winrt::hstring(url));
        }
        catch (hresult_error const& ex)
        {
            if (s && s->tableEditorToken == token)
                ShowToast(L"表格编辑器初始化失败：" + ex.message());
        }
        catch (...)
        {
            if (s && s->tableEditorToken == token)
                ShowToast(L"表格编辑器初始化失败（未知错误）");
        }
    }

    void MainPage::SendTableEditorInit(std::shared_ptr<TabSession> const& s, uint64_t token)
    {
        if (!s || s->tableEditorToken != token || !s->tableWebView) return;
        auto core = s->tableWebView.CoreWebView2();
        if (!core) return;

        const bool workbook = s->kind == TabKind::Workbook;
        JsonObject init;
        init.Insert(L"type", JsonValue::CreateStringValue(L"init"));
        init.Insert(L"mode", JsonValue::CreateStringValue(workbook ? L"xlsx" : L"delimited"));
        init.Insert(L"title", JsonValue::CreateStringValue(winrt::hstring(s->title)));
        init.Insert(L"theme", BuildEditorThemeJson(asako::BuildReadingPalette(m_palette, s->readingPaper)));
        init.Insert(L"dirty", JsonValue::CreateBooleanValue(workbook ? s->officeDirty : s->isDirty));

        if (workbook)
        {
            EnsureOfficeRawText(s);
            init.Insert(L"text", JsonValue::CreateStringValue(winrt::hstring(s->officeRawText)));
            init.Insert(L"sheetIndex", JsonValue::CreateNumberValue(static_cast<double>(std::max(0, s->sheetIndex))));
            JsonArray meta;
            try
            {
                auto root = JsonObject::Parse(s->docJsonWide);
                auto sheets = root.GetNamedArray(L"sheets");
                for (auto const& value : sheets)
                {
                    auto sheet = value.GetObject();
                    JsonObject m;
                    m.Insert(L"name", JsonValue::CreateStringValue(sheet.GetNamedString(L"name", L"Sheet")));
                    JsonArray cols = sheet.HasKey(L"cols") ? sheet.GetNamedArray(L"cols") : JsonArray();
                    JsonArray rowNumbers = sheet.HasKey(L"rowNumbers") ? sheet.GetNamedArray(L"rowNumbers") : JsonArray();
                    JsonArray rows = sheet.HasKey(L"rows") ? sheet.GetNamedArray(L"rows") : JsonArray();
                    m.Insert(L"cols", cols);
                    m.Insert(L"rowNumbers", rowNumbers);
                    m.Insert(L"rowCount", JsonValue::CreateNumberValue(static_cast<double>(rows.Size())));
                    m.Insert(L"colCount", JsonValue::CreateNumberValue(static_cast<double>(cols.Size())));
                    meta.Append(m);
                }
            }
            catch (...) {}
            init.Insert(L"sheets", meta);
        }
        else
        {
            std::wstring ext = asako::DocumentTypes::LowerExt(s->title);
            if (ext.empty()) ext = asako::DocumentTypes::LowerExt(s->path);
            const wchar_t* delimiter = (ext == L"tsv") ? L"\t" : L",";
            init.Insert(L"text", JsonValue::CreateStringValue(winrt::hstring(s->textContent)));
            init.Insert(L"delimiter", JsonValue::CreateStringValue(delimiter));
        }
        try
        {
            core.PostWebMessageAsJson(init.Stringify());
        }
        catch (...) {}
    }

    void MainPage::HandleTableEditorMessage(std::shared_ptr<TabSession> s, uint64_t token, wv2::CoreWebView2WebMessageReceivedEventArgs const& args)
    {
        if (!s || s->tableEditorToken != token || !s->tableWebView) return;
        auto msg = JsonObject::Parse(args.WebMessageAsJson());
        std::wstring type(msg.GetNamedString(L"type", L""));

        if (type == L"ready")
        {
            SendTableEditorInit(s, token);
            s->tableEditorReady = true;
            if (!s->tablePendingAction.empty())
            {
                auto action = std::move(s->tablePendingAction);
                s->tablePendingAction.clear();
                s->tablePendingSave = false;
                RequestTableEditorAction(s, action);
            }
            else if (s->tablePendingSave)
            {
                const bool saveAs = s->tablePendingSaveAs;
                s->tablePendingSave = false;
                RequestTableEditorSave(s, saveAs);
            }
            return;
        }
        if (type == L"content")
        {
            const bool dirty = msg.GetNamedBoolean(L"dirty", true);
            std::wstring text(msg.GetNamedString(L"text", L""));
            if (s->kind == TabKind::Workbook && s->officeEditing)
            {
                s->officeRawText = std::move(text);
                s->officeDirty = dirty;
                if (s->officeDirtyText) s->officeDirtyText.Text(winrt::hstring(dirty ? L"未保存" : L""));
            }
            else if (s->kind == TabKind::Text && s->isDelimited && !s->isSourceMode)
            {
                s->textContent = std::move(text);
                s->isDirty = dirty;
                UpdateTabHeader(s);
            }
            return;
        }
        if (type == L"save")
        {
            const bool saveAs = msg.GetNamedBoolean(L"saveAs", false);
            if (s->kind == TabKind::Workbook && s->officeEditing)
            {
                SaveOfficeSessionAsync(s, saveAs || s->officeSigned);
            }
            else if (s->kind == TabKind::Text && s->isDelimited && !s->isSourceMode)
            {
                SaveTextSessionAsync(s, saveAs);
            }
            return;
        }
        if (type == L"action")
        {
            std::wstring action(msg.GetNamedString(L"action", L""));
            if (action == L"toggleSource" && s->kind == TabKind::Text && s->isDelimited)
            {
                s->isSourceMode = true;
                RefreshTextViewMode(s);
            }
            else if (action == L"exitEdit" && s->kind == TabKind::Workbook && s->officeEditing)
            {
                ExitOfficeEditingAsync(s);
            }
            return;
        }
        if (type == L"sheet" && s->kind == TabKind::Workbook)
        {
            const double index = msg.GetNamedNumber(L"index", -1);
            if (index >= 0 && index < 100000)
                s->sheetIndex = static_cast<int>(index);
            return;
        }
        if (type == L"clipboardSet")
        {
            std::wstring text(msg.GetNamedString(L"text", L""));
            DataPackage dp;
            dp.SetText(winrt::hstring(text));
            Clipboard::SetContent(dp);
            return;
        }
        if (type == L"clipboardGet")
        {
            std::wstring id(msg.GetNamedString(L"id", L""));
            auto core = s->tableWebView.CoreWebView2();
            if (core && !id.empty())
                ReadEditorClipboardAsync(core, id, s, token);
            return;
        }
    }

    void MainPage::ApplyTableEditorPaperTheme(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->tableWebView || !s->tableEditorReady) return;
        auto core = s->tableWebView.CoreWebView2();
        if (!core) return;
        try
        {
            JsonObject msg;
            msg.Insert(L"type", JsonValue::CreateStringValue(L"theme"));
            msg.Insert(L"theme", BuildEditorThemeJson(asako::BuildReadingPalette(m_palette, s->readingPaper)));
            core.PostWebMessageAsJson(msg.Stringify());
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::ReadEditorClipboardAsync(
        wv2::CoreWebView2 core,
        std::wstring reqId,
        std::shared_ptr<TabSession> s,
        uint64_t token)
    {
        auto lifetime = get_strong();
        std::wstring text;
        try
        {
            DataPackageView view = Clipboard::GetContent();
            if (view && view.Contains(StandardDataFormats::Text()))
            {
                auto value = co_await view.GetTextAsync();
                text = std::wstring(value.c_str());
            }
        }
        catch (...) {}
        try
        {
            if (!s || s->tableEditorToken != token || !s->tableWebView) co_return;
            JsonObject reply;
            reply.Insert(L"type", JsonValue::CreateStringValue(L"clipboard"));
            reply.Insert(L"id", JsonValue::CreateStringValue(winrt::hstring(reqId)));
            reply.Insert(L"text", JsonValue::CreateStringValue(winrt::hstring(text)));
            core.PostWebMessageAsJson(reply.Stringify());
        }
        catch (...) {}
    }

    void MainPage::RequestTableEditorSave(std::shared_ptr<TabSession> const& s, bool saveAs)
    {
        if (!s || !s->tableWebView) return;
        if (!s->tableEditorReady)
        {
            s->tablePendingSave = true;
            s->tablePendingSaveAs = saveAs;
            s->tablePendingAction.clear();
            return;
        }
        auto core = s->tableWebView.CoreWebView2();
        if (!core) return;
        try
        {
            JsonObject msg;
            msg.Insert(L"type", JsonValue::CreateStringValue(L"requestSave"));
            msg.Insert(L"saveAs", JsonValue::CreateBooleanValue(saveAs));
            core.PostWebMessageAsJson(msg.Stringify());
        }
        catch (...) {}
    }

    void MainPage::RequestTableEditorAction(std::shared_ptr<TabSession> const& s, std::wstring const& action)
    {
        if (!s || !s->tableWebView) return;
        if (!s->tableEditorReady)
        {
            s->tablePendingAction = action;
            s->tablePendingSave = false;
            return;
        }
        auto core = s->tableWebView.CoreWebView2();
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

    void MainPage::NotifyTableEditorSaved(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->tableWebView || !s->isDelimited || s->isSourceMode) return;
        auto core = s->tableWebView.CoreWebView2();
        if (!core) return;
        try
        {
            JsonObject msg;
            msg.Insert(L"type", JsonValue::CreateStringValue(L"saved"));
            core.PostWebMessageAsJson(msg.Stringify());
        }
        catch (...) {}
    }
}
