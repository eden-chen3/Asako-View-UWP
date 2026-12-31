#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"
#include "Core/PluginVersion.h"

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        constexpr wchar_t const* kPluginViewModesKey = L"PluginViewModesV1";
        constexpr wchar_t const* kAsakoWebSdkJs = LR"ASAKO_SDK(
(() => {
  if (window !== window.top || location.origin !== "https://asako.invalid") return;
  const port = window.chrome && window.chrome.webview;
  if (!port) return;
  const pending = new Map();
  let sequence = 0, visible = false, active = false, initialized = false;
  let viewControls = false, hostShortcuts = false, barsControlled = false, fullscreen = false, barsCollapsed = false;
  function sync() {
    const next = initialized && visible && !document.hidden;
    if (active === next) return;
    active = next;
    window.dispatchEvent(new CustomEvent("asako:active", { detail: active }));
  }
  function leaveFullscreen() {
    if (!document.fullscreenElement || typeof document.exitFullscreen !== "function") return;
    try {
      const done = document.exitFullscreen();
      if (done && typeof done.catch === "function") done.catch(_ => {});
    } catch (_) {}
  }
  document.addEventListener("visibilitychange", sync);
  document.addEventListener("fullscreenchange", () => {
    if (viewControls) port.postMessage({ type: "view_fullscreen" });
  });
  window.addEventListener("keydown", event => {
    if (!hostShortcuts || event.repeat) return;
    const key = event.key;
    const code = event.code;
    if (viewControls && fullscreen && !event.ctrlKey && !event.altKey &&
        (key === "Escape" || key === "Esc" || key === "F10")) {
      event.preventDefault();
      event.stopImmediatePropagation();
      if (document.fullscreenElement) leaveFullscreen();
      else port.postMessage({ type: "view_fullscreen" });
      return;
    }
    const toggleBars = viewControls && barsControlled && (
      (!event.ctrlKey && !event.altKey && !event.shiftKey && key === "F11") ||
      (event.ctrlKey && event.shiftKey && !event.altKey &&
       (key === "b" || key === "B" || key === "f" || key === "F" ||
        code === "KeyB" || code === "KeyF")));
    if (toggleBars) {
      event.preventDefault();
      event.stopImmediatePropagation();
      barsCollapsed = !barsCollapsed;
      port.postMessage({ type: "view_bars", collapsed: barsCollapsed });
      return;
    }
    if (!event.ctrlKey || event.altKey) return;
    let action = "";
    if (event.shiftKey) {
      if (key === "Tab" || code === "Tab") action = "prev_tab";
      else if (code === "KeyO" || key === "o" || key === "O") action = "open_folder";
      else if (code === "KeyE" || key === "e" || key === "E") action = "toggle_tree";
      else if (code === "Comma" || key === "," || key === "<") action = "toggle_vertical_tabs";
    } else {
      if (code === "KeyW" || key === "w" || key === "W") action = "close_tab";
      else if (code === "KeyT" || key === "t" || key === "T") action = "new_home";
      else if (key === "Tab" || code === "Tab") action = "next_tab";
      else if (code === "KeyO" || key === "o" || key === "O") action = "open_file";
      else if (code === "Comma" || key === ",") action = "settings";
    }
    if (!action) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    port.postMessage({ type: "host_shortcut", action });
  }, true);
  // 1.13.2 Esc ownership: only a clean, unconsumed Esc reaches the host.
  const escLayers = 'dialog[open],:popover-open,[aria-modal=true],[role=dialog],[role=alertdialog],[role=menu],[role=listbox]';
  const escEditing = el => !!el && (el.isContentEditable ||
    (typeof el.matches === 'function' &&
     el.matches('input,textarea,select,iframe,[role=textbox],[role=combobox],[aria-expanded=true]')));
  const escBlocked = () => {
    if (document.fullscreenElement) return true;
    for (let el = document.activeElement; el; el = el.shadowRoot && el.shadowRoot.activeElement) {
      if (escEditing(el)) return true;
    }
    for (const el of document.querySelectorAll(escLayers)) {
      if (el.getClientRects().length && getComputedStyle(el).visibility === 'visible') return true;
    }
    return false;
  };
  let escPending = null;
  window.addEventListener('keydown', event => {
    if (!event.isTrusted || event.key !== 'Escape' || event.repeat) return;
    escPending = null;
    if (event.isComposing || event.composedPath().some(escEditing) || escBlocked()) return;
    escPending = event;
  }, true);
  window.addEventListener('keydown', event => {
    if (event !== escPending) return;
    escPending = null;
    if (event.defaultPrevented || !document.hasFocus() || escBlocked()) return;
    port.postMessage({ type: 'host_escape' });
  });
  window.addEventListener('blur', () => { escPending = null; });
  port.addEventListener("message", event => {
    const m = event.data;
    if (!m || typeof m !== "object") return;
    if (m.type === "asako:visibility") {
      event.stopImmediatePropagation();
      visible = !!m.active;
      sync();
    } else if (m.type === "init") {
      initialized = true;
      visible = true;
      viewControls = !!(m.capabilities && m.capabilities.view_controls);
      hostShortcuts = viewControls || !!(m.capabilities && m.capabilities.host_shortcuts);
      barsControlled = !!m.barsControlled;
      fullscreen = !!m.fullscreen;
      barsCollapsed = !!m.barsCollapsed;
      sync();
    } else if (m.type === "context") {
      barsControlled = !!m.barsControlled;
      fullscreen = !!m.fullscreen;
      barsCollapsed = !!m.barsCollapsed;
    } else if (m.type === "exit_fullscreen") {
      if (viewControls) leaveFullscreen();
    } else if (m.type === "reply") {
      const call = pending.get(m.id);
      if (!call) return;
      if (m.error === "Timeout") call.finish(new DOMException("Timeout", "TimeoutError"));
      else call.finish(m.error == null ? null : new Error(String(m.error)), m.data);
    }
  });
  function request(frame, { signal, timeoutMs = 35000 } = {}) {
    return new Promise((resolve, reject) => {
      if (signal && signal.aborted) return reject(signal.reason);
      if (!initialized) return reject(new Error("not_ready"));
      if (frame.type === "invoke" && !active) return reject(new Error("inactive"));
      const id = "asako:" + (++sequence);
      function finish(error, result) {
        if (!pending.delete(id)) return;
        clearTimeout(timer);
        if (signal) signal.removeEventListener("abort", abort);
        if (error != null) reject(error);
        else resolve(result);
      }
      function abort() {
        finish((signal && signal.reason) || new DOMException("Aborted", "AbortError"));
      }
      const timer = setTimeout(() => finish(new DOMException("Timeout", "TimeoutError")), timeoutMs);
      pending.set(id, { finish });
      if (signal) signal.addEventListener("abort", abort, { once: true });
      try { port.postMessage(Object.assign({}, frame, { id, timeoutMs: Math.floor(timeoutMs) })); }
      catch (err) { finish(err); }
    });
  }
  window.asako = Object.freeze({
    invoke(data, options) { return request({ type: "invoke", data }, options); },
    setTabStyle(style) { port.postMessage({ type: "tab_style", style }); },
    get active() { return active; }
  });
})();
)ASAKO_SDK";

        UIElement MakePluginRailIcon(std::wstring_view svgPathD, wchar_t const* fallbackGlyph, Color ink)
        {
            if (!svgPathD.empty() && svgPathD.size() <= 2048)
            {
                bool safe = true;
                for (wchar_t ch : svgPathD)
                {
                    bool ok = (ch >= L'A' && ch <= L'Z') || (ch >= L'a' && ch <= L'z') ||
                        (ch >= L'0' && ch <= L'9') || ch == L' ' || ch == L',' ||
                        ch == L'.' || ch == L'-' || ch == L'+';
                    if (!ok) { safe = false; break; }
                }
                if (safe)
                {
                    try
                    {
                        std::wstring xaml =
                            L"<Path xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' "
                            L"Width='24' Height='24' StrokeThickness='1.8' StrokeLineJoin='Round' "
                            L"StrokeStartLineCap='Round' StrokeEndLineCap='Round' Data='";
                        xaml.append(svgPathD);
                        xaml.append(L"'/>");
                        auto pathObj = Markup::XamlReader::Load(xaml).try_as<Shapes::Path>();
                        if (pathObj)
                        {
                            pathObj.Stroke(asako::ThemeManager::Brush(ink));
                            Viewbox vb;
                            vb.Width(16);
                            vb.Height(16);
                            vb.Child(pathObj);
                            return vb;
                        }
                    }
                    catch (...) {}
                }
            }
            FontIcon fi;
            fi.Glyph(fallbackGlyph);
            fi.FontSize(15);
            fi.Foreground(asako::ThemeManager::Brush(ink));
            return fi;
        }

        JsonObject BuildPluginColorsJson(asako::ThemePalette const& palette)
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
            return colors;
        }

        asako::PluginTabStyle ParsePluginTabDefaults(JsonObject const& view, std::wstring const& topIcon)
        {
            asako::PluginTabStyle defaults;
            std::wstring viewIcon;
            if (view.HasKey(L"icon") && view.Lookup(L"icon").ValueType() == JsonValueType::String)
            {
                viewIcon = std::wstring(view.Lookup(L"icon").GetString());
            }
            if (!viewIcon.empty() && asako::IsValidTabIcon(viewIcon))
            {
                defaults.icon = viewIcon;
            }
            else if (!topIcon.empty() && asako::IsValidTabIcon(topIcon))
            {
                defaults.icon = topIcon;
            }
            if (view.HasKey(L"tab_style") && view.Lookup(L"tab_style").ValueType() == JsonValueType::Object)
            {
                auto style = view.Lookup(L"tab_style").GetObject();
                auto readBadge = [&]()
                {
                    if (!style.HasKey(L"badge") || style.Lookup(L"badge").ValueType() != JsonValueType::String) return;
                    std::wstring badge;
                    if (asako::NormalizeTabBadge(std::wstring(style.Lookup(L"badge").GetString()), badge)) defaults.badge = badge;
                };
                auto readColor = [&](wchar_t const* key, std::optional<uint32_t>& target)
                {
                    if (!style.HasKey(key) || style.Lookup(key).ValueType() != JsonValueType::String) return;
                    uint32_t rgb = 0;
                    if (asako::TryParseTabColor(std::wstring(style.Lookup(key).GetString()), rgb)) target = rgb;
                };
                readBadge();
                readColor(L"accent", defaults.accent);
                readColor(L"tint", defaults.tint);
                readColor(L"dot", defaults.dot);
            }
            return defaults;
        }

        bool ParsePluginTabStylePatch(IJsonValue const& style, asako::PluginTabStylePatch& patch)
        {
            if (style.ValueType() == JsonValueType::Null)
            {
                patch.resetAll = true;
                return true;
            }
            if (style.ValueType() != JsonValueType::Object) return false;
            auto object = style.GetObject();
            if (object.Size() == 0)
            {
                patch.resetAll = true;
                return true;
            }
            auto read = [&](wchar_t const* key, asako::PluginTabStyleField& field) -> bool
            {
                if (!object.HasKey(key)) return true;
                auto value = object.Lookup(key);
                if (value.ValueType() == JsonValueType::Null)
                {
                    field.mode = asako::TabStyleFieldMode::Reset;
                    return true;
                }
                if (value.ValueType() != JsonValueType::String) return false;
                field.mode = asako::TabStyleFieldMode::Set;
                field.value = std::wstring(value.GetString());
                return true;
            };
            return read(L"title", patch.title) && read(L"icon", patch.icon) &&
                read(L"badge", patch.badge) && read(L"accent", patch.accent) &&
                read(L"tint", patch.tint) && read(L"dot", patch.dot);
        }

        Border MakePluginBadge(std::wstring const& text, Color background, Color foreground)
        {
            Border badge;
            badge.Background(asako::ThemeManager::Brush(background));
            badge.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
            badge.Padding(ThicknessHelper::FromLengths(8, 2, 8, 2));
            badge.VerticalAlignment(VerticalAlignment::Center);
            badge.HorizontalAlignment(HorizontalAlignment::Left);
            TextBlock label;
            label.Text(text);
            label.FontSize(10.5);
            label.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
            label.TextWrapping(TextWrapping::NoWrap);
            label.Foreground(asako::ThemeManager::Brush(foreground));
            badge.Child(label);
            return badge;
        }

    std::unordered_map<std::wstring, bool> ParseInstalledPluginIds(std::optional<std::string> const& jsonOpt)
        {
            std::unordered_map<std::wstring, bool> ids;
            if (!jsonOpt || jsonOpt->empty()) return ids;
            try
            {
                auto arr = JsonArray::Parse(Utf8ToWideStr(*jsonOpt));
                for (auto const& val : arr)
                {
                    if (val.ValueType() != JsonValueType::Object) continue;
                    auto obj = val.GetObject();
                    std::wstring id(obj.GetNamedString(L"id", L""));
                    if (!id.empty()) ids[id] = true;
                }
            }
            catch (...) {}
        return ids;
    }

    std::unordered_map<std::wstring, std::wstring> ParseInstalledPluginVersions(std::optional<std::string> const& jsonOpt)
    {
        std::unordered_map<std::wstring, std::wstring> versions;
        if (!jsonOpt || jsonOpt->empty()) return versions;
        try
        {
            auto arr = JsonArray::Parse(Utf8ToWideStr(*jsonOpt));
            for (auto const& val : arr)
            {
                if (val.ValueType() != JsonValueType::Object) continue;
                auto obj = val.GetObject();
                std::wstring id(obj.GetNamedString(L"id", L""));
                if (!id.empty()) versions[id] = std::wstring(obj.GetNamedString(L"version", L""));
            }
        }
        catch (...) {}
        return versions;
    }

    std::wstring VersionDisplay(std::wstring const& version)
    {
        if (version.empty()) return version;
        if (version.front() == L'v' || version.front() == L'V') return version;
        return L"v" + version;
    }

    struct MarketPluginInfo
    {
        std::wstring version;
        std::wstring repo;
        std::wstring branch;
        bool official = false;
    };

    std::optional<MarketPluginInfo> FindMarketPlugin(std::string const& marketJson, std::wstring const& id)
    {
        if (marketJson.empty() || id.empty()) return std::nullopt;
        try
        {
            auto arr = JsonArray::Parse(Utf8ToWideStr(marketJson));
            for (auto const& val : arr)
            {
                if (val.ValueType() != JsonValueType::Object) continue;
                auto obj = val.GetObject();
                if (std::wstring(obj.GetNamedString(L"id", L"")) != id) continue;
                MarketPluginInfo info;
                info.version = std::wstring(obj.GetNamedString(L"version", L""));
                info.repo = std::wstring(obj.GetNamedString(L"repo", L""));
                info.branch = std::wstring(obj.GetNamedString(L"branch", L""));
                info.official = obj.GetNamedBoolean(L"official", false);
                return info;
            }
        }
        catch (...) {}
        return std::nullopt;
    }

    size_t CountAvailablePluginUpdates(std::shared_ptr<PluginsDialogState> const& ui)
    {
        if (!ui || ui->marketJson.empty() || ui->installedPluginVersions.empty()) return 0;
        size_t count = 0;
        try
        {
            auto arr = JsonArray::Parse(Utf8ToWideStr(ui->marketJson));
            for (auto const& val : arr)
            {
                if (val.ValueType() != JsonValueType::Object) continue;
                auto obj = val.GetObject();
                const std::wstring id(obj.GetNamedString(L"id", L""));
                auto installed = ui->installedPluginVersions.find(id);
                if (installed == ui->installedPluginVersions.end()) continue;
                const std::wstring marketVersion(obj.GetNamedString(L"version", L""));
                if (asako::IsNewerPluginVersion(installed->second, marketVersion)) ++count;
            }
        }
        catch (...) {}
        return count;
    }

    std::wstring FindXamlSelectedTextInTree(DependencyObject const& node, int depth = 0)
        {
            if (!node || depth > 64) return {};
            try
            {
                if (auto rtb = node.try_as<RichTextBlock>())
                {
                    auto selected = rtb.SelectedText();
                    if (selected.size() > 0) return std::wstring(selected.c_str());
                }
                if (auto tb = node.try_as<TextBlock>())
                {
                    auto selected = tb.SelectedText();
                    if (selected.size() > 0) return std::wstring(selected.c_str());
                }
                int children = VisualTreeHelper::GetChildrenCount(node);
                for (int i = 0; i < children; ++i)
                {
                    auto found = FindXamlSelectedTextInTree(VisualTreeHelper::GetChild(node, i), depth + 1);
                    if (!found.empty()) return found;
                }
            }
            catch (...) {}
            return {};
        }

        void AppendPluginCodepoint(std::wstring& out, uint32_t cp)
        {
            if (cp == 0) return;
            if (cp <= 0xFFFF)
            {
                if (cp >= 0xD800 && cp <= 0xDFFF) return;
                out.push_back(static_cast<wchar_t>(cp));
            }
            else if (cp <= 0x10FFFF)
            {
                cp -= 0x10000;
                out.push_back(static_cast<wchar_t>(0xD800 + (cp >> 10)));
                out.push_back(static_cast<wchar_t>(0xDC00 + (cp & 0x3FF)));
            }
        }

        struct HostCallbackCtx
        {
            winrt::Windows::UI::Core::CoreDispatcher dispatcher{ nullptr };
        };
        HostCallbackCtx g_hostCbCtx{};

        winrt::fire_and_forget HostRevealDirWork(std::wstring path, std::shared_ptr<std::promise<int32_t>> done)
        {
            try
            {
                auto folder = co_await StorageFolder::GetFolderFromPathAsync(path);
                bool ok = co_await Launcher::LaunchFolderAsync(folder);
                done->set_value(ok ? 0 : -2);
            }
            catch (...) { done->set_value(-3); }
        }

        winrt::fire_and_forget HostPickFolderWork(std::shared_ptr<std::promise<std::string>> done)
        {
            try
            {
                FolderPicker picker;
                picker.SuggestedStartLocation(PickerLocationId::Downloads);
                picker.FileTypeFilter().Append(L"*");
                auto folder = co_await picker.PickSingleFolderAsync();
                done->set_value(folder ? WideToUtf8Str(folder.Path()) : std::string{});
            }
            catch (...) { done->set_value({}); }
        }

        int32_t __cdecl HostRevealDirUtf8(void* userData, const char* pathUtf8, size_t len)
        {
            auto* ctx = static_cast<HostCallbackCtx*>(userData);
            if (!ctx || !ctx->dispatcher || !pathUtf8 || len == 0) return -1;
            std::wstring path = Utf8ToWideStr(std::string_view(pathUtf8, len));
            try
            {
                auto done = std::make_shared<std::promise<int32_t>>();
                auto fut = done->get_future();
                ctx->dispatcher.RunAsync(CoreDispatcherPriority::Normal, [path, done]()
                {
                    HostRevealDirWork(path, done);
                });
                return fut.get();
            }
            catch (...) { return -4; }
        }

        int32_t __cdecl HostPickFolderUtf8(void* userData, const char*, size_t, AsakoBuffer* outPath)
        {
            auto* ctx = static_cast<HostCallbackCtx*>(userData);
            if (!ctx || !ctx->dispatcher || !outPath) return -1;
            *outPath = {};
            try
            {
                auto done = std::make_shared<std::promise<std::string>>();
                auto fut = done->get_future();
                ctx->dispatcher.RunAsync(CoreDispatcherPriority::Normal, [done]()
                {
                    HostPickFolderWork(done);
                });
                std::string picked = fut.get();
                if (!picked.empty())
                {
                    *outPath = asako::RustFfi::Instance().AllocRustBuffer(
                        reinterpret_cast<const uint8_t*>(picked.data()), picked.size());
                }
                return 0;
            }
            catch (...) { return -2; }
        }

        // AppContainer-native replacement for classic DPAPI CryptProtectData/CryptUnprotectData
        int32_t __cdecl HostProtectBytes(void*, const uint8_t* data, size_t len, AsakoBuffer* outBuf)
        {
            if (!outBuf || (!data && len > 0)) return -1;
            *outBuf = {};
            try
            {
                DataProtectionProvider provider(L"LOCAL=user");
                auto input = CryptographicBuffer::CreateFromByteArray(winrt::array_view<const uint8_t>(data, data + len));
                auto protectedBuf = provider.ProtectAsync(input).get();
                winrt::com_array<uint8_t> arr;
                CryptographicBuffer::CopyToByteArray(protectedBuf, arr);
                *outBuf = asako::RustFfi::Instance().AllocRustBuffer(arr.data(), arr.size());
                return 0;
            }
            catch (...) { return -2; }
        }

        int32_t __cdecl HostUnprotectBytes(void*, const uint8_t* data, size_t len, AsakoBuffer* outBuf)
        {
            if (!outBuf || (!data && len > 0)) return -1;
            *outBuf = {};
            try
            {
                DataProtectionProvider provider;
                auto input = CryptographicBuffer::CreateFromByteArray(winrt::array_view<const uint8_t>(data, data + len));
                auto plainBuf = provider.UnprotectAsync(input).get();
                winrt::com_array<uint8_t> arr;
                CryptographicBuffer::CopyToByteArray(plainBuf, arr);
                *outBuf = asako::RustFfi::Instance().AllocRustBuffer(arr.data(), arr.size());
                return 0;
            }
            catch (...) { return -2; }
        }
    }

    void MainPage::InitPluginHost()
    {
        if (m_pluginHostReady || !asako::RustFfi::Instance().EnsureLoaded()) return;
        g_hostCbCtx.dispatcher = Dispatcher();
        AsakoUwpHostCallbacks cbs{};
        cbs.user_data = &g_hostCbCtx;
        cbs.reveal_dir_utf8 = &HostRevealDirUtf8;
        cbs.pick_folder_utf8 = &HostPickFolderUtf8;
        cbs.protect_bytes = &HostProtectBytes;
        cbs.unprotect_bytes = &HostUnprotectBytes;

        try
        {
            std::wstring localRoot(ApplicationData::Current().LocalFolder().Path());
            std::wstring pluginsPath = localRoot + L"\\plugins";
            m_pluginHostReady = asako::RustFfi::Instance().InitPluginHost(WideToUtf8Str(pluginsPath), &cbs);
        }
        catch (...) {}
    }

    void MainPage::OnPluginsClick(IInspectable const&, RoutedEventArgs const&)
    {
        SetExtRailOpen(!m_extRailOpen);
        if (m_extRailOpen) RefreshExtRailAsync(false);
    }

    void MainPage::OnPluginsRightTapped(IInspectable const&, RightTappedRoutedEventArgs const& e)
    {
        e.Handled(true);
        ShowPluginsDialogAsync();
    }

    void MainPage::OnExtViewCloseClick(IInspectable const&, RoutedEventArgs const&)
    {
        SetExtViewOpen(false);
    }

    void MainPage::OnExtManageClick(IInspectable const&, RoutedEventArgs const&)
    {
        ShowPluginsDialogAsync();
    }

    void MainPage::SetExtRailOpen(bool open)
    {
        m_extRailOpen = open;
        const bool visible = open && !m_domFullscreen.Active() && !m_immersiveFullscreen;
        ExtRailCol().Width(visible ? GridLengthHelper::FromPixels(44) : GridLengthHelper::FromPixels(0));
        ExtRailDividerCol().Width(visible ? GridLengthHelper::FromPixels(1) : GridLengthHelper::FromPixels(0));
        ExtRailPanel().Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
        ExtRailDivider().Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
        if (!open) SetExtViewOpen(false);
    }

    void MainPage::SetExtViewOpen(bool open, double width)
    {
        m_extViewOpen = open;
        if (open) m_extViewWidth = std::clamp(width, 300.0, 560.0);
        const bool visible = open && !m_domFullscreen.Active() && !m_immersiveFullscreen;
        ExtPanelCol().Width(visible ? GridLengthHelper::FromPixels(m_extViewWidth) : GridLengthHelper::FromPixels(0));
        ExtPanelDividerCol().Width(visible ? GridLengthHelper::FromPixels(1) : GridLengthHelper::FromPixels(0));
        ExtViewPanel().Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
        ExtPanelDivider().Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
        if (m_extWebView && m_extWebView.CoreWebView2())
        {
            try
            {
                JsonObject vis;
                vis.Insert(L"type", JsonValue::CreateStringValue(L"asako:visibility"));
                vis.Insert(L"active", JsonValue::CreateBooleanValue(visible));
                m_extWebView.CoreWebView2().PostWebMessageAsJson(vis.Stringify());
            }
            catch (...) {}
        }
        if (!open)
        {
            m_extActiveViewKey.clear();
        }
    }

    void MainPage::SendExtWebViewThemeContext(bool isInit)
    {
        if (!m_extWebView || !m_extWebView.CoreWebView2()) return;
        try
        {
            auto core = m_extWebView.CoreWebView2();
            if (isInit)
            {
                JsonObject vis;
                vis.Insert(L"type", JsonValue::CreateStringValue(L"asako:visibility"));
                vis.Insert(L"active", JsonValue::CreateBooleanValue(m_extViewOpen));
                core.PostWebMessageAsJson(vis.Stringify());
            }

            JsonObject colors = BuildPluginColorsJson(m_palette);

            JsonObject msg;
            msg.Insert(L"type", JsonValue::CreateStringValue(isInit ? L"init" : L"context"));
            msg.Insert(L"language", JsonValue::CreateStringValue(L"zh-CN"));
            msg.Insert(L"dark", JsonValue::CreateBooleanValue(m_palette.isDark));
            msg.Insert(L"colors", colors);
            JsonObject caps;
            if (isInit) caps.Insert(L"host_shortcuts", JsonValue::CreateBooleanValue(true));
            msg.Insert(L"capabilities", caps);
            if (auto s = GetActiveSession(); s && s->kind != TabKind::Home)
            {
                JsonObject doc;
                doc.Insert(L"id", JsonValue::CreateStringValue(std::to_wstring(s->id)));
                doc.Insert(L"title", JsonValue::CreateStringValue(s->title));
                doc.Insert(L"page", JsonValue::CreateNumberValue(s->kind == TabKind::Pdf ? s->pdfPageIndex + 1 : 1));
                doc.Insert(L"count", JsonValue::CreateNumberValue(s->kind == TabKind::Pdf ? std::max(1, s->pdfPageCount) : 1));
                msg.Insert(L"document", doc);
            }
            core.PostWebMessageAsJson(msg.Stringify());
        }
        catch (...) {}
    }

    bool MainPage::ApplyPluginActions(std::wstring const& rawJson, IJsonValue& replyData, std::wstring& error, std::wstring const& sourcePluginId)
    {
        error.clear();
        replyData = JsonValue::CreateNullValue();
        auto parsed = JsonValue::CreateNullValue();
        try
        {
            parsed = JsonValue::Parse(rawJson);
        }
        catch (hresult_error const&)
        {
            error = L"插件返回了无效的 JSON";
            return false;
        }

        auto applyOne = [&](IJsonValue const& item) -> bool
        {
            if (item.ValueType() == JsonValueType::Object)
            {
                auto obj = item.GetObject();
                std::wstring action;
                if (obj.HasKey(L"action") && obj.Lookup(L"action").ValueType() == JsonValueType::String)
                {
                    action = std::wstring(obj.Lookup(L"action").GetString());
                }
                if (action.empty())
                {
                    // 兼容直接返回数据对象的旧处理器。
                    replyData = item;
                    return true;
                }
                auto textOf = [&](wchar_t const* key) -> std::wstring
                {
                    if (!obj.HasKey(key)) return {};
                    auto v = obj.Lookup(key);
                    if (v.ValueType() != JsonValueType::String) return {};
                    return std::wstring(v.GetString());
                };

                if (action == L"reply")
                {
                    if (obj.HasKey(L"data")) replyData = obj.Lookup(L"data");
                    else replyData = JsonValue::CreateNullValue();
                    return true;
                }
                if (action == L"toast")
                {
                    auto message = textOf(L"message");
                    if (message.empty())
                    {
                        error = L"插件动作 toast 缺少 message";
                        return false;
                    }
                    ShowToast(hstring(message));
                    return true;
                }
                if (action == L"copy")
                {
                    auto text = textOf(L"text");
                    if (text.empty())
                    {
                        error = L"插件动作 copy 缺少 text";
                        return false;
                    }
                    DataPackage dp;
                    dp.SetText(hstring(text));
                    Clipboard::SetContent(dp);
                    auto toast = textOf(L"toast");
                    if (!toast.empty()) ShowToast(hstring(toast));
                    return true;
                }
                if (action == L"open_url")
                {
                    auto url = textOf(L"url");
                    // 与原版保持一致：仅放行 http/https，拒绝 file:// 和自定义协议。
                    if (url.rfind(L"http://", 0) != 0 && url.rfind(L"https://", 0) != 0)
                    {
                        error = L"仅支持打开 http 或 https 链接";
                        return false;
                    }
                    OpenPluginExternalUrlAsync(url);
                    return true;
                }
                if (action == L"open_gallery")
                {
                    return OpenPluginGalleryFromAction(obj, sourcePluginId, error);
                }
                if (action == L"error")
                {
                    error = textOf(L"message");
                    if (error.empty()) error = L"插件返回了错误";
                    return false;
                }
                if (action == L"log") return true;
                error = L"不支持的插件动作：" + action;
                return false;
            }
            replyData = item;
            return true;
        };

        if (parsed.ValueType() == JsonValueType::Array)
        {
            for (auto const& item : parsed.GetArray())
            {
                if (!applyOne(item)) return false;
            }
        }
        else if (!applyOne(parsed))
        {
            return false;
        }
        return true;
    }

    winrt::fire_and_forget MainPage::OpenPluginExternalUrlAsync(std::wstring url)
    {
        auto lifetime = get_strong();
        try
        {
            bool launched = co_await Launcher::LaunchUriAsync(Uri{url});
            if (!launched) ShowToast(L"无法打开链接");
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"无法打开链接：" + ex.message());
        }
    }

    winrt::fire_and_forget MainPage::HandleExtWebMessageInvokeAsync(
        wv2::CoreWebView2 core,
        std::wstring pluginId,
        std::wstring handlerName,
        std::wstring reqId,
        std::wstring dataJson)
    {
        auto lifetime = get_strong();
        auto dispatcher = Dispatcher();
        std::wstring ctxW = L"{\"message\":" + (dataJson.empty() ? L"null" : dataJson) + L"}";
        std::string pid = WideToUtf8Str(pluginId);
        std::string hid = WideToUtf8Str(handlerName);
        std::string ctxUtf8 = WideToUtf8Str(ctxW);

        std::pair<bool, std::string> res;
        co_await winrt::resume_background();
        res = asako::RustFfi::Instance().RunPluginCommand(pid, hid, ctxUtf8);
        co_await winrt::resume_foreground(dispatcher);

        try
        {
            JsonObject reply;
            reply.Insert(L"type", JsonValue::CreateStringValue(L"reply"));
            reply.Insert(L"id", JsonValue::CreateStringValue(reqId));
            if (res.first)
            {
                auto replyData = JsonValue::CreateNullValue();
                std::wstring actionError;
                if (ApplyPluginActions(Utf8ToWideStr(res.second), replyData, actionError, pluginId))
                {
                    reply.Insert(L"data", replyData);
                }
                else
                {
                    reply.Insert(L"error", JsonValue::CreateStringValue(actionError));
                }
            }
            else
            {
                std::wstring errText = Utf8ToWideStr(res.second);
                if (!errText.empty() && errText.front() == L'{')
                {
                    try
                    {
                        auto parsed = JsonObject::Parse(errText);
                        errText = std::wstring(parsed.GetNamedString(L"message", errText));
                    }
                    catch (...) {}
                }
                reply.Insert(L"error", JsonValue::CreateStringValue(errText));
            }
            core.PostWebMessageAsJson(reply.Stringify());
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::OpenPluginWebViewAsync(
        std::wstring pluginId,
        std::wstring pluginDir,
        std::wstring pageRel,
        std::wstring title,
        std::wstring handlerName,
        double preferredWidth)
    {
        auto lifetime = get_strong();
        std::wstring viewKey = pluginId + L"/" + pageRel;
        if (m_extViewOpen && m_extActiveViewKey == viewKey)
        {
            SetExtViewOpen(false);
            co_return;
        }

        SetExtRailOpen(true);
        ExtViewTitle().Text(title);
        m_extActivePluginId = pluginId;
        m_extActiveViewKey = viewKey;
        m_extActivePluginDir = pluginDir;
        m_extActiveHandler = handlerName;
        SetExtViewOpen(true, preferredWidth);

        try
        {
            if (!m_extWebView)
            {
                m_extWebView = muxc::WebView2();
                m_extWebView.HorizontalAlignment(HorizontalAlignment::Stretch);
                m_extWebView.VerticalAlignment(VerticalAlignment::Stretch);
                ExtWebViewHost().Child(m_extWebView);
            }
            co_await m_extWebView.EnsureCoreWebView2Async();
            auto core = m_extWebView.CoreWebView2();
            if (!core)
            {
                ShowToast(L"WebView2 运行时初始化失败");
                co_return;
            }
            try
            {
                // Sidebar extensions also use the injected host-shortcut bridge;
                // let those combinations reach the SDK instead of browser UI.
                core.Settings().AreBrowserAcceleratorKeysEnabled(false);
            }
            catch (...) {}

            if (!m_extWebViewEventsWired)
            {
                m_extWebViewEventsWired = true;
                co_await core.AddScriptToExecuteOnDocumentCreatedAsync(kAsakoWebSdkJs);
                core.NavigationCompleted([weak = get_weak()](wv2::CoreWebView2 const&, wv2::CoreWebView2NavigationCompletedEventArgs const&)
                {
                    if (auto self = weak.get()) self->SendExtWebViewThemeContext(true);
                });
                core.WebMessageReceived([weak = get_weak()](wv2::CoreWebView2 const& sender, wv2::CoreWebView2WebMessageReceivedEventArgs const& args)
                {
                    auto self = weak.get();
                    if (!self) return;
                    try
                    {
                        auto msg = JsonObject::Parse(args.WebMessageAsJson());
                        std::wstring type(msg.GetNamedString(L"type", L""));
                        std::wstring reqId(msg.GetNamedString(L"id", L""));
                        if (type == L"invoke" && !reqId.empty())
                        {
                            if (self->m_extActiveHandler.empty())
                            {
                                JsonObject reply;
                                reply.Insert(L"type", JsonValue::CreateStringValue(L"reply"));
                                reply.Insert(L"id", JsonValue::CreateStringValue(reqId));
                                reply.Insert(L"error", JsonValue::CreateStringValue(L"handler_not_declared"));
                                sender.PostWebMessageAsJson(reply.Stringify());
                                return;
                            }
                            std::wstring dataJson = msg.HasKey(L"data") ? std::wstring(msg.Lookup(L"data").Stringify()) : L"null";
                            self->HandleExtWebMessageInvokeAsync(sender, self->m_extActivePluginId, self->m_extActiveHandler, reqId, dataJson);
                        }
                        else if (type == L"selection" && !reqId.empty())
                        {
                            std::wstring sel;
                            if (auto s = self->GetActiveSession())
                            {
                                sel = self->CaptureCurrentSelection(s);
                                if (sel.empty()) sel = s->pluginSelectionCache;
                            }
                            JsonObject reply;
                            reply.Insert(L"type", JsonValue::CreateStringValue(L"reply"));
                            reply.Insert(L"id", JsonValue::CreateStringValue(reqId));
                            reply.Insert(L"data", JsonValue::CreateStringValue(sel));
                            sender.PostWebMessageAsJson(reply.Stringify());
                        }
                        else if (type == L"host_shortcut")
                        {
                            if (!self->m_extViewOpen || self->m_extActiveViewKey.empty()) return;
                            std::wstring action(msg.GetNamedString(L"action", L""));
                            if (action.empty()) return;
                            auto weakSelf = weak;
                            const std::wstring viewKey = self->m_extActiveViewKey;
                            self->Dispatcher().RunAsync(CoreDispatcherPriority::Normal,
                                [weakSelf, viewKey, action]()
                                {
                                    if (auto live = weakSelf.get())
                                        live->ExecuteSidebarHostShortcut(viewKey, action);
                                });
                        }
                    }
                    catch (...) {}
                });
            }

            core.SetVirtualHostNameToFolderMapping(L"asako.invalid", pluginDir, wv2::CoreWebView2HostResourceAccessKind::Allow);
            std::wstring rel = pageRel;
            std::replace(rel.begin(), rel.end(), L'\\', L'/');
            while (!rel.empty() && rel.front() == L'/') rel.erase(rel.begin());
            core.Navigate(L"https://asako.invalid/" + rel);
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"打开扩展 WebView2 视图失败：" + ex.message());
        }
    }

    void MainPage::LoadPluginViewModes()
    {
        m_pluginViewModes.clear();
        try
        {
            auto value = ApplicationData::Current().LocalSettings().Values().TryLookup(kPluginViewModesKey);
            if (!value) return;
            std::wstring raw(unbox_value<hstring>(value));
            size_t pos = 0;
            while (pos < raw.size())
            {
                size_t nl = raw.find(L'\n', pos);
                std::wstring_view line = (nl == std::wstring::npos)
                    ? std::wstring_view(raw).substr(pos)
                    : std::wstring_view(raw).substr(pos, nl - pos);
                auto cols = SplitTabs(line);
                if (cols.size() >= 3 && !cols[0].empty() && (cols[2] == L"sidebar" || cols[2] == L"tab"))
                {
                    std::wstring key = cols[0];
                    key.push_back(L'\t');
                    key += cols[1];
                    m_pluginViewModes[key] = cols[2];
                }
                if (nl == std::wstring::npos) break;
                pos = nl + 1;
            }
        }
        catch (...) {}
    }

    void MainPage::SavePluginViewModes() const
    {
        try
        {
            std::wstring packed;
            for (auto const& [key, mode] : m_pluginViewModes)
            {
                if (!packed.empty()) packed.push_back(L'\n');
                packed += key;
                packed.push_back(L'\t');
                packed += mode;
            }
            ApplicationData::Current().LocalSettings().Values().Insert(
                kPluginViewModesKey, box_value(packed));
        }
        catch (...) {}
    }

    std::wstring MainPage::GetPluginViewModePreference(std::wstring const& pluginId, std::wstring const& viewId) const
    {
        std::wstring key = pluginId;
        key.push_back(L'\t');
        key += viewId;
        auto it = m_pluginViewModes.find(key);
        return (it == m_pluginViewModes.end()) ? std::wstring{} : it->second;
    }

    void MainPage::SetPluginViewModePreference(std::wstring const& pluginId, std::wstring const& viewId, std::wstring const& mode)
    {
        std::wstring key = pluginId;
        key.push_back(L'\t');
        key += viewId;
        if (mode == L"sidebar" || mode == L"tab") m_pluginViewModes[key] = mode;
        else m_pluginViewModes.erase(key);
        SavePluginViewModes();
    }

    std::wstring MainPage::ResolvePluginViewLocation(std::wstring const& pluginId, std::wstring const& viewId, std::wstring const& manifestLocation) const
    {
        auto pref = GetPluginViewModePreference(pluginId, viewId);
        if (pref == L"sidebar" || pref == L"tab") return pref;
        // Upstream ViewLocation defaults to Tab; only an explicit "sidebar"
        // keeps a view in the right-hand panel.
        return (manifestLocation == L"sidebar") ? L"sidebar" : L"tab";
    }

    void MainPage::OpenPluginView(
        std::wstring const& pluginId,
        std::wstring const& pluginDir,
        std::wstring const& viewId,
        std::wstring const& pageRel,
        std::wstring const& title,
        std::wstring const& handlerName,
        std::wstring const& location,
        double preferredWidth,
        uint32_t api,
        asako::PluginTabStyle const& tabDefaults,
        bool toggleSidebarIfSame)
    {
        const std::wstring resolved = ResolvePluginViewLocation(pluginId, viewId, location);
        if (resolved == L"sidebar")
        {
            // Moving the same page into the side panel should not leave a
            // duplicate full-screen copy behind.
            std::vector<uint64_t> toClose;
            for (auto const& entry : m_tabs)
            {
                auto const& tab = entry.second;
                if (tab && tab->kind == TabKind::PluginView &&
                    tab->pluginId == pluginId && tab->pluginViewId == viewId)
                    toClose.push_back(entry.first);
            }
            for (auto closeId : toClose) CloseTab(closeId);
            if (!toggleSidebarIfSame && m_extViewOpen && m_extActivePluginId == pluginId &&
                m_extActiveViewKey == pluginId + L"/" + pageRel)
            {
                return;
            }
            OpenPluginWebViewAsync(pluginId, pluginDir, pageRel, title, handlerName, preferredWidth);
        }
        else
        {
            if (m_extViewOpen && m_extActivePluginId == pluginId &&
                m_extActiveViewKey == pluginId + L"/" + pageRel)
            {
                SetExtViewOpen(false);
            }
            OpenPluginViewTabAsync(pluginId, pluginDir, viewId, pageRel, title, handlerName, api, tabDefaults);
        }
    }

    winrt::fire_and_forget MainPage::OpenPluginViewTabAsync(
        std::wstring pluginId,
        std::wstring pluginDir,
        std::wstring viewId,
        std::wstring pageRel,
        std::wstring title,
        std::wstring handlerName,
        uint32_t api,
        asako::PluginTabStyle tabDefaults)
    {
        auto lifetime = get_strong();
        for (auto const& entry : m_tabs)
        {
            const uint64_t id = entry.first;
            auto const& existing = entry.second;
            if (existing && existing->kind == TabKind::PluginView &&
                existing->pluginId == pluginId && existing->pluginViewId == viewId)
            {
                SelectTab(id);
                co_return;
            }
        }
        auto s = CreateTab(TabKind::PluginView, title.empty() ? pluginId : title, L"\uEA86");
        s->pluginId = std::move(pluginId);
        s->pluginViewId = std::move(viewId);
        s->pluginDir = std::move(pluginDir);
        s->pluginPageRel = pageRel.empty() ? std::wstring(L"index.html") : pageRel;
        s->pluginHandler = std::move(handlerName);
        s->pluginApi = std::max<uint32_t>(1, api);
        s->pluginTabDefaults = tabDefaults;
        s->pluginTabLook = std::move(tabDefaults);
        UpdateTabHeader(s);
        s->view = BuildPluginViewTab(s);
        SelectTab(s->id);
    }

    FrameworkElement MainPage::BuildPluginViewTab(std::shared_ptr<TabSession> const& s)
    {
        Border host;
        host.Background(asako::ThemeManager::Brush(m_palette.canvas));
        host.HorizontalAlignment(HorizontalAlignment::Stretch);
        host.VerticalAlignment(VerticalAlignment::Stretch);
        s->pluginHost = host;
        // WebView2 in UWP initializes reliably only after its host has entered
        // the visual tree, so wait for Loaded rather than starting from the
        // constructor path.
        std::weak_ptr<TabSession> ws = s;
        host.Loaded([weak = get_weak(), ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto self = weak.get();
            auto session = ws.lock();
            if (!self || !session || session->kind != TabKind::PluginView ||
                !session->pluginHost || session->pluginWebView) return;
            self->StartPluginTabAsync(session);
        });
        return host;
    }

    winrt::fire_and_forget MainPage::StartPluginTabAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->kind != TabKind::PluginView || !s->pluginHost) co_return;
        auto web = muxc::WebView2();
        web.HorizontalAlignment(HorizontalAlignment::Stretch);
        web.VerticalAlignment(VerticalAlignment::Stretch);
        const uint64_t token = ++s->pluginToken;
        s->pluginWebView = web;
        s->pluginHost.Child(web);
        try
        {
            co_await web.EnsureCoreWebView2Async();
            if (m_tabs.find(s->id) == m_tabs.end() || s->pluginToken != token || !s->pluginWebView) co_return;
            auto core = web.CoreWebView2();
            if (!core)
            {
                ShowToast(L"WebView2 运行时初始化失败，无法打开插件视图");
                co_return;
            }
            try
            {
                core.Settings().AreDefaultContextMenusEnabled(false);
                core.Settings().IsZoomControlEnabled(false);
                // Match the desktop extension host: page/host shortcuts must
                // reach the injected SDK instead of the built-in browser UI.
                core.Settings().AreBrowserAcceleratorKeysEnabled(false);
            }
            catch (...) {}
            co_await core.AddScriptToExecuteOnDocumentCreatedAsync(kAsakoWebSdkJs);
            if (m_tabs.find(s->id) == m_tabs.end() || s->pluginToken != token || !s->pluginWebView) co_return;

            std::weak_ptr<TabSession> ws = s;
            core.NavigationCompleted([weak = get_weak(), ws, token](
                wv2::CoreWebView2 const&, wv2::CoreWebView2NavigationCompletedEventArgs const&)
            {
                auto self = weak.get();
                auto s = ws.lock();
                if (!self || !s || s->pluginToken != token ||
                    s->kind != TabKind::PluginView || !s->pluginWebView) return;
                self->SendPluginTabContext(s, true);
            });
            core.WebMessageReceived([weak = get_weak(), ws, token](
                wv2::CoreWebView2 const& sender, wv2::CoreWebView2WebMessageReceivedEventArgs const& args)
            {
                auto self = weak.get();
                auto s = ws.lock();
                if (!self || !s || s->pluginToken != token ||
                    s->kind != TabKind::PluginView || !s->pluginWebView) return;
                try
                {
                    auto msg = JsonObject::Parse(args.WebMessageAsJson());
                    std::wstring type(msg.GetNamedString(L"type", L""));
                    std::wstring reqId(msg.GetNamedString(L"id", L""));
                    if (type == L"invoke" && !reqId.empty())
                    {
                        if (s->pluginHandler.empty())
                        {
                            JsonObject reply;
                            reply.Insert(L"type", JsonValue::CreateStringValue(L"reply"));
                            reply.Insert(L"id", JsonValue::CreateStringValue(winrt::hstring(reqId)));
                            reply.Insert(L"error", JsonValue::CreateStringValue(L"handler_not_declared"));
                            sender.PostWebMessageAsJson(reply.Stringify());
                            return;
                        }
                        std::wstring dataJson = msg.HasKey(L"data") ? std::wstring(msg.Lookup(L"data").Stringify()) : L"null";
                        self->HandleExtWebMessageInvokeAsync(sender, s->pluginId, s->pluginHandler, reqId, dataJson);
                    }
                    else if (type == L"selection" && !reqId.empty())
                    {
                        std::wstring sel;
                        if (auto active = self->GetActiveSession())
                        {
                            sel = self->CaptureCurrentSelection(active);
                            if (sel.empty()) sel = active->pluginSelectionCache;
                        }
                        JsonObject reply;
                        reply.Insert(L"type", JsonValue::CreateStringValue(L"reply"));
                        reply.Insert(L"id", JsonValue::CreateStringValue(winrt::hstring(reqId)));
                        reply.Insert(L"data", JsonValue::CreateStringValue(winrt::hstring(sel)));
                        sender.PostWebMessageAsJson(reply.Stringify());
                    }
                    else if (type == L"view_bars")
                    {
                        if (self->GetActiveSession() != s || !msg.HasKey(L"collapsed")) return;
                        auto collapsedValue = msg.Lookup(L"collapsed");
                        if (collapsedValue.ValueType() != JsonValueType::Boolean) return;
                        s->viewControls.ApplyBarsMessage(collapsedValue.GetBoolean());
                        self->ApplyPluginChromeState();
                        self->SendPluginTabContext(s, false);
                    }
                    else if (type == L"view_fullscreen")
                    {
                        if (self->GetActiveSession() != s) return;
                        bool full = false;
                        try { full = sender.ContainsFullScreenElement(); } catch (...) {}
                        if (full) self->EnterPluginDomFullscreen(s);
                        else self->ExitPluginDomFullscreen(s->id);
                    }
                    else if (type == L"host_shortcut")
                    {
                        if (self->GetActiveSession() != s) return;
                        std::wstring action(msg.GetNamedString(L"action", L""));
                        if (action.empty()) return;
                        auto weakSelf = weak;
                        const uint64_t tabId = s->id;
                        self->Dispatcher().RunAsync(CoreDispatcherPriority::Normal,
                            [weakSelf, tabId, action]()
                            {
                                if (auto live = weakSelf.get())
                                    live->ExecutePluginHostShortcut(tabId, action);
                            });
                    }
                    else if (type == L"host_escape")
                    {
                        if (self->GetActiveSession() != s) return;
                        auto weakSelf = weak;
                        const uint64_t tabId = s->id;
                        self->Dispatcher().RunAsync(CoreDispatcherPriority::Normal,
                            [weakSelf, tabId]()
                            {
                                if (auto live = weakSelf.get()) live->ExecutePluginHostEscape(tabId);
                            });
                    }
                    else if (type == L"tab_style")
                    {
                        if (!msg.HasKey(L"style")) return;
                        asako::PluginTabStylePatch patch;
                        if (!ParsePluginTabStylePatch(msg.Lookup(L"style"), patch)) return;
                        asako::PluginTabStyle nextStyle;
                        if (!asako::ApplyPluginTabStyle(
                                s->pluginTabLook, s->pluginTabDefaults, patch, nextStyle))
                        {
                            return;
                        }
                        s->pluginTabLook = std::move(nextStyle);
                        self->UpdateTabHeader(s);
                    }
                }
                catch (...) {}
            });
            core.ContainsFullScreenElementChanged(
                [weak = get_weak(), ws, token](
                    wv2::CoreWebView2 const& sender, winrt::Windows::Foundation::IInspectable const&)
                {
                    auto self = weak.get();
                    auto s = ws.lock();
                    if (!self || !s || s->pluginToken != token ||
                        s->kind != TabKind::PluginView || !s->pluginWebView) return;
                    bool full = false;
                    try { full = sender.ContainsFullScreenElement(); } catch (...) {}
                    if (full) self->EnterPluginDomFullscreen(s);
                    else self->ExitPluginDomFullscreen(s->id);
                });
            core.SetVirtualHostNameToFolderMapping(
                L"asako.invalid", s->pluginDir, wv2::CoreWebView2HostResourceAccessKind::Allow);
            std::wstring rel = s->pluginPageRel;
            std::replace(rel.begin(), rel.end(), L'\\', L'/');
            while (!rel.empty() && rel.front() == L'/') rel.erase(rel.begin());
            core.Navigate(L"https://asako.invalid/" + rel);
        }
        catch (hresult_error const& ex)
        {
            if (s->pluginToken == token)
                ShowToast(winrt::hstring(L"打开插件视图失败：" + std::wstring(ex.message().c_str())));
        }
        catch (...)
        {
            if (s->pluginToken == token)
                ShowToast(L"打开插件视图失败（未知错误）");
        }
    }

    void MainPage::SendPluginTabContext(std::shared_ptr<TabSession> const& s, bool isInit)
    {
        if (!s || s->kind != TabKind::PluginView || !s->pluginWebView) return;
        try
        {
            auto core = s->pluginWebView.CoreWebView2();
            if (!core) return;
            JsonObject msg;
            msg.Insert(L"type", JsonValue::CreateStringValue(isInit ? L"init" : L"context"));
            msg.Insert(L"api", JsonValue::CreateNumberValue(static_cast<double>(s->pluginApi)));
            msg.Insert(L"immersive", JsonValue::CreateBooleanValue(false));
            msg.Insert(L"fullscreen", JsonValue::CreateBooleanValue(m_domFullscreen.Owns(s->id)));
            msg.Insert(L"barsCollapsed", JsonValue::CreateBooleanValue(s->viewControls.BarsCollapsed()));
            msg.Insert(L"barsControlled", JsonValue::CreateBooleanValue(s->viewControls.BarsControlled()));
            msg.Insert(L"view", JsonValue::CreateStringValue(winrt::hstring(s->pluginViewId)));
            msg.Insert(L"language", JsonValue::CreateStringValue(L"zh-CN"));
            msg.Insert(L"dark", JsonValue::CreateBooleanValue(m_palette.isDark));
            msg.Insert(L"isDark", JsonValue::CreateBooleanValue(m_palette.isDark));
            msg.Insert(L"colors", BuildPluginColorsJson(m_palette));
            if (isInit)
            {
                JsonObject caps;
                caps.Insert(L"view_controls", JsonValue::CreateBooleanValue(true));
                caps.Insert(L"tab_style", JsonValue::CreateBooleanValue(true));
                caps.Insert(L"capture_session", JsonValue::CreateBooleanValue(
                    s->pluginApi >= 2 && !s->pluginHandler.empty()));
                msg.Insert(L"capabilities", caps);
            }
            core.PostWebMessageAsJson(msg.Stringify());

            JsonObject vis;
            vis.Insert(L"type", JsonValue::CreateStringValue(L"asako:visibility"));
            vis.Insert(L"active", JsonValue::CreateBooleanValue(GetActiveSession() == s));
            core.PostWebMessageAsJson(vis.Stringify());
        }
        catch (...) {}
    }

    void MainPage::NotifyPluginTabVisibility(std::shared_ptr<TabSession> const& s, bool active)
    {
        if (!s || s->kind != TabKind::PluginView || !s->pluginWebView) return;
        try
        {
            auto core = s->pluginWebView.CoreWebView2();
            if (!core) return;
            JsonObject vis;
            vis.Insert(L"type", JsonValue::CreateStringValue(L"asako:visibility"));
            vis.Insert(L"active", JsonValue::CreateBooleanValue(active));
            core.PostWebMessageAsJson(vis.Stringify());
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::RefreshExtRailAsync(bool autoShowIfHasPlugins)
    {
        auto lifetime = get_strong();
        InitPluginHost();
        auto dispatcher = Dispatcher();
        std::optional<std::string> jsonOpt;
        co_await winrt::resume_background();
        jsonOpt = asako::RustFfi::Instance().ScanPluginsJson();
        co_await winrt::resume_foreground(dispatcher);

        ExtRailIcons().Children().Clear();
        int addedCount = 0;
        if (jsonOpt.has_value())
        {
            try
            {
                auto arr = JsonArray::Parse(Utf8ToWideStr(*jsonOpt));
                for (auto const& val : arr)
                {
                    auto obj = val.GetObject();
                    std::wstring id(obj.GetNamedString(L"id", L""));
                    std::wstring name(obj.GetNamedString(L"name", id));
                    std::wstring desc(obj.GetNamedString(L"description", L""));
                    std::wstring dir(obj.GetNamedString(L"dir", L""));
                    std::wstring iconSvg(obj.GetNamedString(L"icon", L""));
                    std::wstring launcher(obj.GetNamedString(L"launcher", L""));
                    uint32_t pluginApi = static_cast<uint32_t>(std::max(1.0, obj.GetNamedNumber(L"api", 1)));
                    if (!obj.GetNamedBoolean(L"show_in_bar", true)) continue;
                    bool hasViews = obj.GetNamedBoolean(L"has_views", false);
                    bool hasTheme = obj.GetNamedBoolean(L"has_theme", false);
                    auto cmds = obj.HasKey(L"commands") ? obj.GetNamedArray(L"commands") : JsonArray();
                    auto views = obj.HasKey(L"views") ? obj.GetNamedArray(L"views") : JsonArray();

                    if (!hasViews && cmds.Size() == 0 && !hasTheme) continue;

                    Button iconBtn;
                    iconBtn.Width(34);
                    iconBtn.Height(34);
                    iconBtn.Padding(ThicknessHelper::FromUniformLength(0));
                    iconBtn.Background(asako::ThemeManager::Brush(Colors::Transparent()));
                    iconBtn.BorderThickness(ThicknessHelper::FromUniformLength(0));
                    iconBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(7));
                    // Keep the document selection alive while a plugin command
                    // is clicked; the rail button should not steal text focus.
                    iconBtn.AllowFocusOnInteraction(false);
                    iconBtn.PointerPressed([weak = get_weak()](IInspectable const&, PointerRoutedEventArgs const&)
                    {
                        if (auto self = weak.get()) self->CaptureActiveSelectionForPlugins();
                    });
                    wchar_t const* fallbackGlyph = hasViews ? L"\uEA86" : (cmds.Size() > 0 ? L"\uE756" : L"\uE790");
                    iconBtn.Content(MakePluginRailIcon(iconSvg, fallbackGlyph, m_palette.ink));
                    ToolTipService::SetToolTip(iconBtn, box_value(name + (desc.empty() ? L"" : (L"\n" + desc))));

                    // 与桌面版 resolve_bar_entry 一致：manifest 的
                    // launcher = "command:<id>" 时，点击图标直接运行该命令，
                    // 不弹多命令菜单，避免菜单夺走焦点导致划词高亮消失。
                    std::wstring launcherCommandId;
                    if (launcher.rfind(L"command:", 0) == 0)
                    {
                        std::wstring wanted = launcher.substr(8);
                        for (auto const& cv : cmds)
                        {
                            auto co = cv.GetObject();
                            if (std::wstring(co.GetNamedString(L"id", L"")) == wanted)
                            {
                                launcherCommandId = wanted;
                                break;
                            }
                        }
                    }

                    // Resolve the view used by the rail entry once; a user
                    // override (sidebar / full-screen tab) is applied later by
                    // OpenPluginView. The right-click menu below also exposes
                    // the two display modes for this view.
                    bool hasChosenView = false;
                    std::wstring chosenViewId;
                    std::wstring chosenPageRel;
                    std::wstring chosenViewTitle;
                    std::wstring chosenLoc;
                    std::wstring chosenHandler;
                    double chosenWidth = 360.0;
                    asako::PluginTabStyle chosenTabDefaults;
                    if (hasViews && views.Size() > 0)
                    {
                        JsonObject v0 = views.GetAt(0).GetObject();
                        if (launcher.rfind(L"view:", 0) == 0)
                        {
                            std::wstring wanted = launcher.substr(5);
                            for (auto const& vv : views)
                            {
                                auto candidate = vv.GetObject();
                                if (std::wstring(candidate.GetNamedString(L"id", L"")) == wanted)
                                {
                                    v0 = candidate;
                                    break;
                                }
                            }
                        }
                        chosenViewId = std::wstring(v0.GetNamedString(L"id", L""));
                        chosenPageRel = std::wstring(v0.GetNamedString(L"page", L"index.html"));
                        chosenViewTitle = std::wstring(v0.GetNamedString(L"title", name));
                        chosenLoc = std::wstring(v0.GetNamedString(L"location", L"tab"));
                        if (chosenLoc.empty()) chosenLoc = L"tab";
                        if (v0.HasKey(L"handler") && v0.Lookup(L"handler").ValueType() == JsonValueType::String)
                            chosenHandler = std::wstring(v0.GetNamedString(L"handler", L""));
                        chosenWidth = (chosenLoc == L"tab") ? 480.0 : 360.0;
                        if (v0.HasKey(L"width") && v0.Lookup(L"width").ValueType() == JsonValueType::Number)
                            chosenWidth = v0.GetNamedNumber(L"width", chosenWidth);
                        chosenTabDefaults = ParsePluginTabDefaults(v0, iconSvg);
                        hasChosenView = !chosenViewId.empty();
                    }

                    // Left-click keeps the manifest launcher behaviour (for
                    // "Markdown 摘录" that is the direct quote command, so the
                    // selection is not disturbed by a menu). Right-click exposes
                    // every declared command, including secondary ones such as
                    // "统计选中字数". The selected text was already cached by
                    // PointerPressed, so choosing from this menu is safe.
                    if (cmds.Size() > 1 || hasChosenView)
                    {
                        MenuFlyout flyout;
                        bool anyItem = false;
                        if (cmds.Size() > 1)
                        {
                            std::string pid = WideToUtf8Str(id);
                            for (auto const& cv : cmds)
                            {
                                auto co = cv.GetObject();
                                std::string cid = WideToUtf8Str(co.GetNamedString(L"id", L""));
                                MenuFlyoutItem mi;
                                mi.Text(std::wstring(co.GetNamedString(L"title", L"运行")));
                                mi.Click([this, pid, cid](IInspectable const&, RoutedEventArgs const&)
                                {
                                    RunPluginCommandAsync(pid, cid);
                                });
                                flyout.Items().Append(mi);
                                anyItem = true;
                            }
                        }
                        if (hasChosenView)
                        {
                            if (anyItem) flyout.Items().Append(MenuFlyoutSeparator());
                            MenuFlyoutItem sideItem;
                            sideItem.Text(L"在侧栏显示：" + chosenViewTitle);
                            sideItem.Click([this, id, dir, chosenViewId, chosenPageRel, chosenViewTitle, chosenHandler, chosenLoc, chosenWidth, pluginApi, chosenTabDefaults](IInspectable const&, RoutedEventArgs const&)
                            {
                                SetPluginViewModePreference(id, chosenViewId, L"sidebar");
                                OpenPluginView(id, dir, chosenViewId, chosenPageRel, chosenViewTitle, chosenHandler, chosenLoc, chosenWidth, pluginApi, chosenTabDefaults, false);
                            });
                            flyout.Items().Append(sideItem);
                            MenuFlyoutItem tabItem;
                            tabItem.Text(L"在全屏标签页显示：" + chosenViewTitle);
                            tabItem.Click([this, id, dir, chosenViewId, chosenPageRel, chosenViewTitle, chosenHandler, chosenLoc, chosenWidth, pluginApi, chosenTabDefaults](IInspectable const&, RoutedEventArgs const&)
                            {
                                SetPluginViewModePreference(id, chosenViewId, L"tab");
                                OpenPluginView(id, dir, chosenViewId, chosenPageRel, chosenViewTitle, chosenHandler, chosenLoc, chosenWidth, pluginApi, chosenTabDefaults, false);
                            });
                            flyout.Items().Append(tabItem);
                        }
                        if (anyItem || hasChosenView)
                        {
                            iconBtn.ContextFlyout(flyout);
                            std::wstring tip = name + (desc.empty() ? L"" : (L"\n" + desc));
                            bool tipChanged = false;
                            if (hasChosenView)
                            {
                                tip += L"\n右键：选择侧栏 / 全屏标签页";
                                tipChanged = true;
                            }
                            if (cmds.Size() > 1 && !launcherCommandId.empty())
                            {
                                std::wstring more;
                                for (auto const& cv : cmds)
                                {
                                    auto co = cv.GetObject();
                                    std::wstring cid(co.GetNamedString(L"id", L""));
                                    if (cid == launcherCommandId) continue;
                                    if (!more.empty()) more += L" / ";
                                    more += std::wstring(co.GetNamedString(L"title", L""));
                                }
                                if (!more.empty())
                                {
                                    tip += L"\n右键：" + more;
                                    tipChanged = true;
                                }
                            }
                            if (tipChanged) ToolTipService::SetToolTip(iconBtn, box_value(tip));
                        }
                    }

                    if (!launcherCommandId.empty())
                    {
                        std::string pid = WideToUtf8Str(id);
                        std::string cid = WideToUtf8Str(launcherCommandId);
                        iconBtn.Click([this, pid, cid](IInspectable const&, RoutedEventArgs const&)
                        {
                            RunPluginCommandAsync(pid, cid);
                        });
                    }
                    else if (hasChosenView)
                    {
                        iconBtn.Click([this, id, dir, chosenViewId, chosenPageRel, chosenViewTitle, chosenHandler, chosenLoc, chosenWidth, pluginApi, chosenTabDefaults](IInspectable const&, RoutedEventArgs const&)
                        {
                            OpenPluginView(id, dir, chosenViewId, chosenPageRel, chosenViewTitle, chosenHandler, chosenLoc, chosenWidth, pluginApi, chosenTabDefaults);
                        });
                    }
                    else if (cmds.Size() == 1)
                    {
                        std::string pid = WideToUtf8Str(id);
                        std::string cid = WideToUtf8Str(cmds.GetAt(0).GetObject().GetNamedString(L"id", L""));
                        iconBtn.Click([this, pid, cid](IInspectable const&, RoutedEventArgs const&)
                        {
                            RunPluginCommandAsync(pid, cid);
                        });
                    }
                    else if (cmds.Size() > 1)
                    {
                        std::string pid = WideToUtf8Str(id);
                        std::vector<std::pair<std::string, std::wstring>> cmdPairs;
                        for (auto const& cv : cmds)
                        {
                            auto co = cv.GetObject();
                            cmdPairs.emplace_back(
                                WideToUtf8Str(co.GetNamedString(L"id", L"")),
                                std::wstring(co.GetNamedString(L"title", L"运行")));
                        }
                        iconBtn.Click([this, pid, cmdPairs](IInspectable const& sender, RoutedEventArgs const&)
                        {
                            auto anchor = sender.try_as<FrameworkElement>();
                            if (!anchor) return;
                            MenuFlyout fly;
                            for (auto const& [cid, ctitle] : cmdPairs)
                            {
                                MenuFlyoutItem mi;
                                mi.Text(ctitle);
                                mi.Click([this, pid, cid](IInspectable const&, RoutedEventArgs const&) { RunPluginCommandAsync(pid, cid); });
                                fly.Items().Append(mi);
                            }
                            fly.ShowAt(anchor);
                        });
                    }
                    else if (hasTheme && obj.HasKey(L"theme") && obj.Lookup(L"theme").ValueType() == JsonValueType::Object)
                    {
                        auto tObj = obj.Lookup(L"theme").GetObject();
                        iconBtn.Click([this, tObj](IInspectable const&, RoutedEventArgs const&)
                        {
                            asako::ThemePalette tp = asako::ThemeManager::GetPalette(asako::ThemeFamilyId::Paper, false);
                            auto applyHex = [&](wchar_t const* key, Color& slot)
                            {
                                if (auto c = asako::ThemeManager::ParseHexString(std::wstring(tObj.GetNamedString(key, L"")))) slot = *c;
                            };
                            applyHex(L"canvas", tp.canvas);
                            applyHex(L"chrome", tp.chrome);
                            applyHex(L"surface", tp.surface);
                            applyHex(L"elevated", tp.elevated);
                            applyHex(L"line", tp.line);
                            applyHex(L"ink", tp.ink);
                            applyHex(L"muted", tp.muted);
                            applyHex(L"accent", tp.accent);
                            applyHex(L"soft", tp.soft);
                            std::wstring tName(tObj.GetNamedString(L"name", L"插件主题"));
                            asako::ThemeManager::SetPluginPalette(tp, tName);
                            m_themeFamily = asako::ThemeFamilyId::PluginCustom;
                            RebuildQuickThemeMenu();
                            ApplyTheme();
                            ShowToast(L"已应用插件主题：" + hstring(tName));
                        });
                    }

                    ExtRailIcons().Children().Append(iconBtn);
                    ++addedCount;
                }
            }
            catch (...) {}
        }

        if (addedCount == 0)
        {
            Button addBtn;
            addBtn.Width(34);
            addBtn.Height(34);
            addBtn.Padding(ThicknessHelper::FromUniformLength(0));
            addBtn.Background(asako::ThemeManager::Brush(Colors::Transparent()));
            addBtn.BorderThickness(ThicknessHelper::FromUniformLength(0));
            addBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(7));
            FontIcon plus;
            plus.Glyph(L"\uE710");
            plus.FontSize(14);
            plus.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            addBtn.Content(plus);
            ToolTipService::SetToolTip(addBtn, box_value(L"暂无插件，点击前往插件市场安装"));
            addBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { ShowPluginsDialogAsync(); });
            ExtRailIcons().Children().Append(addBtn);
        }
        else if (autoShowIfHasPlugins && !m_extRailOpen)
        {
            SetExtRailOpen(true);
        }
    }

    std::wstring MainPage::CaptureCurrentSelection(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return {};

        if (s->kind == TabKind::Text && s->textEditorBox)
        {
            auto selected = s->textEditorBox.SelectedText();
            if (selected.size() > 0) return std::wstring(selected.c_str());
        }
        if ((s->kind == TabKind::Word || s->kind == TabKind::Workbook) && s->officeEditBox)
        {
            auto selected = s->officeEditBox.SelectedText();
            if (selected.size() > 0) return std::wstring(selected.c_str());
        }
        if (s->kind == TabKind::Pdf && s->pdfSelPage >= 0 && s->pdfSelStart >= 0 && s->pdfSelEnd >= 0)
        {
            auto const& page = GetPdfPageTextCached(s, s->pdfSelPage);
            int from = std::min(s->pdfSelStart, s->pdfSelEnd);
            int to = std::min<int>(static_cast<int>(page.chars.size()) - 1, std::max(s->pdfSelStart, s->pdfSelEnd));
            if (from >= 0 && to >= from)
            {
                std::wstring selected;
                selected.reserve(static_cast<size_t>(to - from + 1));
                for (int i = from; i <= to; ++i) AppendPluginCodepoint(selected, page.chars[i].codepoint);
                while (!selected.empty() && (selected.front() == L'\r' || selected.front() == L'\n')) selected.erase(selected.begin());
                while (!selected.empty() && (selected.back() == L'\r' || selected.back() == L'\n')) selected.pop_back();
                if (!selected.empty()) return selected;
            }
        }

        // XAML text controls (Markdown preview, code preview, WebView-free
        // document views, e-book chapters, Word page). TextBox editors were
        // handled above because their visual tree does not expose SelectedText.
        if (!s->textEditorBox && !s->officeEditBox)
        {
            auto content = TabContentPresenter().Content();
            if (auto root = content.try_as<DependencyObject>())
            {
                return FindXamlSelectedTextInTree(root, 0);
            }
        }
        return {};
    }

    void MainPage::CaptureActiveSelectionForPlugins()
    {
        if (auto s = GetActiveSession()) s->pluginSelectionCache = CaptureCurrentSelection(s);
    }

    winrt::fire_and_forget MainPage::RunPluginCommandAsync(std::string pluginId, std::string cmdId)
    {
        auto lifetime = get_strong();
        InitPluginHost();

        std::wstring docTitle = L"";
        std::wstring selectedText = L"";
        int pageNumber = 1;
        if (auto s = GetActiveSession())
        {
            docTitle = s->title;
            if (s->kind == TabKind::Pdf)
            {
                pageNumber = (s->pdfSelPage >= 0 && s->pdfSelStart >= 0) ? s->pdfSelPage + 1 : s->pdfPageIndex + 1;
            }
            selectedText = CaptureCurrentSelection(s);
            if (selectedText.empty()) selectedText = s->pluginSelectionCache;
            s->pluginSelectionCache.clear();
        }
        JsonObject ctxObj;
        ctxObj.Insert(L"doc_title", JsonValue::CreateStringValue(docTitle));
        ctxObj.Insert(L"selected_text", JsonValue::CreateStringValue(selectedText));
        ctxObj.Insert(L"page_number", JsonValue::CreateNumberValue(pageNumber));
        std::string ctxJson = WideToUtf8Str(ctxObj.Stringify());

        std::pair<bool, std::string> res;
        auto dispatcher = Dispatcher();
        co_await winrt::resume_background();
        res = asako::RustFfi::Instance().RunPluginCommand(pluginId, cmdId, ctxJson);
        co_await winrt::resume_foreground(dispatcher);

        if (!res.first)
        {
            std::wstring errText = Utf8ToWideStr(res.second);
            if (!errText.empty() && errText.front() == L'{')
            {
                try
                {
                    auto obj = JsonObject::Parse(errText);
                    errText = std::wstring(obj.GetNamedString(L"message", errText));
                }
                catch (...) {}
            }
            ShowToast(hstring(errText.empty() ? L"插件执行失败" : errText));
            co_return;
        }
        auto replyData = JsonValue::CreateNullValue();
        std::wstring actionError;
        if (!ApplyPluginActions(Utf8ToWideStr(res.second), replyData, actionError, Utf8ToWideStr(pluginId)))
        {
            ShowToast(hstring(actionError));
        }
    }

    winrt::fire_and_forget MainPage::OpenPluginsFolderAsync()
    {
        auto lifetime = get_strong();
        try
        {
            auto pFolder = co_await ApplicationData::Current().LocalFolder().CreateFolderAsync(L"plugins", CreationCollisionOption::OpenIfExists);
            co_await Launcher::LaunchFolderAsync(pFolder);
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::PopulateInstalledPluginsAsync(std::shared_ptr<PluginsDialogState> ui)
    {
        auto lifetime = get_strong();
        if (!ui || ui->closed || !ui->installedList) co_return;
        auto dispatcher = ui->dispatcher;
        ui->installedList.Children().Clear();

        std::optional<std::string> jsonOpt;
        co_await winrt::resume_background();
        jsonOpt = asako::RustFfi::Instance().ScanPluginsJson();
        co_await winrt::resume_foreground(dispatcher);

        if (!ui || ui->closed || !ui->installedList) co_return;
        ui->installedList.Children().Clear();
        if (!jsonOpt.has_value())
        {
            TextBlock tb;
            tb.Text(L"插件运行时未就绪。");
            ui->installedList.Children().Append(tb);
            if (ui->installedStatusText) ui->installedStatusText.Text(L"插件运行时未就绪，无法检查更新。");
            co_return;
        }
        try
        {
            auto arr = JsonArray::Parse(Utf8ToWideStr(*jsonOpt));
            ui->installedPluginIds = ParseInstalledPluginIds(jsonOpt);
            ui->installedPluginVersions = ParseInstalledPluginVersions(jsonOpt);
            if (arr.Size() == 0)
            {
                TextBlock tb;
                tb.Text(L"尚未安装插件。切到「插件市场」即可一键安装官方示例或任意 GitHub 插件仓库。");
                tb.TextWrapping(TextWrapping::Wrap);
                tb.Foreground(asako::ThemeManager::Brush(m_palette.muted));
                ui->installedList.Children().Append(tb);
                if (ui->installedStatusText) ui->installedStatusText.Text(L"尚未安装插件，没有可检查的更新。");
                if (!ui->marketJson.empty()) RenderMarketList(ui, false);
                co_return;
            }
            for (auto const& val : arr)
            {
                auto obj = val.GetObject();
                std::wstring id(obj.GetNamedString(L"id", L""));
                std::wstring name(obj.GetNamedString(L"name", id));
                std::wstring ver(obj.GetNamedString(L"version", L""));
                std::wstring author(obj.GetNamedString(L"author", L""));
                std::wstring desc(obj.GetNamedString(L"description", L""));
                const uint32_t pluginApi = static_cast<uint32_t>(std::max(1.0, obj.GetNamedNumber(L"api", 1)));

                Border card;
                card.Background(asako::ThemeManager::Brush(m_palette.surface));
                card.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
                card.BorderThickness(ThicknessHelper::FromUniformLength(1));
                card.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                card.Padding(ThicknessHelper::FromLengths(14, 12, 14, 12));

                StackPanel sp;
                sp.Spacing(6);
                TextBlock title;
                title.Text(name + L"  v" + ver + (author.empty() ? L"" : (L" · " + author)));
                title.FontSize(14.5);
                title.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
                title.TextWrapping(TextWrapping::Wrap);
                title.Foreground(asako::ThemeManager::Brush(m_palette.ink));
                TextBlock dTb;
                dTb.Text(desc);
                dTb.FontSize(12);
                dTb.TextWrapping(TextWrapping::Wrap);
                dTb.MaxLines(3);
                dTb.TextTrimming(TextTrimming::CharacterEllipsis);
                dTb.Foreground(asako::ThemeManager::Brush(m_palette.muted));
                sp.Children().Append(title);
                sp.Children().Append(dTb);

                StackPanel actions;
                actions.Orientation(Orientation::Horizontal);
                actions.Spacing(8);
                StackPanel viewsPanel;
                viewsPanel.Spacing(8);

                if (obj.GetNamedBoolean(L"has_theme", false) && obj.HasKey(L"theme"))
                {
                    auto themeVal = obj.Lookup(L"theme");
                    if (themeVal.ValueType() == JsonValueType::Object)
                    {
                        auto tObj = themeVal.GetObject();
                        Button applyThemeBtn;
                        applyThemeBtn.Content(box_value(L"应用主题"));
                        applyThemeBtn.Click([this, tObj](IInspectable const&, RoutedEventArgs const&)
                        {
                            asako::ThemePalette tp = asako::ThemeManager::GetPalette(asako::ThemeFamilyId::Paper, false);
                            auto applyHex = [&](wchar_t const* key, Color& slot)
                            {
                                if (auto c = asako::ThemeManager::ParseHexString(std::wstring(tObj.GetNamedString(key, L"")))) slot = *c;
                            };
                            applyHex(L"canvas", tp.canvas);
                            applyHex(L"chrome", tp.chrome);
                            applyHex(L"surface", tp.surface);
                            applyHex(L"elevated", tp.elevated);
                            applyHex(L"line", tp.line);
                            applyHex(L"ink", tp.ink);
                            applyHex(L"muted", tp.muted);
                            applyHex(L"accent", tp.accent);
                            applyHex(L"soft", tp.soft);
                            std::wstring tName(tObj.GetNamedString(L"name", L"插件主题"));
                            asako::ThemeManager::SetPluginPalette(tp, tName);
                            m_themeFamily = asako::ThemeFamilyId::PluginCustom;
                            RebuildQuickThemeMenu();
                            ApplyTheme();
                            ShowToast(L"已应用插件主题：" + hstring(tName));
                        });
                        actions.Children().Append(applyThemeBtn);
                    }
                }

                if (obj.HasKey(L"commands"))
                {
                    for (auto const& cv : obj.GetNamedArray(L"commands"))
                    {
                        auto co = cv.GetObject();
                        std::string cid = WideToUtf8Str(co.GetNamedString(L"id", L""));
                        std::wstring ctitle(co.GetNamedString(L"title", L"运行"));
                        Button runBtn;
                        runBtn.Content(box_value(ctitle));
                        std::string pid = WideToUtf8Str(id);
                        runBtn.Click([this, pid, cid, ui](IInspectable const&, RoutedEventArgs const&)
                        {
                            if (ui->dlg) ui->dlg.Hide();
                            RunPluginCommandAsync(pid, cid);
                        });
                        actions.Children().Append(runBtn);
                    }
                }

                if (obj.GetNamedBoolean(L"has_views", false) && obj.HasKey(L"views"))
                {
                    std::wstring dir(obj.GetNamedString(L"dir", L""));
                    std::wstring pluginIcon(obj.GetNamedString(L"icon", L""));
                    for (auto const& vv : obj.GetNamedArray(L"views"))
                    {
                        auto vo = vv.GetObject();
                        std::wstring vTitle(vo.GetNamedString(L"title", name));
                        std::wstring pageRel(vo.GetNamedString(L"page", L"index.html"));
                        std::wstring viewId(vo.GetNamedString(L"id", L""));
                        std::wstring loc(vo.GetNamedString(L"location", L"tab"));
                        if (loc.empty()) loc = L"tab";
                        std::wstring handler;
                        if (vo.HasKey(L"handler") && vo.Lookup(L"handler").ValueType() == JsonValueType::String)
                            handler = std::wstring(vo.GetNamedString(L"handler", L""));
                        double prefW = (loc == L"tab") ? 480.0 : 360.0;
                        if (vo.HasKey(L"width") && vo.Lookup(L"width").ValueType() == JsonValueType::Number)
                            prefW = vo.GetNamedNumber(L"width", prefW);
                        asako::PluginTabStyle tabDefaults = ParsePluginTabDefaults(vo, pluginIcon);
                        Button openViewBtn;
                        openViewBtn.Content(box_value(L"打开视图：" + vTitle));
                        openViewBtn.Click([this, ui, id, dir, viewId, pageRel, vTitle, handler, loc, prefW, pluginApi, tabDefaults](IInspectable const&, RoutedEventArgs const&)
                        {
                            if (ui->dlg) ui->dlg.Hide();
                            OpenPluginView(id, dir, viewId, pageRel, vTitle, handler, loc, prefW, pluginApi, tabDefaults, false);
                        });
                        ComboBox modeBox;
                        modeBox.Width(132);
                        modeBox.Items().Append(box_value(L"跟随插件清单"));
                        modeBox.Items().Append(box_value(L"侧栏显示"));
                        modeBox.Items().Append(box_value(L"全屏标签页"));
                        auto preference = GetPluginViewModePreference(id, viewId);
                        int selectedMode = (preference == L"sidebar") ? 1 : (preference == L"tab" ? 2 : 0);
                        modeBox.SelectedIndex(selectedMode);
                        modeBox.SelectionChanged([this, id, viewId](IInspectable const& sender, SelectionChangedEventArgs const&)
                        {
                            auto box = sender.try_as<ComboBox>();
                            if (!box) return;
                            const int index = box.SelectedIndex();
                            if (index == 1) SetPluginViewModePreference(id, viewId, L"sidebar");
                            else if (index == 2) SetPluginViewModePreference(id, viewId, L"tab");
                            else SetPluginViewModePreference(id, viewId, L"");
                        });
                        ToolTipService::SetToolTip(modeBox, box_value(L"此视图的显示方式；下次打开时生效"));
                        StackPanel viewRow;
                        viewRow.Orientation(Orientation::Horizontal);
                        viewRow.Spacing(6);
                        viewRow.Children().Append(openViewBtn);
                        viewRow.Children().Append(modeBox);
                        viewsPanel.Children().Append(viewRow);
                    }
                }

                const auto marketInfo = FindMarketPlugin(ui->marketJson, id);
                if (marketInfo && !marketInfo->version.empty() &&
                    (marketInfo->official || !marketInfo->repo.empty()) &&
                    asako::IsNewerPluginVersion(ver, marketInfo->version))
                {
                    Button updateBtn;
                    updateBtn.Content(box_value(L"更新至 " + VersionDisplay(marketInfo->version)));
                    ToolTipService::SetToolTip(updateBtn, box_value(
                        L"当前 " + VersionDisplay(ver) + L"，市场 " + VersionDisplay(marketInfo->version) +
                        L"；将原位更新插件文件并保留插件数据目录"));
                    const std::string spec = WideToUtf8Str(marketInfo->official ? id : marketInfo->repo);
                    const std::string branch = WideToUtf8Str(marketInfo->branch);
                    const bool official = marketInfo->official;
                        updateBtn.Click([this, ui, spec, branch, official](IInspectable const&, RoutedEventArgs const&)
                        {
                            InstallPluginFromDialogAsync(ui, spec, branch, official);
                        });
                    actions.Children().Append(updateBtn);
                }

                Button delBtn;
                delBtn.Content(box_value(L"卸载"));
                std::string pid = WideToUtf8Str(id);
                delBtn.Click([this, ui, pid](IInspectable const&, RoutedEventArgs const&)
                {
                    UninstallPluginFromDialogAsync(ui, pid);
                });
                actions.Children().Append(delBtn);

                if (viewsPanel.Children().Size() > 0)
                {
                    TextBlock viewLabel;
                    viewLabel.Text(L"视图显示方式");
                    viewLabel.FontSize(11.5);
                    viewLabel.Foreground(asako::ThemeManager::Brush(m_palette.muted));
                    sp.Children().Append(viewLabel);
                    sp.Children().Append(viewsPanel);
                }
                sp.Children().Append(actions);
                card.Child(sp);
                ui->installedList.Children().Append(card);
            }
            if (!ui->marketJson.empty()) RenderMarketList(ui, false);
            if (ui->installedStatusText)
            {
                const size_t updates = CountAvailablePluginUpdates(ui);
                if (ui->marketJson.empty())
                {
                    ui->installedStatusText.Text(L"插件市场目录尚未加载；点击“检查更新”获取最新版本。");
                }
                else if (updates > 0)
                {
                    ui->installedStatusText.Text(hstring(
                        L"发现 " + std::to_wstring(updates) +
                        L" 个可更新插件；点击“更新至 …”原位升级并保留插件数据。"));
                }
                else
                {
                    ui->installedStatusText.Text(L"已检查插件市场目录：没有发现可更新版本。");
                }
            }
        }
        catch (...)
        {
            if (ui->installedStatusText) ui->installedStatusText.Text(L"刷新已安装插件失败。");
        }
    }

    winrt::fire_and_forget MainPage::UninstallPluginFromDialogAsync(std::shared_ptr<PluginsDialogState> ui, std::string pluginId)
    {
        auto lifetime = get_strong();
        if (!ui || ui->closed) co_return;
        auto dispatcher = ui->dispatcher;
        std::pair<bool, std::string> r;
        co_await winrt::resume_background();
        r = asako::RustFfi::Instance().UninstallPlugin(pluginId);
        co_await winrt::resume_foreground(dispatcher);
        ShowToast(hstring(Utf8ToWideStr(r.second)));
        if (!ui->closed) PopulateInstalledPluginsAsync(ui);
        if (r.first && !ui->closed) RefreshMarketInstalledStateAsync(ui);
        RefreshExtRailAsync(false);
    }

    winrt::fire_and_forget MainPage::InstallPluginFromDialogAsync(std::shared_ptr<PluginsDialogState> ui, std::string spec, std::string branch, bool officialSample)
    {
        auto lifetime = get_strong();
        if (!ui || ui->closed) co_return;
        auto dispatcher = ui->dispatcher;
        if (officialSample)
        {
            if (ui->marketStatusText) ui->marketStatusText.Text(L"正在从内置离线包安装…");
            try
            {
                std::wstring idW = Utf8ToWideStr(spec);
                auto srcFolder = co_await Windows::ApplicationModel::Package::Current()
                    .InstalledLocation()
                    .GetFolderAsync(L"Assets\\SamplePlugins\\" + idW);
                auto pluginsRoot = co_await ApplicationData::Current().LocalFolder()
                    .CreateFolderAsync(L"plugins", CreationCollisionOption::OpenIfExists);
                auto dstFolder = co_await pluginsRoot.CreateFolderAsync(idW, CreationCollisionOption::ReplaceExisting);
                auto files = co_await srcFolder.GetFilesAsync();
                for (auto const& f : files)
                {
                    co_await f.CopyAsync(dstFolder, f.Name(), NameCollisionOption::ReplaceExisting);
                }
                std::wstring okMsg = L"已离线安装官方示例：" + idW;
                if (!ui->closed && ui->marketStatusText) ui->marketStatusText.Text(hstring(okMsg));
                ShowToast(hstring(okMsg));
                if (!ui->closed) PopulateInstalledPluginsAsync(ui);
                if (!ui->closed) RefreshMarketInstalledStateAsync(ui);
                RefreshExtRailAsync(true);
            }
            catch (hresult_error const& ex)
            {
                std::wstring errMsg = L"离线安装失败：" + std::wstring(ex.message());
                if (!ui->closed && ui->marketStatusText) ui->marketStatusText.Text(hstring(errMsg));
                ShowToast(hstring(errMsg));
            }
            co_return;
        }

        uint32_t mode = 0;
        if (ui->mirrorBox) mode = static_cast<uint32_t>(std::max(0, ui->mirrorBox.SelectedIndex()));
        if (ui->marketStatusText) ui->marketStatusText.Text(L"正在通过选定线路下载插件包…");

        std::pair<bool, std::string> res;
        co_await winrt::resume_background();
        res = asako::RustFfi::Instance().MarketInstall(spec, branch, mode);
        co_await winrt::resume_foreground(dispatcher);

        auto msg = hstring(Utf8ToWideStr(res.second));
        if (!ui->closed && ui->marketStatusText) ui->marketStatusText.Text(msg);
        ShowToast(msg);
        if (res.first && !ui->closed) PopulateInstalledPluginsAsync(ui);
        if (res.first && !ui->closed) RefreshMarketInstalledStateAsync(ui);
        if (res.first) RefreshExtRailAsync(true);
    }

    winrt::fire_and_forget MainPage::LoadMarketInDialogAsync(std::shared_ptr<PluginsDialogState> ui)
    {
        auto lifetime = get_strong();
        if (!ui || ui->closed || !ui->marketList) co_return;
        auto dispatcher = ui->dispatcher;

        ui->marketList.Children().Clear();
        ui->marketJson.clear();
        if (ui->installedStatusText) ui->installedStatusText.Text(L"正在检查插件更新…");
        TextBlock loading;
        loading.Text(L"正在获取官方示例与原版社区插件目录（GitHub topic: asakoview-plugin，逐个校验 plugin.toml）…");
        loading.TextWrapping(TextWrapping::Wrap);
        loading.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        ui->marketList.Children().Append(loading);
        if (ui->marketStatusText) ui->marketStatusText.Text(L"正在获取原版市场目录并校验清单与入口文件…");

        std::optional<std::string> jsonOpt;
        std::optional<std::string> installedOpt;
        co_await winrt::resume_background();
        jsonOpt = asako::RustFfi::Instance().MarketDiscoverJson();
        installedOpt = asako::RustFfi::Instance().ScanPluginsJson();
        co_await winrt::resume_foreground(dispatcher);

        if (!ui || ui->closed || !ui->marketList) co_return;
        if (installedOpt.has_value())
        {
            ui->installedPluginIds = ParseInstalledPluginIds(installedOpt);
            ui->installedPluginVersions = ParseInstalledPluginVersions(installedOpt);
        }
        ui->marketList.Children().Clear();
        if (!jsonOpt.has_value())
        {
            TextBlock err;
            err.Text(L"插件市场服务不可用。");
            err.TextWrapping(TextWrapping::Wrap);
            ui->marketList.Children().Append(err);
            if (ui->marketStatusText) ui->marketStatusText.Text(L"无法获取插件目录，请稍后刷新或检查网络。");
            if (ui->installedStatusText) ui->installedStatusText.Text(L"无法检查更新：插件市场目录获取失败。");
            co_return;
        }
        ui->marketJson = *jsonOpt;
        RenderMarketList(ui, true);
        // Rebuild the installed page as well so it immediately offers the
        // updates found in the fresh catalogue.
        PopulateInstalledPluginsAsync(ui);
    }

    void MainPage::RenderMarketList(std::shared_ptr<PluginsDialogState> const& ui, bool updateStatus)
    {
        if (!ui || ui->closed || !ui->marketList) return;
        ui->marketList.Children().Clear();
        if (ui->marketJson.empty()) return;

        size_t officialCount = 0;
        size_t communityCount = 0;
        try
        {
            auto arr = JsonArray::Parse(Utf8ToWideStr(ui->marketJson));
            for (auto const& val : arr)
            {
                if (val.ValueType() != JsonValueType::Object) continue;
                auto obj = val.GetObject();
                std::wstring id(obj.GetNamedString(L"id", L""));
                std::wstring name(obj.GetNamedString(L"name", id));
                std::wstring version(obj.GetNamedString(L"version", L""));
                std::wstring author(obj.GetNamedString(L"author", L""));
                std::wstring desc(obj.GetNamedString(L"description", L""));
                std::wstring repo(obj.GetNamedString(L"repo", L""));
                std::wstring branch(obj.GetNamedString(L"branch", L""));
                std::wstring iconSvg(obj.GetNamedString(L"icon", L""));
                bool official = obj.GetNamedBoolean(L"official", false);
                bool installed = !id.empty() && ui->installedPluginIds.find(id) != ui->installedPluginIds.end();
                double stars = 0;
                if (obj.HasKey(L"stars") && obj.Lookup(L"stars").ValueType() == JsonValueType::Number)
                {
                    stars = obj.Lookup(L"stars").GetNumber();
                }
                std::wstring tagsLine;
                if (obj.HasKey(L"tags") && obj.Lookup(L"tags").ValueType() == JsonValueType::Array)
                {
                    for (auto const& tv : obj.GetNamedArray(L"tags"))
                    {
                        if (tv.ValueType() != JsonValueType::String) continue;
                        if (!tagsLine.empty()) tagsLine += L" · ";
                        tagsLine += std::wstring(tv.GetString());
                    }
                }
                if (official) ++officialCount; else ++communityCount;

                Border card;
                card.Background(asako::ThemeManager::Brush(m_palette.surface));
                card.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
                card.BorderThickness(ThicknessHelper::FromUniformLength(1));
                card.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                card.Padding(ThicknessHelper::FromLengths(14, 12, 14, 12));

                Grid g;
                g.ColumnSpacing(12);
                ColumnDefinition gcIcon; gcIcon.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                ColumnDefinition gc0; gc0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
                ColumnDefinition gc1; gc1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                g.ColumnDefinitions().Append(gcIcon);
                g.ColumnDefinitions().Append(gc0);
                g.ColumnDefinitions().Append(gc1);

                Border iconBox;
                iconBox.Width(42);
                iconBox.Height(42);
                iconBox.VerticalAlignment(VerticalAlignment::Top);
                iconBox.Background(asako::ThemeManager::Brush(m_palette.soft));
                iconBox.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                auto marketIcon = MakePluginRailIcon(iconSvg, official ? L"\uE734" : L"\uEA86", m_palette.ink);
                if (auto iconFe = marketIcon.try_as<FrameworkElement>())
                {
                    iconFe.HorizontalAlignment(HorizontalAlignment::Center);
                    iconFe.VerticalAlignment(VerticalAlignment::Center);
                }
                iconBox.Child(marketIcon);
                Grid::SetColumn(iconBox, 0);
                g.Children().Append(iconBox);

                StackPanel info;
                info.Spacing(5);

                Grid titleRow;
                titleRow.ColumnSpacing(8);
                ColumnDefinition tr0; tr0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
                ColumnDefinition tr1; tr1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                titleRow.ColumnDefinitions().Append(tr0);
                titleRow.ColumnDefinitions().Append(tr1);

                TextBlock title;
                title.Text(name);
                title.FontSize(14.5);
                title.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
                title.TextWrapping(TextWrapping::Wrap);
                title.VerticalAlignment(VerticalAlignment::Center);
                title.Foreground(asako::ThemeManager::Brush(m_palette.ink));
                Grid::SetColumn(title, 0);
                titleRow.Children().Append(title);

                StackPanel badges;
                badges.Orientation(Orientation::Horizontal);
                badges.Spacing(6);
                badges.VerticalAlignment(VerticalAlignment::Center);
                if (official)
                {
                    badges.Children().Append(MakePluginBadge(L"官方示例", m_palette.soft, m_palette.accent));
                }
                Grid::SetColumn(badges, 1);
                titleRow.Children().Append(badges);
                info.Children().Append(titleRow);

                std::wstring metaLine;
                auto addMeta = [&metaLine](std::wstring const& part)
                {
                    if (part.empty()) return;
                    if (!metaLine.empty()) metaLine += L"  ·  ";
                    metaLine += part;
                };
                if (!version.empty())
                {
                    addMeta((version[0] == L'v' || version[0] == L'V') ? version : (L"v" + version));
                }
                addMeta(author);
                if (!official && !repo.empty()) addMeta(L"仓库 " + repo);
                addMeta(tagsLine);
                if (stars > 0) addMeta(L"★ " + std::to_wstring(static_cast<unsigned long long>(stars)));

                TextBlock meta;
                meta.Text(metaLine);
                meta.FontSize(11.5);
                meta.TextWrapping(TextWrapping::Wrap);
                meta.Foreground(asako::ThemeManager::Brush(m_palette.muted));
                if (metaLine.empty()) meta.Visibility(Visibility::Collapsed);
                info.Children().Append(meta);

                TextBlock dTb;
                dTb.Text(desc);
                dTb.FontSize(12.5);
                dTb.TextWrapping(TextWrapping::Wrap);
                dTb.MaxLines(3);
                dTb.TextTrimming(TextTrimming::CharacterEllipsis);
                dTb.Foreground(asako::ThemeManager::Brush(m_palette.ink));
                if (desc.empty()) dTb.Visibility(Visibility::Collapsed);
                info.Children().Append(dTb);

                Grid::SetColumn(info, 1);
                g.Children().Append(info);

                StackPanel actionCol;
                actionCol.VerticalAlignment(VerticalAlignment::Top);
                actionCol.HorizontalAlignment(HorizontalAlignment::Right);
                actionCol.Spacing(6);
                if (installed)
                {
                    // Installed state: the action slot becomes a clear badge instead
                    // of an "安装" button. Manage/uninstall from the 已安装 tab.
                    auto installedBadge = MakePluginBadge(L"已安装", m_palette.accent, m_palette.OnAccent());
                    installedBadge.HorizontalAlignment(HorizontalAlignment::Right);
                    ToolTipService::SetToolTip(installedBadge, box_value(L"已安装；可在「已安装」页运行命令、设置视图或卸载"));
                    actionCol.Children().Append(installedBadge);
                    const auto installedVersion = ui->installedPluginVersions.find(id);
                    if (installedVersion != ui->installedPluginVersions.end() &&
                        (official || !repo.empty()) &&
                        asako::IsNewerPluginVersion(installedVersion->second, version))
                    {
                        Button updateBtn;
                        updateBtn.Content(box_value(L"更新至 " + VersionDisplay(version)));
                        updateBtn.MinWidth(84);
                        updateBtn.HorizontalAlignment(HorizontalAlignment::Right);
                        ToolTipService::SetToolTip(updateBtn, box_value(
                            L"当前 " + VersionDisplay(installedVersion->second) + L"，市场 " + VersionDisplay(version) +
                            L"；将原位更新插件文件并保留插件数据目录"));
                        std::string spec = official ? WideToUtf8Str(id) : WideToUtf8Str(repo);
                        std::string br = WideToUtf8Str(branch);
                        updateBtn.Click([this, ui, spec, br, official](IInspectable const&, RoutedEventArgs const&)
                        {
                            InstallPluginFromDialogAsync(ui, spec, br, official);
                        });
                        actionCol.Children().Append(updateBtn);
                    }
                }
                else
                {
                    Button instBtn;
                    instBtn.Content(box_value(L"安装"));
                    instBtn.MinWidth(84);
                    instBtn.HorizontalAlignment(HorizontalAlignment::Right);
                    std::string spec = official ? WideToUtf8Str(id) : WideToUtf8Str(repo);
                    std::string br = WideToUtf8Str(branch);
                    instBtn.Click([this, ui, spec, br, official](IInspectable const&, RoutedEventArgs const&)
                    {
                        InstallPluginFromDialogAsync(ui, spec, br, official);
                    });
                    actionCol.Children().Append(instBtn);
                }
                Grid::SetColumn(actionCol, 2);
                g.Children().Append(actionCol);

                card.Child(g);
                ui->marketList.Children().Append(card);
            }
            if (updateStatus && ui->marketStatusText)
            {
                std::wstring summary = L"已加载 " + std::to_wstring(officialCount) +
                    L" 个官方示例与 " + std::to_wstring(communityCount) + L" 个社区插件";
                summary += L"；原版 GitHub topic: asakoview-plugin，已逐个校验 plugin.toml。";
                const size_t updates = CountAvailablePluginUpdates(ui);
                if (updates > 0)
                {
                    summary += L" 发现 " + std::to_wstring(updates) + L" 个可更新插件。";
                }
                ui->marketStatusText.Text(summary);
            }
        }
        catch (...)
        {
            ui->marketList.Children().Clear();
            TextBlock err;
            err.Text(L"解析插件市场目录失败。");
            err.TextWrapping(TextWrapping::Wrap);
            ui->marketList.Children().Append(err);
            if (updateStatus && ui->marketStatusText) ui->marketStatusText.Text(L"解析插件市场目录失败。");
        }
    }

    winrt::fire_and_forget MainPage::RefreshMarketInstalledStateAsync(std::shared_ptr<PluginsDialogState> ui)
    {
        auto lifetime = get_strong();
        if (!ui || ui->closed) co_return;
        auto dispatcher = ui->dispatcher;
        std::optional<std::string> installedOpt;
        co_await winrt::resume_background();
        installedOpt = asako::RustFfi::Instance().ScanPluginsJson();
        co_await winrt::resume_foreground(dispatcher);
        if (!ui || ui->closed) co_return;
        if (!installedOpt.has_value()) co_return;
        auto ids = ParseInstalledPluginIds(installedOpt);
        auto versions = ParseInstalledPluginVersions(installedOpt);
        if (ids == ui->installedPluginIds && versions == ui->installedPluginVersions) co_return;
        ui->installedPluginIds = std::move(ids);
        ui->installedPluginVersions = std::move(versions);
        if (ui->marketList && !ui->marketJson.empty())
        {
            // Rebuild the cached market cards only; no network request and no
            // status-text replacement (install success messages stay visible).
            RenderMarketList(ui, false);
        }
    }

    winrt::fire_and_forget MainPage::ShowPluginsDialogAsync()
    {
        auto lifetime = get_strong();
        LeavePluginFullscreenForHostAction();
        InitPluginHost();

        auto ui = std::make_shared<PluginsDialogState>();
        ui->dispatcher = Dispatcher();

        ContentDialog dlg;
        dlg.Title(box_value(L"插件与市场（UWP AppContainer 安全运行时）"));
        dlg.CloseButtonText(L"关闭");
        // The stock UWP ContentDialog template caps itself at 548 DIPs. The
        // template resolves ContentDialogMaxWidth at the application theme scope
        // (a dialog-local resource is not reliable), so set it just for this show.
        dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
        dlg.Closed([ui](ContentDialog const&, ContentDialogClosedEventArgs const&)
        {
            ui->closed = true;
        });
        ui->dlg = dlg;
        SetWideDialogSizeResources(900.0, 840.0);

        Pivot pivot;
        pivot.MinWidth(780);
        pivot.MinHeight(400);

        // ---- Tab 1: Installed Plugins ----
        PivotItem installedTab;
        installedTab.Header(box_value(L"已安装"));
        Grid installedRoot;
        RowDefinition ir0; ir0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition ir1; ir1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        installedRoot.RowDefinitions().Append(ir0);
        installedRoot.RowDefinitions().Append(ir1);

        StackPanel topBar;
        topBar.Orientation(Orientation::Horizontal);
        topBar.Spacing(8);

        Button checkUpdatesBtn;
        checkUpdatesBtn.Content(box_value(L"检查更新"));
        ToolTipService::SetToolTip(checkUpdatesBtn, box_value(L"重新获取插件市场目录，比较已安装插件版本并显示可更新项（需要网络）"));
        Button rescanBtn;
        rescanBtn.Content(box_value(L"重新扫描"));
        Button openDirBtn;
        openDirBtn.Content(box_value(L"打开插件目录"));
        openDirBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { OpenPluginsFolderAsync(); });
        topBar.Children().Append(checkUpdatesBtn);
        topBar.Children().Append(rescanBtn);
        topBar.Children().Append(openDirBtn);

        TextBlock installedStatusText;
        installedStatusText.FontSize(11.5);
        installedStatusText.TextWrapping(TextWrapping::Wrap);
        installedStatusText.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        installedStatusText.Text(L"正在扫描已安装插件…");
        StackPanel installedHeader;
        installedHeader.Spacing(5);
        installedHeader.Margin(ThicknessHelper::FromLengths(0, 4, 0, 10));
        installedHeader.Children().Append(topBar);
        installedHeader.Children().Append(installedStatusText);
        Grid::SetRow(installedHeader, 0);
        installedRoot.Children().Append(installedHeader);
        ui->installedStatusText = installedStatusText;

        ScrollViewer installedScroll;
        installedScroll.MaxHeight(360);
        installedScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
        StackPanel installedList;
        installedList.Spacing(10);
        installedScroll.Content(installedList);
        Grid::SetRow(installedScroll, 1);
        installedRoot.Children().Append(installedScroll);
        ui->installedList = installedList;

        rescanBtn.Click([this, ui](IInspectable const&, RoutedEventArgs const&) { PopulateInstalledPluginsAsync(ui); });
        checkUpdatesBtn.Click([this, ui](IInspectable const&, RoutedEventArgs const&)
        {
            if (ui->installedStatusText) ui->installedStatusText.Text(L"正在检查插件更新…");
            LoadMarketInDialogAsync(ui);
        });
        PopulateInstalledPluginsAsync(ui);
        installedTab.Content(installedRoot);
        pivot.Items().Append(installedTab);

        // ---- Tab 2: Plugin Market ----
        PivotItem marketTab;
        marketTab.Header(box_value(L"插件市场"));
        Grid marketRoot;
        RowDefinition mr0; mr0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition mr1; mr1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        marketRoot.RowDefinitions().Append(mr0);
        marketRoot.RowDefinitions().Append(mr1);

        StackPanel mHeader;
        mHeader.Spacing(6);
        mHeader.Margin(ThicknessHelper::FromLengths(0, 4, 0, 8));

        Grid mTop;
        mTop.ColumnSpacing(6);
        ColumnDefinition mt0; mt0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition mt1; mt1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        ColumnDefinition mt2; mt2.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        mTop.ColumnDefinitions().Append(mt0);
        mTop.ColumnDefinitions().Append(mt1);
        mTop.ColumnDefinitions().Append(mt2);

        TextBox repoInput;
        repoInput.PlaceholderText(L"GitHub 仓库（作者/仓库）或示例 ID");
        repoInput.HorizontalAlignment(HorizontalAlignment::Stretch);
        Grid::SetColumn(repoInput, 0);
        Button installCustomBtn;
        installCustomBtn.Content(box_value(L"安装"));
        Grid::SetColumn(installCustomBtn, 1);
        Button discoverBtn;
        discoverBtn.Content(box_value(L"刷新目录/检查更新"));
        ToolTipService::SetToolTip(discoverBtn, box_value(L"重新获取插件市场目录，并刷新已安装插件的可更新状态"));
        Grid::SetColumn(discoverBtn, 2);
        mTop.Children().Append(repoInput);
        mTop.Children().Append(installCustomBtn);
        mTop.Children().Append(discoverBtn);
        mHeader.Children().Append(mTop);
        ui->repoInput = repoInput;

        StackPanel mirrorRow;
        mirrorRow.Orientation(Orientation::Horizontal);
        mirrorRow.Spacing(8);
        TextBlock mirrorLbl;
        mirrorLbl.Text(L"下载线路：");
        mirrorLbl.FontSize(12);
        mirrorLbl.VerticalAlignment(VerticalAlignment::Center);
        mirrorLbl.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        ComboBox mirrorBox;
        mirrorBox.FontSize(12);
        mirrorBox.Items().Append(box_value(L"国内优先 (gh-proxy.org → 直连)"));
        mirrorBox.Items().Append(box_value(L"仅 GitHub 直连"));
        mirrorBox.Items().Append(box_value(L"仅加速镜像 (gh-proxy / ghfast)"));
        mirrorBox.SelectedIndex(0);
        mirrorRow.Children().Append(mirrorLbl);
        mirrorRow.Children().Append(mirrorBox);
        mHeader.Children().Append(mirrorRow);
        ui->mirrorBox = mirrorBox;

        TextBlock marketStatusText;
        marketStatusText.FontSize(11.5);
        marketStatusText.TextWrapping(TextWrapping::Wrap);
        marketStatusText.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        mHeader.Children().Append(marketStatusText);
        ui->marketStatusText = marketStatusText;

        TextBlock marketHint;
        marketHint.Text(L"已安装插件存在更新版本时会显示“更新至 …”，可直接原位升级并保留插件数据；个别依赖桌面版新版运行时 API（如 HTTPS 会话、图集提供器）的插件，在当前 UWP 运行时中可能无法完整运行。");
        marketHint.FontSize(11.5);
        marketHint.TextWrapping(TextWrapping::Wrap);
        marketHint.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        mHeader.Children().Append(marketHint);

        Grid::SetRow(mHeader, 0);
        marketRoot.Children().Append(mHeader);

        ScrollViewer marketScroll;
        marketScroll.MaxHeight(360);
        marketScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
        StackPanel marketList;
        marketList.Spacing(10);
        marketScroll.Content(marketList);
        Grid::SetRow(marketScroll, 1);
        marketRoot.Children().Append(marketScroll);
        ui->marketList = marketList;

        installCustomBtn.Click([this, ui](IInspectable const&, RoutedEventArgs const&)
        {
            if (!ui->repoInput) return;
            std::string spec = WideToUtf8Str(ui->repoInput.Text());
            bool isSample = (spec == "matcha-paper-theme" || spec == "markdown-quote" || spec == "pulse" || spec == "draft" || spec == "orbit");
            if (!spec.empty()) InstallPluginFromDialogAsync(ui, spec, "", isSample);
        });
        discoverBtn.Click([this, ui](IInspectable const&, RoutedEventArgs const&) { LoadMarketInDialogAsync(ui); });
        LoadMarketInDialogAsync(ui);
        marketTab.Content(marketRoot);
        pivot.Items().Append(marketTab);

        dlg.Content(pivot);
        try { co_await dlg.ShowAsync(); }
        catch (hresult_error const& ex) { ShowToast(L"打开插件窗口失败：" + ex.message()); }
        ClearWideDialogSizeResources();
        ui->closed = true;
    }

}
