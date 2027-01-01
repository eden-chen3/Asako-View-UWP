#include "pch.h"
#include "MainPage.xaml.h"
#if __has_include("MainPage.g.cpp")
#include "MainPage.g.cpp"
#endif
#include "MainPageShared.h"
#include <robuffer.h>
#include <future>
#include <cwctype>

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        constexpr size_t kMaxTreeSearchResults = 300;

        std::wstring FoldForSearch(std::wstring const& text)
        {
            std::wstring folded;
            folded.reserve(text.size());
            for (wchar_t c : text) folded.push_back(static_cast<wchar_t>(std::towlower(c)));
            return folded;
        }

        std::wstring PrepareSearchQuery(std::wstring const& raw)
        {
            const size_t first = raw.find_first_not_of(L" \t\r\n");
            if (first == std::wstring::npos) return {};
            const size_t last = raw.find_last_not_of(L" \t\r\n");
            return FoldForSearch(raw.substr(first, last - first + 1));
        }

        bool ContainsFolded(std::wstring const& haystack, std::wstring const& foldedQuery)
        {
            if (foldedQuery.empty()) return true;
            return FoldForSearch(haystack).find(foldedQuery) != std::wstring::npos;
        }

        // Shared reader jump parser: accepts "12", "12-13" (first page), and
        // "35%" for estimated e-book / PDF percentage jumps. Returns a 1-based
        // page number already clamped to the document.
        bool ParseReaderPageInput(std::wstring const& raw, int total, int& page)
        {
            if (total <= 0) return false;
            std::wstring text;
            for (wchar_t c : raw)
            {
                if (c == L' ' || c == L'\t' || c == L'\r' || c == L'\n' || c == 0x3000) continue;
                text.push_back(c);
            }
            if (text.empty()) return false;
            const size_t range = text.find_first_of(L"-–—~");
            if (range != std::wstring::npos) text.resize(range);
            if (text.empty()) return false;
            bool percent = false;
            if (text.back() == L'%')
            {
                percent = true;
                text.pop_back();
            }
            if (text.empty()) return false;
            double value = 0.0;
            try
            {
                size_t used = 0;
                value = std::stod(text, &used);
                if (used != text.size()) return false;
            }
            catch (...)
            {
                return false;
            }
            if (!std::isfinite(value) || value < 0.0) return false;
            int target = 1;
            if (percent)
            {
                value = std::clamp(value, 0.0, 100.0);
                target = static_cast<int>(std::lround(value / 100.0 * static_cast<double>(total)));
            }
            else
            {
                target = static_cast<int>(std::llround(value));
            }
            page = std::clamp(target, 1, total);
            return true;
        }

        double MeasureUiTextWidth(std::wstring const& text, double fontSize)
        {
            if (text.empty()) return 0.0;
            TextBlock probe;
            probe.FontSize(fontSize);
            probe.Text(winrt::hstring(text));
            probe.Measure(Size{ 10000.0f, 1000.0f });
            return probe.DesiredSize().Width;
        }

        // Keep the extension and a tail of the stem, then fill from the start.
        std::wstring MiddleEllipsizeText(std::wstring const& name, double maxWidth, double fontSize)
        {
            if (name.empty() || MeasureUiTextWidth(name, fontSize) <= maxWidth) return name;
            std::wstring stem = name;
            std::wstring ext;
            const size_t dot = name.rfind(L'.');
            if (dot != std::wstring::npos && dot > 0 && name.size() - dot <= 20)
            {
                stem = name.substr(0, dot);
                ext = name.substr(dot);
            }
            if (stem.empty())
            {
                if (ext.empty()) return L"…";
                return L"…" + ext;
            }
            auto fits = [&](std::wstring const& candidate)
            {
                return MeasureUiTextWidth(candidate, fontSize) <= maxWidth;
            };
            size_t suffixLen = 0;
            for (size_t len = stem.size(); len > 0; --len)
            {
                if (fits(L"…" + stem.substr(stem.size() - len) + ext))
                {
                    suffixLen = len;
                    break;
                }
            }
            if (suffixLen == 0)
            {
                return ext.empty() ? L"…" : L"…" + ext;
            }
            const std::wstring suffix = stem.substr(stem.size() - suffixLen);
            const size_t remaining = stem.size() - suffixLen;
            std::wstring prefix;
            for (size_t len = 1; len <= remaining; ++len)
            {
                const std::wstring candidate = stem.substr(0, len) + L"…" + suffix + ext;
                if (!fits(candidate)) break;
                prefix = stem.substr(0, len);
            }
            return prefix + L"…" + suffix + ext;
        }

        std::wstring LeadingEllipsizePath(std::wstring const& path, double maxWidth, double fontSize)
        {
            if (path.empty() || MeasureUiTextWidth(path, fontSize) <= maxWidth) return path;
            for (size_t start = 1; start < path.size(); ++start)
            {
                const std::wstring candidate = L"…" + path.substr(start);
                if (MeasureUiTextWidth(candidate, fontSize) <= maxWidth) return candidate;
            }
            return L"…";
        }

        void ApplyTreeEntryLabel(TreeNodeEntry& entry, double sidebarWidth, double uiScale)
        {
            if (!entry.label) return;
            const double fontSize = 12.5 * uiScale;
            const double available = std::max(50.0, sidebarWidth - 48.0 - static_cast<double>(entry.depth) * 16.0);
            const std::wstring fitted = MiddleEllipsizeText(entry.name, available, fontSize);
            entry.label.Text(winrt::hstring(fitted));
            if (fitted != entry.name)
                ToolTipService::SetToolTip(entry.label, box_value(winrt::hstring(entry.name)));
            else
                ToolTipService::SetToolTip(entry.label, winrt::Windows::Foundation::IInspectable{ nullptr });
        }

        void ApplyTreeSearchRowLabels(TreeSearchRowEntry& row, double sidebarWidth, double uiScale)
        {
            if (!row.openRow || !row.name || !row.path) return;
            const double available = std::max(60.0, sidebarWidth - 70.0);
            const std::wstring fittedName = MiddleEllipsizeText(row.fileName, available, 12.5 * uiScale);
            const std::wstring fittedPath = LeadingEllipsizePath(row.parentPath, available, 11.0 * uiScale);
            row.name.Text(winrt::hstring(fittedName));
            row.path.Text(winrt::hstring(fittedPath));
            const bool clipped = fittedName != row.fileName || fittedPath != row.parentPath;
            if (clipped)
            {
                const winrt::hstring tip(row.fileName + L"\n" + row.parentPath);
                ToolTipService::SetToolTip(row.openRow, box_value(tip));
                ToolTipService::SetToolTip(row.name, box_value(tip));
                ToolTipService::SetToolTip(row.path, box_value(tip));
            }
            else
            {
                ToolTipService::SetToolTip(row.openRow, winrt::Windows::Foundation::IInspectable{ nullptr });
                ToolTipService::SetToolTip(row.name, winrt::Windows::Foundation::IInspectable{ nullptr });
                ToolTipService::SetToolTip(row.path, winrt::Windows::Foundation::IInspectable{ nullptr });
            }
        }

        uint32_t RgbOf(Color const& color)
        {
            return (static_cast<uint32_t>(color.R) << 16) |
                (static_cast<uint32_t>(color.G) << 8) |
                static_cast<uint32_t>(color.B);
        }

        Color MixColor(Color const& base, uint32_t target, double amount)
        {
            const double t = std::clamp(amount, 0.0, 1.0);
            const uint32_t from = RgbOf(base);
            auto channel = [&](uint32_t shift) -> uint32_t
            {
                const double a = static_cast<double>((from >> shift) & 0xFFu);
                const double b = static_cast<double>((target >> shift) & 0xFFu);
                return static_cast<uint32_t>(std::clamp(a + (b - a) * t, 0.0, 255.0));
            };
            return asako::ThemeManager::ColorFromHex(
                (channel(16) << 16) | (channel(8) << 8) | channel(0));
        }

        wchar_t const* PluginTabIconGlyph(std::wstring_view name)
        {
            if (name == L"puzzle") return L"\uEA86";
            if (name == L"book" || name == L"library") return L"\uE8F1";
            if (name == L"picture" || name == L"image") return L"\uEB9F";
            if (name == L"star") return L"\uE734";
            if (name == L"search") return L"\uE721";
            if (name == L"refresh") return L"\uE72C";
            if (name == L"home") return L"\uE80F";
            if (name == L"file" || name == L"document") return L"\uE7C3";
            if (name == L"theme") return L"\uE790";
            if (name == L"settings") return L"\uE713";
            if (name == L"folder") return L"\uE8B7";
            if (name == L"code") return L"\uE943";
            if (name == L"globe") return L"\uE774";
            if (name == L"download") return L"\uE896";
            if (name == L"clock") return L"\uE823";
            if (name == L"info") return L"\uE946";
            if (name == L"warning") return L"\uE7BA";
            if (name == L"check") return L"\uE73E";
            if (name == L"music") return L"\uE8D6";
            if (name == L"video") return L"\uE714";
            if (name == L"camera") return L"\uE722";
            if (name == L"map") return L"\uE81D";
            if (name == L"calendar") return L"\uE787";
            if (name == L"mail") return L"\uE715";
            if (name == L"link") return L"\uE71B";
            if (name == L"tag") return L"\uE8EC";
            if (name == L"edit") return L"\uE70F";
            if (name == L"save") return L"\uE74E";
            if (name == L"print") return L"\uE749";
            if (name == L"layers") return L"\uE81E";
            if (name == L"filter") return L"\uE71C";
            if (name == L"plus" || name == L"add") return L"\uE710";
            if (name == L"close") return L"\uE711";
            if (name == L"delete" || name == L"trash") return L"\uE74D";
            if (name == L"play") return L"\uE768";
            if (name == L"pause") return L"\uE769";
            if (name == L"eye") return L"\uE7B3";
            if (name == L"lock") return L"\uE72E";
            if (name == L"cloud") return L"\uE753";
            if (name == L"terminal") return L"\uE756";
            return nullptr;
        }

        std::wstring TabDisplayTitle(TabSession const& s)
        {
            if (s.kind == TabKind::PluginView && !s.pluginTabLook.titleOverride.empty())
                return s.pluginTabLook.titleOverride;
            return s.title.empty() ? std::wstring(L"标签页") : s.title;
        }

        bool PluginTabNeedsCustomHeader(asako::PluginTabStyle const& look)
        {
            return !look.icon.empty() || !look.badge.empty() ||
                look.accent.has_value() || look.tint.has_value() || look.dot.has_value();
        }

        FrameworkElement MakePluginTabIconHost(
            std::wstring_view iconSpec,
            std::wstring_view fallbackGlyph,
            Color const& color,
            double size,
            std::optional<uint32_t> dotRgb)
        {
            FrameworkElement iconElement{ nullptr };
            if (asako::IsTabIconPath(iconSpec))
            {
                try
                {
                    std::wstring xaml =
                        L"<Path xmlns='http://schemas.microsoft.com/winfx/2006/xaml/presentation' "
                        L"Width='24' Height='24' StrokeThickness='1.8' StrokeLineJoin='Round' "
                        L"StrokeStartLineCap='Round' StrokeEndLineCap='Round' Data='";
                    xaml.append(iconSpec);
                    xaml.append(L"'/>");
                    if (auto path = Markup::XamlReader::Load(xaml).try_as<Shapes::Path>())
                    {
                        path.Stroke(asako::ThemeManager::Brush(color));
                        Viewbox box;
                        box.Width(size);
                        box.Height(size);
                        box.Child(path);
                        iconElement = box;
                    }
                }
                catch (...) {}
            }
            if (!iconElement)
            {
                winrt::hstring glyphText;
                if (asako::IsTabIconName(iconSpec))
                {
                    if (wchar_t const* mapped = PluginTabIconGlyph(iconSpec)) glyphText = winrt::hstring(mapped);
                }
                if (glyphText.empty())
                {
                    glyphText = fallbackGlyph.empty()
                        ? winrt::hstring(L"\uEA86")
                        : winrt::hstring(fallbackGlyph);
                }
                FontIcon icon;
                icon.Glyph(glyphText);
                icon.FontSize(size);
                icon.Foreground(asako::ThemeManager::Brush(color));
                iconElement = icon;
            }
            if (!dotRgb.has_value()) return iconElement;

            Grid host;
            host.Width(size + 5.0);
            host.Height(size + 2.0);
            iconElement.HorizontalAlignment(HorizontalAlignment::Left);
            iconElement.VerticalAlignment(VerticalAlignment::Center);
            host.Children().Append(iconElement);
            Shapes::Ellipse dot;
            dot.Width(6);
            dot.Height(6);
            dot.HorizontalAlignment(HorizontalAlignment::Right);
            dot.VerticalAlignment(VerticalAlignment::Top);
            dot.Fill(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(*dotRgb)));
            host.Children().Append(dot);
            return host;
        }

        Border MakePluginTabBadge(std::wstring const& text, uint32_t accentRgb, Color const& base)
        {
            Border badge;
            badge.Background(asako::ThemeManager::Brush(MixColor(base, accentRgb, 0.16)));
            badge.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
            badge.Padding(ThicknessHelper::FromLengths(5, 1, 5, 1));
            badge.VerticalAlignment(VerticalAlignment::Center);
            TextBlock label;
            label.Text(winrt::hstring(text));
            label.FontSize(9.5);
            label.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
            label.TextWrapping(TextWrapping::NoWrap);
            label.Foreground(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(accentRgb)));
            badge.Child(label);
            return badge;
        }
    }

    MainPage::MainPage()
    {
        InitializeComponent();

        m_themeFamily = asako::ThemeManager::LoadSavedFamily();
        m_appearance = asako::ThemeManager::LoadSavedAppearance();
        m_uiScale = asako::ThemeManager::LoadSavedUiScale();
        m_fonts = asako::FontManager::LoadSaved();
        LoadVerticalTabsPreference();
        LoadPluginViewModes();
        m_toolbarFolded = asako::AppPreferences::DocumentToolbarFolded();
        asako::RustFfi::Instance().EnsureLoaded();
        InitPluginHost();

        // Track the last text selection made anywhere in the active document.
        // Plugin rail buttons do not take focus, but a plugin flyout may; the
        // cached selection keeps "selection" plugins working after focus moves.
        auto captureNow = [weak = get_weak()]()
        {
            if (auto self = weak.get()) self->CaptureActiveSelectionForPlugins();
        };
        auto captureDeferred = [weak = get_weak()]()
        {
            if (auto self = weak.get())
            {
                self->Dispatcher().RunAsync(CoreDispatcherPriority::Low, [weak]()
                {
                    if (auto self = weak.get()) self->CaptureActiveSelectionForPlugins();
                });
            }
        };
        try
        {
            auto contentPresenter = TabContentPresenter();
            contentPresenter.AddHandler(
                UIElement::PointerReleasedEvent(),
                // WinRT delegates are IUnknown, not IInspectable. AddHandler expects a
                // boxed IReference<Delegate>; .as<IInspectable>() throws E_NOINTERFACE.
                winrt::box_value(PointerEventHandler([captureNow, captureDeferred](IInspectable const&, PointerRoutedEventArgs const&)
                {
                    captureNow();
                    // The control may finalize its selection after routing the
                    // pointer event; capture again once that work has settled.
                    captureDeferred();
                })),
                true);
            contentPresenter.AddHandler(
                UIElement::KeyUpEvent(),
                winrt::box_value(KeyEventHandler([captureNow, captureDeferred](IInspectable const&, KeyRoutedEventArgs const&)
                {
                    captureNow();
                    captureDeferred();
                })),
                true);
        }
        catch (hresult_error const&)
        {
            // Capture also happens from the plugin rail's PointerPressed; a
            // failure to hook the presenter must never block app startup.
        }

        ConfigureTitleBar();
        RebuildQuickThemeMenu();
        ApplyTheme();
        InitFileTreeResize();
        RefreshExtRailAsync(true);

        m_colorChangedRevoker = m_uiSettings.ColorValuesChanged(winrt::auto_revoke, [weak = get_weak()](UISettings const&, IInspectable const&)
        {
            if (auto self = weak.get())
            {
                self->Dispatcher().RunAsync(CoreDispatcherPriority::Normal, [weak]()
                {
                    if (auto s = weak.get(); s && s->m_appearance == asako::AppearanceMode::System)
                    {
                        s->ApplyTheme();
                    }
                });
            }
        });

        // Open initial Desk Home tab
        auto home = CreateTab(TabKind::Home, L"书桌主页", L"\uE80F");
        home->view = BuildHomeView();
        SelectTab(home->id);
        ApplyVerticalTabsMode();

        auto weak = get_weak();
        Loaded([weak](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto self = weak.get())
            {
                self->Dispatcher().RunAsync(CoreDispatcherPriority::Low, [weak]()
                {
                    if (auto live = weak.get()) live->RestoreRememberedWindowSize();
                });
            }
        });
        Window::Current().Closed([weak](IInspectable const&, CoreWindowEventArgs const&)
        {
            if (auto self = weak.get()) self->SaveRememberedWindowSize();
        });
        // 1.13 immersive fullscreen: pointer proximity reveals the exit capsule,
        // the bottom reading bar and the paging arrows. These handlers observe
        // events even when a document view marks them handled, because the
        // click-to-toggle gesture lives underneath text/PDF selection.
        auto immersiveMoved = PointerEventHandler([weak](IInspectable const&, PointerRoutedEventArgs const& e)
        {
            auto self = weak.get();
            if (self) self->OnImmersivePointerMoved(e);
        });
        auto immersivePressed = PointerEventHandler([weak](IInspectable const&, PointerRoutedEventArgs const& e)
        {
            auto self = weak.get();
            if (self) self->OnImmersivePointerPressed(e);
        });
        auto immersiveReleased = PointerEventHandler([weak](IInspectable const&, PointerRoutedEventArgs const& e)
        {
            auto self = weak.get();
            if (self) self->OnImmersivePointerReleased(e);
        });
        // WinRT delegates are IUnknown, not IInspectable, so box them first.
        RootGrid().AddHandler(UIElement::PointerPressedEvent(), winrt::box_value(immersivePressed), true);
        RootGrid().AddHandler(UIElement::PointerMovedEvent(), winrt::box_value(immersiveMoved), true);
        RootGrid().AddHandler(UIElement::PointerReleasedEvent(), winrt::box_value(immersiveReleased), true);
        RootGrid().PointerExited([weak](IInspectable const&, PointerRoutedEventArgs const&)
        {
            auto self = weak.get();
            if (!self || self->m_immersiveFullscreen) return;
            if (auto s = self->GetActiveSession();
                s && (s->kind == TabKind::Pdf || s->kind == TabKind::Ebook) && s->bottomBarNear)
            {
                s->bottomBarNear = false;
                self->ApplyReaderBottomBarState(s);
            }
        });
        RootGrid().SizeChanged([weak](IInspectable const&, SizeChangedEventArgs const&)
        {
            if (auto self = weak.get())
            {
                self->RefreshTopPageCounters();
                if (self->m_sidebarOpen)
                {
                    self->ApplySidebarLayout();
                    if (!self->m_sidebarResizing) self->RefreshFileTreeLabels();
                }
            }
        });
    }

    void MainPage::RestoreRememberedWindowSize()
    {
        if (!asako::AppPreferences::RememberWindowSize()) return;
        const auto size = asako::AppPreferences::SavedWindowSize();
        if (size.first <= 0.0 || size.second <= 0.0) return;
        try
        {
            auto view = ApplicationView::GetForCurrentView();
            if (!view.IsFullScreenMode())
            {
                view.TryResizeView(Size{ static_cast<float>(size.first), static_cast<float>(size.second) });
            }
        }
        catch (...) {}
    }

    void MainPage::SaveRememberedWindowSize()
    {
        if (!asako::AppPreferences::RememberWindowSize()) return;
        try
        {
            auto bounds = Window::Current().Bounds();
            asako::AppPreferences::SaveWindowSize(bounds.Width, bounds.Height);
        }
        catch (...) {}
    }

    void MainPage::ConfigureTitleBar()
    {
        try
        {
            auto coreTitleBar = CoreApplication::GetCurrentView().TitleBar();
            coreTitleBar.ExtendViewIntoTitleBar(true);
            Window::Current().SetTitleBar(CustomDragRegion());

            m_titleBarMetricsRevoker = coreTitleBar.LayoutMetricsChanged(
                winrt::auto_revoke,
                [weak = get_weak()](CoreApplicationViewTitleBar const&, IInspectable const&)
                {
                    if (auto self = weak.get())
                    {
                        self->UpdateTitleBarMetrics();
                    }
                });
            UpdateTitleBarMetrics();
        }
        catch (...) {}
    }

    void MainPage::UpdateTitleBarMetrics()
    {
        double rightInset = 140.0;
        try
        {
            auto coreTitleBar = CoreApplication::GetCurrentView().TitleBar();
            if (coreTitleBar.SystemOverlayRightInset() > 0.0)
            {
                rightInset = coreTitleBar.SystemOverlayRightInset();
            }
            double h = coreTitleBar.Height();
            if (h >= 32.0 && h <= 56.0 && !IsPluginTitleBarHidden())
            {
                TitleBarRow().Height(GridLengthHelper::FromPixels(std::max(40.0, h)));
            }
        }
        catch (...) {}

        RightInsetCol().Width(GridLengthHelper::FromPixels(rightInset));
        double totalW = TitleBarGrid().ActualWidth();
        if (totalW > 0.0)
        {
            double leftW = LeftActionsPanel().ActualWidth();
            double rightW = RightActionsPanel().ActualWidth();
            double maxTabsW = std::max(120.0, totalW - leftW - rightW - rightInset - 44.0);
            MainTabView().MaxWidth(maxTabsW);
        }
    }

    bool MainPage::IsPluginTitleBarHidden() const
    {
        if (m_domFullscreen.Active()) return true;
        if (m_immersiveFullscreen) return true;
        auto s = GetActiveSession();
        return s && s->kind == TabKind::PluginView && s->viewControls.BarsCollapsed();
    }

    void MainPage::SetPluginTitleBarHidden(bool hidden)
    {
        if (hidden)
        {
            try
            {
                if (TitleBarGrid().Visibility() == Visibility::Visible)
                {
                    const auto height = TitleBarRow().Height();
                    if (height.Value > 0.0) m_savedTitleBarHeight = height.Value;
                }
            }
            catch (...) {}
            TitleBarGrid().Visibility(Visibility::Collapsed);
            TitleBarLine().Visibility(Visibility::Collapsed);
            TitleBarRow().Height(GridLengthHelper::FromPixels(0));
            return;
        }
        TitleBarGrid().Visibility(Visibility::Visible);
        TitleBarLine().Visibility(Visibility::Visible);
        if (TitleBarRow().Height().Value <= 0.0)
        {
            TitleBarRow().Height(GridLengthHelper::FromPixels(
                m_savedTitleBarHeight > 0.0 ? m_savedTitleBarHeight : 40.0));
        }
        UpdateTitleBarMetrics();
    }

    void MainPage::ApplyPluginChromeState()
    {
        SetPluginTitleBarHidden(IsPluginTitleBarHidden());
        // The same layout helpers also honor the fullscreen owner, so panels
        // cannot reappear while a plugin tab owns the immersive window.
        ApplyVerticalTabsMode();
        SetSidebarOpen(m_sidebarOpen);
        SetExtRailOpen(m_extRailOpen);
        SetExtViewOpen(m_extViewOpen, m_extViewWidth);
    }

    void MainPage::EnterPluginDomFullscreen(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->kind != TabKind::PluginView) return;
        if (GetActiveSession() != s) return;
        // Only one owner may hold the immersive window.
        if (m_immersiveFullscreen) ExitImmersiveFullscreen();
        if (!m_domFullscreen.Enter(s->id)) return;
        bool entered = false;
        try
        {
            auto view = ApplicationView::GetForCurrentView();
            entered = view.TryEnterFullScreenMode();
        }
        catch (...) {}
        if (!entered)
        {
            // Ask the page to leave DOM fullscreen and keep the host chrome in
            // its normal state if the window cannot enter fullscreen.
            HostExitPluginDomFullscreen(s->id);
            return;
        }
        ApplyPluginChromeState();
        SendPluginTabContext(s, false);
    }

    void MainPage::ExitPluginDomFullscreen(uint64_t ownerTabId)
    {
        if (!m_domFullscreen.Exit(ownerTabId)) return;
        try
        {
            auto view = ApplicationView::GetForCurrentView();
            if (view.IsFullScreenMode()) view.ExitFullScreenMode();
        }
        catch (...) {}
        ApplyPluginChromeState();
        auto it = m_tabs.find(ownerTabId);
        if (it != m_tabs.end()) SendPluginTabContext(it->second, false);
    }

    void MainPage::HostExitPluginDomFullscreen(uint64_t ownerTabId)
    {
        if (!m_domFullscreen.Owns(ownerTabId)) return;
        auto it = m_tabs.find(ownerTabId);
        if (it != m_tabs.end() && it->second && it->second->pluginWebView)
        {
            try
            {
                auto core = it->second->pluginWebView.CoreWebView2();
                if (core)
                {
                    JsonObject msg;
                    msg.Insert(L"type", JsonValue::CreateStringValue(L"exit_fullscreen"));
                    core.PostWebMessageAsJson(msg.Stringify());
                }
            }
            catch (...) {}
            try
            {
                auto core = it->second->pluginWebView.CoreWebView2();
                if (core)
                {
                    core.ExecuteScriptAsync(
                        L"if (document.fullscreenElement) document.exitFullscreen();");
                }
            }
            catch (...) {}
        }
        ExitPluginDomFullscreen(ownerTabId);
    }

    void MainPage::OnTitleBarSizeChanged(IInspectable const&, SizeChangedEventArgs const&)
    {
        UpdateTitleBarMetrics();
    }

    void MainPage::OnTabClipGridSizeChanged(IInspectable const&, SizeChangedEventArgs const&)
    {
        double w = TabClipGrid().ActualWidth();
        double h = TabClipGrid().ActualHeight();
        if (w > 0.0 && h > 0.0)
        {
            RectangleGeometry clip;
            clip.Rect(Rect{ 0.0f, 0.0f, static_cast<float>(w), static_cast<float>(h) });
            TabClipGrid().Clip(clip);
        }
    }

    void MainPage::RebuildQuickThemeMenu()
    {
        auto items = QuickThemeFlyout().Items();
        items.Clear();

        for (int i = 0; i < 4; ++i)
        {
            auto fam = static_cast<asako::ThemeFamilyId>(i);
            ToggleMenuFlyoutItem item;
            item.Text(asako::ThemeManager::FamilyDisplayName(fam));
            item.IsChecked(m_themeFamily == fam);
            item.Click([this, fam](IInspectable const&, RoutedEventArgs const&)
            {
                m_themeFamily = fam;
                asako::ThemeManager::SaveFamily(fam);
                RebuildQuickThemeMenu();
                ApplyTheme();
            });
            items.Append(item);
        }

        if (asako::ThemeManager::HasPluginPalette())
        {
            ToggleMenuFlyoutItem pItem;
            pItem.Text(asako::ThemeManager::PluginThemeName());
            pItem.IsChecked(m_themeFamily == asako::ThemeFamilyId::PluginCustom);
            pItem.Click([this](IInspectable const&, RoutedEventArgs const&)
            {
                m_themeFamily = asako::ThemeFamilyId::PluginCustom;
                RebuildQuickThemeMenu();
                ApplyTheme();
            });
            items.Append(pItem);
        }

        items.Append(MenuFlyoutSeparator());

        struct ModeOption { asako::AppearanceMode mode; wchar_t const* label; };
        constexpr ModeOption kModes[] = {
            { asako::AppearanceMode::System, L"跟随系统" },
            { asako::AppearanceMode::Light, L"浅色（日间）" },
            { asako::AppearanceMode::Dark, L"深色（夜间）" },
        };
        for (auto const& m : kModes)
        {
            ToggleMenuFlyoutItem item;
            item.Text(m.label);
            item.IsChecked(m_appearance == m.mode);
            item.Click([this, mode = m.mode](IInspectable const&, RoutedEventArgs const&)
            {
                m_appearance = mode;
                asako::ThemeManager::SaveAppearance(mode);
                RebuildQuickThemeMenu();
                ApplyTheme();
            });
            items.Append(item);
        }
    }

    void MainPage::ApplyTheme()
    {
        const bool isDark = asako::ThemeManager::ResolveIsDark(m_appearance);
        m_palette = asako::ThemeManager::GetPalette(m_themeFamily, isDark);

        RequestedTheme(isDark ? ElementTheme::Dark : ElementTheme::Light);
        FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Ui));

        RootGrid().Background(asako::ThemeManager::Brush(m_palette.canvas));
        TitleBarGrid().Background(asako::ThemeManager::Brush(m_palette.chrome));
        TitleBarLine().Background(asako::ThemeManager::Brush(m_palette.line));
        SidebarPanel().Background(asako::ThemeManager::Brush(m_palette.surface));
        SidebarDivider().Background(asako::ThemeManager::Brush(m_palette.line));
        if (auto indicator = SidebarResizeIndicator())
            indicator.Background(asako::ThemeManager::Brush(m_palette.accent));
        ContentHostGrid().Background(asako::ThemeManager::Brush(m_palette.canvas));
        ExtPanelDivider().Background(asako::ThemeManager::Brush(m_palette.line));
        ExtViewPanel().Background(asako::ThemeManager::Brush(m_palette.surface));
        ExtRailDivider().Background(asako::ThemeManager::Brush(m_palette.line));
        ExtRailPanel().Background(asako::ThemeManager::Brush(m_palette.chrome));
        VerticalTabsPanel().Background(asako::ThemeManager::Brush(m_palette.surface));
        VerticalTabsDivider().Background(asako::ThemeManager::Brush(m_palette.line));

        auto inkBrush = asako::ThemeManager::Brush(m_palette.ink);
        auto mutedBrush = asako::ThemeManager::Brush(m_palette.muted);
        BrandTitleText().Foreground(inkBrush);
        ToggleTreeIcon().Foreground(inkBrush);
        OpenFileIcon().Foreground(inkBrush);
        PluginsIcon().Foreground(inkBrush);
        QuickThemeIcon().Foreground(inkBrush);
        SettingsIcon().Foreground(inkBrush);
        SidebarFolderTitle().Foreground(mutedBrush);
        OpenFolderIcon().Foreground(inkBrush);
        RefreshTreeIcon().Foreground(inkBrush);
        ExtViewTitle().Foreground(inkBrush);
        ExtViewCloseIcon().Foreground(inkBrush);
        ExtRailManageIcon().Foreground(inkBrush);
        VerticalTabsHeader().Foreground(mutedBrush);
        VerticalTabsAddIcon().Foreground(inkBrush);
        VerticalTabsAddText().Foreground(inkBrush);
        VerticalTabsIcon().Foreground(asako::ThemeManager::Brush(m_verticalTabs ? m_palette.accent : m_palette.ink));
        VerticalTabsSearchBox().Background(asako::ThemeManager::Brush(m_palette.surface));
        VerticalTabsSearchBox().Foreground(inkBrush);
        VerticalTabsSearchBox().BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        FileTreeSearchBox().Background(asako::ThemeManager::Brush(m_palette.surface));
        FileTreeSearchBox().Foreground(inkBrush);
        FileTreeSearchBox().BorderBrush(asako::ThemeManager::Brush(m_palette.line));

        ToastBorder().Background(asako::ThemeManager::Brush(m_palette.elevated));
        ToastBorder().BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        ToastBorder().BorderThickness(ThicknessHelper::FromUniformLength(1));
        ToastText().Foreground(inkBrush);

        // Update caption buttons colors
        try
        {
            auto tb = ApplicationView::GetForCurrentView().TitleBar();
            tb.ButtonBackgroundColor(Colors::Transparent());
            tb.ButtonInactiveBackgroundColor(Colors::Transparent());
            tb.ButtonForegroundColor(m_palette.ink);
            tb.ButtonInactiveForegroundColor(m_palette.muted);
            tb.ButtonHoverBackgroundColor(m_palette.soft);
            tb.ButtonHoverForegroundColor(m_palette.ink);
            tb.ButtonPressedBackgroundColor(m_palette.line);
            tb.ButtonPressedForegroundColor(m_palette.ink);
        }
        catch (...) {}

        RefreshActiveViewsTheme();
        if (m_extRailOpen) RefreshExtRailAsync(false);
        if (m_extViewOpen) SendExtWebViewThemeContext(false);
    }

    void MainPage::RefreshActiveViewsTheme()
    {
        for (auto& [id, s] : m_tabs)
        {
            s->pluginSelectionCache.clear();
            if (s->kind == TabKind::Home)
            {
                s->view = BuildHomeView();
            }
            else if (s->kind == TabKind::Pdf)
            {
                s->view = BuildPdfView(s);
                if (s->pdfDocId != 0 && s->pdfPageCount > 0) RenderPdfSessionAsync(s);
            }
            else if (s->kind == TabKind::Image)
            {
                auto existingFile = s->file;
                s->view = BuildImageView(s);
                if (s->imgIsGallery)
                {
                    if (s->imgViewerSource) SetGalleryPageLoaded(s, s->imgViewerSource, s->imgPixelW, s->imgPixelH, s->imgFileSize);
                    else LoadGalleryPageAsync(s);
                }
                else if (existingFile && !s->imgEditing) LoadImageIntoSessionAsync(s, existingFile);
            }
            else if (s->kind == TabKind::Text)
            {
                // Preserve live editor edits before rebuilding themed chrome
                if (s->textEditorBox)
                {
                    s->textContent = s->textEditorBox.Text();
                }
                s->view = BuildTextView(s);
                RefreshTextViewMode(s);
            }
            else if (s->kind == TabKind::Word)
            {
                s->view = BuildWordView(s);
            }
            else if (s->kind == TabKind::Workbook)
            {
                s->view = BuildWorkbookView(s);
                RenderWorkbookSheet(s);
            }
            else if (s->kind == TabKind::Ebook)
            {
                s->view = BuildEbookView(s);
                RenderEbookChapter(s);
            }
        else if (s->kind == TabKind::Hex)
        {
            s->view = BuildHexView(s);
            s->hexPendingFocus = UINT64_MAX;
            if (s->file) LoadHexPageAsync(s, s->hexPageIndex);
        }
        else if (s->kind == TabKind::PluginView)
        {
            // Keep the live plugin page (and its in-page state); only the theme
            // context is refreshed below.
        }
    }
    for (auto& [id, s] : m_tabs)
    {
        if (s && s->kind == TabKind::PluginView)
        {
            if (s->pluginHost)
                s->pluginHost.Background(asako::ThemeManager::Brush(m_palette.canvas));
            SendPluginTabContext(s, false);
            UpdateTabHeader(s);
        }
    }
    if (auto active = GetActiveSession())
    {
        TabContentPresenter().Content(active->view);
    }
    RefreshVerticalTabs();
    }

    void MainPage::ShowToast(winrt::hstring const& message)
    {
        ToastText().Text(message);
        ToastBorder().Visibility(Visibility::Visible);

        if (!m_toastTimer)
        {
            m_toastTimer = DispatcherTimer();
            m_toastTimer.Interval(std::chrono::milliseconds(2600));
            m_toastTimer.Tick([this](IInspectable const&, IInspectable const&)
            {
                m_toastTimer.Stop();
                ToastBorder().Visibility(Visibility::Collapsed);
            });
        }
        m_toastTimer.Stop();
        m_toastTimer.Start();
    }

    std::shared_ptr<TabSession> MainPage::CreateTab(TabKind kind, std::wstring const& title, winrt::hstring const& glyph)
    {
        auto s = std::make_shared<TabSession>();
        s->id = m_nextTabId++;
        s->kind = kind;
        s->title = title;
        s->glyph = std::wstring(glyph);
        if (kind == TabKind::Image)
        {
            const auto backgroundPref = asako::AppPreferences::LoadImageBackground();
            s->imgBackground = backgroundPref.choice;
            s->imgBackgroundPaperId = backgroundPref.paperId;
        }

        muxc::TabViewItem item;
        item.Tag(box_value(s->id));
        item.Header(box_value(title));
        muxc::FontIconSource iconSource;
        iconSource.Glyph(glyph);
        item.IconSource(iconSource);

        s->tabItem = item;
        m_tabs.emplace(s->id, s);

        m_suppressSelectionChange = true;
        MainTabView().TabItems().Append(item);
        m_suppressSelectionChange = false;
        RefreshVerticalTabs();
        return s;
    }

    std::shared_ptr<TabSession> MainPage::GetActiveSession() const
    {
        auto it = m_tabs.find(m_activeTabId);
        return (it != m_tabs.end()) ? it->second : nullptr;
    }

    void MainPage::SelectTab(uint64_t id)
    {
        auto it = m_tabs.find(id);
        if (it == m_tabs.end()) return;
        if (m_domFullscreen.Active() && !m_domFullscreen.Owns(id))
        {
            // Leave HTML DOM fullscreen too; otherwise returning to this tab
            // would resume it without an app-fullscreen title-bar state.
            HostExitPluginDomFullscreen(m_domFullscreen.Owner());
        }
        if (m_activeTabId != id) it->second->pluginSelectionCache.clear();
        m_activeTabId = id;

        m_suppressSelectionChange = true;
        MainTabView().SelectedItem(it->second->tabItem);
        m_suppressSelectionChange = false;

        TabContentPresenter().Content(it->second->view);
        if (m_extViewOpen) SendExtWebViewThemeContext(false);
        // Full-screen plugin tabs use the SDK's active flag to pause background
        // work while another tab is selected.
        for (auto const& [tabId, tab] : m_tabs)
        {
            if (tab && tab->kind == TabKind::PluginView)
                NotifyPluginTabVisibility(tab, tabId == id);
        }
        RefreshVerticalTabs();
        ApplyPluginChromeState();
        m_immersiveClickToken++;
        m_immersiveClickEligible = false;
        ApplyImmersiveBarsAndOverlays();
        if (it->second->kind == TabKind::PluginView && it->second->pluginWebView)
        {
            bool full = false;
            try
            {
                auto core = it->second->pluginWebView.CoreWebView2();
                if (core) full = core.ContainsFullScreenElement();
            }
            catch (...) {}
            if (full) EnterPluginDomFullscreen(it->second);
        }
    }

    void MainPage::SelectAdjacentTab(int delta)
    {
        if (delta == 0) return;
        auto items = MainTabView().TabItems();
        const uint32_t count = items.Size();
        if (count == 0) return;
        uint32_t current = 0;
        bool found = false;
        for (uint32_t i = 0; i < count; ++i)
        {
            auto item = items.GetAt(i).try_as<muxc::TabViewItem>();
            if (!item || !item.Tag()) continue;
            if (unbox_value<uint64_t>(item.Tag()) == m_activeTabId)
            {
                current = i;
                found = true;
                break;
            }
        }
        if (!found) return;
        const int n = static_cast<int>(count);
        int next = (static_cast<int>(current) + delta) % n;
        if (next < 0) next += n;
        if (auto nextItem = items.GetAt(static_cast<uint32_t>(next)).try_as<muxc::TabViewItem>();
            nextItem && nextItem.Tag())
        {
            SelectTab(unbox_value<uint64_t>(nextItem.Tag()));
        }
    }

    void MainPage::ExecutePluginHostShortcut(uint64_t tabId, std::wstring const& action)
    {
        auto active = GetActiveSession();
        if (!active || active->id != tabId || active->kind != TabKind::PluginView) return;
        if (action == L"close_tab")
        {
            CloseTab(tabId);
            return;
        }
        ExecuteGlobalHostShortcut(action);
    }

    void MainPage::ExecuteSidebarHostShortcut(std::wstring const& viewKey, std::wstring const& action)
    {
        if (!m_extViewOpen || m_extActiveViewKey != viewKey) return;
        if (action == L"close_tab")
        {
            SetExtViewOpen(false);
            return;
        }
        ExecuteGlobalHostShortcut(action);
    }

    void MainPage::ExecuteGlobalHostShortcut(std::wstring const& action)
    {
        LeavePluginFullscreenForHostAction();
        if (action == L"new_home")
        {
            auto home = CreateTab(TabKind::Home, L"书桌主页", L"\uE80F");
            home->view = BuildHomeView();
            SelectTab(home->id);
        }
        else if (action == L"next_tab")
        {
            SelectAdjacentTab(1);
        }
        else if (action == L"prev_tab")
        {
            SelectAdjacentTab(-1);
        }
        else if (action == L"open_file")
        {
            PickAndOpenFileAsync();
        }
        else if (action == L"open_folder")
        {
            PickAndOpenFolderAsync();
        }
        else if (action == L"toggle_tree")
        {
            OnToggleTreeClick(nullptr, nullptr);
        }
        else if (action == L"toggle_vertical_tabs")
        {
            OnToggleVerticalTabsClick(nullptr, nullptr);
        }
        else if (action == L"settings")
        {
            ShowSettingsDialogAsync();
        }
    }

    void MainPage::LeavePluginFullscreenForHostAction()
    {
        // Host actions such as opening the tree, a picker, or a modal must not
        // run underneath the hidden chrome of a fullscreen plugin tab.
        if (m_domFullscreen.Active()) HostExitPluginDomFullscreen(m_domFullscreen.Owner());
    }

    bool MainPage::IsWebViewFocusedForSession(std::shared_ptr<TabSession> const& s) const
    {
        // Every page that owns Esc itself, including the extension sidebar:
        // while one of them has focus the host must not run the close policy.
        std::vector<UIElement> targets;
        try
        {
            if (s)
            {
                if (s->pluginWebView) targets.push_back(s->pluginWebView.as<UIElement>());
                if (s->textWebMode && s->textWebView) targets.push_back(s->textWebView.as<UIElement>());
                if (s->kind == TabKind::Text && !s->isSourceMode && s->tableWebView)
                {
                    targets.push_back(s->tableWebView.as<UIElement>());
                }
                if (s->imgEditing && s->imgEditWebView) targets.push_back(s->imgEditWebView.as<UIElement>());
            }
            if (m_extWebView) targets.push_back(m_extWebView.as<UIElement>());
        }
        catch (...) {}
        if (targets.empty()) return false;
        try
        {
            auto focused = FocusManager::GetFocusedElement(XamlRoot());
            auto current = focused ? focused.try_as<UIElement>() : nullptr;
            for (int depth = 0; current && depth < 24; ++depth)
            {
                for (auto const& target : targets)
                {
                    if (current == target) return true;
                }
                auto parent = VisualTreeHelper::GetParent(current);
                current = parent ? parent.try_as<UIElement>() : nullptr;
            }
        }
        catch (...) {}
        return false;
    }

    bool MainPage::TryHandleEscapeBlockingState(std::shared_ptr<TabSession> const& s)
    {
        // 1.13.2: Esc closes the layers above the page first; only a clean
        // reading/browsing state reaches the close policy.
        if (m_domFullscreen.Active())
        {
            HostExitPluginDomFullscreen(m_domFullscreen.Owner());
            return true;
        }
        if (m_immersiveFullscreen)
        {
            ExitImmersiveFullscreen();
            return true;
        }
        if (!s) return false;
        // Editing states own Esc; the close policy must never pierce them.
        if (s->imgEditing || s->officeEditing) return true;
        if (s->kind == TabKind::Text && s->isDelimited && !s->isSourceMode && s->tableWebView) return true;
        // Source views return to the reading view first; unsaved text is kept.
        if (s->kind == TabKind::Text && s->isSourceMode)
        {
            if (s->textEditorBox) s->textContent = s->textEditorBox.Text();
            s->isSourceMode = false;
            RefreshTextViewMode(s);
            return true;
        }
        if (s->kind == TabKind::Image && s->imgSvgSourceMode)
        {
            ToggleSvgSourceMode(s);
            return true;
        }
        return false;
    }

    void MainPage::ExecuteEscapePolicy()
    {
        auto s = GetActiveSession();
        if (!s) return;
        const bool closeWindow =
            asako::AppPreferences::ReaderEscapeAction() == asako::EscapeAction::CloseWindow ||
            m_tabs.size() <= 1;
        const bool dirty = s->isDirty || s->officeDirty || s->imgEditDirty;
        if (dirty)
        {
            // 1.13.2: unsaved work starts a close flow; Esc on that prompt cancels it.
            ConfirmDiscardAndEscapeAsync(s, closeWindow);
            return;
        }
        if (closeWindow)
        {
            CloseWindowForEscape();
            return;
        }
        CloseTab(s->id);
    }

    void MainPage::ExecutePluginHostEscape(uint64_t tabId)
    {
        auto s = GetActiveSession();
        if (!s || s->id != tabId) return;
        if (TryHandleEscapeBlockingState(s)) return;
        ExecuteEscapePolicy();
    }

    void MainPage::CloseWindowForEscape()
    {
        SaveRememberedWindowSize();
        try
        {
            Application::Current().Exit();
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::ConfirmDiscardAndEscapeAsync(std::shared_ptr<TabSession> s, bool closeWindow)
    {
        auto lifetime = get_strong();
        if (!s || m_escapeConfirmOpen) co_return;
        m_escapeConfirmOpen = true;
        ContentDialog dlg;
        dlg.Title(box_value(L"放弃未保存的修改？"));
        dlg.PrimaryButtonText(closeWindow ? L"放弃并关闭窗口" : L"放弃并关闭标签");
        dlg.CloseButtonText(L"取消");
        dlg.DefaultButton(ContentDialogButton::Close);
        dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
        TextBlock body;
        body.Text(closeWindow
            ? L"当前标签有未保存的修改。关闭窗口会丢弃这些修改，原文件不会被改动。"
            : L"当前标签有未保存的修改。关闭标签会丢弃这些修改，原文件不会被改动。");
        body.TextWrapping(TextWrapping::Wrap);
        body.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        dlg.Content(body);

        ContentDialogResult result = ContentDialogResult::None;
        try
        {
            result = co_await dlg.ShowAsync();
        }
        catch (...)
        {
            m_escapeConfirmOpen = false;
            co_return;
        }
        m_escapeConfirmOpen = false;
        if (result != ContentDialogResult::Primary) co_return;
        if (closeWindow)
        {
            CloseWindowForEscape();
            co_return;
        }
        if (m_tabs.find(s->id) != m_tabs.end()) CloseTab(s->id);
    }

    void MainPage::EnsureImmersiveOverlays()
    {
        if (m_immersiveExitCapsule && m_immersivePrevArrow && m_immersiveNextArrow) return;
        auto host = ContentHostGrid();
        if (!host) return;

        Button capsule;
        capsule.Visibility(Visibility::Collapsed);
        capsule.Background(SolidColorBrush(ColorHelper::FromArgb(0xDE, 0x11, 0x18, 0x20)));
        capsule.BorderBrush(SolidColorBrush(ColorHelper::FromArgb(0x42, 0xFF, 0xFF, 0xFF)));
        capsule.BorderThickness(ThicknessHelper::FromUniformLength(1));
        capsule.CornerRadius(CornerRadiusHelper::FromUniformRadius(16));
        capsule.Padding(ThicknessHelper::FromLengths(14, 6, 14, 6));
        capsule.MinHeight(0);
        capsule.HorizontalAlignment(HorizontalAlignment::Center);
        capsule.VerticalAlignment(VerticalAlignment::Top);
        capsule.Margin(ThicknessHelper::FromLengths(0, 10, 0, 0));
        TextBlock capsuleText;
        capsuleText.Text(L"退出沉浸全屏 (Esc)");
        capsuleText.FontSize(12.5);
        capsuleText.Foreground(SolidColorBrush(Colors::White()));
        capsule.Content(capsuleText);
        Canvas::SetZIndex(capsule, 40);
        capsule.Click([weak = get_weak()](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto self = weak.get()) self->ExitImmersiveFullscreen();
        });
        host.Children().Append(capsule);
        m_immersiveExitCapsule = capsule;

        auto makeArrow = [this](bool left) -> Button
        {
            Button arrow;
            arrow.Visibility(Visibility::Collapsed);
            arrow.Width(34);
            arrow.Height(34);
            arrow.MinWidth(0);
            arrow.MinHeight(0);
            arrow.Padding(ThicknessHelper::FromUniformLength(0));
            arrow.Background(SolidColorBrush(ColorHelper::FromArgb(0xB8, 0x11, 0x18, 0x20)));
            arrow.BorderBrush(SolidColorBrush(ColorHelper::FromArgb(0x28, 0xFF, 0xFF, 0xFF)));
            arrow.BorderThickness(ThicknessHelper::FromUniformLength(1));
            arrow.CornerRadius(CornerRadiusHelper::FromUniformRadius(17));
            arrow.HorizontalAlignment(left ? HorizontalAlignment::Left : HorizontalAlignment::Right);
            arrow.VerticalAlignment(VerticalAlignment::Center);
            arrow.Margin(ThicknessHelper::FromLengths(left ? 8 : 0, 0, left ? 0 : 8, 0));
            arrow.Opacity(0.92);
            FontIcon icon;
            icon.Glyph(left ? L"\uE76B" : L"\uE76C");
            icon.FontSize(15);
            icon.Foreground(SolidColorBrush(Colors::White()));
            arrow.Content(icon);
            Canvas::SetZIndex(arrow, 40);
            arrow.PointerEntered([](IInspectable const& sender, PointerRoutedEventArgs const&)
            {
                if (auto button = sender.try_as<Button>()) button.Opacity(1.0);
            });
            arrow.PointerExited([](IInspectable const& sender, PointerRoutedEventArgs const&)
            {
                if (auto button = sender.try_as<Button>()) button.Opacity(0.92);
            });
            arrow.Click([weak = get_weak(), left](IInspectable const&, RoutedEventArgs const&)
            {
                auto self = weak.get();
                if (!self) return;
                if (auto s = self->GetActiveSession()) self->NavigateImmersiveEdge(s, left);
            });
            return arrow;
        };

        auto prev = makeArrow(true);
        auto next = makeArrow(false);
        host.Children().Append(prev);
        host.Children().Append(next);
        m_immersivePrevArrow = prev;
        m_immersiveNextArrow = next;
    }

    void MainPage::ApplyImmersiveBarsAndOverlays()
    {
        const bool immersive = m_immersiveFullscreen;
        // The document toolbar also folds in a normal window; only bars the host
        // hid itself are restored, so view-managed visibility is never clobbered.
        // In immersive fullscreen the click-toggled bars are a floating overlay
        // that never writes the normal-window fold state.
        const bool hideTop = immersive ? !m_immersiveBarsShown : m_toolbarFolded;
        const bool showBottom = immersive ? (m_immersiveBarsShown || m_immersiveBottomShown) : true;
        for (auto& [id, tab] : m_tabs)
        {
            (void)id;
            if (!tab) continue;
            if (hideTop)
            {
                for (auto const& bar : tab->immersiveTopBars)
                {
                    if (bar) bar.Visibility(Visibility::Collapsed);
                }
                if (!tab->immersiveTopBars.empty()) tab->hostHidTopBars = true;
            }
            else if (tab->hostHidTopBars)
            {
                for (auto const& bar : tab->immersiveTopBars)
                {
                    if (bar) bar.Visibility(Visibility::Visible);
                }
                tab->hostHidTopBars = false;
            }
            // 1.14: the reading HUD floats over the page. Normal windows use
            // proximity/pin/auto-pulse; immersive fullscreen keeps its own
            // temporary overlay state and must never write the normal fold.
            if (immersive)
            {
                const bool showBottomForTab = showBottom && !tab->bottomBarFolded;
                for (auto const& bar : tab->immersiveBottomBars)
                {
                    if (bar) bar.Visibility(showBottomForTab ? Visibility::Visible : Visibility::Collapsed);
                }
                tab->hostHidBottomBars = !showBottomForTab && !tab->immersiveBottomBars.empty();
                if (tab->readingBottomBar)
                {
                    tab->readingBottomBar.Opacity(showBottomForTab ? 1.0 : 0.0);
                    tab->readingBottomBar.IsHitTestVisible(showBottomForTab);
                }
                if (tab->bottomBarExpandHandle) tab->bottomBarExpandHandle.Visibility(Visibility::Collapsed);
            }
            else
            {
                if (tab->hostHidBottomBars)
                {
                    for (auto const& bar : tab->immersiveBottomBars)
                    {
                        if (bar) bar.Visibility(Visibility::Visible);
                    }
                    tab->hostHidBottomBars = false;
                }
                if (tab->readingBottomBar) ApplyReaderBottomBarState(tab);
            }
        }
        for (auto& [id, tab] : m_tabs)
        {
            (void)id;
            if (tab) UpdateMarkdownFormatBarState(tab);
        }
        if (m_toolbarExpandHandle)
        {
            const bool showHandle = !immersive && m_toolbarFolded && m_toolbarFoldNear;
            m_toolbarExpandHandle.Visibility(showHandle ? Visibility::Visible : Visibility::Collapsed);
        }
        if (!immersive)
        {
            if (m_immersiveExitCapsule) m_immersiveExitCapsule.Visibility(Visibility::Collapsed);
            if (m_immersivePrevArrow) m_immersivePrevArrow.Visibility(Visibility::Collapsed);
            if (m_immersiveNextArrow) m_immersiveNextArrow.Visibility(Visibility::Collapsed);
            return;
        }
        auto s = GetActiveSession();
        const bool edges = ImmersiveEdgeNavigationAvailable(s);
        if (m_immersiveExitCapsule)
        {
            m_immersiveExitCapsule.Visibility(m_immersiveCapsuleShown ? Visibility::Visible : Visibility::Collapsed);
        }
        if (m_immersivePrevArrow)
        {
            m_immersivePrevArrow.Visibility(edges && m_immersiveLeftShown ? Visibility::Visible : Visibility::Collapsed);
        }
        if (m_immersiveNextArrow)
        {
            m_immersiveNextArrow.Visibility(edges && m_immersiveRightShown ? Visibility::Visible : Visibility::Collapsed);
        }
    }

    void MainPage::ApplyReaderBottomBarState(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->readingBottomBar || m_immersiveFullscreen) return;
        const bool folded = s->bottomBarFolded;
        s->readingBottomBar.Visibility(folded ? Visibility::Collapsed : Visibility::Visible);
        const bool pinned = s->kind == TabKind::Pdf
            ? asako::AppPreferences::PdfHudPinned()
            : asako::AppPreferences::EbookHudPinned();
        const bool show = !folded && (pinned || s->bottomBarNear || s->bottomBarPulsing ||
            s->bottomBarPageHeld || s->bottomBarMenuHeld);
        s->readingBottomBar.Opacity(show ? 1.0 : 0.0);
        s->readingBottomBar.IsHitTestVisible(show);
        if (s->bottomBarExpandHandle)
        {
            const bool showHandle = folded && s->bottomBarNear;
            s->bottomBarExpandHandle.Visibility(showHandle ? Visibility::Visible : Visibility::Collapsed);
        }
    }

    void MainPage::SetReaderBottomFolded(std::shared_ptr<TabSession> const& s, bool folded)
    {
        if (!s || (s->kind != TabKind::Pdf && s->kind != TabKind::Ebook)) return;
        if (s->bottomBarFolded == folded) return;
        s->bottomBarFolded = folded;
        s->bottomBarFoldInitialized = true;
        if (s->kind == TabKind::Pdf) asako::AppPreferences::SavePdfHudFolded(folded);
        else if (s->kind == TabKind::Ebook) asako::AppPreferences::SaveEbookHudFolded(folded);
        s->bottomBarNear = !folded;
        s->bottomBarPageHeld = false;
        s->bottomBarMenuHeld = false;
        s->bottomBarPulsing = false;
        s->bottomBarPulseToken++;
        if (s->bottomPageInput) s->bottomPageInput.Visibility(Visibility::Collapsed);
        if (s->bottomPageButton) s->bottomPageButton.Visibility(Visibility::Visible);
        if (s->ebookJumpHost) s->ebookJumpHost.Visibility(Visibility::Collapsed);
        if (s->bottomBarExpandHandle) s->bottomBarExpandHandle.Visibility(Visibility::Collapsed);
        if (m_immersiveFullscreen) ApplyImmersiveBarsAndOverlays();
        else ApplyReaderBottomBarState(s);
    }

    void MainPage::UpdateReaderHudLockButton(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->bottomBarLockButton) return;
        const bool pdf = s->kind == TabKind::Pdf;
        const bool pinned = pdf ? asako::AppPreferences::PdfHudPinned() : asako::AppPreferences::EbookHudPinned();
        if (auto sp = s->bottomBarLockButton.Content().try_as<StackPanel>())
        {
            for (auto const& child : sp.Children())
            {
                if (auto icon = child.try_as<FontIcon>())
                {
                    icon.Glyph(pinned ? L"\uE785" : L"\uE72E");
                    break;
                }
            }
        }
        const wchar_t* tip = pinned
            ? L"取消锁定底栏（恢复靠近显示）"
            : (pdf ? L"锁定 PDF 底栏（常驻显示）" : L"锁定电子书底栏（常驻显示）");
        ToolTipService::SetToolTip(s->bottomBarLockButton, box_value(tip));
    }

    void MainPage::RefreshReaderHudStates()
    {
        for (auto& [id, tab] : m_tabs)
        {
            (void)id;
            if (!tab) continue;
            UpdateReaderHudLockButton(tab);
            ApplyReaderBottomBarState(tab);
        }
    }

    void MainPage::ToggleReaderHudPin(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        if (s->kind == TabKind::Pdf)
        {
            asako::AppPreferences::SavePdfHudPinned(!asako::AppPreferences::PdfHudPinned());
        }
        else if (s->kind == TabKind::Ebook)
        {
            asako::AppPreferences::SaveEbookHudPinned(!asako::AppPreferences::EbookHudPinned());
        }
        else
        {
            return;
        }
        RefreshReaderHudStates();
    }

    void MainPage::PulseReaderBottomBar(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->readingBottomBar || s->bottomBarFolded || m_immersiveFullscreen) return;
        if (!asako::AppPreferences::ShowHudOnPageChange()) return;
        s->bottomBarPulsing = true;
        const uint64_t token = ++s->bottomBarPulseToken;
        ApplyReaderBottomBarState(s);
        EndReaderBottomBarPulseAsync(s, token);
    }

    winrt::fire_and_forget MainPage::EndReaderBottomBarPulseAsync(std::shared_ptr<TabSession> s, uint64_t token)
    {
        auto lifetime = get_strong();
        auto dispatcher = Dispatcher();
        co_await winrt::resume_after(std::chrono::milliseconds(1850));
        co_await winrt::resume_foreground(dispatcher);
        if (!s || m_tabs.find(s->id) == m_tabs.end()) co_return;
        if (s->bottomBarPulseToken != token) co_return;
        s->bottomBarPulsing = false;
        ApplyReaderBottomBarState(s);
    }

    Windows::UI::Xaml::Controls::StackPanel MainPage::BuildTopPageCounter(std::shared_ptr<TabSession> const& s)
    {
        StackPanel host;
        host.Orientation(Orientation::Horizontal);
        host.Spacing(2);
        host.VerticalAlignment(VerticalAlignment::Center);
        if (!s) return host;

        Button button;
        button.Background(asako::ThemeManager::Brush(m_palette.chrome));
        button.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        button.BorderThickness(ThicknessHelper::FromUniformLength(1));
        button.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
        button.Padding(ThicknessHelper::FromLengths(8, 2, 8, 2));
        button.Height(28);
        button.MinWidth(0);
        button.VerticalAlignment(VerticalAlignment::Center);
        TextBlock text;
        text.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Mono));
        text.FontSize(12.5 * m_uiScale);
        text.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        text.VerticalAlignment(VerticalAlignment::Center);
        text.Text(L"…");
        button.Content(text);
        ToolTipService::SetToolTip(button, box_value(L"点击输入页码，滚轮翻页"));

        std::weak_ptr<TabSession> ws = s;
        auto navigate = [this, ws](int delta)
        {
            auto live = ws.lock();
            if (!live) return;
            if (live->kind == TabKind::Pdf) NavigatePdfOffset(live, delta);
            else if (live->kind == TabKind::Ebook) StepEbookPage(live, delta);
            else if (live->kind == TabKind::Image) NavigateImageOffset(live, delta);
        };
        auto makeArrow = [this, navigate](bool left)
        {
            Button arrow;
            arrow.Width(26);
            arrow.Height(26);
            arrow.MinWidth(0);
            arrow.MinHeight(0);
            arrow.Padding(ThicknessHelper::FromUniformLength(0));
            arrow.Background(asako::ThemeManager::Brush(Colors::Transparent()));
            arrow.BorderThickness(ThicknessHelper::FromUniformLength(0));
            arrow.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
            arrow.VerticalAlignment(VerticalAlignment::Center);
            FontIcon icon;
            icon.Glyph(left ? L"\uE76B" : L"\uE76C");
            icon.FontSize(13);
            icon.Foreground(asako::ThemeManager::Brush(m_palette.ink));
            arrow.Content(icon);
            arrow.Click([navigate, left](IInspectable const&, RoutedEventArgs const&)
            {
                navigate(left ? -1 : 1);
            });
            return arrow;
        };
        Button prevBtn = makeArrow(true);
        Button nextBtn = makeArrow(false);
        button.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) ShowTopPageInput(live, true);
        });
        TextBox input;
        input.Width(84);
        input.Height(28);
        input.FontSize(12.5 * m_uiScale);
        input.Padding(ThicknessHelper::FromLengths(6, 2, 6, 2));
        input.PlaceholderText(s->kind == TabKind::Ebook ? L"页码或 35%" :
            (s->kind == TabKind::Image ? L"图片序号" : L"页码"));
        input.Visibility(Visibility::Collapsed);
        input.VerticalAlignment(VerticalAlignment::Center);
        input.KeyDown([this, ws](IInspectable const& sender, KeyRoutedEventArgs const& e)
        {
            auto live = ws.lock();
            auto box = sender.try_as<TextBox>();
            if (!live || !box) return;
            if (e.Key() == VirtualKey::Enter)
            {
                CommitTopPageInput(live, std::wstring(box.Text()));
                e.Handled(true);
            }
            else if (e.Key() == VirtualKey::Escape)
            {
                ShowTopPageInput(live, false);
                e.Handled(true);
            }
        });
        input.LostFocus([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto live = ws.lock();
            if (!live) return;
            if (live->topPageInput && live->topPageInput.Visibility() == Visibility::Visible)
                ShowTopPageInput(live, false);
        });

        s->topPagePrevButton = prevBtn;
        s->topPageButton = button;
        s->topPageText = text;
        s->topPageInput = input;
        s->topPageNextButton = nextBtn;
        // The whole group captures the wheel so it never scrolls the document.
        host.PointerWheelChanged([this, ws](IInspectable const&, PointerRoutedEventArgs const& e)
        {
            auto live = ws.lock();
            if (!live) return;
            const int delta = e.GetCurrentPoint(nullptr).Properties().MouseWheelDelta();
            if (delta == 0) return;
            e.Handled(true);
            if (live->topPageInput && live->topPageInput.Visibility() == Visibility::Visible) return;
            if (live->kind == TabKind::Pdf) NavigatePdfOffset(live, delta < 0 ? 1 : -1);
            else if (live->kind == TabKind::Ebook) StepEbookPage(live, delta < 0 ? 1 : -1);
            else if (live->kind == TabKind::Image) NavigateImageOffset(live, delta < 0 ? 1 : -1);
        });
        host.Children().Append(prevBtn);
        host.Children().Append(button);
        host.Children().Append(input);
        host.Children().Append(nextBtn);
        UpdateTopPageCounter(s);
        return host;
    }

    void MainPage::UpdateTopPageCounter(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->topPageButton || !s->topPageText) return;
        const int imageTotal = s->kind == TabKind::Image
            ? (s->imgIsGallery ? static_cast<int>(s->imgGalleryPages.size())
                               : static_cast<int>(s->imgFolderFiles.size()))
            : 0;
        const bool supported = (s->kind == TabKind::Pdf && s->pdfPageCount > 0) ||
            (s->kind == TabKind::Ebook && s->ebookChapters && !s->ebookChapters->empty()) ||
            (s->kind == TabKind::Image && imageTotal > 1);
        const bool enabled = supported && asako::AppPreferences::ShowToolbarPageCounter();
        const bool editing = s->topPageInput && s->topPageInput.Visibility() == Visibility::Visible;
        auto setArrows = [&](bool visible, bool prevEnabled, bool nextEnabled)
        {
            if (s->topPagePrevButton)
            {
                s->topPagePrevButton.Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
                s->topPagePrevButton.IsEnabled(visible && prevEnabled && !editing);
            }
            if (s->topPageNextButton)
            {
                s->topPageNextButton.Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
                s->topPageNextButton.IsEnabled(visible && nextEnabled && !editing);
            }
        };
        if (!enabled)
        {
            if (s->topPageInput) s->topPageInput.Visibility(Visibility::Collapsed);
            s->topPageButton.Visibility(Visibility::Collapsed);
            setArrows(false, false, false);
            return;
        }

        auto host = ContentHostGrid();
        const double width = host ? host.ActualWidth() : 0.0;
        const bool compact = width > 0.0 && width < 640.0;
        const bool showArrows = width <= 0.0 || width >= 420.0;
        s->topPageButton.Visibility(editing ? Visibility::Collapsed : Visibility::Visible);
        if (editing)
        {
            setArrows(showArrows, false, false);
            return;
        }
        std::wstring hint;
        bool canPrev = false;
        bool canNext = false;
        if (s->kind == TabKind::Pdf)
        {
            const int total = std::max(1, s->pdfPageCount);
            const int left = std::clamp(s->pdfPageIndex, 0, total - 1);
            const int step = s->pdfDoublePage ? 2 : 1;
            canPrev = left > 0;
            canNext = left + step < total;
            const bool showRight = s->pdfDoublePage && left + 1 < total;
            const int first = left + 1;
            const int last = showRight ? left + 2 : first;
            const std::wstring range = showRight ? (std::to_wstring(first) + L"–" + std::to_wstring(last)) : std::to_wstring(first);
            s->topPageText.Text(compact ? std::to_wstring(first) : (range + L" / " + std::to_wstring(total)));
            hint = L"第 " + range + L" / " + std::to_wstring(total) + L" 页 · 点击输入页码，滚轮翻页";
        }
        else if (s->kind == TabKind::Image)
        {
            const int total = std::max(1, imageTotal);
            const int index = s->imgIsGallery ? s->imgGalleryIndex : s->imgFolderIndex;
            const int current = std::clamp(index + 1, 1, total);
            s->topPageText.Text(compact ? std::to_wstring(current)
                : (std::to_wstring(current) + L" / " + std::to_wstring(total)));
            hint = L"第 " + std::to_wstring(current) + L" / " + std::to_wstring(total) +
                L" 张 · 点击输入图片序号，滚轮翻图";
            canPrev = current > 1;
            canNext = current < total;
        }
        else
        {
            EnsureEbookPageIndex(s);
            const uint32_t current = CurrentEbookPage(s);
            const uint32_t total = std::max<uint32_t>(1, s->ebookTotalPages);
            s->topPageText.Text(compact ? std::to_wstring(current)
                : (std::to_wstring(current) + L" / 约 " + std::to_wstring(total)));
            const int percent = std::clamp(static_cast<int>(std::lround(
                100.0 * static_cast<double>(current) / static_cast<double>(total))), 0, 100);
            hint = L"约 " + std::to_wstring(current) + L" / " + std::to_wstring(total) +
                L" 页 · 已读 " + std::to_wstring(percent) +
                L"% · 每约 600 个正文字符为一页 · 点击输入页码或 35% 跳转，滚轮翻页";
            canPrev = current > 1;
            canNext = current < total;
        }
        setArrows(showArrows, canPrev, canNext);
        if (s->topPagePrevButton)
            ToolTipService::SetToolTip(s->topPagePrevButton, box_value(s->kind == TabKind::Image ? L"上一张" : L"上一页"));
        if (s->topPageNextButton)
            ToolTipService::SetToolTip(s->topPageNextButton, box_value(s->kind == TabKind::Image ? L"下一张" : L"下一页"));
        ToolTipService::SetToolTip(s->topPageButton, box_value(winrt::hstring(hint)));
    }

    void MainPage::RefreshTopPageCounters()
    {
        for (auto& [id, tab] : m_tabs)
        {
            (void)id;
            if (tab) UpdateTopPageCounter(tab);
        }
    }

    void MainPage::RefreshToolbarFoldButtons()
    {
        const bool showTop = asako::AppPreferences::ShowToolbarCollapseButton();
        const bool showBottom = asako::AppPreferences::ShowBottomBarCollapseButton();
        for (auto& [id, tab] : m_tabs)
        {
            (void)id;
            if (!tab) continue;
            if (tab->topBarFoldButton)
                tab->topBarFoldButton.Visibility(showTop ? Visibility::Visible : Visibility::Collapsed);
            if (tab->markdownFormatCollapseButton)
                tab->markdownFormatCollapseButton.Visibility(showTop ? Visibility::Visible : Visibility::Collapsed);
            if (tab->bottomBarFoldButton)
                tab->bottomBarFoldButton.Visibility(showBottom ? Visibility::Visible : Visibility::Collapsed);
        }
    }

    void MainPage::ShowTopPageInput(std::shared_ptr<TabSession> const& s, bool show)
    {
        if (!s || !s->topPageInput || !s->topPageButton) return;
        if (show)
        {
            if (!asako::AppPreferences::ShowToolbarPageCounter()) return;
            if (s->bottomPageInput) s->bottomPageInput.Visibility(Visibility::Collapsed);
            if (s->bottomPageButton) s->bottomPageButton.Visibility(Visibility::Visible);
            if (s->ebookJumpHost) s->ebookJumpHost.Visibility(Visibility::Collapsed);
            if (s->bottomBarPageHeld)
            {
                s->bottomBarPageHeld = false;
                ApplyReaderBottomBarState(s);
            }
            s->topPageInput.Text(L"");
            s->topPageInput.Visibility(Visibility::Visible);
            s->topPageButton.Visibility(Visibility::Collapsed);
            UpdateTopPageCounter(s);
            try
            {
                s->topPageInput.Focus(FocusState::Programmatic);
                s->topPageInput.SelectAll();
            }
            catch (...) {}
        }
        else
        {
            s->topPageInput.Visibility(Visibility::Collapsed);
            UpdateTopPageCounter(s);
        }
    }

    void MainPage::CommitTopPageInput(std::shared_ptr<TabSession> const& s, std::wstring const& text)
    {
        if (!s) return;
        if (s->kind == TabKind::Pdf)
        {
            int page = 0;
            if (!ParseReaderPageInput(text, s->pdfPageCount, page))
            {
                ShowToast(L"请输入页码（如 12）或百分比（如 35%）");
                return;
            }
            ShowTopPageInput(s, false);
            JumpToPdfPage(s, page);
        }
        else if (s->kind == TabKind::Ebook)
        {
            CommitEbookPageInput(s, text);
        }
        else if (s->kind == TabKind::Image)
        {
            const int total = s->imgIsGallery
                ? static_cast<int>(s->imgGalleryPages.size())
                : static_cast<int>(s->imgFolderFiles.size());
            int page = 0;
            if (!ParseReaderPageInput(text, total, page))
            {
                ShowToast(L"请输入图片序号（如 3）");
                return;
            }
            ShowTopPageInput(s, false);
            NavigateImageToIndex(s, page - 1);
        }
    }

    void MainPage::JumpToPdfPage(std::shared_ptr<TabSession> const& s, int page)
    {
        if (!s || s->kind != TabKind::Pdf || s->pdfPageCount <= 0) return;
        NavigatePdfToPage(s, page - 1);
    }

    void MainPage::ShowPdfPageInput(std::shared_ptr<TabSession> const& s, bool show)
    {
        if (!s || s->kind != TabKind::Pdf || !s->bottomPageInput || !s->bottomPageButton) return;
        if (show)
        {
            if (s->bottomBarFolded) return;
            if (s->topPageInput) s->topPageInput.Visibility(Visibility::Collapsed);
            UpdateTopPageCounter(s);
            s->bottomPageButton.Visibility(Visibility::Collapsed);
            s->bottomPageInput.Text(L"");
            s->bottomPageInput.Visibility(Visibility::Visible);
            s->bottomBarPageHeld = true;
            ApplyReaderBottomBarState(s);
            try
            {
                s->bottomPageInput.Focus(FocusState::Programmatic);
                s->bottomPageInput.SelectAll();
            }
            catch (...) {}
        }
        else
        {
            s->bottomPageInput.Visibility(Visibility::Collapsed);
            s->bottomPageButton.Visibility(Visibility::Visible);
            if (s->bottomBarPageHeld)
            {
                s->bottomBarPageHeld = false;
                ApplyReaderBottomBarState(s);
            }
        }
    }

    void MainPage::CommitPdfPageInput(std::shared_ptr<TabSession> const& s, std::wstring const& text)
    {
        if (!s || s->kind != TabKind::Pdf) return;
        int page = 0;
        if (!ParseReaderPageInput(text, s->pdfPageCount, page))
        {
            ShowToast(L"请输入页码（如 12）或百分比（如 35%）");
            return;
        }
        ShowPdfPageInput(s, false);
        JumpToPdfPage(s, page);
    }

    void MainPage::ApplyImmersiveState()
    {
        ApplyPluginChromeState();
        ApplyImmersiveBarsAndOverlays();
    }

    void MainPage::EnterImmersiveFullscreen()
    {
        if (m_immersiveFullscreen || m_escapeConfirmOpen) return;
        // A plugin tab that owns DOM fullscreen keeps the window; hand it back first.
        if (m_domFullscreen.Active()) HostExitPluginDomFullscreen(m_domFullscreen.Owner());
        bool entered = false;
        try
        {
            auto view = ApplicationView::GetForCurrentView();
            entered = view.TryEnterFullScreenMode();
        }
        catch (...) {}
        if (!entered)
        {
            ShowToast(L"无法进入沉浸全屏（当前窗口不支持全屏）");
            return;
        }
        m_immersiveFullscreen = true;
        m_immersiveBottomShown = false;
        m_immersiveCapsuleShown = false;
        m_immersiveLeftShown = false;
        m_immersiveRightShown = false;
        m_immersiveBarsShown = false;
        m_immersiveClickEligible = false;
        m_immersiveClickToken++;
        EnsureImmersiveOverlays();
        ApplyImmersiveState();
        const uint64_t token = ++m_immersiveHintToken;
        ShowImmersiveHintAsync(token);
    }

    void MainPage::ExitImmersiveFullscreen()
    {
        if (!m_immersiveFullscreen) return;
        m_immersiveFullscreen = false;
        m_immersiveHintToken++;
        m_immersiveBottomShown = false;
        m_immersiveCapsuleShown = false;
        m_immersiveLeftShown = false;
        m_immersiveRightShown = false;
        m_immersiveBarsShown = false;
        m_immersiveClickEligible = false;
        m_immersiveClickToken++;
        try
        {
            auto view = ApplicationView::GetForCurrentView();
            if (view.IsFullScreenMode()) view.ExitFullScreenMode();
        }
        catch (...) {}
        ApplyImmersiveState();
    }

    void MainPage::ToggleImmersiveFullscreen()
    {
        if (m_immersiveFullscreen) ExitImmersiveFullscreen();
        else EnterImmersiveFullscreen();
    }

    winrt::fire_and_forget MainPage::ShowImmersiveHintAsync(uint64_t token)
    {
        auto lifetime = get_strong();
        // The exit capsule flashes once on entry, then follows the pointer.
        m_immersiveCapsuleShown = true;
        ApplyImmersiveBarsAndOverlays();
        auto dispatcher = Dispatcher();
        co_await winrt::resume_after(std::chrono::milliseconds(1600));
        co_await winrt::resume_foreground(dispatcher);
        if (!m_immersiveFullscreen || m_immersiveHintToken != token) co_return;
        m_immersiveCapsuleShown = false;
        ApplyImmersiveBarsAndOverlays();
    }

    void MainPage::UpdateImmersiveHover(Windows::Foundation::Point const& position)
    {
        if (!m_immersiveFullscreen) return;
        auto host = ContentHostGrid();
        if (!host) return;
        const double w = host.ActualWidth();
        const double h = host.ActualHeight();
        if (w <= 0.0 || h <= 0.0) return;
        const double x = position.X;
        const double y = position.Y;
        bool changed = false;

        // Desktop thresholds: 5px enter / 60px leave for the exit capsule,
        // 10px / 100px for the floating bottom bar, and a 56px edge column for
        // the paging arrows.
        const bool capsule = m_immersiveCapsuleShown ? (y < 60.0) : (y < 5.0);
        if (capsule != m_immersiveCapsuleShown)
        {
            m_immersiveCapsuleShown = capsule;
            changed = true;
        }
        bool bottom = m_immersiveBottomShown;
        if (asako::AppPreferences::ImmersiveBottomBarHover())
        {
            bottom = m_immersiveBottomShown ? (y >= h - 100.0) : (y >= h - 10.0);
        }
        else
        {
            bottom = false;
        }
        if (bottom != m_immersiveBottomShown)
        {
            m_immersiveBottomShown = bottom;
            changed = true;
        }
        const bool left = m_immersiveLeftShown ? (x <= 60.0) : (x <= 56.0);
        const bool right = m_immersiveRightShown ? (x >= w - 60.0) : (x >= w - 56.0);
        if (left != m_immersiveLeftShown)
        {
            m_immersiveLeftShown = left;
            changed = true;
        }
        if (right != m_immersiveRightShown)
        {
            m_immersiveRightShown = right;
            changed = true;
        }
        if (changed) ApplyImmersiveBarsAndOverlays();
    }

    bool MainPage::ImmersiveEdgeNavigationAvailable(std::shared_ptr<TabSession> const& s) const
    {
        if (!s) return false;
        if (s->imgEditing || s->officeEditing) return false;
        switch (s->kind)
        {
        case TabKind::Image:
            return s->imgIsGallery ? !s->imgGalleryPages.empty() : s->imgFolderFiles.size() > 1;
        case TabKind::Pdf:
            return s->pdfPageCount > 1;
        case TabKind::Text:
            return !s->isSourceMode && !s->textWebMode && !(s->isDelimited && s->tableWebView);
        case TabKind::Word:
        case TabKind::Workbook:
        case TabKind::Ebook:
            return true;
        default:
            return false;
        }
    }

    void MainPage::NavigateImmersiveEdge(std::shared_ptr<TabSession> const& s, bool left)
    {
        if (!s || !m_immersiveFullscreen) return;
        if (!ImmersiveEdgeNavigationAvailable(s)) return;
        switch (s->kind)
        {
        case TabKind::Image:
            NavigateImageOffset(s, left ? -1 : 1);
            break;
        case TabKind::Pdf:
            NavigatePdfOffset(s, left ? -1 : 1);
            break;
        default:
            ScrollReaderByScreen(s, !left);
            break;
        }
    }

    void MainPage::ScrollReaderByScreen(std::shared_ptr<TabSession> const& s, bool forward)
    {
        if (!s || !s->view) return;
        ScrollViewer best{ nullptr };
        double bestHeight = 0.0;
        try
        {
            std::vector<DependencyObject> queue;
            queue.push_back(s->view);
            size_t head = 0;
            int visited = 0;
            while (head < queue.size() && visited < 800)
            {
                auto node = queue[head++];
                ++visited;
                const int count = VisualTreeHelper::GetChildrenCount(node);
                for (int i = 0; i < count; ++i)
                {
                    auto child = VisualTreeHelper::GetChild(node, i);
                    if (!child) continue;
                    if (auto viewer = child.try_as<ScrollViewer>())
                    {
                        if (viewer.ScrollableHeight() > 0.0 && viewer.ActualHeight() > bestHeight)
                        {
                            best = viewer;
                            bestHeight = viewer.ActualHeight();
                        }
                    }
                    queue.push_back(child);
                }
            }
        }
        catch (...) {}
        if (!best) return;
        const double delta = best.ActualHeight() * (forward ? 0.85 : -0.85);
        const double target = std::clamp(best.VerticalOffset() + delta, 0.0, best.ScrollableHeight());
        try
        {
            best.ChangeView(nullptr, target, nullptr, false);
        }
        catch (...) {}
    }

    void MainPage::UpdateHostHover(Windows::Foundation::Point const& position)
    {
        if (m_immersiveFullscreen)
        {
            UpdateImmersiveHover(position);
            return;
        }
        UpdateToolbarFoldHover(position);
        auto s = GetActiveSession();
        if (!s || (s->kind != TabKind::Pdf && s->kind != TabKind::Ebook) || !s->readingBottomBar) return;
        auto host = ContentHostGrid();
        if (!host) return;
        const double w = host.ActualWidth();
        const double h = host.ActualHeight();
        if (w <= 0.0 || h <= 0.0) return;
        if (position.X < 0.0 || position.X > w) return;
        // Folded handle: 56/84 px. Floating bar: 86/118 px, matching the
        // desktop reader HUD's enter/leave hysteresis.
        const double threshold = s->bottomBarFolded
            ? (s->bottomBarNear ? 84.0 : 56.0)
            : (s->bottomBarNear ? 118.0 : 86.0);
        const bool nearBottom = position.Y >= h - threshold;
        if (nearBottom != s->bottomBarNear)
        {
            s->bottomBarNear = nearBottom;
            ApplyReaderBottomBarState(s);
        }
    }

    void MainPage::UpdateToolbarFoldHover(Windows::Foundation::Point const& position)
    {
        if (!m_toolbarFolded)
        {
            if (m_toolbarFoldNear)
            {
                m_toolbarFoldNear = false;
                ApplyImmersiveBarsAndOverlays();
            }
            return;
        }
        auto host = ContentHostGrid();
        if (!host) return;
        const double w = host.ActualWidth();
        if (w <= 0.0) return;
        // Full-width reveal zone right below the title bar: 44px to reveal and
        // 76px to release, exactly like the desktop fold handle.
        const double delta = position.Y;
        const bool inside = position.X >= 0.0 && position.X <= w && delta >= 0.0 &&
            delta < (m_toolbarFoldNear ? 76.0 : 44.0);
        if (inside != m_toolbarFoldNear)
        {
            m_toolbarFoldNear = inside;
            EnsureToolbarFoldOverlay();
            ApplyImmersiveBarsAndOverlays();
        }
    }

    void MainPage::EnsureToolbarFoldOverlay()
    {
        if (m_toolbarExpandHandle) return;
        auto host = ContentHostGrid();
        if (!host) return;
        Button handle;
        handle.Visibility(Visibility::Collapsed);
        handle.Width(68);
        handle.Height(26);
        handle.MinWidth(0);
        handle.MinHeight(0);
        handle.Padding(ThicknessHelper::FromUniformLength(0));
        handle.Background(asako::ThemeManager::Brush(m_palette.elevated));
        handle.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        handle.BorderThickness(ThicknessHelper::FromUniformLength(1));
        handle.CornerRadius(CornerRadiusHelper::FromUniformRadius(13));
        handle.HorizontalAlignment(HorizontalAlignment::Center);
        handle.VerticalAlignment(VerticalAlignment::Top);
        handle.Margin(ThicknessHelper::FromLengths(0, 6, 0, 0));
        FontIcon icon;
        icon.Glyph(L"\uE70D");
        icon.FontSize(15);
        icon.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        handle.Content(icon);
        Canvas::SetZIndex(handle, 39);
        ToolTipService::SetToolTip(handle, box_value(L"展开顶部工具栏"));
        handle.Click([weak = get_weak()](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto self = weak.get()) self->SetDocumentToolbarFolded(false);
        });
        host.Children().Append(handle);
        m_toolbarExpandHandle = handle;
    }

    void MainPage::SetDocumentToolbarFolded(bool folded)
    {
        if (m_toolbarFolded == folded) return;
        m_toolbarFolded = folded;
        asako::AppPreferences::SaveDocumentToolbarFolded(folded);
        m_toolbarFoldNear = false;
        if (folded) EnsureToolbarFoldOverlay();
        ApplyImmersiveBarsAndOverlays();
    }

    void MainPage::ToggleDocumentToolbarFolded()
    {
        SetDocumentToolbarFolded(!m_toolbarFolded);
    }

    bool MainPage::IsImmersiveClickInteractive(Windows::UI::Xaml::DependencyObject const& source) const
    {
        auto node = source;
        for (int depth = 0; node && depth < 24; ++depth)
        {
            try
            {
                if (node.try_as<Windows::UI::Xaml::Controls::Primitives::ButtonBase>()) return true;
                if (node.try_as<Windows::UI::Xaml::Controls::Slider>()) return true;
                if (node.try_as<Windows::UI::Xaml::Controls::TextBox>()) return true;
                if (node.try_as<Windows::UI::Xaml::Controls::ComboBox>()) return true;
                if (node.try_as<Windows::UI::Xaml::Controls::ToggleSwitch>()) return true;
                if (node.try_as<Windows::UI::Xaml::Controls::Primitives::ScrollBar>()) return true;
                if (node.try_as<Microsoft::UI::Xaml::Controls::WebView2>()) return true;
                node = VisualTreeHelper::GetParent(node);
            }
            catch (...)
            {
                break;
            }
        }
        return false;
    }

    void MainPage::OnImmersivePointerPressed(Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e)
    {
        // Every new press cancels a pending single-click toggle (double clicks).
        m_immersiveClickToken++;
        m_immersiveClickEligible = false;
        if (!m_immersiveFullscreen) return;
        auto s = GetActiveSession();
        if (!s) return;
        try
        {
            const auto point = e.GetCurrentPoint(ContentHostGrid());
            if (!point.Properties().IsLeftButtonPressed()) return;
            m_immersiveClickTabId = s->id;
            m_immersiveClickPointerId = point.PointerId();
            m_immersiveClickOrigin = point.Position();
            auto original = e.OriginalSource();
            if (original)
            {
                const auto source = original.try_as<Windows::UI::Xaml::DependencyObject>();
                m_immersiveClickEligible = !IsImmersiveClickInteractive(source);
            }
            else
            {
                m_immersiveClickEligible = true;
            }
        }
        catch (...) {}
    }

    void MainPage::OnImmersivePointerMoved(Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e)
    {
        try
        {
            UpdateHostHover(e.GetCurrentPoint(ContentHostGrid()).Position());
        }
        catch (...) {}
        if (!m_immersiveFullscreen || !m_immersiveClickEligible) return;
        try
        {
            const auto point = e.GetCurrentPoint(ContentHostGrid());
            if (!point.Properties().IsLeftButtonPressed()) return;
            const double dx = point.Position().X - m_immersiveClickOrigin.X;
            const double dy = point.Position().Y - m_immersiveClickOrigin.Y;
            // A drag (text selection, PDF selection, panning) cancels the click.
            if (dx * dx + dy * dy > 16.0) m_immersiveClickEligible = false;
        }
        catch (...) {}
    }

    void MainPage::OnImmersivePointerReleased(Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e)
    {
        if (!m_immersiveFullscreen || !m_immersiveClickEligible) return;
        try
        {
            const auto point = e.GetCurrentPoint(ContentHostGrid());
            if (point.PointerId() != m_immersiveClickPointerId) return;
            m_immersiveClickEligible = false;
            const double dx = point.Position().X - m_immersiveClickOrigin.X;
            const double dy = point.Position().Y - m_immersiveClickOrigin.Y;
            if (dx * dx + dy * dy > 16.0) return;
            auto s = GetActiveSession();
            if (!s || s->id != m_immersiveClickTabId) return;
            const uint64_t token = ++m_immersiveClickToken;
            ToggleImmersiveBarsAfterClickAsync(token);
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::ToggleImmersiveBarsAfterClickAsync(uint64_t token)
    {
        auto lifetime = get_strong();
        auto dispatcher = Dispatcher();
        // UWP exposes no double-click time API; 500 ms matches the Windows
        // default and the desktop fallback. A double tap cancels the pending
        // toggle on its second press, so it never flashes the bars.
        co_await winrt::resume_after(std::chrono::milliseconds(500));
        co_await winrt::resume_foreground(dispatcher);
        if (!m_immersiveFullscreen || m_immersiveClickToken != token) co_return;
        auto s = GetActiveSession();
        if (!s || s->id != m_immersiveClickTabId) co_return;
        m_immersiveBarsShown = !m_immersiveBarsShown;
        m_immersiveBottomShown = false;
        ApplyImmersiveBarsAndOverlays();
    }

    void MainPage::UpdateTabHeader(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->tabItem) return;
        std::wstring header = TabDisplayTitle(*s);
        if (s->isDirty) header = L"● " + header;
        if (s->kind == TabKind::PluginView)
        {
            const auto& look = s->pluginTabLook;
            if (PluginTabNeedsCustomHeader(look))
            {
                const uint32_t accentRgb = look.accent.value_or(RgbOf(m_palette.accent));
                Border root;
                root.Padding(ThicknessHelper::FromLengths(6, 2, 7, 2));
                root.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
                root.VerticalAlignment(VerticalAlignment::Center);
                if (look.tint)
                {
                    root.Background(asako::ThemeManager::Brush(
                        MixColor(m_palette.chrome, *look.tint, m_palette.isDark ? 0.13 : 0.08)));
                }
                StackPanel row;
                row.Orientation(Orientation::Horizontal);
                row.Spacing(5);
                row.VerticalAlignment(VerticalAlignment::Center);
                row.Children().Append(MakePluginTabIconHost(
                    look.icon, s->glyph,
                    asako::ThemeManager::ColorFromHex(accentRgb), 14, look.dot));
                TextBlock title;
                title.Text(winrt::hstring(header));
                title.FontSize(12.5);
                title.VerticalAlignment(VerticalAlignment::Center);
                title.TextTrimming(TextTrimming::CharacterEllipsis);
                title.TextWrapping(TextWrapping::NoWrap);
                title.MaxWidth(220);
                title.Foreground(asako::ThemeManager::Brush(m_palette.ink));
                row.Children().Append(title);
                if (!look.badge.empty())
                {
                    row.Children().Append(MakePluginTabBadge(look.badge, accentRgb, m_palette.surface));
                }
                root.Child(row);
                s->tabItem.IconSource(nullptr);
                s->tabItem.Header(root);
            }
            else
            {
                muxc::FontIconSource iconSource;
                const std::wstring glyph = s->glyph.empty() ? std::wstring(L"\uE7C3") : s->glyph;
                iconSource.Glyph(winrt::hstring(glyph));
                s->tabItem.IconSource(iconSource);
                s->tabItem.Header(box_value(winrt::hstring(header)));
            }
            ToolTipService::SetToolTip(s->tabItem, box_value(winrt::hstring(header)));
        }
        else
        {
            s->tabItem.Header(box_value(header));
        }
        if (s->textDirtyText)
        {
            s->textDirtyText.Text(s->isDirty ? L"未保存" : (s->path.empty() ? L"新草稿" : L"已保存"));
        }
        RefreshVerticalTabs();
    }

    void MainPage::CloseTab(uint64_t id)
    {
        auto it = m_tabs.find(id);
        if (it == m_tabs.end()) return;

        auto s = it->second;
        auto tabItem = s->tabItem;
        if (m_domFullscreen.Owns(id)) HostExitPluginDomFullscreen(id);
        if (s->imgIsGallery) NotifyPluginGalleryEvent(s, true);
        s->imgGalleryLoadSeq++;
        s->imgGalleryNotified = -1;
        s->imgGalleryPages.clear();
        s->imgGalleryIndex = -1;
        s->imgGalleryProxy.clear();
        s->imgGalleryId.clear();
        s->imgGalleryPluginId.clear();
        s->imgIsGallery = false;
        s->pdfSearchToken++;
        if (s->pdfSearchCancel) s->pdfSearchCancel->store(true, std::memory_order_relaxed);
        s->pdfSearchCancel.reset();
        if (s->pdfDocId != 0)
        {
            asako::PdfEngine::Instance().CloseDocument(s->pdfDocId);
            s->pdfDocId = 0;
        }
        s->pdfImageLeft = nullptr;
        s->pdfImageRight = nullptr;
        s->pdfFrameRight = nullptr;
        s->imgControl = nullptr;
        s->imgCanvasBg = nullptr;
        s->imgScroller = nullptr;
        s->imgSvgSourceToken++;
        s->imgSvgSourceMode = false;
        s->imgSvgSourcePath.clear();
        s->imgSvgSourceText.clear();
        s->imgSvgSourcePanel = nullptr;
        s->imgSvgSourceView = nullptr;
        s->imgSvgSourceButton = nullptr;
        s->imgBoundaryHintToken++;
        s->imgBoundaryHint = nullptr;
        s->imgBoundaryHintText = nullptr;
        s->imgInspectHasReturn = false;
        s->imgZoomText = nullptr;
        s->imgFilmstripToken++;
        s->imgFilmstripPanel = nullptr;
        s->imgFilmstripScroller = nullptr;
        s->imgFilmstripButtons.clear();
        s->imgFilmstripImages.clear();
        s->imgFilmstripThumbState.clear();
        s->imgHoverThumbToken++;
        s->imgFolderSlider = nullptr;
        s->imgFolderHoverTip = nullptr;
        s->imgFolderHoverImage = nullptr;
        s->imgFolderHoverText = nullptr;
        s->imgPsdProbeToken++;
        s->imgPsdRenderToken++;
        s->imgPsdLayersButton = nullptr;
        s->imgPsdStatusText = nullptr;
        s->imgPsdLayerFlyout = nullptr;
        s->imgPsdLayers.clear();
        s->imgPsdVisibility.clear();
        s->imgPsdLayersAvailable = false;
        s->imgPsdApproximate = false;
        s->imgEditToken++;
        s->imgEditWebView = nullptr;
        s->imgEditHostContainer = nullptr;
        s->imgViewerSource = nullptr;
        s->imgEditing = false;
        s->textEditorBox = nullptr;
        s->tableWebView = nullptr;
        s->tableEditorToken++;
        s->textHostContainer = nullptr;
        s->pluginToken++;
        s->pluginWebView = nullptr;
        s->pluginHost = nullptr;
        s->view = nullptr;
        s->tabItem = nullptr;
        s->rawBytes.clear();
        s->imgFolderFiles.clear();
        s->ebookBytes.clear();
        s->ebookChapters.reset();
        s->ebookSearchHits.clear();
        if (s->ebookSearchCancel) s->ebookSearchCancel->store(true);
        s->ebookSearchCancel.reset();
        s->ebookSearchBox = nullptr;
        s->ebookSearchStatusText = nullptr;
        s->ebookTocBox = nullptr;
        s->ebookHitsListBtn = nullptr;
        s->docHostContainer = nullptr;
        s->ebookScroller = nullptr;
        s->readingBottomBar = nullptr;
        s->bottomPageButton = nullptr;
        s->bottomPageInfoText = nullptr;
        s->bottomPageInput = nullptr;
        s->bottomBarLockButton = nullptr;
        s->bottomBarExpandHandle = nullptr;
        s->topPageButton = nullptr;
        s->topPageText = nullptr;
        s->topPageInput = nullptr;
        s->ebookZoomText = nullptr;
        s->ebookJumpHost = nullptr;
        s->ebookJumpInput = nullptr;
        s->ebookPagesBefore.clear();
        s->ebookTotalPages = 0;
        s->ebookAnnotations.clear();
        s->ebookUndoStack.clear();
        s->ebookRedoStack.clear();
        s->ebookTextBlocks.clear();
        s->ebookAnnotationsLoaded = false;
        s->ebookSelBlock = -1;
        s->ebookSelLength = 0;
        s->ebookSelText.clear();
        s->hexLoadSeq++;
        s->hexScroller = nullptr;
        s->hexContentText = nullptr;
        s->hexInfoText = nullptr;
        s->hexJumpBox = nullptr;
        s->hexPendingFocus = UINT64_MAX;

        uint32_t idx = 0;
        auto items = MainTabView().TabItems();
        if (tabItem && items.IndexOf(tabItem, idx))
        {
            m_suppressSelectionChange = true;
            items.RemoveAt(idx);
            m_suppressSelectionChange = false;
        }
        m_tabs.erase(it);

        if (items.Size() == 0)
        {
            auto home = CreateTab(TabKind::Home, L"书桌主页", L"\uE80F");
            home->view = BuildHomeView();
            SelectTab(home->id);
            return;
        }

        if (m_activeTabId == id)
        {
            uint32_t nextIdx = (idx < items.Size()) ? idx : (items.Size() - 1);
            if (auto nextItem = items.GetAt(nextIdx).try_as<muxc::TabViewItem>())
            {
                if (nextItem.Tag()) SelectTab(unbox_value<uint64_t>(nextItem.Tag()));
            }
        }
        RefreshVerticalTabs();
    }

    void MainPage::LoadVerticalTabsPreference()
    {
        try
        {
            auto value = ApplicationData::Current().LocalSettings().Values().TryLookup(L"VerticalTabsEnabled");
            if (value) m_verticalTabs = unbox_value<int>(value) != 0;
            m_verticalTabsWidth = asako::AppPreferences::VerticalTabsWidth();
        }
        catch (...) {}
    }

    void MainPage::SaveVerticalTabsPreference() const
    {
        try
        {
            ApplicationData::Current().LocalSettings().Values().Insert(
                L"VerticalTabsEnabled", box_value(m_verticalTabs ? 1 : 0));
            asako::AppPreferences::SaveVerticalTabsWidth(m_verticalTabsWidth);
        }
        catch (...) {}
    }

    void MainPage::ApplyVerticalTabsMode()
    {
        const bool enabled = m_verticalTabs;
        const bool visible = enabled && !m_domFullscreen.Active() && !m_immersiveFullscreen;
        VerticalTabsCol().Width(GridLengthHelper::FromPixels(visible ? m_verticalTabsWidth : 0.0));
        VerticalTabsDividerCol().Width(GridLengthHelper::FromPixels(visible ? 1.0 : 0.0));
        VerticalTabsPanel().Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
        VerticalTabsDivider().Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
        TabClipGrid().Visibility(visible ? Visibility::Collapsed : Visibility::Visible);
        VerticalTabsIcon().Foreground(asako::ThemeManager::Brush(enabled ? m_palette.accent : m_palette.ink));
        ToolTipService::SetToolTip(VerticalTabsBtn(), box_value(enabled ? L"关闭垂直标签页" : L"启用垂直标签页"));
        if (enabled) RefreshVerticalTabs();
        UpdateTitleBarMetrics();
    }

    void MainPage::OnToggleVerticalTabsClick(IInspectable const&, RoutedEventArgs const&)
    {
        m_verticalTabs = !m_verticalTabs;
        SaveVerticalTabsPreference();
        ApplyVerticalTabsMode();
        ShowToast(m_verticalTabs ? L"已启用垂直标签页" : L"已恢复顶部标签页");
    }

    void MainPage::OnVerticalTabsAddClick(IInspectable const&, RoutedEventArgs const&)
    {
        auto home = CreateTab(TabKind::Home, L"书桌主页", L"\uE80F");
        home->view = BuildHomeView();
        SelectTab(home->id);
    }

    void MainPage::OnVerticalTabsSearchChanged(IInspectable const&, TextChangedEventArgs const&)
    {
        RefreshVerticalTabs();
    }

    void MainPage::OnMainTabItemsChanged(muxc::TabView const&, Windows::Foundation::Collections::IVectorChangedEventArgs const&)
    {
        RefreshVerticalTabs();
    }

    void MainPage::RefreshVerticalTabs()
    {
        if (!m_verticalTabs) return;
        auto list = VerticalTabsList();
        if (!list) return;
        list.Children().Clear();
        auto ink = asako::ThemeManager::Brush(m_palette.ink);
        auto muted = asako::ThemeManager::Brush(m_palette.muted);
        auto accent = asako::ThemeManager::Brush(m_palette.accent);
        std::wstring foldedQuery;
        if (auto search = VerticalTabsSearchBox()) foldedQuery = PrepareSearchQuery(search.Text().c_str());
        size_t shown = 0;
        auto items = MainTabView().TabItems();
        for (auto const& tabItemObj : items)
        {
            auto tabItem = tabItemObj.try_as<muxc::TabViewItem>();
            if (!tabItem || !tabItem.Tag()) continue;
            const uint64_t id = unbox_value<uint64_t>(tabItem.Tag());
            auto it = m_tabs.find(id);
            if (it == m_tabs.end()) continue;
            auto s = it->second;
            const std::wstring displayTitle = TabDisplayTitle(*s);
            if (!foldedQuery.empty()
                && !ContainsFolded(displayTitle, foldedQuery)
                && !ContainsFolded(s->path, foldedQuery))
            {
                continue;
            }
            ++shown;
            const bool selected = (id == m_activeTabId);

            Grid row;
            ColumnDefinition mainCol;
            mainCol.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            ColumnDefinition closeCol;
            closeCol.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            row.ColumnDefinitions().Append(mainCol);
            row.ColumnDefinitions().Append(closeCol);

            std::wstring header = displayTitle;
            if (s->isDirty) header = L"● " + header;

            Button tabBtn;
            tabBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
            tabBtn.HorizontalContentAlignment(HorizontalAlignment::Stretch);
            tabBtn.VerticalAlignment(VerticalAlignment::Center);
            tabBtn.Padding(ThicknessHelper::FromLengths(8, 6, 4, 6));
            tabBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
            tabBtn.BorderThickness(ThicknessHelper::FromUniformLength(0));
            Color buttonBackground = selected ? m_palette.soft : Colors::Transparent();
            if (s->kind == TabKind::PluginView && s->pluginTabLook.tint)
            {
                buttonBackground = MixColor(
                    selected ? m_palette.surface : m_palette.chrome,
                    *s->pluginTabLook.tint, m_palette.isDark ? 0.13 : 0.08);
            }
            tabBtn.Background(asako::ThemeManager::Brush(buttonBackground));
            tabBtn.Foreground(ink);

            Grid inner;
            ColumnDefinition iconCol;
            iconCol.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            ColumnDefinition textCol;
            textCol.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            inner.ColumnDefinitions().Append(iconCol);
            inner.ColumnDefinitions().Append(textCol);
            if (s->kind == TabKind::PluginView && !s->pluginTabLook.badge.empty())
            {
                ColumnDefinition badgeCol;
                badgeCol.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                inner.ColumnDefinitions().Append(badgeCol);
            }
            if (s->kind == TabKind::PluginView)
            {
                const Color iconColor = s->pluginTabLook.accent
                    ? asako::ThemeManager::ColorFromHex(*s->pluginTabLook.accent)
                    : (selected ? m_palette.accent : m_palette.ink);
                inner.Children().Append(MakePluginTabIconHost(
                    s->pluginTabLook.icon, s->glyph, iconColor, 13, s->pluginTabLook.dot));
            }
            else
            {
                FontIcon icon;
                wchar_t const* glyph = s->glyph.empty() ? L"\uE7C3" : s->glyph.c_str();
                icon.Glyph(winrt::hstring(glyph));
                icon.FontSize(13);
                icon.VerticalAlignment(VerticalAlignment::Center);
                icon.Foreground(selected ? accent : ink);
                inner.Children().Append(icon);
            }
            TextBlock titleText;
            titleText.Text(winrt::hstring(header));
            titleText.FontSize(12.5);
            titleText.VerticalAlignment(VerticalAlignment::Center);
            titleText.TextTrimming(TextTrimming::CharacterEllipsis);
            titleText.TextWrapping(TextWrapping::NoWrap);
            titleText.Foreground(ink);
            titleText.FontWeight(selected ? Windows::UI::Text::FontWeights::SemiBold() : Windows::UI::Text::FontWeights::Normal());
            Grid::SetColumn(titleText, 1);
            inner.Children().Append(titleText);
            if (s->kind == TabKind::PluginView && !s->pluginTabLook.badge.empty())
            {
                const uint32_t accentRgb = s->pluginTabLook.accent.value_or(RgbOf(m_palette.accent));
                auto badge = MakePluginTabBadge(s->pluginTabLook.badge, accentRgb, m_palette.surface);
                Grid::SetColumn(badge, 2);
                inner.Children().Append(badge);
            }
            tabBtn.Content(inner);
            ToolTipService::SetToolTip(tabBtn, box_value(header));
            tabBtn.Click([this, id](IInspectable const&, RoutedEventArgs const&)
            {
                SelectTab(id);
            });
            tabBtn.PointerPressed([this, id](IInspectable const& sender, PointerRoutedEventArgs const& e)
            {
                auto element = sender.try_as<UIElement>();
                if (element && e.GetCurrentPoint(element).Properties().IsMiddleButtonPressed())
                {
                    e.Handled(true);
                    CloseTab(id);
                }
            });
            row.Children().Append(tabBtn);

            Button closeBtn;
            closeBtn.Width(28);
            closeBtn.Height(28);
            closeBtn.Padding(ThicknessHelper::FromUniformLength(0));
            closeBtn.Background(asako::ThemeManager::Brush(Colors::Transparent()));
            closeBtn.BorderThickness(ThicknessHelper::FromUniformLength(0));
            closeBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
            closeBtn.VerticalAlignment(VerticalAlignment::Center);
            closeBtn.Margin(ThicknessHelper::FromLengths(0, 0, 2, 0));
            FontIcon closeIcon;
            closeIcon.Glyph(L"\uE711");
            closeIcon.FontSize(10);
            closeIcon.Foreground(muted);
            closeBtn.Content(closeIcon);
            ToolTipService::SetToolTip(closeBtn, box_value(L"关闭标签页"));
            closeBtn.Click([this, id](IInspectable const&, RoutedEventArgs const&)
            {
                CloseTab(id);
            });
            Grid::SetColumn(closeBtn, 1);
            row.Children().Append(closeBtn);
            list.Children().Append(row);
        }
        if (!foldedQuery.empty() && shown == 0)
        {
            TextBlock empty;
            empty.Text(L"没有匹配的标签页");
            empty.FontSize(12 * m_uiScale);
            empty.Foreground(muted);
            empty.TextWrapping(TextWrapping::Wrap);
            empty.Margin(ThicknessHelper::FromLengths(10, 10, 10, 6));
            list.Children().Append(empty);
        }
    }

    // ------------------------------------------------------------------------
    // Desk Home View (书桌主页)
    // ------------------------------------------------------------------------
    FrameworkElement MainPage::BuildHomeView()
    {
        ScrollViewer scroller;
        scroller.Background(asako::ThemeManager::Brush(m_palette.canvas));
        scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);

        StackPanel root;
        root.MaxWidth(900);
        root.HorizontalAlignment(HorizontalAlignment::Center);
        root.Padding(ThicknessHelper::FromLengths(36, 40, 36, 48));
        root.Spacing(28);

        // Preview-build notice. Keep this above the hero so it is visible on
        // every fresh Home tab, regardless of theme or window size.
        Border previewBanner;
        previewBanner.Background(asako::ThemeManager::Brush(m_palette.soft));
        previewBanner.BorderBrush(asako::ThemeManager::Brush(m_palette.accent));
        previewBanner.BorderThickness(ThicknessHelper::FromUniformLength(1));
        previewBanner.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
        previewBanner.Padding(ThicknessHelper::FromLengths(16, 12, 16, 12));

        Grid bannerGrid;
        bannerGrid.ColumnSpacing(12);
        ColumnDefinition pb0; pb0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        ColumnDefinition pb1; pb1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition pb2; pb2.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        bannerGrid.ColumnDefinitions().Append(pb0);
        bannerGrid.ColumnDefinitions().Append(pb1);
        bannerGrid.ColumnDefinitions().Append(pb2);

        FontIcon noticeIcon;
        noticeIcon.Glyph(L"\uE7BA");
        noticeIcon.FontSize(22);
        noticeIcon.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        noticeIcon.VerticalAlignment(VerticalAlignment::Center);
        Grid::SetColumn(noticeIcon, 0);
        bannerGrid.Children().Append(noticeIcon);

        StackPanel noticeText;
        noticeText.Spacing(2);
        noticeText.VerticalAlignment(VerticalAlignment::Center);
        TextBlock noticeTitle;
        noticeTitle.Text(L"测试版本，不代表最终品质");
        noticeTitle.FontSize(15 * m_uiScale);
        noticeTitle.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
        noticeTitle.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        TextBlock noticeSub;
        noticeSub.Text(L"此构建仍在持续开发中，功能、界面与兼容性可能继续调整，欢迎反馈问题。");
        noticeSub.FontSize(12 * m_uiScale);
        noticeSub.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        noticeSub.TextWrapping(TextWrapping::Wrap);
        noticeText.Children().Append(noticeTitle);
        noticeText.Children().Append(noticeSub);
        Grid::SetColumn(noticeText, 1);
        bannerGrid.Children().Append(noticeText);

        Border previewPill;
        previewPill.Background(asako::ThemeManager::Brush(m_palette.accent));
        previewPill.CornerRadius(CornerRadiusHelper::FromUniformRadius(9));
        previewPill.Padding(ThicknessHelper::FromLengths(9, 4, 9, 4));
        previewPill.VerticalAlignment(VerticalAlignment::Center);
        TextBlock previewPillText;
        previewPillText.Text(L"预览版");
        previewPillText.FontSize(11.5 * m_uiScale);
        previewPillText.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
        previewPillText.Foreground(asako::ThemeManager::Brush(m_palette.OnAccent()));
        previewPill.Child(previewPillText);
        Grid::SetColumn(previewPill, 2);
        bannerGrid.Children().Append(previewPill);

        previewBanner.Child(bannerGrid);
        root.Children().Append(previewBanner);

        // Hero banner
        Grid hero;
        ColumnDefinition hc0; hc0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        ColumnDefinition hc1; hc1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition hc2; hc2.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        hero.ColumnDefinitions().Append(hc0);
        hero.ColumnDefinitions().Append(hc1);
        hero.ColumnDefinitions().Append(hc2);

        Image logo;
        BitmapImage logoSrc(Uri(L"ms-appx:///Assets/icon.png"));
        logo.Source(logoSrc);
        logo.Width(58);
        logo.Height(58);
        logo.Margin(ThicknessHelper::FromLengths(0, 0, 18, 0));
        Grid::SetColumn(logo, 0);
        hero.Children().Append(logo);

        StackPanel heroText;
        heroText.Spacing(4);
        heroText.VerticalAlignment(VerticalAlignment::Center);
        heroText.Margin(ThicknessHelper::FromLengths(0, 0, 18, 0));
        TextBlock hTitle;
        hTitle.Text(L"AsakoView UWP · 书桌主页");
        hTitle.FontSize(26 * m_uiScale);
        hTitle.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
        hTitle.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        TextBlock hSub;
        hSub.Text(L"轻快、安静、顺手的多格式阅读器 · C++/WinRT + WinUI 2 · PDFium 按需组件");
        hSub.FontSize(13.5 * m_uiScale);
        hSub.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        hSub.TextWrapping(TextWrapping::Wrap);
        heroText.Children().Append(hTitle);
        heroText.Children().Append(hSub);
        Grid::SetColumn(heroText, 1);
        hero.Children().Append(heroText);

        StackPanel heroActions;
        heroActions.Orientation(Orientation::Horizontal);
        heroActions.Spacing(8);
        heroActions.VerticalAlignment(VerticalAlignment::Center);

        Button openBtn;
        openBtn.Content(box_value(L"打开文件…"));
        openBtn.Background(asako::ThemeManager::Brush(m_palette.accent));
        openBtn.Foreground(asako::ThemeManager::Brush(m_palette.OnAccent()));
        openBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(7));
        openBtn.Padding(ThicknessHelper::FromLengths(16, 8, 16, 8));
        openBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { PickAndOpenFileAsync(); });

        Button folderBtn;
        folderBtn.Content(box_value(L"打开文件夹…"));
        folderBtn.Background(asako::ThemeManager::Brush(m_palette.surface));
        folderBtn.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        folderBtn.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        folderBtn.BorderThickness(ThicknessHelper::FromUniformLength(1));
        folderBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(7));
        folderBtn.Padding(ThicknessHelper::FromLengths(14, 8, 14, 8));
        folderBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { PickAndOpenFolderAsync(); });

        heroActions.Children().Append(openBtn);
        heroActions.Children().Append(folderBtn);
        Grid::SetColumn(heroActions, 2);
        hero.Children().Append(heroActions);
        root.Children().Append(hero);

        // 6 New Draft Cards (aligned with AsakoView README)
        StackPanel draftSection;
        draftSection.Spacing(12);
        TextBlock draftTitle;
        draftTitle.Text(L"新建空白草稿（拖入任意文件或文件夹也可直接打开）");
        draftTitle.FontSize(13.5 * m_uiScale);
        draftTitle.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
        draftTitle.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        draftSection.Children().Append(draftTitle);

        Grid cards;
        cards.ColumnSpacing(12);
        cards.RowSpacing(12);
        for (int c = 0; c < 3; ++c)
        {
            ColumnDefinition cd;
            cd.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            cards.ColumnDefinitions().Append(cd);
        }
        for (int r = 0; r < 2; ++r)
        {
            RowDefinition rd;
            rd.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            cards.RowDefinitions().Append(rd);
        }

        struct DraftSpec
        {
            wchar_t const* glyph;
            wchar_t const* title;
            wchar_t const* desc;
            wchar_t const* fileName;
            wchar_t const* ext;
            wchar_t const* content;
            bool isMd;
        };
        static constexpr DraftSpec kDrafts[6] = {
            { L"\uE8A5", L"Markdown", L"实时阅览与源码双模", L"未命名笔记.md", L".md", L"# 新建笔记\n\n在这里开始写作，按 `Ctrl+E` 切换预览与源码，按 `Ctrl+S` 保存到本机。\n\n- [ ] 待办事项\n- 支持标题、列表、引用与代码块\n", true },
            { L"\uE8C4", L"纯文本", L"多编码轻量编辑", L"未命名文档.txt", L".txt", L"", false },
            { L"\uE8A5", L"Word 草稿", L"待接入 asakoview-office", L"未命名.md", L".md", L"# Word 草稿暂存\n\n> 提示：`.docx` 原生轻编辑将随 Rust `asakoview-office` FFI 接入；当前可先用 Markdown 撰写草稿。\n", true },
            { L"\uE80A", L"Excel 草稿", L"以 CSV 兼容开始", L"未命名表格.csv", L".csv", L"列1,列2,列3\n示例A,100,备注\n示例B,200,备注\n", false },
            { L"\uE80A", L"CSV 表格", L"纯文本逗号分隔", L"未命名.csv", L".csv", L"名称,数值,说明\n,,\n", false },
            { L"\uE943", L"JSON 配置", L"结构化数据草稿", L"未命名.json", L".json", L"{\n  \"name\": \"asakoview-uwp\",\n  \"version\": \"0.1.0\"\n}\n", false },
        };

        for (int idx = 0; idx < 6; ++idx)
        {
            auto const& d = kDrafts[idx];
            Button card;
            card.HorizontalAlignment(HorizontalAlignment::Stretch);
            card.HorizontalContentAlignment(HorizontalAlignment::Left);
            card.Background(asako::ThemeManager::Brush(m_palette.surface));
            card.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
            card.BorderThickness(ThicknessHelper::FromUniformLength(1));
            card.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
            card.Padding(ThicknessHelper::FromLengths(16, 14, 16, 14));

            StackPanel inner;
            inner.Spacing(6);
            StackPanel row;
            row.Orientation(Orientation::Horizontal);
            row.Spacing(8);
            FontIcon fi;
            fi.Glyph(d.glyph);
            fi.FontSize(16);
            fi.Foreground(asako::ThemeManager::Brush(m_palette.accent));
            TextBlock tbTitle;
            tbTitle.Text(d.title);
            tbTitle.FontSize(14.5 * m_uiScale);
            tbTitle.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
            tbTitle.Foreground(asako::ThemeManager::Brush(m_palette.ink));
            row.Children().Append(fi);
            row.Children().Append(tbTitle);

            TextBlock tbDesc;
            tbDesc.Text(d.desc);
            tbDesc.FontSize(12 * m_uiScale);
            tbDesc.Foreground(asako::ThemeManager::Brush(m_palette.muted));

            inner.Children().Append(row);
            inner.Children().Append(tbDesc);
            card.Content(inner);

            card.Click([this, d](IInspectable const&, RoutedEventArgs const&)
            {
                CreateNewDraftTab(d.fileName, d.ext, d.content, d.isMd);
            });

            Grid::SetRow(card, idx / 3);
            Grid::SetColumn(card, idx % 3);
            cards.Children().Append(card);
        }
        draftSection.Children().Append(cards);
        root.Children().Append(draftSection);

        // Recent files shelf
        StackPanel recentSection;
        recentSection.Spacing(10);
        Grid recentHeader;
        ColumnDefinition rh0; rh0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition rh1; rh1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        recentHeader.ColumnDefinitions().Append(rh0);
        recentHeader.ColumnDefinitions().Append(rh1);

        TextBlock recTitle;
        recTitle.Text(L"最近阅读书架");
        recTitle.FontSize(13.5 * m_uiScale);
        recTitle.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
        recTitle.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        recTitle.VerticalAlignment(VerticalAlignment::Center);
        Grid::SetColumn(recTitle, 0);
        recentHeader.Children().Append(recTitle);

        auto recents = LoadRecents();
        if (!recents.empty())
        {
            Button clearBtn = MakeToolbarButton(L"\uE74D", L"清空记录", L"仅移除书架历史，不删除磁盘原件", m_palette);
            clearBtn.Click([this](IInspectable const&, RoutedEventArgs const&)
            {
                m_recentQuery.clear();
                SaveRecents({});
                RefreshActiveViewsTheme();
            });
            Grid::SetColumn(clearBtn, 1);
            recentHeader.Children().Append(clearBtn);
        }
        recentSection.Children().Append(recentHeader);

        if (recents.empty())
        {
            m_recentQuery.clear();
            Border emptyBox;
            emptyBox.Background(asako::ThemeManager::Brush(m_palette.surface));
            emptyBox.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
            emptyBox.BorderThickness(ThicknessHelper::FromUniformLength(1));
            emptyBox.CornerRadius(CornerRadiusHelper::FromUniformRadius(10));
            emptyBox.Padding(ThicknessHelper::FromLengths(20, 22, 20, 22));

            TextBlock emptyTb;
            emptyTb.Text(L"还没有阅读记录。试试拖入一份 PDF、图片或 Markdown 文件，或点击右上角“打开文件…”。");
            emptyTb.FontSize(13 * m_uiScale);
            emptyTb.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            emptyTb.TextWrapping(TextWrapping::Wrap);
            emptyBox.Child(emptyTb);
            recentSection.Children().Append(emptyBox);
        }
        else
        {
            TextBox recentSearch;
            recentSearch.PlaceholderText(L"搜索最近阅读…");
            recentSearch.Text(m_recentQuery);
            recentSearch.FontSize(12.5 * m_uiScale);
            recentSearch.Padding(ThicknessHelper::FromLengths(10, 6, 10, 6));
            recentSearch.Background(asako::ThemeManager::Brush(m_palette.surface));
            recentSearch.Foreground(asako::ThemeManager::Brush(m_palette.ink));
            recentSearch.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
            recentSearch.BorderThickness(ThicknessHelper::FromUniformLength(1));
            recentSearch.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
            recentSection.Children().Append(recentSearch);

            StackPanel list;
            list.Spacing(6);
            std::vector<std::pair<RecentEntry, Border>> recentRows;
            for (auto const& r : recents)
            {
                Border rowBorder;
                rowBorder.Background(asako::ThemeManager::Brush(m_palette.surface));
                rowBorder.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
                rowBorder.BorderThickness(ThicknessHelper::FromUniformLength(1));
                rowBorder.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                rowBorder.Padding(ThicknessHelper::FromLengths(10, 6, 8, 6));

                Grid rowGrid;
                ColumnDefinition rc0; rc0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
                ColumnDefinition rc1; rc1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                rowGrid.ColumnDefinitions().Append(rc0);
                rowGrid.ColumnDefinitions().Append(rc1);

                Button openItem;
                openItem.HorizontalAlignment(HorizontalAlignment::Stretch);
                openItem.HorizontalContentAlignment(HorizontalAlignment::Left);
                openItem.Background(asako::ThemeManager::Brush(Colors::Transparent()));
                openItem.BorderThickness(ThicknessHelper::FromUniformLength(0));
                openItem.Padding(ThicknessHelper::FromLengths(6, 4, 6, 4));
                StackPanel sp;
                sp.Spacing(2);
                TextBlock nameTb;
                nameTb.Text(r.name + L"  ·  " + r.kindLabel);
                nameTb.FontSize(13.5 * m_uiScale);
                nameTb.FontWeight(Windows::UI::Text::FontWeights::Medium());
                nameTb.Foreground(asako::ThemeManager::Brush(m_palette.ink));
                TextBlock pathTb;
                pathTb.Text(r.path);
                pathTb.FontSize(11.5 * m_uiScale);
                pathTb.Foreground(asako::ThemeManager::Brush(m_palette.muted));
                pathTb.TextTrimming(TextTrimming::CharacterEllipsis);
                sp.Children().Append(nameTb);
                sp.Children().Append(pathTb);
                openItem.Content(sp);
                openItem.Click([this, r](IInspectable const&, RoutedEventArgs const&) { OpenRecentAsync(r); });
                Grid::SetColumn(openItem, 0);
                rowGrid.Children().Append(openItem);

                Button delBtn = MakeToolbarButton(L"\uE711", L"", L"从最近列表移除", m_palette);
                delBtn.Click([this, tok = r.token](IInspectable const&, RoutedEventArgs const&)
                {
                    RemoveRecentByToken(tok);
                    RefreshActiveViewsTheme();
                });
                Grid::SetColumn(delBtn, 1);
                rowGrid.Children().Append(delBtn);

                rowBorder.Child(rowGrid);
                list.Children().Append(rowBorder);
                recentRows.emplace_back(r, rowBorder);
            }

            TextBlock noMatches;
            noMatches.Text(L"没有匹配的最近阅读");
            noMatches.FontSize(12 * m_uiScale);
            noMatches.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            noMatches.TextWrapping(TextWrapping::Wrap);
            noMatches.Margin(ThicknessHelper::FromLengths(10, 6, 10, 6));
            noMatches.Visibility(Visibility::Collapsed);
            list.Children().Append(noMatches);
            recentSection.Children().Append(list);

            auto applyRecentFilter = [recentRows, noMatches](std::wstring const& rawQuery) mutable
            {
                const std::wstring query = PrepareSearchQuery(rawQuery);
                size_t shown = 0;
                for (auto const& entry : recentRows)
                {
                    const bool matches = query.empty()
                        || ContainsFolded(entry.first.name, query)
                        || ContainsFolded(entry.first.kindLabel, query)
                        || ContainsFolded(entry.first.path, query);
                    entry.second.Visibility(matches ? Visibility::Visible : Visibility::Collapsed);
                    if (matches) ++shown;
                }
                noMatches.Visibility(shown == 0 ? Visibility::Visible : Visibility::Collapsed);
            };
            applyRecentFilter(m_recentQuery);
            recentSearch.TextChanged([this, applyRecentFilter](IInspectable const& sender, TextChangedEventArgs const&) mutable
            {
                auto box = sender.try_as<TextBox>();
                if (!box) return;
                m_recentQuery = std::wstring(box.Text().c_str());
                applyRecentFilter(m_recentQuery);
            });
        }
        root.Children().Append(recentSection);

        // Runtime status pill footer
        Border footer;
        footer.Background(asako::ThemeManager::Brush(m_palette.chrome));
        footer.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        footer.BorderThickness(ThicknessHelper::FromUniformLength(1));
        footer.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
        footer.Padding(ThicknessHelper::FromLengths(14, 10, 14, 10));

        TextBlock ft;
        std::wstring ffiStatus = L"Rust FFI：" + std::wstring(asako::RustFfi::Instance().StatusText());
        ft.Text(L"PDFium 引擎：" + std::wstring(asako::PdfEngine::Instance().StatusText()) + L"    |    " + ffiStatus);
        ft.FontSize(11.5 * m_uiScale);
        ft.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        ft.TextWrapping(TextWrapping::Wrap);
        footer.Child(ft);
        root.Children().Append(footer);

        scroller.Content(root);
        return scroller;
    }

    // ------------------------------------------------------------------------
    // PDF Viewer View
    // ------------------------------------------------------------------------
    winrt::fire_and_forget MainPage::InstallOfficialSampleAsync(std::string sampleId, std::function<void(bool, std::wstring)> onDone)
    {
        auto lifetime = get_strong();
        try
        {
            std::wstring idW = Utf8ToWideStr(sampleId);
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
            if (onDone) onDone(true, L"已离线安装官方示例：" + idW);
        }
        catch (hresult_error const& ex)
        {
            if (onDone) onDone(false, L"离线安装失败：" + std::wstring(ex.message()));
        }
    }

    // ------------------------------------------------------------------------
    // File Opening & Activation
    // ------------------------------------------------------------------------
    void MainPage::OpenActivatedFiles(std::vector<StorageFile> const& files)
    {
        for (auto const& f : files) OpenFileAsync(f);
    }

    winrt::fire_and_forget MainPage::PickAndOpenFileAsync()
    {
        auto lifetime = get_strong();
        try
        {
            FileOpenPicker picker;
            picker.ViewMode(PickerViewMode::List);
            picker.SuggestedStartLocation(PickerLocationId::DocumentsLibrary);
            picker.FileTypeFilter().Append(L"*");
            if (auto file = co_await picker.PickSingleFileAsync())
            {
                OpenFileAsync(file);
            }
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"打开文件选择器失败：" + ex.message());
        }
    }

    winrt::fire_and_forget MainPage::OpenFileAsync(StorageFile file, bool forceNewTab)
    {
        auto lifetime = get_strong();
        if (!file) co_return;

        std::wstring filePath(file.Path());
        std::wstring fileName(file.Name());

        // Focus existing tab if already open
        if (!forceNewTab && !filePath.empty())
        {
            for (auto const& [id, existing] : m_tabs)
            {
                if (existing->path == filePath)
                {
                    SelectTab(id);
                    co_return;
                }
            }
        }

        auto info = asako::DocumentTypes::Classify(fileName);
        AddRecentFile(file, info);
        auto dispatcher = Dispatcher();

        if (info.kind == asako::DocumentKind::Pdf)
        {
            try
            {
                auto buf = co_await FileIO::ReadBufferAsync(file);
                std::vector<uint8_t> bytes(buf.Length());
                if (!bytes.empty())
                {
                    auto reader = DataReader::FromBuffer(buf);
                    reader.ReadBytes(bytes);
                }

                uint64_t docId = 0;
                co_await winrt::resume_background();
                docId = asako::PdfEngine::Instance().OpenFromMemory(std::move(bytes));
                co_await winrt::resume_foreground(dispatcher);
                if (docId == 0)
                {
                    ShowToast(L"打开 PDF 失败：" + asako::PdfEngine::Instance().StatusText());
                    co_return;
                }

                auto s = CreateTab(TabKind::Pdf, fileName, asako::DocumentTypes::KindGlyph(info.kind));
                s->file = file;
                s->path = filePath;
        s->pdfDocId = docId;
        s->pdfPageCount = asako::PdfEngine::Instance().GetPageCount(docId);
        s->pdfPageIndex = 0;
        s->pdfDoublePage = asako::AppPreferences::PdfDefaultDoublePage();
        s->readingPaper = asako::AppPreferences::DefaultReadingPaper();
        InitializePdfZoomForSession(s);
        s->view = BuildPdfView(s);
                SelectTab(s->id);
                RenderPdfSessionAsync(s);
            }
            catch (hresult_error const& ex)
            {
                ShowToast(L"读取 PDF 失败：" + ex.message());
            }
            co_return;
        }

        if (info.kind == asako::DocumentKind::Image && info.isImageDirect)
        {
            auto s = CreateTab(TabKind::Image, fileName, asako::DocumentTypes::KindGlyph(info.kind));
            s->file = file;
            s->path = filePath;
            InitializeImageZoomForSession(s);
            s->view = BuildImageView(s);
            SelectTab(s->id);
            LoadImageIntoSessionAsync(s, file);
            PopulateSiblingImagesAsync(s, file);
            co_return;
        }

        // Professional raster & SVG/SVGZ decoded via Rust FFI (asakoview-image)
        if (info.kind == asako::DocumentKind::Image && !info.isImageDirect)
        {
            if (!asako::RustFfi::Instance().EnsureLoaded())
            {
                auto s = CreateTab(TabKind::Unsupported, fileName, asako::DocumentTypes::KindGlyph(info.kind));
                s->file = file;
                s->path = filePath;
                s->view = BuildUnsupportedView(s, info);
                SelectTab(s->id);
                co_return;
            }
            try
            {
                auto props = co_await file.GetBasicPropertiesAsync();
                auto buf = co_await FileIO::ReadBufferAsync(file);
                std::vector<uint8_t> bytes(buf.Length());
                if (!bytes.empty())
                {
                    auto reader = DataReader::FromBuffer(buf);
                    reader.ReadBytes(bytes);
                }
                std::optional<asako::FfiBitmap> decoded;
                asako::FfiBytesResult detailed;
                const auto ext8 = WideToUtf8Str(asako::DocumentTypes::LowerExt(fileName));
                co_await winrt::resume_background();
                decoded = asako::RustFfi::Instance().DecodeImagePreviewBgra(bytes, 4096);
                if (!decoded.has_value())
                {
                    detailed = asako::RustFfi::Instance().PreviewImageEditPngDetailed(bytes, ext8);
                }
                co_await winrt::resume_foreground(dispatcher);
                if (!decoded.has_value())
                {
                    const std::wstring rustError = detailed.ok
                        ? L"Rust asakoview-image 能生成预览，但 UWP 预览通道未返回像素（内部状态异常）。"
                        : std::wstring(Utf8ToWideStr(detailed.error));
                    ShowImageDecodeFailureAsync(file, L"", rustError, true);
                    co_return;
                }
                auto s = CreateTab(TabKind::Image, fileName, asako::DocumentTypes::KindGlyph(info.kind));
                s->file = file;
                s->path = filePath;
                InitializeImageZoomForSession(s);
                s->imgFileSize = props.Size();
                s->imgPixelW = decoded->width;
                s->imgPixelH = decoded->height;
                s->imgDecodeLabel = L"Rust asakoview-image";
                s->view = BuildImageView(s);
                SelectTab(s->id);
                if (s->imgControl)
                {
                    WriteableBitmap wb(static_cast<int>(decoded->width), static_cast<int>(decoded->height));
                    auto access = wb.PixelBuffer().as<::Windows::Storage::Streams::IBufferByteAccess>();
                    byte* dst = nullptr;
                    check_hresult(access->Buffer(&dst));
                    std::memcpy(dst, decoded->bgra.data(), decoded->bgra.size());
                    wb.Invalidate();
                    s->imgControl.Source(wb);
                    UpdateImageLayout(s);
                }
                if (s->imgInfoText)
                {
                    wchar_t ibuf[256]{};
                    swprintf_s(ibuf, L"%u × %u px  ·  %s  ·  Rust asakoview-image",
                        s->imgPixelW, s->imgPixelH, FormatBytes(s->imgFileSize).c_str());
                    s->imgInfoText.Text(ibuf);
                }
                PopulateSiblingImagesAsync(s, file);
                if (asako::DocumentTypes::LowerExt(filePath) == L"psd" ||
                    asako::DocumentTypes::LowerExt(filePath) == L"psb")
                {
                    ProbeImagePsdLayersAsync(s);
                }
            }
            catch (hresult_error const& ex)
            {
                ShowImageDecodeFailureAsync(file, L"", L"读取/显示源文件阶段错误：" + std::wstring(ex.message()), true);
            }
            co_return;
        }

        // PPT / PPTX offline vector layout via Rust FFI (asakoview-office) -> PDFium!
        if (info.kind == asako::DocumentKind::Presentation && asako::RustFfi::Instance().EnsureLoaded())
        {
            try
            {
                ShowToast(L"正在用 Rust 引擎离线排版演示文稿…");
                auto buf = co_await FileIO::ReadBufferAsync(file);
                std::vector<uint8_t> bytes(buf.Length());
                if (!bytes.empty())
                {
                    auto reader = DataReader::FromBuffer(buf);
                    reader.ReadBytes(bytes);
                }
                std::optional<std::vector<uint8_t>> pdfBytes;
                co_await winrt::resume_background();
                pdfBytes = asako::RustFfi::Instance().ConvertPresentationToPdf(bytes);
                co_await winrt::resume_foreground(dispatcher);
                if (!pdfBytes.has_value() || pdfBytes->empty())
                {
                    ShowToast(L"演示文稿离线排版失败：" + hstring(fileName));
                    co_return;
                }
                uint64_t docId = 0;
                co_await winrt::resume_background();
                docId = asako::PdfEngine::Instance().OpenFromMemory(std::move(*pdfBytes));
                co_await winrt::resume_foreground(dispatcher);
                if (docId == 0)
                {
                    ShowToast(L"加载演示文稿 PDF 副本失败：" + asako::PdfEngine::Instance().StatusText());
                    co_return;
                }
                auto s = CreateTab(TabKind::Pdf, fileName, asako::DocumentTypes::KindGlyph(info.kind));
                s->file = file;
                s->path = filePath;
        s->pdfDocId = docId;
        s->pdfPageCount = asako::PdfEngine::Instance().GetPageCount(docId);
        s->pdfPageIndex = 0;
        s->pdfDoublePage = asako::AppPreferences::PdfDefaultDoublePage();
        s->readingPaper = asako::AppPreferences::DefaultReadingPaper();
        InitializePdfZoomForSession(s);
        s->view = BuildPdfView(s);
                SelectTab(s->id);
                RenderPdfSessionAsync(s);
            }
            catch (hresult_error const& ex)
            {
                ShowToast(L"读取演示文稿失败：" + ex.message());
            }
            co_return;
        }

        if (info.kind == asako::DocumentKind::Markdown || info.kind == asako::DocumentKind::PlainText || info.kind == asako::DocumentKind::Code)
        {
            try
            {
                auto buf = co_await FileIO::ReadBufferAsync(file);
                std::vector<uint8_t> bytes(buf.Length());
                if (!bytes.empty())
                {
                    auto reader = DataReader::FromBuffer(buf);
                    reader.ReadBytes(bytes);
                }
                auto decoded = asako::TextEncoding::Decode(bytes);

                auto s = CreateTab(TabKind::Text, fileName, asako::DocumentTypes::KindGlyph(info.kind));
                s->file = file;
                s->path = filePath;
                s->rawBytes = std::move(bytes);
                s->textContent = std::move(decoded.content);
                s->encoding = decoded.encoding;
                s->lineEnding = decoded.lineEnding;
                s->isMarkdown = (info.kind == asako::DocumentKind::Markdown);
                s->isCode = (info.kind == asako::DocumentKind::Code);
                s->readingPaper = asako::AppPreferences::DefaultReadingPaper();
                {
                    std::wstring ext = asako::DocumentTypes::LowerExt(fileName);
                    s->isDelimited = (ext == L"csv" || ext == L"tsv");
                }
                s->isSourceMode = !(s->isMarkdown || s->isCode || s->isDelimited);
                s->view = BuildTextView(s);
                RefreshTextViewMode(s);
                SelectTab(s->id);
            }
            catch (hresult_error const& ex)
            {
                ShowToast(L"读取文本失败：" + ex.message());
            }
            co_return;
        }

        // Word (.docx) & Excel (.xlsx) via Rust FFI (asakoview-office)
        if ((info.kind == asako::DocumentKind::Word || info.kind == asako::DocumentKind::Workbook) && info.isBuiltInViewerReady)
        {
            try
            {
                auto buf = co_await FileIO::ReadBufferAsync(file);
                std::vector<uint8_t> bytes(buf.Length());
                if (!bytes.empty())
                {
                    auto reader = DataReader::FromBuffer(buf);
                    reader.ReadBytes(bytes);
                }
                std::string ext = WideToUtf8Str(asako::DocumentTypes::LowerExt(fileName));
                std::pair<bool, std::string> res;
                co_await winrt::resume_background();
                res = asako::RustFfi::Instance().OpenOfficeJson(bytes, ext);
                co_await winrt::resume_foreground(dispatcher);
                if (!res.first)
                {
                    ShowToast(hstring(L"打开 Office 文档失败：" + Utf8ToWideStr(res.second)));
                    co_return;
                }
                auto kind = (info.kind == asako::DocumentKind::Word) ? TabKind::Word : TabKind::Workbook;
                auto s = CreateTab(kind, fileName, asako::DocumentTypes::KindGlyph(info.kind));
                s->file = file;
                s->path = filePath;
                s->docJsonWide = Utf8ToWideStr(res.second);
                s->officeBaseHash = Fnv1a64(bytes.data(), bytes.size());
                s->officeBaseSize = bytes.size();
                try
                {
                    auto root = JsonObject::Parse(s->docJsonWide);
                    s->officeSigned = root.GetNamedBoolean(L"signed", false);
                    if (root.HasKey(L"text")) s->officeRawText = root.GetNamedString(L"text", L"");
                }
                catch (...) {}
                s->readingPaper = asako::AppPreferences::DefaultReadingPaper();
                if (kind == TabKind::Word)
                {
                    s->view = BuildWordView(s);
                }
                else
                {
                    s->view = BuildWorkbookView(s);
                    RenderWorkbookSheet(s);
                }
                SelectTab(s->id);
            }
            catch (hresult_error const& ex)
            {
                ShowToast(L"读取 Office 文档失败：" + ex.message());
            }
            co_return;
        }

        // Native EPUB / KEPUB / FB2 / MOBI / AZW3 / CBZ reader via Rust FFI (no Calibre required!)
        if ((info.kind == asako::DocumentKind::Epub || info.kind == asako::DocumentKind::Comic) && info.isBuiltInViewerReady)
        {
            try
            {
                auto buf = co_await FileIO::ReadBufferAsync(file);
                std::vector<uint8_t> bytes(buf.Length());
                if (!bytes.empty())
                {
                    auto reader = DataReader::FromBuffer(buf);
                    reader.ReadBytes(bytes);
                }
                std::string ext = WideToUtf8Str(asako::DocumentTypes::LowerExt(fileName));
                std::pair<bool, std::string> res;
                std::shared_ptr<const std::vector<asako::EbookChapter>> chapters;
                co_await winrt::resume_background();
                res = asako::RustFfi::Instance().OpenEbookJson(bytes, ext);
                if (res.first)
                {
                    try
                    {
                        chapters = asako::ParseEbookChapters(Utf8ToWideStr(res.second));
                    }
                    catch (...)
                    {
                        chapters = nullptr;
                    }
                }
                co_await winrt::resume_foreground(dispatcher);
                if (!res.first)
                {
                    ShowToast(hstring(L"打开电子书失败：" + Utf8ToWideStr(res.second)));
                    co_return;
                }
                if (!chapters || chapters->empty())
                {
                    ShowToast(L"电子书解析失败：未找到可阅读章节");
                    co_return;
                }
                auto s = CreateTab(TabKind::Ebook, fileName, asako::DocumentTypes::KindGlyph(info.kind));
                s->file = file;
                s->path = filePath;
                s->ebookBytes = std::move(bytes);
                s->ebookChapters = std::move(chapters);
                s->ebookChapterIndex = 0;
                s->ebookZoom = 1.0;
                if (asako::AppPreferences::RememberFileZoom() && !s->path.empty())
                {
                    if (auto factor = asako::AppPreferences::RememberedFileZoom(s->path, asako::ZoomSlot::Reading, true))
                    {
                        s->ebookZoom = std::clamp(*factor, 0.5, 3.0);
                    }
                }
                LoadEbookAnnotations(s);
                s->readingPaper = asako::AppPreferences::DefaultReadingPaper();
                s->view = BuildEbookView(s);
                RenderEbookChapter(s);
                SelectTab(s->id);
            }
            catch (hresult_error const& ex)
            {
                ShowToast(L"读取电子书失败：" + ex.message());
            }
            co_return;
        }

        if (info.kind == asako::DocumentKind::Unknown)
        {
            auto s = CreateTab(TabKind::Hex, fileName, asako::DocumentTypes::KindGlyph(info.kind));
            s->file = file;
            s->path = filePath;
            s->view = BuildHexView(s);
            SelectTab(s->id);
            LoadHexPageAsync(s, 0);
            co_return;
        }

        auto s = CreateTab(TabKind::Unsupported, fileName, asako::DocumentTypes::KindGlyph(info.kind));
        s->file = file;
        s->path = filePath;
        s->view = BuildUnsupportedView(s, info);
        SelectTab(s->id);
    }

    // ------------------------------------------------------------------------
    // Folder File Tree Sidebar
    // ------------------------------------------------------------------------
    void MainPage::SetSidebarOpen(bool open)
    {
        m_sidebarOpen = open;
        ApplySidebarLayout();
        if (m_sidebarOpen) RefreshFileTreeLabels();
    }

    double MainPage::ComputeSidebarMaxWidth()
    {
        double total = WorkbenchGrid() ? WorkbenchGrid().ActualWidth() : 0.0;
        if (total <= 0.0 && RootGrid()) total = RootGrid().ActualWidth();
        double reserved = 1.0; // sidebar divider
        if (ExtViewPanel() && ExtViewPanel().Visibility() == Visibility::Visible)
            reserved += ExtViewPanel().ActualWidth() + ExtPanelDivider().ActualWidth();
        if (ExtRailPanel() && ExtRailPanel().Visibility() == Visibility::Visible)
            reserved += ExtRailPanel().ActualWidth() + ExtRailDivider().ActualWidth();
        return std::clamp(total - reserved - 220.0, 200.0, 480.0);
    }

    void MainPage::ApplySidebarLayout()
    {
        if (!SidebarPanel() || !SidebarCol()) return;
        const bool visible = m_sidebarOpen && !m_domFullscreen.Active() && !m_immersiveFullscreen;
        if (!visible)
        {
            SidebarCol().Width(GridLengthHelper::FromPixels(0));
            SidebarDividerCol().Width(GridLengthHelper::FromPixels(0));
            SidebarPanel().Visibility(Visibility::Collapsed);
            SidebarDivider().Visibility(Visibility::Collapsed);
            return;
        }
        const double pref = asako::AppPreferences::FileTreeWidth();
        const double maxWidth = ComputeSidebarMaxWidth();
        const double desired = m_sidebarResizing ? m_sidebarWidth : pref;
        m_sidebarWidth = std::clamp(desired, 200.0, maxWidth);
        SidebarCol().Width(GridLengthHelper::FromPixels(m_sidebarWidth));
        SidebarDividerCol().Width(GridLengthHelper::FromPixels(1));
        SidebarPanel().Visibility(Visibility::Visible);
        SidebarDivider().Visibility(Visibility::Visible);
    }

    void MainPage::RefreshFileTreeLabels()
    {
        for (auto& entry : m_treeEntries) ApplyTreeEntryLabel(entry, m_sidebarWidth, m_uiScale);
        for (auto& row : m_treeSearchRows) ApplyTreeSearchRowLabels(row, m_sidebarWidth, m_uiScale);
    }

    void MainPage::UpdateSidebarResizeIndicator(bool show)
    {
        if (auto indicator = SidebarResizeIndicator())
            indicator.Visibility(show ? Visibility::Visible : Visibility::Collapsed);
    }

    Windows::UI::Xaml::Controls::StackPanel MainPage::BuildFileTreeRow(std::wstring const& name, bool isFolder,
        int depth, Windows::UI::Xaml::Controls::TextBlock& outLabel)
    {
        StackPanel row;
        row.Orientation(Orientation::Horizontal);
        row.Spacing(5);
        row.VerticalAlignment(VerticalAlignment::Center);
        FontIcon icon;
        icon.Glyph(isFolder ? L"\uE8B7" : L"\uE8A5");
        icon.FontSize(13);
        icon.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        TextBlock label;
        label.FontSize(12.5 * m_uiScale);
        label.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        label.VerticalAlignment(VerticalAlignment::Center);
        label.TextTrimming(TextTrimming::CharacterEllipsis);
        const double available = std::max(50.0, m_sidebarWidth - 48.0 - static_cast<double>(depth) * 16.0);
        const std::wstring fitted = MiddleEllipsizeText(name, available, 12.5 * m_uiScale);
        label.Text(winrt::hstring(fitted));
        if (fitted != name) ToolTipService::SetToolTip(label, box_value(winrt::hstring(name)));
        row.Children().Append(icon);
        row.Children().Append(label);
        outLabel = label;
        return row;
    }

    void MainPage::InitFileTreeResize()
    {
        auto grip = SidebarResizeGrip();
        if (!grip) return;
        auto weak = get_weak();
        grip.PointerEntered([weak](IInspectable const&, PointerRoutedEventArgs const&)
        {
            auto self = weak.get();
            if (!self || self->m_immersiveFullscreen) return;
            self->UpdateSidebarResizeIndicator(true);
            if (auto core = Window::Current().CoreWindow())
                core.PointerCursor(CoreCursor(CoreCursorType::SizeWestEast, 0));
        });
        grip.PointerExited([weak](IInspectable const&, PointerRoutedEventArgs const&)
        {
            auto self = weak.get();
            if (!self || self->m_sidebarResizing) return;
            self->UpdateSidebarResizeIndicator(false);
            if (auto core = Window::Current().CoreWindow())
                core.PointerCursor(CoreCursor(CoreCursorType::Arrow, 0));
        });
        grip.PointerPressed([weak](IInspectable const& sender, PointerRoutedEventArgs const& e)
        {
            auto self = weak.get();
            auto element = sender.try_as<UIElement>();
            if (!self || !element || self->m_immersiveFullscreen) return;
            auto point = e.GetCurrentPoint(self->RootGrid());
            if (!point.Properties().IsLeftButtonPressed()) return;
            self->m_sidebarResizing = true;
            self->m_sidebarResizePointerId = e.Pointer().PointerId();
            self->m_sidebarResizeStartX = point.Position().X;
            self->m_sidebarResizeStartWidth = self->m_sidebarWidth;
            element.CapturePointer(e.Pointer());
            self->UpdateSidebarResizeIndicator(true);
            e.Handled(true);
        });
        grip.PointerMoved([weak](IInspectable const&, PointerRoutedEventArgs const& e)
        {
            auto self = weak.get();
            if (!self || !self->m_sidebarResizing) return;
            if (e.Pointer().PointerId() != self->m_sidebarResizePointerId) return;
            auto point = e.GetCurrentPoint(self->RootGrid());
            self->m_sidebarWidth = self->m_sidebarResizeStartWidth +
                (point.Position().X - self->m_sidebarResizeStartX);
            self->ApplySidebarLayout();
            e.Handled(true);
        });
        grip.PointerReleased([weak](IInspectable const& sender, PointerRoutedEventArgs const& e)
        {
            auto self = weak.get();
            if (!self || !self->m_sidebarResizing) return;
            auto element = sender.try_as<UIElement>();
            self->m_sidebarResizing = false;
            if (element) element.ReleasePointerCaptures();
            const double maxWidth = self->ComputeSidebarMaxWidth();
            const bool atWindowCap = maxWidth < 479.5 &&
                std::abs(self->m_sidebarWidth - maxWidth) < 0.5;
            if (!atWindowCap)
                asako::AppPreferences::SaveFileTreeWidth(self->m_sidebarWidth);
            self->ApplySidebarLayout();
            self->RefreshFileTreeLabels();
            self->UpdateSidebarResizeIndicator(false);
            if (auto core = Window::Current().CoreWindow())
                core.PointerCursor(CoreCursor(CoreCursorType::Arrow, 0));
            e.Handled(true);
        });
        grip.PointerCaptureLost([weak](IInspectable const&, PointerRoutedEventArgs const&)
        {
            auto self = weak.get();
            if (!self || !self->m_sidebarResizing) return;
            self->m_sidebarResizing = false;
            self->ApplySidebarLayout();
            self->RefreshFileTreeLabels();
            self->UpdateSidebarResizeIndicator(false);
        });
        grip.DoubleTapped([weak](IInspectable const&, DoubleTappedRoutedEventArgs const& e)
        {
            auto self = weak.get();
            if (!self || self->m_immersiveFullscreen) return;
            self->m_sidebarResizing = false;
            asako::AppPreferences::SaveFileTreeWidth(268.0);
            self->ApplySidebarLayout();
            self->RefreshFileTreeLabels();
            e.Handled(true);
        });
    }

    winrt::fire_and_forget MainPage::PickAndOpenFolderAsync()
    {
        auto lifetime = get_strong();
        try
        {
            FolderPicker picker;
            picker.SuggestedStartLocation(PickerLocationId::DocumentsLibrary);
            picker.FileTypeFilter().Append(L"*");
            if (auto folder = co_await picker.PickSingleFolderAsync())
            {
                SetSidebarOpen(true);
                LoadFolderIntoTreeAsync(folder);
            }
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"打开文件夹失败：" + ex.message());
        }
    }

    winrt::fire_and_forget MainPage::LoadFolderIntoTreeAsync(StorageFolder folder)
    {
        auto lifetime = get_strong();
        if (!folder) co_return;
        m_rootFolder = folder;
        SidebarFolderTitle().Text(folder.Name());
        m_treeSearchToken++;
        m_treeSearchResultCount = 0;
        if (auto search = FileTreeSearchBox()) search.Text(L"");
        if (auto results = FileTreeSearchResultsList()) results.Children().Clear();
        m_treeSearchRows.clear();
        FileTreeSearchResultsPanel().Visibility(Visibility::Collapsed);
        FileTreeView().Visibility(Visibility::Visible);
        FileTreeView().RootNodes().Clear();
        m_treeEntries.clear();

        try
        {
            auto items = co_await folder.GetItemsAsync();
            for (auto const& item : items)
            {
                bool isDir = item.IsOfType(StorageItemTypes::Folder);
                if (!isDir && !asako::DocumentTypes::IsSupportedExtension(item.Name().c_str()))
                    continue;
                muxc::TreeViewNode node;
                TextBlock label;
                const std::wstring name(item.Name().c_str());
                node.Content(BuildFileTreeRow(name, isDir, 0, label));
                if (isDir) node.HasUnrealizedChildren(true);
                FileTreeView().RootNodes().Append(node);
                m_treeEntries.push_back({ node, item, isDir, false, name, 0, label });
            }
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"读取目录失败：" + ex.message());
        }
    }

    winrt::fire_and_forget MainPage::ExpandTreeNodeAsync(size_t entryIndex)
    {
        auto lifetime = get_strong();
        if (entryIndex >= m_treeEntries.size()) co_return;
        auto& entry = m_treeEntries[entryIndex];
        if (!entry.isFolder || entry.loaded) co_return;

        auto folder = entry.item.try_as<StorageFolder>();
        auto parentNode = entry.node;
        const int childDepth = entry.depth + 1;
        entry.loaded = true;
        if (!folder) co_return;

        try
        {
            auto items = co_await folder.GetItemsAsync();
            for (auto const& item : items)
            {
            bool isDir = item.IsOfType(StorageItemTypes::Folder);
            if (!isDir && !asako::DocumentTypes::IsSupportedExtension(item.Name().c_str()))
                continue;
            muxc::TreeViewNode child;
            TextBlock label;
            const std::wstring childName(item.Name().c_str());
            child.Content(BuildFileTreeRow(childName, isDir, childDepth, label));
            if (isDir) child.HasUnrealizedChildren(true);
            parentNode.Children().Append(child);
            m_treeEntries.push_back({ child, item, isDir, false, childName, childDepth, label });
            }
            parentNode.HasUnrealizedChildren(false);
        }
        catch (...) {}
    }

    void MainPage::OnFileTreeSearchChanged(IInspectable const&, TextChangedEventArgs const&)
    {
        const uint64_t token = ++m_treeSearchToken;
        m_treeSearchResultCount = 0;
        if (auto results = FileTreeSearchResultsList()) results.Children().Clear();
        m_treeSearchRows.clear();
        std::wstring query;
        if (auto box = FileTreeSearchBox()) query = PrepareSearchQuery(box.Text().c_str());
        if (query.empty())
        {
            FileTreeView().Visibility(Visibility::Visible);
            FileTreeSearchResultsPanel().Visibility(Visibility::Collapsed);
            return;
        }
        FileTreeView().Visibility(Visibility::Collapsed);
        FileTreeSearchResultsPanel().Visibility(Visibility::Visible);
        RunFileTreeSearchAsync(query, token);
    }

    void MainPage::AppendTreeSearchResult(StorageFile file, std::wstring const& relative, uint64_t token)
    {
        if (!file || token != m_treeSearchToken) return;
        auto list = FileTreeSearchResultsList();
        if (!list) return;
        const std::wstring fileName(file.Name().c_str());
        std::wstring parent = relative;
        const size_t slash = parent.rfind(L'\\');
        if (slash != std::wstring::npos && slash > 0) parent.resize(slash);
        else parent.clear();
        if (parent.empty()) parent = L"当前文件夹";

        Grid rowGrid;
        rowGrid.HorizontalAlignment(HorizontalAlignment::Stretch);
        ColumnDefinition rc0; rc0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition rc1; rc1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        rowGrid.ColumnDefinitions().Append(rc0);
        rowGrid.ColumnDefinitions().Append(rc1);

        Button row;
        row.HorizontalAlignment(HorizontalAlignment::Stretch);
        row.HorizontalContentAlignment(HorizontalAlignment::Left);
        row.Background(asako::ThemeManager::Brush(Colors::Transparent()));
        row.BorderThickness(ThicknessHelper::FromUniformLength(0));
        row.Padding(ThicknessHelper::FromLengths(6, 5, 6, 5));
        row.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));

        StackPanel sp;
        sp.Spacing(2);
        TextBlock name;
        name.Text(winrt::hstring(fileName));
        name.FontSize(12.5 * m_uiScale);
        name.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        name.TextTrimming(TextTrimming::CharacterEllipsis);
        TextBlock pathText;
        pathText.Text(winrt::hstring(parent));
        pathText.FontSize(11 * m_uiScale);
        pathText.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        pathText.TextTrimming(TextTrimming::CharacterEllipsis);
        sp.Children().Append(name);
        sp.Children().Append(pathText);
        row.Content(sp);
        row.Click([this, file](IInspectable const&, RoutedEventArgs const&)
        {
            OpenFileAsync(file, IsKeyDown(VirtualKey::Control));
        });
        Grid::SetColumn(row, 0);
        rowGrid.Children().Append(row);

        Button plus;
        plus.Width(26);
        plus.Height(26);
        plus.MinWidth(0);
        plus.MinHeight(0);
        plus.Padding(ThicknessHelper::FromUniformLength(0));
        plus.Background(asako::ThemeManager::Brush(Colors::Transparent()));
        plus.BorderThickness(ThicknessHelper::FromUniformLength(0));
        plus.VerticalAlignment(VerticalAlignment::Center);
        FontIcon plusIcon;
        plusIcon.Glyph(L"\uE710");
        plusIcon.FontSize(12);
        plusIcon.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        plus.Content(plusIcon);
        ToolTipService::SetToolTip(plus, box_value(L"在新标签页打开（Ctrl+单击）"));
        plus.Click([this, file](IInspectable const&, RoutedEventArgs const&)
        {
            OpenFileAsync(file, true);
        });
        Grid::SetColumn(plus, 1);
        rowGrid.Children().Append(plus);
        list.Children().Append(rowGrid);
        m_treeSearchRows.push_back({ row, name, pathText, fileName, parent });
        ApplyTreeSearchRowLabels(m_treeSearchRows.back(), m_sidebarWidth, m_uiScale);
    }

    Windows::Foundation::IAsyncAction MainPage::SearchTreeFolderAsync(
        StorageFolder folder,
        std::wstring foldedQuery,
        std::wstring relative,
        uint64_t token)
    {
        auto lifetime = get_strong();
        if (!folder || token != m_treeSearchToken) co_return;
        try
        {
            auto items = co_await folder.GetItemsAsync();
            if (token != m_treeSearchToken) co_return;
            for (auto const& item : items)
            {
                if (token != m_treeSearchToken || m_treeSearchResultCount >= kMaxTreeSearchResults)
                {
                    co_return;
                }
                const std::wstring name(item.Name().c_str());
                const std::wstring path = relative.empty() ? name : relative + L"\\" + name;
                if (item.IsOfType(StorageItemTypes::Folder))
                {
                    if (auto sub = item.try_as<StorageFolder>())
                    {
                        co_await SearchTreeFolderAsync(sub, foldedQuery, path, token);
                    }
                }
                else if (asako::DocumentTypes::IsSupportedExtension(name.c_str()))
                {
                    if (ContainsFolded(path, foldedQuery) || ContainsFolded(name, foldedQuery))
                    {
                        if (auto file = item.try_as<StorageFile>())
                        {
                            AppendTreeSearchResult(file, path, token);
                            ++m_treeSearchResultCount;
                        }
                    }
                }
            }
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::RunFileTreeSearchAsync(std::wstring query, uint64_t token)
    {
        auto lifetime = get_strong();
        if (token != m_treeSearchToken) co_return;
        auto list = FileTreeSearchResultsList();
        if (!list) co_return;
        TextBlock searching;
        searching.Text(L"正在搜索…");
        searching.FontSize(12 * m_uiScale);
        searching.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        searching.Margin(ThicknessHelper::FromLengths(10, 8, 10, 6));
        list.Children().Append(searching);
        if (!m_rootFolder)
        {
            searching.Text(L"请先选择文件夹");
            co_return;
        }

        co_await SearchTreeFolderAsync(m_rootFolder, query, L"", token);
        if (token != m_treeSearchToken) co_return;
        uint32_t index = 0;
        if (list.Children().IndexOf(searching, index)) list.Children().RemoveAt(index);
        if (m_treeSearchResultCount == 0)
        {
            TextBlock empty;
            empty.Text(L"没有匹配的文件");
            empty.FontSize(12 * m_uiScale);
            empty.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            empty.TextWrapping(TextWrapping::Wrap);
            empty.Margin(ThicknessHelper::FromLengths(10, 8, 10, 6));
            list.Children().Append(empty);
        }
        else if (m_treeSearchResultCount >= kMaxTreeSearchResults)
        {
            TextBlock note;
            note.Text(L"结果较多，仅显示前 300 项，请输入更具体的关键词。");
            note.FontSize(11.5 * m_uiScale);
            note.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            note.TextWrapping(TextWrapping::Wrap);
            note.Margin(ThicknessHelper::FromLengths(10, 8, 10, 6));
            list.Children().Append(note);
        }
    }

    // ------------------------------------------------------------------------
    // Recents Persistence (LocalSettings + FutureAccessList)
    // ------------------------------------------------------------------------
    std::vector<RecentEntry> MainPage::LoadRecents() const
    {
        std::vector<RecentEntry> out;
        try
        {
            auto v = ApplicationData::Current().LocalSettings().Values().TryLookup(kRecentSettingKey);
            if (!v) return out;
            std::wstring raw(unbox_value<hstring>(v));
            size_t pos = 0;
            while (pos < raw.size())
            {
                size_t nl = raw.find(L'\n', pos);
                std::wstring_view line = (nl == std::wstring::npos) ? std::wstring_view(raw).substr(pos) : std::wstring_view(raw).substr(pos, nl - pos);
                auto cols = SplitTabs(line);
                if (cols.size() >= 4 && !cols[0].empty())
                {
                    out.push_back({ cols[0], cols[1], cols[2], cols[3] });
                }
                if (nl == std::wstring::npos) break;
                pos = nl + 1;
            }
        }
        catch (...) {}
        return out;
    }

    void MainPage::SaveRecents(std::vector<RecentEntry> const& recents) const
    {
        try
        {
            std::wstring packed;
            for (auto const& r : recents)
            {
                if (!packed.empty()) packed.push_back(L'\n');
                packed += SanitizeDelimited(r.token) + L"\t" + SanitizeDelimited(r.name) + L"\t" +
                    SanitizeDelimited(r.path) + L"\t" + SanitizeDelimited(r.kindLabel);
            }
            ApplicationData::Current().LocalSettings().Values().Insert(kRecentSettingKey, box_value(packed));
        }
        catch (...) {}
    }

    namespace
    {
        std::wstring TrimRenameText(std::wstring value);
        std::wstring RenameStem(std::wstring const& fileName, std::wstring const& ext);
        std::wstring ParentFolderPath(std::wstring const& path);
        bool SamePathIgnoreCase(std::wstring const& a, std::wstring const& b);
        std::wstring ValidateRenameStem(std::wstring const& stemValue, std::wstring const& ext);
    }

    winrt::fire_and_forget MainPage::RenameActiveTabAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s) co_return;
        if (s->imgEditing)
        {
            ShowToast(L"图片编辑过程中不能重命名源文件，请先完成或退出编辑");
            co_return;
        }
        if (s->kind == TabKind::PluginView || s->kind == TabKind::Home || !s->file || s->path.empty())
        {
            ShowToast(L"当前标签没有可重命名的本地文件");
            co_return;
        }

        StorageFile original = s->file;
        const std::wstring oldName(original.Name());
        const std::wstring oldPath(original.Path());
        const std::wstring ext(original.FileType());
        const std::wstring originalStem = RenameStem(oldName, ext);

        ContentDialog dlg;
        dlg.Title(box_value(L"重命名"));
        dlg.PrimaryButtonText(L"重命名");
        dlg.CloseButtonText(L"取消");
        dlg.DefaultButton(ContentDialogButton::Primary);
        dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);

        StackPanel body;
        body.Spacing(8);
        TextBlock where;
        where.Text(L"位置：" + ParentFolderPath(oldPath));
        where.FontSize(12);
        where.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        where.TextWrapping(TextWrapping::Wrap);
        body.Children().Append(where);
        TextBlock nameLabel;
        nameLabel.Text(L"新的文件名");
        nameLabel.FontSize(12.5);
        nameLabel.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        body.Children().Append(nameLabel);
        TextBox nameBox;
        nameBox.Text(winrt::hstring(originalStem));
        nameBox.PlaceholderText(L"输入新的名称");
        body.Children().Append(nameBox);
        TextBlock extHint;
        extHint.Text(ext.empty() ? L"此文件没有扩展名" : L"扩展名保持不变：" + ext);
        extHint.FontSize(12);
        extHint.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        body.Children().Append(extHint);
        TextBlock error;
        error.FontSize(12);
        error.TextWrapping(TextWrapping::Wrap);
        error.Foreground(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(0xE5484D)));
        error.Visibility(Visibility::Collapsed);
        body.Children().Append(error);
        TextBlock hint;
        hint.Text(L"重命名不会覆盖已有文件；按 F2 可再次重命名。标签、最近书架和图片缩放记忆会同步更新。");
        hint.FontSize(11.5);
        hint.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        hint.TextWrapping(TextWrapping::Wrap);
        body.Children().Append(hint);
        dlg.Content(body);

        dlg.PrimaryButtonClick([nameBox, error, ext](ContentDialog const&, ContentDialogButtonClickEventArgs const& args)
        {
            const auto message = ValidateRenameStem(std::wstring(nameBox.Text()), ext);
            if (!message.empty())
            {
                error.Text(message);
                error.Visibility(Visibility::Visible);
                args.Cancel(true);
                return;
            }
        });
        dlg.Opened([nameBox](ContentDialog const&, ContentDialogOpenedEventArgs const&)
        {
            try
            {
                nameBox.Focus(FocusState::Programmatic);
                nameBox.SelectAll();
            }
            catch (...) {}
        });

        ContentDialogResult result = ContentDialogResult::None;
        try
        {
            result = co_await dlg.ShowAsync();
        }
        catch (hresult_error const& ex)
        {
            ShowToast(hstring(L"无法打开重命名窗口：") + ex.message());
            co_return;
        }
        if (result != ContentDialogResult::Primary) co_return;

        const std::wstring stem = TrimRenameText(std::wstring(nameBox.Text()));
        const std::wstring validation = ValidateRenameStem(stem, ext);
        if (!validation.empty())
        {
            ShowToast(winrt::hstring(validation));
            co_return;
        }
        const std::wstring newName = stem + ext;
        if (newName == oldName) co_return;

        try
        {
            co_await original.RenameAsync(winrt::hstring(newName), NameCollisionOption::FailIfExists);
            std::wstring newPath = ParentFolderPath(oldPath);
            if (!newPath.empty()) newPath += L"\\";
            newPath += newName;
            StorageFile renamed = nullptr;
            try
            {
                renamed = co_await StorageFile::GetFileFromPathAsync(winrt::hstring(newPath));
            }
            catch (...)
            {
                renamed = original;
            }
            if (!renamed) renamed = original;

            // Move the PDF UWP sidecar entry to the new book key. Never
            // overwrite marks that already belong to the new path.
            if (s->kind == TabKind::Pdf)
            {
                auto notebookPath = std::wstring(ApplicationData::Current().LocalFolder().Path()) + L"\\annotations\\notebook.toml";
                auto oldMarks = asako::RustFfi::Instance().LoadAnnotationsJson(WideToUtf8Str(notebookPath), WideToUtf8Str(oldPath));
                auto newMarks = asako::RustFfi::Instance().LoadAnnotationsJson(WideToUtf8Str(notebookPath), WideToUtf8Str(newPath));
                if (oldMarks.first && newMarks.first && !oldMarks.second.empty() &&
                    (newMarks.second.empty() || newMarks.second == "[]"))
                {
                    asako::RustFfi::Instance().SaveAnnotationsJson(WideToUtf8Str(notebookPath), WideToUtf8Str(newPath), oldMarks.second);
                    asako::RustFfi::Instance().SaveAnnotationsJson(WideToUtf8Str(notebookPath), WideToUtf8Str(oldPath), "[]");
                }
            }

            asako::AppPreferences::RenamePictureZoomMemory(oldPath, newPath);
            RenameEbookAnnotations(oldPath, newPath);

            auto recents = LoadRecents();
            auto fal = StorageApplicationPermissions::FutureAccessList();
            bool recentChanged = false;
            for (auto& entry : recents)
            {
                if (!SamePathIgnoreCase(entry.path, oldPath)) continue;
                recentChanged = true;
                entry.name = newName;
                entry.path = newPath;
                try
                {
                    fal.Remove(entry.token);
                    entry.token = std::wstring(fal.Add(renamed, newName));
                }
                catch (...) {}
            }
            if (recentChanged) SaveRecents(recents);

            for (auto& [id, tab] : m_tabs)
            {
                (void)id;
                if (!tab || tab->path.empty() || !SamePathIgnoreCase(tab->path, oldPath)) continue;
                tab->file = renamed;
                tab->path = newPath;
                if (!tab->imgSvgSourcePath.empty()) tab->imgSvgSourcePath = newPath;
                if (!tab->imgIsGallery)
                {
                    tab->title = newName;
                    UpdateTabHeader(tab);
                }
                if (tab->kind == TabKind::Image && !tab->imgIsGallery)
                {
                    for (auto& folderFile : tab->imgFolderFiles)
                    {
                        if (folderFile && SamePathIgnoreCase(std::wstring(folderFile.Path()), oldPath)) folderFile = renamed;
                    }
                    if (tab->imgFilmstripPanel)
                    {
                        RebuildImageFilmstrip(tab);
                    }
                }
            }
            for (auto& [id, tab] : m_tabs)
            {
                (void)id;
                if (!tab || tab->kind != TabKind::Image || tab->imgIsGallery) continue;
                bool folderChanged = false;
                for (auto& folderFile : tab->imgFolderFiles)
                {
                    if (folderFile && SamePathIgnoreCase(std::wstring(folderFile.Path()), oldPath))
                    {
                        folderFile = renamed;
                        folderChanged = true;
                    }
                }
                if (folderChanged && tab->imgFilmstripPanel)
                {
                    RebuildImageFilmstrip(tab);
                }
            }

            ShowToast(L"已重命名为：" + winrt::hstring(newName));
        }
        catch (hresult_error const& ex)
        {
            std::wstring message = L"重命名失败：" + std::wstring(ex.message());
            if (ex.code() == HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS) || ex.code() == HRESULT_FROM_WIN32(ERROR_FILE_EXISTS))
                message = L"重命名失败：目标文件夹中已有同名文件，未覆盖。";
            else if (ex.code() == HRESULT_FROM_WIN32(ERROR_SHARING_VIOLATION))
                message = L"重命名失败：文件正在被占用，请关闭占用后重试。";
            ShowToast(winrt::hstring(message));
        }
        catch (...)
        {
            ShowToast(L"重命名失败：未知错误");
        }
    }

    namespace
    {
        std::wstring TrimRenameText(std::wstring value)
        {
            const auto first = value.find_first_not_of(L" \t\r\n");
            if (first == std::wstring::npos) return {};
            const auto last = value.find_last_not_of(L" \t\r\n");
            return value.substr(first, last - first + 1);
        }

        std::wstring RenameStem(std::wstring const& fileName, std::wstring const& ext)
        {
            if (!ext.empty() && fileName.size() > ext.size() &&
                _wcsicmp(fileName.c_str() + fileName.size() - ext.size(), ext.c_str()) == 0)
            {
                return fileName.substr(0, fileName.size() - ext.size());
            }
            return fileName;
        }

        std::wstring ParentFolderPath(std::wstring const& path)
        {
            const auto pos = path.find_last_of(L"\\/");
            return pos == std::wstring::npos ? std::wstring() : path.substr(0, pos);
        }

        bool SamePathIgnoreCase(std::wstring const& a, std::wstring const& b)
        {
            if (a.empty() || b.empty()) return false;
            return _wcsicmp(a.c_str(), b.c_str()) == 0;
        }

        std::wstring ValidateRenameStem(std::wstring const& stemValue, std::wstring const& ext)
        {
            const std::wstring stem = TrimRenameText(stemValue);
            if (stem.empty()) return L"名称不能为空。";
            if (stem == L"." || stem == L"..")
            {
                return L"名称不能只由点组成。";
            }
            if (stem.back() == L'.' || stem.back() == L' ')
            {
                return L"名称不能以句点或空格结尾。";
            }
            for (wchar_t ch : stem)
            {
                if (ch < 0x20 || std::wstring_view(L"<>:\"/\\|?*").find(ch) != std::wstring_view::npos)
                {
                    return L"名称不能包含 \\ / : * ? \" < > | 或控制字符。";
                }
            }
            if (stem.size() + ext.size() > 255)
            {
                return L"名称过长（完整文件名最多 255 个字符）。";
            }
            return {};
        }
    }

    winrt::fire_and_forget MainPage::SaveTabCopyAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->file || s->kind == TabKind::Home || s->kind == TabKind::PluginView)
        {
            ShowToast(L"当前标签页没有可另存的文件");
            co_return;
        }
        try
        {
            std::wstring fileName = !s->title.empty() ? s->title : std::wstring(s->file.Name());
            std::wstring ext = asako::DocumentTypes::LowerExt(fileName);
            if (ext.empty()) ext = asako::DocumentTypes::LowerExt(std::wstring(s->file.Name()));
            if (ext.empty())
            {
                ShowToast(L"无法确定当前文件格式，未另存副本");
                co_return;
            }

            FileSavePicker picker;
            std::wstring suggested = fileName;
            auto dot = suggested.find_last_of(L'.');
            if (dot != std::wstring::npos && dot > 0) suggested.resize(dot);
            suggested += L"-副本";
            picker.SuggestedFileName(winrt::hstring(suggested));
            picker.FileTypeChoices().Insert(L"当前格式",
                winrt::single_threaded_vector<hstring>({ hstring(L"." + ext) }));
            auto target = co_await picker.PickSaveFileAsync();
            if (!target) co_return;
            const auto targetKey = ToLowerWide(std::wstring(target.Path()));
            if (targetKey == ToLowerWide(s->path))
            {
                ShowToast(L"另存副本不能覆盖当前文件，请选择新的文件名");
                co_return;
            }
            for (auto const& entry : m_tabs)
            {
                auto const& other = entry.second;
                if (!other || other.get() == s.get() || other->path.empty()) continue;
                if (ToLowerWide(other->path) == targetKey)
                {
                    ShowToast(L"目标文件已在另一个标签页中打开，请先关闭该标签页再另存副本");
                    co_return;
                }
            }

            co_await s->file.CopyAndReplaceAsync(target);
            if (!target) co_return;
            auto info = asako::DocumentTypes::Classify(std::wstring(target.Name()));
            AddRecentFile(target, info);

            bool annotationsCopied = true;
            if (s->kind == TabKind::Pdf)
            {
                annotationsCopied = CopyPdfAnnotationsToPath(s, std::wstring(target.Path()));
            }
            if (annotationsCopied)
            {
                ShowToast(winrt::hstring(L"已另存副本：" + std::wstring(target.Name().c_str())));
            }
        }
        catch (hresult_error const& ex)
        {
            ShowToast(winrt::hstring(L"另存副本失败：" + std::wstring(ex.message().c_str())));
        }
        catch (...)
        {
            ShowToast(L"另存副本失败（未知错误）");
        }
    }

    void MainPage::AddRecentFile(StorageFile const& file, asako::FormatInfo const& info)
    {
        try
        {
            auto fal = StorageApplicationPermissions::FutureAccessList();
            std::wstring path(file.Path());
            auto list = LoadRecents();
            for (auto it = list.begin(); it != list.end(); )
            {
                if (it->path == path && !path.empty()) it = list.erase(it);
                else ++it;
            }
            hstring token = fal.Add(file, file.Name());
            list.insert(list.begin(), { std::wstring(token), std::wstring(file.Name()), path, std::wstring(info.categoryLabel) });
            if (list.size() > kMaxRecents) list.resize(kMaxRecents);
            SaveRecents(list);
        }
        catch (...) {}
    }

    void MainPage::RemoveRecentByToken(std::wstring const& token)
    {
        auto list = LoadRecents();
        list.erase(std::remove_if(list.begin(), list.end(), [&](RecentEntry const& r) { return r.token == token; }), list.end());
        SaveRecents(list);
        try { StorageApplicationPermissions::FutureAccessList().Remove(token); } catch (...) {}
    }

    winrt::fire_and_forget MainPage::OpenRecentAsync(RecentEntry entry)
    {
        auto lifetime = get_strong();
        try
        {
            auto file = co_await StorageApplicationPermissions::FutureAccessList().GetFileAsync(entry.token);
            if (file) OpenFileAsync(file);
        }
        catch (...)
        {
            RemoveRecentByToken(entry.token);
            RefreshActiveViewsTheme();
            ShowToast(L"原文件已移动或无法访问，已从最近书架移除");
        }
    }

    void MainPage::OnHomeNavClick(IInspectable const&, RoutedEventArgs const&)
    {
        for (auto const& [id, s] : m_tabs)
        {
            if (s->kind == TabKind::Home)
            {
                SelectTab(id);
                return;
            }
        }
        auto home = CreateTab(TabKind::Home, L"书桌主页", L"\uE80F");
        home->view = BuildHomeView();
        SelectTab(home->id);
    }

    void MainPage::OnToggleTreeClick(IInspectable const&, RoutedEventArgs const&)
    {
        SetSidebarOpen(!m_sidebarOpen);
        if (m_sidebarOpen && !m_rootFolder)
        {
            PickAndOpenFolderAsync();
        }
    }

    void MainPage::OnOpenFileClick(IInspectable const&, RoutedEventArgs const&)
    {
        PickAndOpenFileAsync();
    }

    void MainPage::OnOpenFolderClick(IInspectable const&, RoutedEventArgs const&)
    {
        PickAndOpenFolderAsync();
    }

    void MainPage::OnRefreshTreeClick(IInspectable const&, RoutedEventArgs const&)
    {
        if (m_rootFolder) LoadFolderIntoTreeAsync(m_rootFolder);
    }

    void MainPage::OnSettingsClick(IInspectable const&, RoutedEventArgs const&)
    {
        ShowSettingsDialogAsync();
    }

    void MainPage::OnAddTabClick(muxc::TabView const&, IInspectable const&)
    {
        auto home = CreateTab(TabKind::Home, L"书桌主页", L"\uE80F");
        home->view = BuildHomeView();
        SelectTab(home->id);
    }

    void MainPage::OnTabCloseRequested(muxc::TabView const&, muxc::TabViewTabCloseRequestedEventArgs const& args)
    {
        if (args.Tab() && args.Tab().Tag())
        {
            CloseTab(unbox_value<uint64_t>(args.Tab().Tag()));
        }
    }

    void MainPage::OnTabSelectionChanged(IInspectable const&, SelectionChangedEventArgs const&)
    {
        if (m_suppressSelectionChange) return;
        if (auto item = MainTabView().SelectedItem().try_as<muxc::TabViewItem>())
        {
            if (item.Tag()) SelectTab(unbox_value<uint64_t>(item.Tag()));
        }
    }

    void MainPage::OnFileTreeExpanding(muxc::TreeView const&, muxc::TreeViewExpandingEventArgs const& args)
    {
        for (size_t i = 0; i < m_treeEntries.size(); ++i)
        {
            if (m_treeEntries[i].node == args.Node())
            {
                ExpandTreeNodeAsync(i);
                break;
            }
        }
    }

    void MainPage::OnFileTreeItemInvoked(muxc::TreeView const&, muxc::TreeViewItemInvokedEventArgs const& args)
    {
        auto invoked = args.InvokedItem().try_as<muxc::TreeViewNode>();
        if (!invoked) return;
        for (auto const& e : m_treeEntries)
        {
            if (e.node == invoked && !e.isFolder)
            {
                if (auto file = e.item.try_as<StorageFile>())
                {
                    OpenFileAsync(file);
                }
                break;
            }
        }
    }

    void MainPage::OnPageDragOver(IInspectable const&, DragEventArgs const& e)
    {
        if (e.DataView().Contains(StandardDataFormats::StorageItems()))
        {
            e.AcceptedOperation(DataPackageOperation::Copy);
            e.DragUIOverride().Caption(L"用 AsakoView UWP 打开");
        }
    }

    void MainPage::OnPageDrop(IInspectable const&, DragEventArgs const& e)
    {
        auto defer = e.GetDeferral();
        HandleDropAsync(e, defer);
    }

    winrt::fire_and_forget MainPage::HandleDropAsync(DragEventArgs e, DragOperationDeferral defer)
    {
        auto lifetime = get_strong();
        try
        {
            if (e.DataView().Contains(StandardDataFormats::StorageItems()))
            {
                auto items = co_await e.DataView().GetStorageItemsAsync();
                for (auto const& item : items)
                {
                    if (auto f = item.try_as<StorageFile>())
                    {
                        OpenFileAsync(f);
                    }
                    else if (auto dir = item.try_as<StorageFolder>())
                    {
                        SetSidebarOpen(true);
                        LoadFolderIntoTreeAsync(dir);
                    }
                }
            }
        }
        catch (...) {}
        defer.Complete();
    }

    void MainPage::OnPageKeyDown(IInspectable const&, KeyRoutedEventArgs const& e)
    {
        const bool ctrl = IsKeyDown(VirtualKey::Control);
        const bool shift = IsKeyDown(VirtualKey::Shift);
        const bool alt = IsKeyDown(VirtualKey::Menu);
        auto key = e.Key();

        if (ctrl && !shift && key == VirtualKey::T)
        {
            auto home = CreateTab(TabKind::Home, L"书桌主页", L"\uE80F");
            home->view = BuildHomeView();
            SelectTab(home->id);
            e.Handled(true);
        }
        else if (ctrl && !shift && key == VirtualKey::O)
        {
            PickAndOpenFileAsync();
            e.Handled(true);
        }
        else if (ctrl && shift && key == VirtualKey::O)
        {
            PickAndOpenFolderAsync();
            e.Handled(true);
        }
        else if (ctrl && !shift && key == VirtualKey::W)
        {
            if (m_activeTabId != 0) CloseTab(m_activeTabId);
            e.Handled(true);
        }
        else if (ctrl && shift && key == VirtualKey::E)
        {
            OnToggleTreeClick(nullptr, nullptr);
            e.Handled(true);
        }
        else if (ctrl && !shift && key == VirtualKey::E)
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Image)
            {
                if (s->imgEditing)
                {
                    if (s->imgEditWebView) RequestImageEditorAction(s, L"exitEdit");
                    else ExitImageEditingAsync(s);
                }
                else if (IsSvgImageSession(s))
                {
                    ToggleSvgSourceMode(s);
                }
                else if (s->file)
                {
                    s->imgViewerSource = s->imgControl ? s->imgControl.Source() : nullptr;
                    s->imgViewerInfo = s->imgInfoText ? std::wstring(s->imgInfoText.Text()) : L"";
                    s->imgEditing = true;
                    s->imgEditDirty = false;
                    s->imgEditExporting = false;
                    s->imgEditOpsJson = L"[]";
                    s->view = BuildImageView(s);
                    if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
                }
                e.Handled(true);
            }
            else if (auto s = GetActiveSession(); s && s->kind == TabKind::Text && (s->isMarkdown || s->isCode || s->isDelimited))
            {
                if (s->isDelimited && !s->isSourceMode && s->tableWebView)
                {
                    RequestTableEditorAction(s, L"toggleSource");
                }
                else
                {
                    if (s->isSourceMode && s->textEditorBox) s->textContent = s->textEditorBox.Text();
                    s->isSourceMode = !s->isSourceMode;
                    RefreshTextViewMode(s);
                }
                e.Handled(true);
            }
        }
        else if (ctrl && key == VirtualKey::S)
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Text)
            {
                if (s->tableWebView) RequestTableEditorSave(s, shift);
                else SaveTextSessionAsync(s, shift);
                e.Handled(true);
            }
            else if (auto s = GetActiveSession(); s && (s->kind == TabKind::Word || s->kind == TabKind::Workbook) && s->officeEditing)
            {
                if (s->tableWebView) RequestTableEditorSave(s, shift || s->officeSigned);
                else SaveOfficeSessionAsync(s, shift || s->officeSigned);
                e.Handled(true);
            }
            else if (auto s = GetActiveSession(); s && s->kind == TabKind::Image && s->imgEditing)
            {
                RequestImageEditorExport(s);
                e.Handled(true);
            }
            else if (shift)
            {
                if (auto s = GetActiveSession(); s && s->file)
                {
                    SaveTabCopyAsync(s);
                    e.Handled(true);
                }
            }
        }
        else if (ctrl && !shift && key == VirtualKey::F)
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Ebook && s->ebookSearchBox)
            {
                s->ebookSearchBox.Focus(FocusState::Programmatic);
                s->ebookSearchBox.SelectAll();
                e.Handled(true);
            }
            else if (auto s = GetActiveSession(); s && (s->kind == TabKind::Pdf || s->kind == TabKind::Word || s->kind == TabKind::Workbook || s->kind == TabKind::Text) && s->pdfSearchBox)
            {
                s->pdfSearchBox.Focus(FocusState::Programmatic);
                s->pdfSearchBox.SelectAll();
                e.Handled(true);
            }
            else if (auto s = GetActiveSession(); s && s->kind == TabKind::Text)
            {
                if (s->textWebMode)
                {
                    ShowToast(L"网页预览模式请先切回原生视图再使用页内查找");
                }
                else if (s->isDelimited && !s->isSourceMode && s->tableWebView)
                {
                    ShowToast(L"请先切换到源码模式（Ctrl+E）再使用页内查找");
                    e.Handled(true);
                }
                else if (s->textSearchBox)
                {
                    if (s->textFindBar) s->textFindBar.Visibility(Visibility::Visible);
                    s->textSearchBox.Focus(FocusState::Programmatic);
                    s->textSearchBox.SelectAll();
                    e.Handled(true);
                }
            }
        }
        else if (!ctrl && key == VirtualKey::F3)
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Ebook && !s->ebookSearchHits.empty())
            {
                int n = static_cast<int>(s->ebookSearchHits.size());
                int next = shift
                    ? ((s->ebookSearchHitIndex <= 0 ? n : s->ebookSearchHitIndex) - 1) % n
                    : (s->ebookSearchHitIndex + 1) % n;
                JumpToEbookSearchHit(s, next);
                e.Handled(true);
            }
            else if (auto s = GetActiveSession(); s && s->kind == TabKind::Pdf && !s->pdfSearchHits.empty())
            {
                int n = static_cast<int>(s->pdfSearchHits.size());
                int next = shift
                    ? ((s->pdfSearchHitIndex <= 0 ? n : s->pdfSearchHitIndex) - 1) % n
                    : (s->pdfSearchHitIndex + 1) % n;
                JumpToPdfSearchHit(s, next);
                e.Handled(true);
            }
            else if (auto s = GetActiveSession(); s && s->kind == TabKind::Text && !s->textWebMode)
            {
                if (s->textSearchHits.empty())
                {
                    if (!s->textSearchQuery.empty()) RunTextSearch(s, s->textSearchQuery, true);
                }
                else
                {
                    int n = static_cast<int>(s->textSearchHits.size());
                    int next = shift
                        ? ((s->textSearchHitIndex <= 0 ? n : s->textSearchHitIndex) - 1) % n
                        : (s->textSearchHitIndex + 1) % n;
                    JumpToTextSearchHit(s, next);
                }
                e.Handled(true);
            }
        }
        else if (ctrl && !shift && key == VirtualKey::C)
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Pdf && s->pdfSelStart >= 0)
            {
                CopyPdfSelection(s);
                e.Handled(true);
            }
        }
        else if (ctrl && !shift && !alt && (key == VirtualKey::B || key == VirtualKey::I))
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Text && s->isMarkdown &&
                s->isSourceMode && !s->textWebMode && s->textEditorBox)
            {
                ApplyMarkdownFormat(s, key == VirtualKey::B ? L"bold" : L"italic");
                e.Handled(true);
            }
        }
        else if (ctrl && !shift && key == VirtualKey::G)
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Ebook)
            {
                ShowEbookPageInput(s, true);
                e.Handled(true);
            }
        }
        else if (ctrl && !shift && !alt && key == VirtualKey::Z)
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Ebook)
            {
                auto focused = FocusManager::GetFocusedElement(XamlRoot());
                if (!(focused && focused.try_as<TextBox>()))
                {
                    UndoEbookAnnotation(s);
                    e.Handled(true);
                }
            }
        }
        else if (ctrl && !shift && !alt && key == VirtualKey::Y)
        {
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Ebook)
            {
                auto focused = FocusManager::GetFocusedElement(XamlRoot());
                if (!(focused && focused.try_as<TextBox>()))
                {
                    RedoEbookAnnotation(s);
                    e.Handled(true);
                }
            }
        }
        else if (ctrl && shift && key == VirtualKey::F11)
        {
            ToggleImmersiveFullscreen();
            e.Handled(true);
        }
        else if (!ctrl && !shift && key == VirtualKey::Escape)
        {
            // 1.13.2: a held Esc must never stack actions or cancel a prompt.
            const auto status = e.KeyStatus();
            if (status.WasKeyDown || status.RepeatCount > 1 || m_escapeConfirmOpen)
            {
                e.Handled(true);
                return;
            }
            auto s = GetActiveSession();
            if (s && s->kind == TabKind::Pdf && s->pdfSelStart >= 0)
            {
                s->pdfSelPage = -1;
                s->pdfSelStart = -1;
                s->pdfSelEnd = -1;
                s->pdfSelDragging = false;
                UpdatePdfOverlays(s);
                e.Handled(true);
                return;
            }
            if (s && s->kind == TabKind::Text && s->textFindBar && s->textFindBar.Visibility() == Visibility::Visible)
            {
                ClearTextSearch(s);
                e.Handled(true);
                return;
            }
            // A focused page arbitrates its own Esc and forwards only a clean one.
            if (IsWebViewFocusedForSession(s))
            {
                e.Handled(true);
                return;
            }
            if (!TryHandleEscapeBlockingState(s)) ExecuteEscapePolicy();
            e.Handled(true);
        }
        else if (alt && !ctrl && (key == VirtualKey::Left || key == VirtualKey::Right))
        {
            auto focused = FocusManager::GetFocusedElement(XamlRoot());
            if (focused && focused.try_as<TextBox>()) return;
            if (auto s = GetActiveSession(); s && s->kind == TabKind::Pdf)
            {
                if (key == VirtualKey::Left) GoBackPdfHistory(s);
                else GoForwardPdfHistory(s);
                e.Handled(true);
            }
        }
        else if (alt && !ctrl && key == VirtualKey::Z)
        {
            const bool wrap = !asako::AppPreferences::SourceWordWrap();
            asako::AppPreferences::SaveSourceWordWrap(wrap);
            for (auto& [id, tab] : m_tabs)
            {
            if (tab && tab->kind == TabKind::Text && tab->textEditorBox)
            {
                tab->textEditorBox.TextWrapping(wrap ? TextWrapping::Wrap : TextWrapping::NoWrap);
                tab->textEditorBox.MaxWidth(wrap ? 840.0 : 1.0e9);
            }
            }
            ShowToast(wrap ? L"源代码已开启自动换行" : L"源代码已关闭自动换行");
            e.Handled(true);
        }
        else if (ctrl && static_cast<int>(key) == 188) // VK_OEM_COMMA
        {
            ShowSettingsDialogAsync();
            e.Handled(true);
        }
        else if (ctrl && alt && (static_cast<int>(key) == 187 || key == VirtualKey::Add)) // Ctrl+Alt+=
        {
            m_fonts.contentFontSize = std::min(28.0, m_fonts.contentFontSize + 1.0);
            asako::FontManager::SaveContentFontSize(m_fonts.contentFontSize);
            RefreshActiveViewsTheme();
            ShowToast(L"正文阅读字号：" + winrt::to_hstring(static_cast<int>(std::round(m_fonts.contentFontSize))) + L" px");
            e.Handled(true);
        }
        else if (ctrl && alt && (static_cast<int>(key) == 189 || key == VirtualKey::Subtract)) // Ctrl+Alt+-
        {
            m_fonts.contentFontSize = std::max(12.0, m_fonts.contentFontSize - 1.0);
            asako::FontManager::SaveContentFontSize(m_fonts.contentFontSize);
            RefreshActiveViewsTheme();
            ShowToast(L"正文阅读字号：" + winrt::to_hstring(static_cast<int>(std::round(m_fonts.contentFontSize))) + L" px");
            e.Handled(true);
        }
        else if (ctrl && alt && key == VirtualKey::Number0) // Ctrl+Alt+0
        {
            m_fonts.contentFontSize = 16.0;
            asako::FontManager::SaveContentFontSize(m_fonts.contentFontSize);
            RefreshActiveViewsTheme();
            ShowToast(L"正文阅读字号已重置为 16 px");
            e.Handled(true);
        }
        else if (ctrl && (static_cast<int>(key) == 187 || key == VirtualKey::Add)) // Ctrl+= / Ctrl++
        {
            if (auto s = GetActiveSession())
            {
                if (s->kind == TabKind::Pdf)
                {
                    if (s->pdfZoomMode >= 0) { s->pdfZoom = EffectivePdfZoom(s); s->pdfZoomMode = -1; }
                    s->pdfZoom = std::min(4.0, s->pdfZoom * 1.18);
                    RenderPdfSessionAsync(s);
                    RecordPdfManualZoom(s);
                    e.Handled(true);
                }
                else if (s->kind == TabKind::Image && !s->imgEditing)
                {
                    if (s->imgZoomMode >= 0) { s->imgZoom = ComputeImageDisplayScale(s); s->imgZoomMode = -1; }
                    s->imgZoom = std::min(8.0, s->imgZoom * 1.2);
                    UpdateImageLayout(s);
                    RecordImageManualZoom(s);
                    e.Handled(true);
                }
            }
        }
        else if (ctrl && (static_cast<int>(key) == 189 || key == VirtualKey::Subtract)) // Ctrl+-
        {
            if (auto s = GetActiveSession())
            {
                if (s->kind == TabKind::Pdf)
                {
                    if (s->pdfZoomMode >= 0) { s->pdfZoom = EffectivePdfZoom(s); s->pdfZoomMode = -1; }
                    s->pdfZoom = std::max(0.25, s->pdfZoom * 0.85);
                    RenderPdfSessionAsync(s);
                    RecordPdfManualZoom(s);
                    e.Handled(true);
                }
                else if (s->kind == TabKind::Image && !s->imgEditing)
                {
                    if (s->imgZoomMode >= 0) { s->imgZoom = ComputeImageDisplayScale(s); s->imgZoomMode = -1; }
                    s->imgZoom = std::max(0.05, s->imgZoom * 0.85);
                    UpdateImageLayout(s);
                    RecordImageManualZoom(s);
                    e.Handled(true);
                }
            }
        }
        else if (ctrl && key == VirtualKey::Number0)
        {
            if (auto s = GetActiveSession())
            {
                if (s->kind == TabKind::Pdf) { ChoosePdfZoomMode(s, 0); e.Handled(true); }
                else if (s->kind == TabKind::Image && !s->imgEditing)
                {
                    ChooseImageZoomMode(s, 0);
                    e.Handled(true);
                }
            }
        }
        else if (ctrl && (key == VirtualKey::Number1 || key == VirtualKey::Number2))
        {
            if (auto s = GetActiveSession())
            {
                if (s->kind == TabKind::Pdf)
                {
                    ChoosePdfZoomMode(s, key == VirtualKey::Number1 ? 1 : 2);
                    e.Handled(true);
                }
                else if (s->kind == TabKind::Image && !s->imgEditing)
                {
                    ChooseImageZoomMode(s, key == VirtualKey::Number1 ? 1 : 2);
                    e.Handled(true);
                }
            }
        }
        else if (!ctrl && !alt && key == VirtualKey::F2)
        {
            auto focused = FocusManager::GetFocusedElement(XamlRoot());
            if (focused && focused.try_as<TextBox>()) return;
            if (auto s = GetActiveSession())
            {
                RenameActiveTabAsync(s);
                e.Handled(true);
            }
        }
        else if (!ctrl && (key == VirtualKey::Left || key == VirtualKey::Right))
        {
            auto focused = FocusManager::GetFocusedElement(XamlRoot());
            if (focused && focused.try_as<TextBox>()) return;
            if (auto s = GetActiveSession())
            {
                int delta = (key == VirtualKey::Right) ? 1 : -1;
                if (s->kind == TabKind::Pdf)
                {
                    int step = s->pdfDoublePage ? 2 : 1;
                    int next = std::clamp(s->pdfPageIndex + delta * step, 0, std::max(0, s->pdfPageCount - 1));
                    if (next != s->pdfPageIndex) NavigatePdfToPage(s, next);
                    e.Handled(true);
                }
                else if (s->kind == TabKind::Image)
                {
                    NavigateImageOffset(s, delta);
                    e.Handled(true);
                }
            }
        }
    }
}
