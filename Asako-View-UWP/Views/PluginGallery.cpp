#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"

// Plugin `open_gallery`: a read-only image tab backed by a plugin-supplied page
// list. Local pages are opened through StorageFile; remote pages are fetched on
// demand through the AppContainer-safe Rust bridge (asako_plugin_gallery_fetch).
// The page list (including per-page Cookie/Referer headers) only lives in memory.
namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        constexpr size_t kGalleryHeaderLimit = 16u * 1024u;
        constexpr uint32_t kGalleryMaxPages = 10000;

        bool GalleryStartsWith(std::wstring_view value, std::wstring_view prefix)
        {
            if (value.size() < prefix.size()) return false;
            for (size_t i = 0; i < prefix.size(); ++i)
            {
                wchar_t a = value[i];
                wchar_t b = prefix[i];
                if (a >= L'A' && a <= L'Z') a = static_cast<wchar_t>(a - L'A' + L'a');
                if (b >= L'A' && b <= L'Z') b = static_cast<wchar_t>(b - L'A' + L'a');
                if (a != b) return false;
            }
            return true;
        }

        std::wstring EscapeGalleryHeaderValue(std::wstring_view value)
        {
            std::wstring out;
            out.reserve(value.size() + 8);
            for (wchar_t ch : value)
            {
                if (ch == L'"' || ch == L'\\') out.push_back(L'\\');
                out.push_back(ch);
            }
            return out;
        }

        // Mirrors the desktop plugin host: only Referer/Origin/User-Agent/Accept are
        // public; Cookie/Authorization may only appear on a single page. Values are
        // printable ASCII, and each map is limited to 16 KiB.
        bool CollectGalleryHeaders(
            JsonObject const& obj,
            bool perPage,
            std::unordered_map<std::wstring, std::wstring>& out,
            std::wstring& error)
        {
            size_t total = 0;
            try
            {
                for (auto const& kv : obj)
                {
                    std::wstring rawName(kv.Key());
                    std::wstring name = ToLowerWide(rawName);
                    if (name != L"referer" && name != L"origin" && name != L"user-agent" &&
                        name != L"accept" && name != L"cookie" && name != L"authorization")
                    {
                        error = L"在线图集不支持此请求头：" + name;
                        return false;
                    }
                    if (!perPage && (name == L"cookie" || name == L"authorization"))
                    {
                        error = L"Cookie 与 Authorization 只能作为单页请求头指定";
                        return false;
                    }
                    auto value = kv.Value();
                    if (value.ValueType() != JsonValueType::String)
                    {
                        error = L"图集请求头的值必须是字符串";
                        return false;
                    }
                    std::wstring text(value.GetString());
                    total += text.size();
                    if (total > kGalleryHeaderLimit)
                    {
                        error = L"图集请求头超过 16 KiB";
                        return false;
                    }
                    if (text.empty() || text.find_first_not_of(L' ') == std::wstring::npos)
                    {
                        error = L"图集请求头不能为空";
                        return false;
                    }
                    for (wchar_t ch : text)
                    {
                        if (ch < 0x20 || ch >= 0x7f)
                        {
                            error = L"图集请求头只能包含可打印的 ASCII 字符";
                            return false;
                        }
                    }
                    if (out.find(name) != out.end())
                    {
                        error = L"图集请求头重复";
                        return false;
                    }
                    out[name] = text;
                }
            }
            catch (...)
            {
                error = L"图集请求头格式无效";
                return false;
            }
            return true;
        }

        std::wstring GalleryHeadersJson(std::unordered_map<std::wstring, std::wstring> const& headers)
        {
            std::wstring out = L"{";
            bool first = true;
            for (auto const& [name, value] : headers)
            {
                if (!first) out += L",";
                first = false;
                out += L"\"" + name + L"\":\"" + EscapeGalleryHeaderValue(value) + L"\"";
            }
            out += L"}";
            return out;
        }

        bool IsAbsoluteGalleryPath(std::wstring_view path)
        {
            if (path.size() >= 3 &&
                ((path[0] >= L'A' && path[0] <= L'Z') || (path[0] >= L'a' && path[0] <= L'z')) &&
                path[1] == L':' && (path[2] == L'\\' || path[2] == L'/'))
            {
                return true;
            }
            return path.size() >= 2 && path[0] == L'\\' && path[1] == L'\\';
        }

        // Light synchronous validation; the Rust side re-validates the full URL
        // (userinfo, whitespace, parser-normalized forms) before every request.
        bool IsValidGalleryUrl(std::wstring_view url)
        {
            if (url.empty() || url.size() > (16u << 10)) return false;
            if (!GalleryStartsWith(url, L"https://")) return false;
            if (GalleryStartsWith(url, L"https:///")) return false;
            if (url.find(L'\\') != std::wstring_view::npos) return false;
            if (url.front() == L' ' || url.back() == L' ') return false;
            for (wchar_t ch : url)
            {
                if (ch < 0x20 || ch == 0x7f) return false;
            }
            std::wstring_view rest = url.substr(8);
            size_t end = rest.find_first_of(L"/?#");
            std::wstring_view authority = (end == std::wstring_view::npos) ? rest : rest.substr(0, end);
            if (authority.empty() || authority.find(L'@') != std::wstring_view::npos) return false;
            return true;
        }

        bool IsValidGalleryProxy(std::wstring_view proxy)
        {
            if (proxy == L"direct") return true;
            if (proxy.empty() || proxy.size() > (16u << 10)) return false;
            for (wchar_t ch : proxy)
            {
                if (ch <= 0x20 || ch >= 0x7f) return false;
            }
            size_t schemeLen = 0;
            if (GalleryStartsWith(proxy, L"http://")) schemeLen = 7;
            else if (GalleryStartsWith(proxy, L"https://")) schemeLen = 8;
            else return false;
            std::wstring_view rest = proxy.substr(schemeLen);
            if (!rest.empty() && rest.back() == L'/') rest.remove_suffix(1);
            if (rest.empty() || rest.back() == L':') return false;
            for (wchar_t ch : rest)
            {
                if (ch == L'/' || ch == L'\\' || ch == L'@' || ch == L'?' || ch == L'#' || ch == L'*')
                {
                    return false;
                }
            }
            return true;
        }
    }

    bool MainPage::OpenPluginGalleryFromAction(
        JsonObject const& action,
        std::wstring const& sourcePluginId,
        std::wstring& error)
    {
        error.clear();
        try
        {
            if (!action.HasKey(L"paths") || action.Lookup(L"paths").ValueType() != JsonValueType::Array)
            {
                error = L"open_gallery 缺少 paths 列表";
                return false;
            }
            JsonArray paths = action.GetNamedArray(L"paths");
            const uint32_t count = paths.Size();
            if (count == 0 || count > kGalleryMaxPages)
            {
                error = L"图集需包含 1–10000 张图片";
                return false;
            }

            std::wstring title;
            bool hasTitle = false;
            if (action.HasKey(L"title"))
            {
                auto tv = action.Lookup(L"title");
                if (tv.ValueType() != JsonValueType::String)
                {
                    error = L"图集标题应为字符串";
                    return false;
                }
                title = std::wstring(tv.GetString());
                if (title.empty() || title.size() > 256 ||
                    title.find_first_not_of(L" \t\r\n") == std::wstring::npos)
                {
                    error = L"图集标题应为 1–256 个字符";
                    return false;
                }
                for (wchar_t ch : title)
                {
                    if (ch < 0x20 || (ch >= 0x7f && ch < 0xa0))
                    {
                        error = L"图集标题不能包含控制字符";
                        return false;
                    }
                }
                hasTitle = true;
            }

            std::unordered_map<std::wstring, std::wstring> sharedHeaders;
            if (action.HasKey(L"headers"))
            {
                auto hv = action.Lookup(L"headers");
                if (hv.ValueType() != JsonValueType::Object)
                {
                    error = L"图集 headers 应为对象";
                    return false;
                }
                if (!CollectGalleryHeaders(hv.GetObject(), false, sharedHeaders, error)) return false;
            }
            const std::wstring sharedJson = GalleryHeadersJson(sharedHeaders);

            std::wstring proxy;
            if (action.HasKey(L"proxy"))
            {
                auto pv = action.Lookup(L"proxy");
                if (pv.ValueType() != JsonValueType::String)
                {
                    error = L"图集 proxy 应为字符串";
                    return false;
                }
                proxy = std::wstring(pv.GetString());
                if (!IsValidGalleryProxy(proxy))
                {
                    error = L"proxy 应为 direct 或无凭据的 HTTP(S) 代理地址";
                    return false;
                }
            }

            std::wstring galleryId;
            for (wchar_t const* key : {L"gallery_id", L"galleryId"})
            {
                if (!action.HasKey(key)) continue;
                auto gv = action.Lookup(key);
                if (gv.ValueType() == JsonValueType::String)
                {
                    galleryId = std::wstring(gv.GetString());
                    if (galleryId.size() > 128)
                    {
                        error = L"图集标识过长";
                        return false;
                    }
                    for (wchar_t ch : galleryId)
                    {
                        if (ch < 0x20 || ch == 0x7f)
                        {
                            error = L"图集标识无效";
                            return false;
                        }
                    }
                }
                break;
            }

            std::vector<GalleryPage> pages;
            pages.reserve(count);
            bool online = false;
            for (auto const& item : paths)
            {
                GalleryPage page;
                if (item.ValueType() == JsonValueType::String)
                {
                    std::wstring s(item.GetString());
                    if (s.empty() || s.find_first_not_of(L" \t\r\n") == std::wstring::npos)
                    {
                        error = L"图片路径应为非空字符串或网络图片对象";
                        return false;
                    }
                    if (GalleryStartsWith(s, L"https://"))
                    {
                        if (!IsValidGalleryUrl(s))
                        {
                            error = L"HTTPS 地址无效";
                            return false;
                        }
                        page.url = WideToUtf8Str(s);
                        page.headers = WideToUtf8Str(sharedJson);
                        online = true;
                    }
                    else if (GalleryStartsWith(s, L"http://") || s.find(L"://") != std::wstring::npos)
                    {
                        error = L"仅接受不含账号的 HTTPS 地址";
                        return false;
                    }
                    else
                    {
                        if (!IsAbsoluteGalleryPath(s))
                        {
                            error = L"本地图片需使用绝对路径";
                            return false;
                        }
                        page.localPath = s;
                    }
                }
                else if (item.ValueType() == JsonValueType::Object)
                {
                    auto obj = item.GetObject();
                    if (!obj.HasKey(L"url") || obj.Lookup(L"url").ValueType() != JsonValueType::String)
                    {
                        error = L"网络图片需要字符串 url";
                        return false;
                    }
                    std::wstring s(obj.Lookup(L"url").GetString());
                    if (!IsValidGalleryUrl(s))
                    {
                        error = L"HTTPS 地址无效";
                        return false;
                    }
                    auto merged = sharedHeaders;
                    if (obj.HasKey(L"headers"))
                    {
                        auto hv = obj.Lookup(L"headers");
                        if (hv.ValueType() != JsonValueType::Object)
                        {
                            error = L"图集 headers 应为对象";
                            return false;
                        }
                        std::unordered_map<std::wstring, std::wstring> perPage;
                        if (!CollectGalleryHeaders(hv.GetObject(), true, perPage, error)) return false;
                        for (auto const& [name, value] : perPage) merged[name] = value;
                    }
                    page.url = WideToUtf8Str(s);
                    page.headers = WideToUtf8Str(GalleryHeadersJson(merged));
                    online = true;
                }
                else
                {
                    error = L"图片路径应为非空字符串或网络图片对象";
                    return false;
                }
                pages.push_back(std::move(page));
            }

            int pageIndex = 0;
            if (action.HasKey(L"page"))
            {
                auto pv = action.Lookup(L"page");
                if (pv.ValueType() != JsonValueType::Number)
                {
                    error = L"图集 page 应为整数";
                    return false;
                }
                double n = pv.GetNumber();
                if (!std::isfinite(n) || std::floor(n) != n || n < 1.0 || n > static_cast<double>(count))
                {
                    error = L"图集 page 超出页码范围";
                    return false;
                }
                pageIndex = static_cast<int>(n) - 1;
            }

            if (!hasTitle)
            {
                title = online ? L"在线图集" : L"图集";
            }

            auto s = CreateTab(TabKind::Image, title, L"\uEB9F");
            s->imgIsGallery = true;
            s->imgGalleryPages = std::move(pages);
            s->imgGalleryIndex = pageIndex;
            s->imgGalleryLoadSeq = 0;
            s->imgGalleryProxy = WideToUtf8Str(proxy);
            s->imgGalleryId = std::move(galleryId);
            s->imgGalleryPluginId = sourcePluginId;
            s->imgGalleryNotified = -1;
            s->file = nullptr;
            s->path.clear();
            s->imgFolderFiles.clear();
            s->imgFolderIndex = -1;
            s->imgRotationAngle = 0.0;
            s->imgFlipH = false;
            s->imgFlipV = false;
            InitializeImageZoomForSession(s);
            s->imgZoom = 1.0;
            s->imgEditing = false;
            s->view = BuildImageView(s);
            SelectTab(s->id);
            // The desktop host announces the starting page before replying to the
            // plugin request; later pages are announced after they decode.
            NotifyPluginGalleryEvent(s, false);
            LoadGalleryPageAsync(s);
            return true;
        }
        catch (...)
        {
            error = L"插件图集动作格式无效";
            return false;
        }
    }

    winrt::fire_and_forget MainPage::LoadGalleryPageAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->kind != TabKind::Image || !s->imgIsGallery) co_return;
        const int index = s->imgGalleryIndex;
        const int total = static_cast<int>(s->imgGalleryPages.size());
        if (index < 0 || index >= total) co_return;

        const uint64_t token = ++s->imgGalleryLoadSeq;
        const uint64_t tabId = s->id;
        auto dispatcher = Dispatcher();
        const std::wstring localPath = s->imgGalleryPages[index].localPath;
        const std::string remoteUrl = s->imgGalleryPages[index].url;
        const std::string remoteHeaders = s->imgGalleryPages[index].headers;
        const std::string proxy = s->imgGalleryProxy;

        auto alive = [this, s, tabId, token]()
        {
            auto it = m_tabs.find(tabId);
            return it != m_tabs.end() && it->second == s &&
                s->imgGalleryLoadSeq == token && s->imgIsGallery;
        };
        if (s->imgInfoText)
        {
            wchar_t buf[128]{};
            swprintf_s(buf, L"正在加载 %d / %d …", index + 1, total);
            s->imgInfoText.Text(buf);
        }
        if (s->imgControl) s->imgControl.Source(nullptr);
        // A new page invalidates whatever was cached for theme/checker rebuilds.
        s->imgViewerSource = nullptr;

        try
        {
            if (!localPath.empty())
            {
                StorageFile file{ nullptr };
                uint64_t byteSize = 0;
                bool decoded = false;
                try
                {
                    file = co_await StorageFile::GetFileFromPathAsync(hstring(localPath));
                    auto props = co_await file.GetBasicPropertiesAsync();
                    byteSize = props.Size();
                    auto stream = co_await file.OpenAsync(FileAccessMode::Read);
                    BitmapImage bmp;
                    co_await bmp.SetSourceAsync(stream);
                    if (!alive()) co_return;
                    SetGalleryPageLoaded(
                        s, bmp,
                        static_cast<uint32_t>(bmp.PixelWidth()),
                        static_cast<uint32_t>(bmp.PixelHeight()),
                        byteSize);
                    decoded = true;
                }
                catch (hresult_error const&)
                {
                    decoded = false;
                }
                if (decoded) co_return;
                if (!alive()) co_return;
                if (!file)
                {
                    ShowGalleryLoadError(s, L"无法打开本地图片文件");
                    co_return;
                }
                std::vector<uint8_t> bytes;
                try
                {
                    auto buffer = co_await FileIO::ReadBufferAsync(file);
                    bytes.resize(buffer.Length());
                    if (!bytes.empty())
                    {
                        auto reader = DataReader::FromBuffer(buffer);
                        reader.ReadBytes(bytes);
                    }
                }
                catch (hresult_error const&)
                {
                    ShowGalleryLoadError(s, L"无法读取本地图片文件");
                    co_return;
                }
                if (!alive()) co_return;
                std::optional<asako::FfiBitmap> localFallback;
                co_await winrt::resume_background();
                localFallback = asako::RustFfi::Instance().DecodeImagePreviewBgra(bytes, 4096);
                co_await winrt::resume_foreground(dispatcher);
                if (!alive()) co_return;
                if (!localFallback.has_value())
                {
                    ShowGalleryLoadError(s, L"无法解码这张图片（仅支持 JPEG、PNG、GIF、WebP）");
                    co_return;
                }
                WriteableBitmap wb(static_cast<int>(localFallback->width), static_cast<int>(localFallback->height));
                auto access = wb.PixelBuffer().as<::Windows::Storage::Streams::IBufferByteAccess>();
                byte* dst = nullptr;
                check_hresult(access->Buffer(&dst));
                std::memcpy(dst, localFallback->bgra.data(), localFallback->bgra.size());
                wb.Invalidate();
                SetGalleryPageLoaded(s, wb, localFallback->width, localFallback->height, byteSize);
                co_return;
            }

            asako::FfiBytesResult fetched;
            co_await winrt::resume_background();
            fetched = asako::RustFfi::Instance().FetchGalleryImage(remoteUrl, remoteHeaders, proxy);
            co_await winrt::resume_foreground(dispatcher);
            if (!alive()) co_return;
            if (!fetched.ok)
            {
                auto message = fetched.error.empty()
                    ? std::wstring(L"网络图片获取失败")
                    : Utf8ToWideStr(fetched.error);
                ShowGalleryLoadError(s, message);
                co_return;
            }

            bool decoded = false;
            try
            {
                InMemoryRandomAccessStream stream;
                DataWriter writer(stream);
                writer.WriteBytes(winrt::array_view<const uint8_t>(fetched.bytes));
                co_await writer.StoreAsync();
                co_await writer.FlushAsync();
                writer.DetachStream();
                stream.Seek(0);
                BitmapImage bmp;
                co_await bmp.SetSourceAsync(stream);
                if (!alive()) co_return;
                SetGalleryPageLoaded(
                    s, bmp,
                    static_cast<uint32_t>(bmp.PixelWidth()),
                    static_cast<uint32_t>(bmp.PixelHeight()),
                    static_cast<uint64_t>(fetched.bytes.size()));
                decoded = true;
            }
            catch (hresult_error const&)
            {
                decoded = false;
            }
            if (decoded) co_return;
            if (!alive()) co_return;

            // XAML's decoder may lack optional codecs (commonly WebP on images
            // with no WIC extension). Fall back to the bundled image engine,
            // which decodes a ≤4096 px preview through asakoview-image.
            const std::vector<uint8_t> bytes = std::move(fetched.bytes);
            std::optional<asako::FfiBitmap> fallback;
            co_await winrt::resume_background();
            fallback = asako::RustFfi::Instance().DecodeImagePreviewBgra(bytes, 4096);
            co_await winrt::resume_foreground(dispatcher);
            if (!alive()) co_return;
            if (!fallback.has_value())
            {
                ShowGalleryLoadError(s, L"无法解码这张图片（仅支持 JPEG、PNG、GIF、WebP）");
                co_return;
            }
            WriteableBitmap wb(static_cast<int>(fallback->width), static_cast<int>(fallback->height));
            auto access = wb.PixelBuffer().as<::Windows::Storage::Streams::IBufferByteAccess>();
            byte* dst = nullptr;
            check_hresult(access->Buffer(&dst));
            std::memcpy(dst, fallback->bgra.data(), fallback->bgra.size());
            wb.Invalidate();
            SetGalleryPageLoaded(s, wb, fallback->width, fallback->height, static_cast<uint64_t>(bytes.size()));
        }
        catch (hresult_error const& ex)
        {
            if (alive()) ShowGalleryLoadError(s, std::wstring(ex.message().c_str()));
        }
        catch (...)
        {
            if (alive()) ShowGalleryLoadError(s, L"加载图片时出现未知错误");
        }
    }

    void MainPage::SetGalleryPageLoaded(
        std::shared_ptr<TabSession> const& s,
        ImageSource const& source,
        uint32_t width,
        uint32_t height,
        uint64_t byteSize)
    {
        if (!s || !s->imgIsGallery) return;
        s->imgFileSize = byteSize;
        s->imgPixelW = width;
        s->imgPixelH = height;
        s->imgViewerSource = source;
        if (s->imgControl)
        {
            s->imgControl.Source(source);
            UpdateImageLayout(s);
        }
        if (s->imgInfoText)
        {
            wchar_t buf[160]{};
            swprintf_s(buf, L"%d / %zu  ·  %u × %u px",
                s->imgGalleryIndex + 1, s->imgGalleryPages.size(), width, height);
            std::wstring info = buf;
        if (byteSize > 0) info += L"  ·  " + FormatBytes(byteSize);
        s->imgInfoText.Text(info);
    }
    UpdateTopPageCounter(s);
    NotifyPluginGalleryEvent(s, false);
}

    void MainPage::ShowGalleryLoadError(std::shared_ptr<TabSession> const& s, std::wstring const& message)
    {
        if (!s || !s->imgIsGallery) return;
        std::wstring where = L"第 " + std::to_wstring(s->imgGalleryIndex + 1) + L" / " +
            std::to_wstring(s->imgGalleryPages.size()) + L" 页";
        if (s->imgInfoText)
        {
            s->imgInfoText.Text(where + L"加载失败：" + message + L"（按「重试」或左右方向键再次尝试）");
        }
        ShowToast(hstring(where + L"加载失败：" + message));
    }

    void MainPage::NotifyPluginGalleryEvent(std::shared_ptr<TabSession> const& s, bool closed)
    {
        if (!s || !s->imgIsGallery || s->imgGalleryId.empty() || s->imgGalleryPluginId.empty()) return;
        const int total = static_cast<int>(s->imgGalleryPages.size());
        if (total <= 0 || s->imgGalleryIndex < 0 || s->imgGalleryIndex >= total) return;
        if (!closed && s->imgGalleryNotified == s->imgGalleryIndex) return;
        if (!closed) s->imgGalleryNotified = s->imgGalleryIndex;
        try
        {
            JsonObject msg;
            msg.Insert(L"type", JsonValue::CreateStringValue(closed ? L"gallery_closed" : L"gallery_progress"));
            msg.Insert(L"galleryId", JsonValue::CreateStringValue(hstring(s->imgGalleryId)));
            msg.Insert(L"page", JsonValue::CreateNumberValue(static_cast<double>(s->imgGalleryIndex + 1)));
            msg.Insert(L"count", JsonValue::CreateNumberValue(static_cast<double>(total)));
            auto json = msg.Stringify();
            // The gallery id belongs to the plugin that opened the tab. Broadcast
            // only to that plugin's live views (sidebar + full-screen tabs).
            for (auto& [id, tab] : m_tabs)
            {
                if (tab && tab->kind == TabKind::PluginView &&
                    tab->pluginId == s->imgGalleryPluginId && tab->pluginWebView)
                {
                    if (auto core = tab->pluginWebView.CoreWebView2())
                    {
                        core.PostWebMessageAsJson(json);
                    }
                }
            }
            if (m_extWebView && m_extActivePluginId == s->imgGalleryPluginId)
            {
                if (auto core = m_extWebView.CoreWebView2())
                {
                    core.PostWebMessageAsJson(json);
                }
            }
        }
        catch (...) {}
    }
}
