#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"
#include "Core/ImageFormats.h"
#include <ctime>
#include <iomanip>
#include <regex>

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        asako::ImageBackgroundAppearance ResolveImageBackground(std::shared_ptr<TabSession> const& s)
        {
            if (!s) return asako::ImageBackgroundAppearanceFor(asako::ImageBackgroundChoice::Transparent);
            if (!s->imgBackgroundPaperId.empty())
            {
                bool found = false;
                uint32_t rgb = 0;
                for (const auto& info : asako::AppPreferences::AllPaperPresets())
                {
                    if (info.id == s->imgBackgroundPaperId)
                    {
                        found = true;
                        rgb = info.paperRgb;
                        break;
                    }
                }
                return asako::ImageBackgroundAppearanceForPaperPreset(found, rgb);
            }
            return asako::ImageBackgroundAppearanceFor(s->imgBackground);
        }

        std::wstring FormatMetadataNumber(double value, int precision = 4)
        {
            if (!std::isfinite(value)) return {};
            std::wostringstream out;
            out.setf(std::ios::fixed);
            out.precision(precision);
            out << value;
            return out.str();
        }

        std::wstring FormatMetadataValue(Windows::Foundation::IInspectable const& value)
        {
            if (!value) return {};
            auto property = value.try_as<Windows::Foundation::IPropertyValue>();
            if (!property) return {};
            using Windows::Foundation::PropertyType;
            switch (property.Type())
            {
            case PropertyType::String:
                return std::wstring(property.GetString());
            case PropertyType::UInt32:
                return std::to_wstring(property.GetUInt32());
            case PropertyType::Int32:
                return std::to_wstring(property.GetInt32());
            case PropertyType::UInt64:
                return std::to_wstring(property.GetUInt64());
            case PropertyType::Int64:
                return std::to_wstring(property.GetInt64());
            case PropertyType::Double:
                return FormatMetadataNumber(property.GetDouble());
            case PropertyType::Single:
                return FormatMetadataNumber(property.GetSingle());
            case PropertyType::Boolean:
                return property.GetBoolean() ? L"是" : L"否";
            case PropertyType::DateTime:
            {
                const std::time_t value = winrt::clock::to_time_t(property.GetDateTime());
                std::tm local{};
                if (localtime_s(&local, &value) != 0) return {};
                std::wostringstream out;
                out << std::put_time(&local, L"%Y-%m-%d %H:%M");
                return out.str();
            }
            default:
                return {};
            }
        }

        bool TryMetadataDouble(
            Windows::Foundation::Collections::IMap<hstring, Windows::Foundation::IInspectable> const& props,
            wchar_t const* key, double& result)
        {
            auto value = props.TryLookup(key);
            if (!value) return false;
            auto property = value.try_as<Windows::Foundation::IPropertyValue>();
            if (!property) return false;
            using Windows::Foundation::PropertyType;
            switch (property.Type())
            {
            case PropertyType::Double:
                result = property.GetDouble();
                return std::isfinite(result);
            case PropertyType::Single:
                result = static_cast<double>(property.GetSingle());
                return std::isfinite(result);
            case PropertyType::UInt32:
                result = static_cast<double>(property.GetUInt32());
                return true;
            case PropertyType::Int32:
                result = static_cast<double>(property.GetInt32());
                return true;
            case PropertyType::UInt64:
                result = static_cast<double>(property.GetUInt64());
                return true;
            case PropertyType::Int64:
                result = static_cast<double>(property.GetInt64());
                return true;
            default:
                return false;
            }
        }

        std::wstring MetadataText(
            Windows::Foundation::Collections::IMap<hstring, Windows::Foundation::IInspectable> const& props,
            wchar_t const* key)
        {
            auto value = props.TryLookup(key);
            return value ? FormatMetadataValue(value) : std::wstring();
        }

        std::wstring DescribeHresult(hresult_error const& error)
        {
            wchar_t code[24]{};
            swprintf_s(code, L"0x%08X", static_cast<unsigned int>(error.code()));
            return std::wstring(error.message()) + L" (" + code + L")";
        }

        std::wstring RedactDiagnosticPaths(std::wstring text)
        {
            try
            {
                static const std::wregex pathPattern(LR"([A-Za-z]:\\[^\r\n]*)");
                return std::regex_replace(text, pathPattern, L"<本地路径已隐藏>");
            }
            catch (...)
            {
                return text;
            }
        }
    }

    // ------------------------------------------------------------------------
    // Image Viewer View
    // ------------------------------------------------------------------------
    WriteableBitmap MainPage::MakeCheckerboardBitmap(bool dark)
    {
        constexpr int kSize = 64;
        constexpr int kTile = 16;
        WriteableBitmap wb(kSize, kSize);
        auto access = wb.PixelBuffer().as<::Windows::Storage::Streams::IBufferByteAccess>();
        byte* dst = nullptr;
        check_hresult(access->Buffer(&dst));

        const uint8_t c1 = dark ? 44 : 232;
        const uint8_t c2 = dark ? 62 : 204;
        for (int y = 0; y < kSize; ++y)
        {
            for (int x = 0; x < kSize; ++x)
            {
                bool alt = (((x / kTile) + (y / kTile)) & 1) != 0;
                uint8_t v = alt ? c2 : c1;
                byte* p = dst + (y * kSize + x) * 4;
                p[0] = v; p[1] = v; p[2] = v; p[3] = 255;
            }
        }
        wb.Invalidate();
        return wb;
    }

    void MainPage::RefreshImageBackgroundAppearance(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->imgCanvasBg) return;
        const auto background = ResolveImageBackground(s);
        if (background.kind == asako::ImageBackgroundKind::Checker)
        {
            ImageBrush bgBrush;
            bgBrush.ImageSource(MakeCheckerboardBitmap(background.darkChecker));
            bgBrush.Stretch(Stretch::UniformToFill);
            s->imgCanvasBg.Background(bgBrush);
        }
        else if (background.kind == asako::ImageBackgroundKind::Theme)
        {
            s->imgCanvasBg.Background(asako::ThemeManager::Brush(m_palette.canvas));
        }
        else
        {
            s->imgCanvasBg.Background(asako::ThemeManager::Brush(
                asako::ThemeManager::ColorFromHex(background.rgb)));
        }
    }

    bool MainPage::IsSvgImageSession(std::shared_ptr<TabSession> const& s) const
    {
        if (!s || s->kind != TabKind::Image || s->imgIsGallery || !s->file) return false;
        const std::wstring ext = asako::DocumentTypes::LowerExt(s->path.empty() ? s->title : s->path);
        return ext == L"svg";
    }

    void MainPage::ApplySvgSourceMode(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        const bool svg = IsSvgImageSession(s);
        const bool source = svg && s->imgSvgSourceMode;
        if (s->imgSvgSourceButton)
        {
            s->imgSvgSourceButton.Visibility(svg ? Visibility::Visible : Visibility::Collapsed);
        }
        if (s->imgSvgSourcePanel)
        {
            s->imgSvgSourcePanel.Visibility(source ? Visibility::Visible : Visibility::Collapsed);
        }
        if (s->imgScroller)
        {
            s->imgScroller.Visibility(source ? Visibility::Collapsed : Visibility::Visible);
        }
        if (!source && s->imgControl) UpdateImageLayout(s);
    }

    void MainPage::ToggleSvgSourceMode(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !IsSvgImageSession(s) || !s->imgSvgSourcePanel) return;
        const bool toSource = !s->imgSvgSourceMode;
        if (toSource && s->imgScroller)
        {
            s->imgSvgPreviewHorizontalOffset = s->imgScroller.HorizontalOffset();
            s->imgSvgPreviewVerticalOffset = s->imgScroller.VerticalOffset();
        }
        s->imgSvgSourceMode = toSource;
        if (s->imgSvgSourceMode && s->imgSvgSourceView)
        {
            if (!s->imgSvgSourceText.empty())
                s->imgSvgSourceView.Text(winrt::hstring(s->imgSvgSourceText));
            else
                s->imgSvgSourceView.Text(L"正在读取 SVG 源码…");
        }
        ApplySvgSourceMode(s);
        if (!toSource && s->imgScroller)
        {
            auto scroller = s->imgScroller;
            const double horizontal = s->imgSvgPreviewHorizontalOffset;
            const double vertical = s->imgSvgPreviewVerticalOffset;
            try
            {
                Dispatcher().RunAsync(CoreDispatcherPriority::Low,
                    [scroller, horizontal, vertical]()
                    {
                        try
                        {
                            if (scroller.Visibility() != Visibility::Visible) return;
                            scroller.UpdateLayout();
                            scroller.ChangeView(horizontal, vertical, nullptr, true);
                        }
                        catch (...) {}
                    });
            }
            catch (...) {}
        }
        if (s->imgSvgSourceMode && s->imgSvgSourceText.empty()) LoadSvgSourceTextAsync(s);
    }

    winrt::fire_and_forget MainPage::LoadSvgSourceTextAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->file) co_return;
        const uint64_t token = ++s->imgSvgSourceToken;
        auto dispatcher = Dispatcher();
        std::vector<uint8_t> bytes;
        bool readOk = false;
        try
        {
            auto buf = co_await FileIO::ReadBufferAsync(s->file);
            bytes.resize(buf.Length());
            if (!bytes.empty())
            {
                auto reader = DataReader::FromBuffer(buf);
                reader.ReadBytes(bytes);
            }
            readOk = true;
        }
        catch (...) {}
        if (!readOk)
        {
            if (m_tabs.find(s->id) != m_tabs.end() && s->imgSvgSourceToken == token && s->imgSvgSourceView)
                s->imgSvgSourceView.Text(L"无法读取 SVG 源码");
            co_return;
        }
        co_await winrt::resume_background();
        std::wstring text;
        bool decodeOk = false;
        try
        {
            auto decoded = asako::TextEncoding::Decode(bytes);
            text = std::move(decoded.content);
            decodeOk = true;
        }
        catch (...) {}
        co_await winrt::resume_foreground(dispatcher);
        if (m_tabs.find(s->id) == m_tabs.end() || s->imgSvgSourceToken != token) co_return;
        if (!decodeOk)
        {
            if (s->imgSvgSourceView) s->imgSvgSourceView.Text(L"无法解码 SVG 源码");
            co_return;
        }
        s->imgSvgSourceText = std::move(text);
        if (s->imgSvgSourceView) s->imgSvgSourceView.Text(winrt::hstring(s->imgSvgSourceText));
    }

    FrameworkElement MainPage::BuildImageView(std::shared_ptr<TabSession> const& s)
    {
        s->imgSvgSourcePanel = nullptr;
        s->imgSvgSourceView = nullptr;
        s->imgSvgSourceButton = nullptr;
        s->imgBoundaryHint = nullptr;
        s->imgBoundaryHintText = nullptr;
        s->imgBoundaryHintToken++;
        s->imgInspectHasReturn = false;
        s->topBarFoldButton = nullptr;
        s->topPagePrevButton = nullptr;
        s->topPageButton = nullptr;
        s->topPageText = nullptr;
        s->topPageInput = nullptr;
        s->topPageNextButton = nullptr;
        if (!s->imgFilmstripInitialized)
        {
            s->imgFilmstripVisible = asako::AppPreferences::ImageFilmstripOpen();
            s->imgFilmstripInitialized = true;
        }
        s->immersiveTopBars.clear();
        s->immersiveBottomBars.clear();
        s->hostHidTopBars = false;
        s->hostHidBottomBars = false;
        if (s->imgSvgSourcePath != s->path)
        {
            s->imgSvgSourceMode = false;
            s->imgSvgSourceToken++;
            s->imgSvgSourceText.clear();
            s->imgSvgSourcePath = s->path;
        }
        if (s->imgEditing) return BuildImageEditorView(s);

        Grid layout;
        RowDefinition r0; r0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r1; r1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        RowDefinition r2; r2.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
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
        auto prevBtn = MakeToolbarButton(L"\uE76B", L"上一张", L"上一张 (←)", m_palette);
        prevBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&) { if (auto s = ws.lock()) NavigateImageOffset(s, -1); });
        auto nextBtn = MakeToolbarButton(L"\uE76C", L"下一张", L"下一张 (→)", m_palette);
        nextBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&) { if (auto s = ws.lock()) NavigateImageOffset(s, +1); });

        auto zoomOutBtn = MakeToolbarButton(L"\uE71F", L"", L"缩小 (Ctrl+-)", m_palette);
        zoomOutBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->imgZoomMode >= 0)
            {
                s->imgZoom = ComputeImageDisplayScale(s);
                s->imgZoomMode = -1;
            }
            s->imgZoom = std::max(0.05, s->imgZoom * 0.85);
            UpdateImageLayout(s);
            RecordImageManualZoom(s);
        });

        TextBlock zoomTb;
        zoomTb.Text(L"适应");
        zoomTb.FontSize(12.5);
        zoomTb.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        zoomTb.VerticalAlignment(VerticalAlignment::Center);
        zoomTb.MinWidth(68);
        zoomTb.TextAlignment(TextAlignment::Center);
        s->imgZoomText = zoomTb;

        auto zoomInBtn = MakeToolbarButton(L"\uE8A3", L"", L"放大 (Ctrl+=)", m_palette);
        zoomInBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->imgZoomMode >= 0)
            {
                s->imgZoom = ComputeImageDisplayScale(s);
                s->imgZoomMode = -1;
            }
            s->imgZoom = std::min(8.0, s->imgZoom * 1.2);
            UpdateImageLayout(s);
            RecordImageManualZoom(s);
        });
        auto fitBtn = MakeToolbarButton(L"\uE740", L"适应", L"适应窗口 (Ctrl+0)", m_palette);
        fitBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            ChooseImageZoomMode(s, 0);
        });
        auto fitWidthBtn = MakeToolbarButton(L"", L"适宽", L"适应宽度 (Ctrl+1)", m_palette);
        fitWidthBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) ChooseImageZoomMode(s, 1);
        });
        auto actualBtn = MakeToolbarButton(L"", L"100%", L"实际大小 (Ctrl+2)", m_palette);
        actualBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) ChooseImageZoomMode(s, 2);
        });
        auto rotBtn = MakeToolbarButton(L"\uE7AD", L"旋转", L"顺时针旋转 90°", m_palette);
        rotBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            s->imgRotationAngle = std::fmod(s->imgRotationAngle + 90.0, 360.0);
            if (s->imgRotationAngle < 0.0) s->imgRotationAngle += 360.0;
            UpdateImageLayout(s);
        });
        auto flipHBtn = MakeToolbarButton(L"\uE8AB", L"镜像", L"水平翻转", m_palette);
        flipHBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            s->imgFlipH = !s->imgFlipH;
            UpdateImageTransform(s);
        });
        auto bgBtn = MakeToolbarButton(L"\uE790", L"背景", L"选择图片背景：纯白、纯黑、主题色、透明底、暗色透明底，或纸面颜色预设（内置与自定义）；仅改变看图衬底，不修改原图像素", m_palette);
        bgBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            auto applyChoice = [this, ws](asako::ImageBackgroundChoice choice, std::wstring paperId)
            {
                auto live = ws.lock();
                if (!live) return;
                asako::ImageBackgroundPreference pref;
                pref.choice = choice;
                pref.paperId = paperId;
                asako::AppPreferences::SaveImageBackground(pref);
                // Picture backgrounds are one persisted preference independent
                // from reading paper. Apply the fill to every open image stage
                // in place; images are not decoded/reloaded and zoom, rotation
                // and gallery position stay untouched.
                for (auto& entry : m_tabs)
                {
                    auto tab = entry.second;
                    if (!tab || tab->kind != TabKind::Image) continue;
                    tab->imgBackground = choice;
                    tab->imgBackgroundPaperId = paperId;
                    RefreshImageBackgroundAppearance(tab);
                }
            };
            auto makeItem = [s, applyChoice](asako::ImageBackgroundChoice choice)
            {
                ToggleMenuFlyoutItem item;
                item.Text(winrt::hstring(asako::ImageBackgroundName(choice)));
                item.IsChecked(s->imgBackgroundPaperId.empty() && s->imgBackground == choice);
                item.Click([applyChoice, choice](IInspectable const&, RoutedEventArgs const&)
                {
                    applyChoice(choice, std::wstring{});
                });
                return item;
            };

            MenuFlyout fly;
            fly.Items().Append(makeItem(asako::ImageBackgroundChoice::White));
            fly.Items().Append(makeItem(asako::ImageBackgroundChoice::Black));
            fly.Items().Append(makeItem(asako::ImageBackgroundChoice::Theme));
            fly.Items().Append(makeItem(asako::ImageBackgroundChoice::Transparent));
            fly.Items().Append(makeItem(asako::ImageBackgroundChoice::DarkTransparent));
            fly.Items().Append(MenuFlyoutSeparator());
            MenuFlyoutSubItem paperMenu;
            paperMenu.Text(L"纸面颜色预设");
            paperMenu.Items().Append(makeItem(asako::ImageBackgroundChoice::PaperWhite));
            paperMenu.Items().Append(makeItem(asako::ImageBackgroundChoice::PaperDark));
            paperMenu.Items().Append(makeItem(asako::ImageBackgroundChoice::PaperXuan));
            paperMenu.Items().Append(makeItem(asako::ImageBackgroundChoice::PaperGreen));
            for (const auto& info : asako::AppPreferences::CustomPaperPresets())
            {
                ToggleMenuFlyoutItem item;
                item.Text(winrt::hstring(std::wstring(L"纸面 · ") + info.name));
                item.IsChecked(s->imgBackgroundPaperId == info.id);
                item.Click([applyChoice, info](IInspectable const&, RoutedEventArgs const&)
                {
                    applyChoice(asako::ImageBackgroundChoice::Transparent, info.id);
                });
                paperMenu.Items().Append(item);
            }
            fly.Items().Append(paperMenu);
            fly.ShowAt(anchor);
        });
        auto angleBtn = MakeToolbarButton(L"", L"角度", L"自由旋转：拖动滑块精确调整角度（-180° 到 180°）", m_palette);
        Flyout angleFlyout;
        StackPanel anglePanel;
        anglePanel.Spacing(8);
        anglePanel.Width(300);
        TextBlock angleTitle;
        angleTitle.Text(L"自由旋转");
        angleTitle.FontSize(13);
        angleTitle.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
        angleTitle.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        anglePanel.Children().Append(angleTitle);
        TextBlock angleValue;
        angleValue.FontSize(12);
        angleValue.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        anglePanel.Children().Append(angleValue);
        Slider angleSlider;
        angleSlider.Minimum(-180.0);
        angleSlider.Maximum(180.0);
        angleSlider.StepFrequency(0.1);
        angleSlider.SmallChange(0.1);
        angleSlider.LargeChange(5.0);
        anglePanel.Children().Append(angleSlider);
        CheckBox angleSnap;
        angleSnap.Content(box_value(L"吸附到 15°"));
        angleSnap.Margin(ThicknessHelper::FromLengths(0, -4, 0, 0));
        anglePanel.Children().Append(angleSnap);
        Button angleReset = MakeToolbarButton(L"", L"重置为 0°", L"重置旋转角度", m_palette);
        anglePanel.Children().Append(angleReset);
        auto angleDisplay = [](double angle)
        {
            angle = std::fmod(angle, 360.0);
            if (angle > 180.0) angle -= 360.0;
            if (angle <= -180.0) angle += 360.0;
            return angle;
        };
        auto angleSuppress = std::make_shared<bool>(false);
        auto applyFreeAngle = [this, ws, angleValue, angleSlider, angleSnap, angleSuppress, angleDisplay](double value)
        {
            auto s = ws.lock();
            if (!s || *angleSuppress) return;
            auto snap = angleSnap.IsChecked();
            if (snap && snap.Value())
            {
                const double snapped = std::round(value / 15.0) * 15.0;
                if (std::abs(snapped - angleSlider.Value()) > 0.05)
                {
                    *angleSuppress = true;
                    angleSlider.Value(snapped);
                    *angleSuppress = false;
                }
                value = snapped;
            }
            const double display = std::clamp(value, -180.0, 180.0);
            double stored = std::fmod(display, 360.0);
            if (stored < 0.0) stored += 360.0;
            s->imgRotationAngle = stored;
            wchar_t buf[48]{};
            swprintf_s(buf, L"当前角度：%.1f°", display);
            angleValue.Text(buf);
            UpdateImageLayout(s);
        };
        const double openingAngle = angleDisplay(s->imgRotationAngle);
        angleSlider.Value(openingAngle);
        {
            wchar_t buf[48]{};
            swprintf_s(buf, L"当前角度：%.1f°", openingAngle);
            angleValue.Text(buf);
        }
        angleSlider.ValueChanged([applyFreeAngle](IInspectable const&, Windows::UI::Xaml::Controls::Primitives::RangeBaseValueChangedEventArgs const& args)
        {
            applyFreeAngle(args.NewValue());
        });
        angleReset.Click([angleSlider](IInspectable const&, RoutedEventArgs const&)
        {
            angleSlider.Value(0.0);
        });
        angleFlyout.Content(anglePanel);
        angleBtn.Flyout(angleFlyout);

        auto stripBtn = MakeToolbarButton(L"", L"胶片条", L"显示/隐藏同目录图片胶片条（按 UWP 窗口尺寸懒加载缩略图）", m_palette);
        stripBtn.Background(asako::ThemeManager::Brush(s->imgFilmstripVisible ? m_palette.soft : Colors::Transparent()));
        stripBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
        s->imgFilmstripVisible = !s->imgFilmstripVisible;
        asako::AppPreferences::SaveImageFilmstripOpen(s->imgFilmstripVisible);
            if (s->imgFilmstripPanel)
            {
                s->imgFilmstripPanel.Visibility(s->imgFilmstripVisible ? Visibility::Visible : Visibility::Collapsed);
            }
            if (auto button = sender.try_as<Button>())
            {
                button.Background(asako::ThemeManager::Brush(s->imgFilmstripVisible ? m_palette.soft : Colors::Transparent()));
            }
            if (s->imgFilmstripVisible)
            {
                RebuildImageFilmstrip(s);
                auto weak = get_weak();
                Dispatcher().RunAsync(CoreDispatcherPriority::Low, [weak, s]()
                {
                    if (auto self = weak.get()) self->UpdateImageFilmstripHighlight(s);
                });
            }
        });
        auto infoBtn = MakeToolbarButton(L"\uE946", L"信息", L"查看图片信息、拍摄参数与 GPS，复制路径、打开目录或重命名", m_palette);
        infoBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) ShowImageInfoAsync(s);
        });
        auto psdBtn = MakeToolbarButton(L"", L"图层", L"PSD/PSB 图层显示（后台解析，按需合成预览）", m_palette);
        psdBtn.Visibility(s->imgPsdLayersAvailable ? Visibility::Visible : Visibility::Collapsed);
        s->imgPsdLayersButton = psdBtn;
        psdBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || !s->imgPsdLayersAvailable || s->imgPsdLayers.empty()) return;
            Flyout fly;
            StackPanel panel;
            panel.Width(370);
            panel.Spacing(8);
            TextBlock title;
            title.Text(L"PSD / PSB 图层");
            title.FontSize(14);
            title.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
            title.Foreground(asako::ThemeManager::Brush(m_palette.ink));
            panel.Children().Append(title);
            TextBlock hint;
            hint.Text(L"眼睛开关会重新合成一个不超过 4096 px 的预览，不修改源文件。含调整层、裁剪组或特殊特效时可能显示近似合成。");
            hint.FontSize(11.5);
            hint.TextWrapping(TextWrapping::Wrap);
            hint.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            panel.Children().Append(hint);

            StackPanel list;
            list.Spacing(2);
            for (auto const& layer : s->imgPsdLayers)
            {
                if (layer.groupEnd) continue;
                Grid row;
                row.ColumnSpacing(8);
                row.Margin(ThicknessHelper::FromLengths(std::min(120.0, layer.depth * 14.0), 0, 0, 0));
                ColumnDefinition cName;
                cName.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
                ColumnDefinition cToggle;
                cToggle.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
                row.ColumnDefinitions().Append(cName);
                row.ColumnDefinitions().Append(cToggle);
                TextBlock name;
                std::wstring label = layer.name;
                if (layer.groupStart) label = L"▾ " + label;
                else if (layer.adjustment) label = L"◆ " + label;
                name.Text(winrt::hstring(label));
                name.FontSize(12.5);
                name.VerticalAlignment(VerticalAlignment::Center);
                name.TextTrimming(TextTrimming::CharacterEllipsis);
                name.Foreground(asako::ThemeManager::Brush(layer.groupStart ? m_palette.muted : m_palette.ink));
                Grid::SetColumn(name, 0);
                row.Children().Append(name);

                ToggleSwitch toggle;
                toggle.IsOn(layer.visible);
                toggle.MinWidth(0);
                toggle.OnContent(box_value(L""));
                toggle.OffContent(box_value(L""));
                toggle.VerticalAlignment(VerticalAlignment::Center);
                toggle.Toggled([this, ws, id = layer.id](IInspectable const& sender, RoutedEventArgs const&)
                {
                    auto live = ws.lock();
                    if (!live) return;
                    auto control = sender.try_as<ToggleSwitch>();
                    if (!control) return;
                    live->imgPsdVisibility[id] = control.IsOn();
                    RenderImagePsdLayersAsync(live);
                });
                Grid::SetColumn(toggle, 1);
                row.Children().Append(toggle);
                list.Children().Append(row);
            }

            ScrollViewer scroll;
            scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
            scroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
            scroll.MaxHeight(430);
            scroll.Content(list);
            panel.Children().Append(scroll);
            TextBlock status;
            status.FontSize(11.5);
            status.TextWrapping(TextWrapping::Wrap);
            status.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            status.Text(L"显示状态继承 PSD 文件；切换任意图层后会重新合成。");
            s->imgPsdStatusText = status;
            panel.Children().Append(status);
            fly.Content(panel);
            s->imgPsdLayerFlyout = fly;
            try { fly.ShowAt(s->imgPsdLayersButton); } catch (...) {}
        });
        auto editBtn = MakeToolbarButton(L"\uE70F", L"编辑", L"图片编辑：标注、裁剪、旋转/翻转、马赛克、高斯模糊与边框（只导出副本）", m_palette);
        editBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (!s->file)
            {
                ShowToast(L"当前图片没有源文件，无法进入编辑器");
                return;
            }
            s->imgViewerSource = s->imgControl ? s->imgControl.Source() : nullptr;
            s->imgViewerInfo = s->imgInfoText ? std::wstring(s->imgInfoText.Text()) : L"";
            s->imgSvgSourceMode = false;
            s->imgSvgSourceToken++;
            s->imgSvgSourceText.clear();
            s->imgEditing = true;
            s->imgEditDirty = false;
            s->imgEditExporting = false;
            s->imgEditOpsJson = L"[]";
            s->view = BuildImageView(s);
            if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
        });
        auto saveAsBtn = MakeToolbarButton(L"\uE792", L"另存为", L"另存所选图片的原始副本 (Ctrl+Shift+S)", m_palette);
        saveAsBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) SaveTabCopyAsync(s);
        });

        bar.Children().Append(prevBtn);
        bar.Children().Append(nextBtn);
        bar.Children().Append(BuildTopPageCounter(s));
        bar.Children().Append(zoomOutBtn);
        bar.Children().Append(zoomTb);
        bar.Children().Append(zoomInBtn);
        bar.Children().Append(fitBtn);
        bar.Children().Append(fitWidthBtn);
        bar.Children().Append(actualBtn);
        bar.Children().Append(rotBtn);
        bar.Children().Append(flipHBtn);
        bar.Children().Append(bgBtn);
        bar.Children().Append(angleBtn);
        if (s->imgIsGallery)
        {
            // Galleries are read-only: no source file to annotate. Keep a retry
            // command because remote pages may expire or fail temporarily.
            auto retryBtn = MakeToolbarButton(L"\uE72C", L"重试", L"重新加载当前页", m_palette);
            retryBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
            {
                if (auto s = ws.lock()) LoadGalleryPageAsync(s);
            });
            bar.Children().Append(retryBtn);
        }
        else
        {
            auto sourceBtn = MakeToolbarButton(
                L"\uE943", L"源码/预览",
                L"切换 SVG 源码与预览 (Ctrl+E)，保留预览缩放与位置；源码只读", m_palette);
            sourceBtn.Visibility(Visibility::Collapsed);
            sourceBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
            {
                if (auto s = ws.lock()) ToggleSvgSourceMode(s);
            });
            s->imgSvgSourceButton = sourceBtn;
            bar.Children().Append(sourceBtn);
            bar.Children().Append(stripBtn);
            bar.Children().Append(infoBtn);
            bar.Children().Append(psdBtn);
            bar.Children().Append(editBtn);
            bar.Children().Append(saveAsBtn);
        }
        auto immersiveBtn = MakeToolbarButton(L"", L"沉浸", L"沉浸全屏 (Ctrl+Shift+F11)", m_palette);
        immersiveBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { ToggleImmersiveFullscreen(); });
        bar.Children().Append(immersiveBtn);
        auto foldBtn = MakeToolbarButton(L"\uE70E", L"", L"收起顶部工具栏（鼠标移至标题栏正下方即可展开）", m_palette);
        foldBtn.Visibility(asako::AppPreferences::ShowToolbarCollapseButton() ? Visibility::Visible : Visibility::Collapsed);
        foldBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { SetDocumentToolbarFolded(true); });
        s->topBarFoldButton = foldBtn;
        bar.Children().Append(foldBtn);
        ScrollViewer toolbarScroll;
        toolbarScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        toolbarScroll.HorizontalScrollMode(ScrollMode::Enabled);
        toolbarScroll.VerticalScrollBarVisibility(ScrollBarVisibility::Disabled);
        toolbarScroll.VerticalScrollMode(ScrollMode::Disabled);
        toolbarScroll.ZoomMode(ZoomMode::Disabled);
        toolbarScroll.Content(bar);
        toolbar.Child(toolbarScroll);
        Grid::SetRow(toolbar, 0);
        layout.Children().Append(toolbar);

        ScrollViewer scroller;
        scroller.Background(asako::ThemeManager::Brush(m_palette.canvas));
        scroller.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.ZoomMode(ZoomMode::Disabled);
        scroller.SizeChanged([this, ws](IInspectable const&, SizeChangedEventArgs const&)
        {
            if (auto s = ws.lock()) UpdateImageLayout(s);
        });
        s->imgScroller = scroller;

        Canvas stage;
        stage.HorizontalAlignment(HorizontalAlignment::Center);
        stage.VerticalAlignment(VerticalAlignment::Center);
        stage.Margin(ThicknessHelper::FromUniformLength(16));
        s->imgCanvasBg = stage;
        RefreshImageBackgroundAppearance(s);

        Image img;
        img.Stretch(Stretch::Uniform);
        img.RenderTransformOrigin(PointHelper::FromCoordinates(0.5f, 0.5f));
        img.DoubleTapped([this, ws](IInspectable const&, DoubleTappedRoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            // 1.13: inspecting 1:1 only changes this view. It never writes the
            // default mode or the per-image mode memory.
            InspectImageZoom(s);
        });
        stage.Children().Append(img);
        s->imgControl = img;

        scroller.Content(stage);
        Grid::SetRow(scroller, 1);
        layout.Children().Append(scroller);

        // 1.13 first/last boundary capsule: decorative only, never hit-testable,
        // floating in the top 10% band of the canvas.
        Grid hintHost;
        hintHost.IsHitTestVisible(false);
        RowDefinition hintRow0; hintRow0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        RowDefinition hintRow1; hintRow1.Height(GridLengthHelper::FromValueAndType(9, GridUnitType::Star));
        hintHost.RowDefinitions().Append(hintRow0);
        hintHost.RowDefinitions().Append(hintRow1);
        Border hintPill;
        hintPill.IsHitTestVisible(false);
        hintPill.Background(SolidColorBrush(ColorHelper::FromArgb(0xCF, 0x10, 0x18, 0x21)));
        hintPill.BorderBrush(SolidColorBrush(ColorHelper::FromArgb(0x36, 0xFF, 0xFF, 0xFF)));
        hintPill.BorderThickness(ThicknessHelper::FromUniformLength(1));
        hintPill.CornerRadius(CornerRadiusHelper::FromUniformRadius(999));
        hintPill.Padding(ThicknessHelper::FromLengths(14, 6, 14, 6));
        hintPill.HorizontalAlignment(HorizontalAlignment::Center);
        hintPill.VerticalAlignment(VerticalAlignment::Center);
        hintPill.Visibility(Visibility::Collapsed);
        TextBlock hintText;
        hintText.FontSize(13);
        hintText.FontWeight(Windows::UI::Text::FontWeights::Medium());
        hintText.Foreground(SolidColorBrush(Colors::White()));
        hintText.TextWrapping(TextWrapping::NoWrap);
        hintPill.Child(hintText);
        Grid::SetRow(hintPill, 0);
        hintHost.Children().Append(hintPill);
        Grid::SetRow(hintHost, 1);
        layout.Children().Append(hintHost);
        s->imgBoundaryHint = hintPill;
        s->imgBoundaryHintText = hintText;

        if (!s->imgIsGallery)
        {
            ScrollViewer sourcePanel;
            sourcePanel.Background(asako::ThemeManager::Brush(m_palette.canvas));
            sourcePanel.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
            sourcePanel.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
            sourcePanel.Visibility(Visibility::Collapsed);
            StackPanel sourceStack;
            sourceStack.Padding(ThicknessHelper::FromLengths(18, 16, 18, 24));
            sourceStack.Spacing(8);
            TextBlock sourceNote;
            sourceNote.Text(L"SVG 源码（只读，Ctrl+E 返回预览）");
            sourceNote.FontSize(11.5);
            sourceNote.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            sourceNote.TextWrapping(TextWrapping::Wrap);
            sourceStack.Children().Append(sourceNote);
            TextBlock sourceText;
            sourceText.Text(s->imgSvgSourceText.empty()
                ? winrt::hstring(L"正在读取 SVG 源码…")
                : winrt::hstring(s->imgSvgSourceText));
            sourceText.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Mono));
            sourceText.FontSize(std::max(11.0, m_fonts.contentFontSize - 1.5) * m_uiScale);
            sourceText.Foreground(asako::ThemeManager::Brush(m_palette.ink));
            sourceText.TextWrapping(TextWrapping::Wrap);
            sourceText.IsTextSelectionEnabled(true);
            sourceStack.Children().Append(sourceText);
            sourcePanel.Content(sourceStack);
            s->imgSvgSourcePanel = sourcePanel;
            s->imgSvgSourceView = sourceText;
            Grid::SetRow(sourcePanel, 1);
            layout.Children().Append(sourcePanel);

            Border filmstrip;
            filmstrip.Background(asako::ThemeManager::Brush(m_palette.chrome));
            filmstrip.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
            filmstrip.BorderThickness(ThicknessHelper::FromLengths(0, 1, 0, 0));
            filmstrip.Padding(ThicknessHelper::FromLengths(10, 4, 10, 4));
            filmstrip.Visibility(s->imgFilmstripVisible ? Visibility::Visible : Visibility::Collapsed);
            s->imgFilmstripPanel = filmstrip;

            ScrollViewer filmScroll;
            filmScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
            filmScroll.HorizontalScrollMode(ScrollMode::Enabled);
            filmScroll.VerticalScrollBarVisibility(ScrollBarVisibility::Disabled);
            filmScroll.VerticalScrollMode(ScrollMode::Disabled);
            filmScroll.ZoomMode(ZoomMode::Disabled);
            s->imgFilmstripScroller = filmScroll;
            filmScroll.ViewChanged([this, ws](IInspectable const&, ScrollViewerViewChangedEventArgs const&)
            {
                auto s = ws.lock();
                if (!s || !s->imgFilmstripVisible || !s->imgFilmstripScroller) return;
                const int n = static_cast<int>(s->imgFolderFiles.size());
                if (n <= 0) return;
                auto scroller = s->imgFilmstripScroller;
                const double pitch = 62.0;
                int first = std::clamp(static_cast<int>(scroller.HorizontalOffset() / pitch) - 3, 0, n - 1);
                int last = std::clamp(static_cast<int>((scroller.HorizontalOffset() + scroller.ViewportWidth()) / pitch) + 3, 0, n - 1);
                if (last < first) return;
                LoadImageFilmstripThumbnailsAsync(s, s->imgFilmstripToken, first, last);
            });
            filmstrip.Child(filmScroll);
            Grid::SetRow(filmstrip, 2);
            layout.Children().Append(filmstrip);
        }

        Border bottom;
        bottom.Background(asako::ThemeManager::Brush(m_palette.chrome));
        bottom.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        bottom.BorderThickness(ThicknessHelper::FromLengths(0, 1, 0, 0));
        bottom.Padding(ThicknessHelper::FromLengths(14, 5, 14, 5));

        TextBlock info;
        info.FontSize(12);
        info.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        info.HorizontalAlignment(HorizontalAlignment::Center);
        info.Text(L"正在解码图像…");
        s->imgInfoText = info;
        StackPanel bottomStack;
        bottomStack.Spacing(2);
        if (!s->imgIsGallery)
        {
            Slider progress;
            progress.Minimum(0.0);
            progress.Maximum(1.0);
            progress.StepFrequency(1.0);
            progress.Value(0.0);
            progress.Height(20.0);
            progress.Visibility(Visibility::Collapsed);
            progress.IsThumbToolTipEnabled(false);
            progress.Margin(ThicknessHelper::FromLengths(24, 0, 24, 0));
            progress.SnapsTo(Windows::UI::Xaml::Controls::Primitives::SliderSnapsTo::StepValues);

            StackPanel tipPanel;
            tipPanel.Spacing(4);
            tipPanel.Width(180);
            Image tipImage;
            tipImage.Width(160);
            tipImage.Height(120);
            tipImage.Stretch(Stretch::Uniform);
            tipPanel.Children().Append(tipImage);
            TextBlock tipText;
            tipText.FontSize(11.5);
            tipText.TextWrapping(TextWrapping::Wrap);
            tipText.TextAlignment(TextAlignment::Center);
            tipPanel.Children().Append(tipText);
            ToolTip tip;
            tip.Placement(Windows::UI::Xaml::Controls::Primitives::PlacementMode::Top);
            tip.PlacementTarget(progress);
            tip.Content(tipPanel);
            ToolTipService::SetToolTip(progress, tip);
            s->imgFolderSlider = progress;
            s->imgFolderHoverTip = tip;
            s->imgFolderHoverImage = tipImage;
            s->imgFolderHoverText = tipText;

            progress.PointerMoved([this, ws](IInspectable const& sender, PointerRoutedEventArgs const& e)
            {
                auto s = ws.lock();
                if (!s || !s->imgFolderHoverTip || !asako::AppPreferences::ImageHoverThumbnail()) return;
                const int n = static_cast<int>(s->imgFolderFiles.size());
                if (n < 2) return;
                auto slider = sender.try_as<Slider>();
                if (!slider) return;
                const double width = std::max(1.0, slider.ActualWidth());
                const double x = std::clamp(static_cast<double>(e.GetCurrentPoint(slider).Position().X), 0.0, width);
                const int index = std::clamp(static_cast<int>(std::lround(x / width * (n - 1))), 0, n - 1);
                if (s->imgFolderHoverText && index < static_cast<int>(s->imgFolderFiles.size()))
                {
                    std::wstring name(s->imgFolderFiles[index].Name().c_str());
                    s->imgFolderHoverText.Text(std::to_wstring(index + 1) + L" / " + std::to_wstring(n) + L"\n" + name);
                }
                if (s->imgFolderHoverImage)
                {
                    ImageSource cached{ nullptr };
                    if (index < static_cast<int>(s->imgFilmstripImages.size()))
                        cached = s->imgFilmstripImages[index].Source();
                    s->imgFolderHoverImage.Source(cached);
                }
                const uint64_t token = ++s->imgHoverThumbToken;
                if (!s->imgFolderHoverImage || !s->imgFolderHoverImage.Source())
                {
                    LoadImageHoverThumbnailAsync(s, token, index);
                }
                try
                {
                    s->imgFolderHoverTip.PlacementTarget(slider);
                    s->imgFolderHoverTip.IsOpen(true);
                }
                catch (...) {}
            });
            progress.PointerExited([this, ws](IInspectable const&, PointerRoutedEventArgs const&)
            {
                auto s = ws.lock();
                if (!s) return;
                s->imgHoverThumbToken++;
                if (s->imgFolderHoverTip)
                {
                    try { s->imgFolderHoverTip.IsOpen(false); } catch (...) {}
                }
            });
            progress.PointerReleased([this, ws](IInspectable const& sender, PointerRoutedEventArgs const&)
            {
                auto s = ws.lock();
                if (!s) return;
                auto slider = sender.try_as<Slider>();
                if (!slider) return;
                const int n = static_cast<int>(s->imgFolderFiles.size());
                if (n < 2) return;
                const int target = std::clamp(static_cast<int>(std::lround(slider.Value())), 0, n - 1);
                if (target != s->imgFolderIndex) NavigateImageToIndex(s, target);
            });
            bottomStack.Children().Append(progress);
        }
        bottomStack.Children().Append(info);
        bottom.Child(bottomStack);
        Grid::SetRow(bottom, 3);
        layout.Children().Append(bottom);

        if (!s->imgIsGallery) RebuildImageFilmstrip(s);
        ApplySvgSourceMode(s);
        if (s->imgSvgSourceMode && s->imgSvgSourceText.empty() && IsSvgImageSession(s))
            LoadSvgSourceTextAsync(s);
        s->immersiveTopBars.push_back(toolbar);
        s->immersiveBottomBars.push_back(bottom);
        ApplyImmersiveBarsAndOverlays();
        return layout;
    }

    double MainPage::ComputeImageFitScale(std::shared_ptr<TabSession> const& s) const
    {
        if (!s || s->imgPixelW == 0 || s->imgPixelH == 0) return 1.0;
        double viewW = s->imgScroller ? s->imgScroller.ActualWidth() : 0.0;
        double viewH = s->imgScroller ? s->imgScroller.ActualHeight() : 0.0;
        if (viewW <= 40.0 || viewH <= 40.0) return 1.0;

        double availW = std::max(32.0, viewW - 32.0);
        double availH = std::max(32.0, viewH - 32.0);
        const double rad = s->imgRotationAngle * 3.14159265358979323846 / 180.0;
        const double ca = std::abs(std::cos(rad));
        const double sa = std::abs(std::sin(rad));
        const double pw = static_cast<double>(s->imgPixelW);
        const double ph = static_cast<double>(s->imgPixelH);
        double rw = pw * ca + ph * sa;
        double rh = pw * sa + ph * ca;
        return std::min(availW / rw, availH / rh);
    }

    double MainPage::ComputeImageFitWidthScale(std::shared_ptr<TabSession> const& s) const
    {
        if (!s || s->imgPixelW == 0 || s->imgPixelH == 0) return 1.0;
        double viewW = s->imgScroller ? s->imgScroller.ActualWidth() : 0.0;
        if (viewW <= 40.0) return 1.0;
        double availW = std::max(32.0, viewW - 32.0);
        const double rad = s->imgRotationAngle * 3.14159265358979323846 / 180.0;
        const double ca = std::abs(std::cos(rad));
        const double sa = std::abs(std::sin(rad));
        double rw = static_cast<double>(s->imgPixelW) * ca + static_cast<double>(s->imgPixelH) * sa;
        return availW / std::max(1.0, rw);
    }

    double MainPage::ComputeImageDisplayScale(std::shared_ptr<TabSession> const& s) const
    {
        if (!s) return 1.0;
        switch (s->imgZoomMode)
        {
        case 0: return ComputeImageFitScale(s);
        case 1: return ComputeImageFitWidthScale(s);
        case 2: return 1.0;
        default: return s->imgZoom;
        }
    }

    void MainPage::ApplyImageZoomMode(std::shared_ptr<TabSession> const& s, int mode)
    {
        if (!s) return;
        s->imgZoomMode = std::clamp(mode, 0, 2);
        if (s->imgZoomMode == 2) s->imgZoom = 1.0;
        if (s->imgControl) UpdateImageLayout(s);
    }

    void MainPage::ChooseImageZoomMode(std::shared_ptr<TabSession> const& s, int mode)
    {
        if (!s) return;
        mode = std::clamp(mode, 0, 2);
        const auto selectedMode = static_cast<asako::PictureZoomMode>(mode);
        const bool hasKey = !s->imgIsGallery && !s->path.empty();
        if (asako::AppPreferences::PictureZoomScopeValue() == asako::PictureZoomScope::Global)
        {
            // 1.10.1 global sync changes both the default and every open picture.
            asako::AppPreferences::SavePictureDefaultZoomMode(selectedMode);
            // 1.13: an explicit choice clears this file's manual ratio only.
            if (hasKey) asako::AppPreferences::ForgetFileZoom(s->path, asako::ZoomSlot::Picture);
            for (auto& [id, tab] : m_tabs)
            {
                (void)id;
                if (!tab || tab->kind != TabKind::Image || tab->imgEditing) continue;
                std::optional<double> manual;
                if (asako::AppPreferences::RememberFileZoom() && !tab->imgIsGallery && !tab->path.empty())
                {
                    manual = asako::AppPreferences::RememberedFileZoom(tab->path, asako::ZoomSlot::Picture, false);
                }
                ApplyImageZoomPolicy(tab, mode, manual);
            }
            return;
        }
        if (hasKey)
        {
            asako::AppPreferences::RememberPictureZoom(s->path, selectedMode);
            asako::AppPreferences::ForgetFileZoom(s->path, asako::ZoomSlot::Picture);
        }
        ApplyImageZoomPolicy(s, mode, std::nullopt);
    }

    int MainPage::ResolveImageZoomMode(std::shared_ptr<TabSession> const& s, bool touch) const
    {
        int mode = static_cast<int>(asako::AppPreferences::PictureDefaultZoomMode());
        if (s && asako::AppPreferences::PictureZoomScopeValue() == asako::PictureZoomScope::PerImage &&
            !s->imgIsGallery && !s->path.empty())
        {
            const int remembered = asako::AppPreferences::RememberedPictureZoom(s->path, touch);
            if (remembered >= 0) mode = remembered;
        }
        return std::clamp(mode, 0, 2);
    }

    void MainPage::ApplyImageZoomPolicy(std::shared_ptr<TabSession> const& s, int mode, std::optional<double> manualFactor)
    {
        if (!s) return;
        s->imgZoomMode = std::clamp(mode, 0, 2);
        if (s->imgZoomMode == 2) s->imgZoom = 1.0;
        // 1.13: a remembered manual ratio wins over both fit-mode scopes.
        if (manualFactor && std::isfinite(*manualFactor) && *manualFactor > 0.0)
        {
            s->imgZoomMode = -1;
            s->imgZoom = std::clamp(*manualFactor, 0.02, 8.0);
        }
        if (s->imgControl) UpdateImageLayout(s);
    }

    void MainPage::InitializeImageZoomForSession(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        const int mode = ResolveImageZoomMode(s, true);
        std::optional<double> manual;
        if (asako::AppPreferences::RememberFileZoom() && !s->imgIsGallery && !s->path.empty())
        {
            manual = asako::AppPreferences::RememberedFileZoom(s->path, asako::ZoomSlot::Picture, true);
        }
        ApplyImageZoomPolicy(s, mode, manual);
    }

    void MainPage::SyncImageZoomPreferenceToOpenImages(bool applyDefaultToAll)
    {
        const int fallback = static_cast<int>(asako::AppPreferences::PictureDefaultZoomMode());
        const bool perImage = asako::AppPreferences::PictureZoomScopeValue() == asako::PictureZoomScope::PerImage;
        const bool remember = asako::AppPreferences::RememberFileZoom();
        for (auto& [id, tab] : m_tabs)
        {
            (void)id;
            if (!tab || tab->kind != TabKind::Image || tab->imgEditing) continue;
            int mode = fallback;
            if (!applyDefaultToAll && perImage && !tab->imgIsGallery && !tab->path.empty())
            {
                const int remembered = asako::AppPreferences::RememberedPictureZoom(tab->path, false);
                if (remembered >= 0) mode = remembered;
            }
            std::optional<double> manual;
            if (remember && !tab->imgIsGallery && !tab->path.empty())
            {
                manual = asako::AppPreferences::RememberedFileZoom(tab->path, asako::ZoomSlot::Picture, false);
            }
            ApplyImageZoomPolicy(tab, mode, manual);
        }
    }

    bool MainPage::RecordImageManualZoom(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->imgEditing || s->imgIsGallery || s->path.empty()) return false;
        if (!asako::AppPreferences::RememberFileZoom()) return false;
        // Only an explicit manual ratio is remembered; fit modes never are.
        if (s->imgZoomMode != -1) return false;
        if (!std::isfinite(s->imgZoom) || s->imgZoom <= 0.0) return false;
        asako::AppPreferences::RememberFileZoom(s->path, asako::ZoomSlot::Picture, s->imgZoom);
        return true;
    }

    bool MainPage::ClearImageManualZoom(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->imgEditing || s->imgIsGallery || s->path.empty()) return false;
        return asako::AppPreferences::ForgetFileZoom(s->path, asako::ZoomSlot::Picture);
    }

    void MainPage::SyncImageZoomPeers(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->path.empty() || m_tabs.size() < 2) return;
        if (!asako::AppPreferences::RememberFileZoom()) return;
        const auto factor = asako::AppPreferences::RememberedFileZoom(s->path, asako::ZoomSlot::Picture, false);
        for (auto& [id, tab] : m_tabs)
        {
            (void)id;
            if (!tab || tab == s || tab->kind != TabKind::Image || tab->imgEditing) continue;
            if (tab->imgIsGallery || tab->path != s->path) continue;
            // Peers re-project their own preview camera; a peer showing SVG
            // source keeps its source view untouched.
            ApplyImageZoomPolicy(tab, ResolveImageZoomMode(tab, false), factor);
        }
    }

    void MainPage::InspectImageZoom(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->imgEditing) return;
        const auto back = asako::AppPreferences::PictureDoubleClickReturn();
        bool restoreOffsets = false;
        int resultingMode = 2;
        if (s->imgZoomMode == 2)
        {
            // Returning from 100%: only the mode decides, never the value, so a
            // free ratio that happens to sit at 100% still returns to free.
            int targetMode = 0;
            double targetZoom = 1.0;
            if (back == asako::DoubleClickReturn::FitWidth) targetMode = 1;
            else if (back == asako::DoubleClickReturn::Previous && s->imgInspectHasReturn)
            {
                targetMode = s->imgInspectReturnMode;
                targetZoom = s->imgInspectReturnZoom;
                restoreOffsets = true;
            }
            s->imgInspectHasReturn = false;
            s->imgZoomMode = targetMode;
            if (targetMode == -1) s->imgZoom = std::clamp(targetZoom, 0.02, 8.0);
            else if (targetMode == 2) s->imgZoom = 1.0;
            resultingMode = s->imgZoomMode;
        }
        else
        {
            // Remember this viewing's return point, then inspect at 1:1.
            s->imgInspectHasReturn = true;
            s->imgInspectReturnMode = s->imgZoomMode;
            s->imgInspectReturnZoom = s->imgZoomMode == -1 ? s->imgZoom : ComputeImageDisplayScale(s);
            s->imgInspectReturnHorizontalOffset = s->imgScroller ? s->imgScroller.HorizontalOffset() : 0.0;
            s->imgInspectReturnVerticalOffset = s->imgScroller ? s->imgScroller.VerticalOffset() : 0.0;
            s->imgZoomMode = 2;
            s->imgZoom = 1.0;
            resultingMode = 2;
        }
        if (s->imgControl) UpdateImageLayout(s);
        if (restoreOffsets && s->imgScroller)
        {
            auto scroller = s->imgScroller;
            const double horizontal = s->imgInspectReturnHorizontalOffset;
            const double vertical = s->imgInspectReturnVerticalOffset;
            try
            {
                Dispatcher().RunAsync(CoreDispatcherPriority::Low,
                    [scroller, horizontal, vertical]()
                    {
                        try
                        {
                            scroller.UpdateLayout();
                            scroller.ChangeView(horizontal, vertical, nullptr, true);
                        }
                        catch (...) {}
                    });
            }
            catch (...) {}
        }

        // 1.13.3: landing on a fit mode clears this file's manual ratio; only a
        // return to a free ratio records it back. The zoom policy is untouched.
        bool changed = false;
        if (resultingMode == -1) changed = RecordImageManualZoom(s);
        else changed = ClearImageManualZoom(s);
        if (changed) SyncImageZoomPeers(s);
    }

    void MainPage::HideImageBoundaryHint(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        s->imgBoundaryHintToken++;
        if (s->imgBoundaryHint)
        {
            s->imgBoundaryHint.Opacity(0.0);
            s->imgBoundaryHint.Visibility(Visibility::Collapsed);
        }
    }

    winrt::fire_and_forget MainPage::ShowImageBoundaryHintAsync(std::shared_ptr<TabSession> s, bool first)
    {
        auto lifetime = get_strong();
        if (!s || !s->imgBoundaryHint || !s->imgBoundaryHintText) co_return;
        const uint64_t token = ++s->imgBoundaryHintToken;
        s->imgBoundaryHintText.Text(first ? L"已到第一张" : L"已到最后一张");
        s->imgBoundaryHint.Opacity(1.0);
        s->imgBoundaryHint.Visibility(Visibility::Visible);

        auto dispatcher = Dispatcher();
        // Upstream holds the capsule for one second and fades the last 200ms.
        co_await winrt::resume_after(std::chrono::milliseconds(800));
        co_await winrt::resume_foreground(dispatcher);
        for (int step = 1; step <= 4; ++step)
        {
            if (s->imgBoundaryHintToken != token || !s->imgBoundaryHint) co_return;
            const double x = (4 - step) / 4.0;
            s->imgBoundaryHint.Opacity(x * x * (3.0 - 2.0 * x));
            co_await winrt::resume_after(std::chrono::milliseconds(50));
            co_await winrt::resume_foreground(dispatcher);
        }
        if (s->imgBoundaryHintToken != token || !s->imgBoundaryHint) co_return;
        s->imgBoundaryHint.Opacity(0.0);
        s->imgBoundaryHint.Visibility(Visibility::Collapsed);
    }

    void MainPage::UpdateImageLayout(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->imgControl) return;
        if (s->imgPixelW > 0 && s->imgPixelH > 0)
        {
            double scale = ComputeImageDisplayScale(s);
            scale = std::clamp(scale, 0.02, 8.0);
            double dispW = static_cast<double>(s->imgPixelW) * scale;
            double dispH = static_cast<double>(s->imgPixelH) * scale;
            s->imgControl.Width(dispW);
            s->imgControl.Height(dispH);
            if (s->imgCanvasBg)
            {
                const double rad = s->imgRotationAngle * 3.14159265358979323846 / 180.0;
                const double ca = std::abs(std::cos(rad));
                const double sa = std::abs(std::sin(rad));
                double stageW = dispW * ca + dispH * sa;
                double stageH = dispW * sa + dispH * ca;
                s->imgCanvasBg.Width(stageW);
                s->imgCanvasBg.Height(stageH);
                Canvas::SetLeft(s->imgControl, (stageW - dispW) * 0.5);
                Canvas::SetTop(s->imgControl, (stageH - dispH) * 0.5);
            }
            if (s->imgZoomText)
            {
                wchar_t zb[48]{};
                int pct = static_cast<int>(std::round(scale * 100.0));
                if (s->imgZoomMode == 0) swprintf_s(zb, L"适应 %d%%", pct);
                else if (s->imgZoomMode == 1) swprintf_s(zb, L"适宽 %d%%", pct);
                else swprintf_s(zb, L"%d%%", pct);
                s->imgZoomText.Text(zb);
            }
        }
        UpdateImageTransform(s);
    }

    void MainPage::UpdateImageTransform(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->imgControl) return;
        CompositeTransform xf;
        xf.Rotation(s->imgRotationAngle);
        xf.ScaleX(s->imgFlipH ? -1.0 : 1.0);
        xf.ScaleY(s->imgFlipV ? -1.0 : 1.0);
        s->imgControl.RenderTransform(xf);
    }

    winrt::fire_and_forget MainPage::ShowImageInfoAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->file) co_return;
        StorageFile file = s->file;
        const std::wstring fileName(file.Name());
        const std::wstring fullPath(file.Path());
        const std::wstring extension(file.FileType());

        Windows::Foundation::Collections::IMap<hstring, Windows::Foundation::IInspectable> props{ nullptr };
        bool metadataRead = false;
        try
        {
            auto keys = winrt::single_threaded_vector<hstring>({
                hstring(L"System.Photo.CameraManufacturer"),
                hstring(L"System.Photo.CameraModel"),
                hstring(L"System.Photo.DateTaken"),
                hstring(L"System.Photo.ISOSpeed"),
                hstring(L"System.Photo.FNumber"),
                hstring(L"System.Photo.ExposureTime"),
                hstring(L"System.Photo.FocalLength"),
                hstring(L"System.GPS.LatitudeDecimal"),
                hstring(L"System.GPS.LongitudeDecimal"),
                hstring(L"System.GPS.Altitude"),
                hstring(L"System.GPS.ImgDirection"),
            });
            props = co_await file.Properties().RetrievePropertiesAsync(keys);
            metadataRead = props != nullptr;
        }
        catch (...) {}

        std::wstring camera;
        if (metadataRead)
        {
            const auto make = MetadataText(props, L"System.Photo.CameraManufacturer");
            const auto model = MetadataText(props, L"System.Photo.CameraModel");
            if (!make.empty() && !model.empty()) camera = make + L" " + model;
            else camera = !make.empty() ? make : model;
        }
        double latitude = 0.0;
        double longitude = 0.0;
        double altitude = 0.0;
        double direction = 0.0;
        const bool hasCoordinates = metadataRead &&
            TryMetadataDouble(props, L"System.GPS.LatitudeDecimal", latitude) &&
            TryMetadataDouble(props, L"System.GPS.LongitudeDecimal", longitude) &&
            !(std::abs(latitude) < 0.0000001 && std::abs(longitude) < 0.0000001);
        const bool hasAltitude = metadataRead && TryMetadataDouble(props, L"System.GPS.Altitude", altitude);
        const bool hasDirection = metadataRead && TryMetadataDouble(props, L"System.GPS.ImgDirection", direction);

        StackPanel lines;
        lines.Spacing(6);
        auto addHeading = [&](std::wstring const& text)
        {
            TextBlock heading;
            heading.Text(winrt::hstring(text));
            heading.FontSize(12.5);
            heading.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
            heading.Foreground(asako::ThemeManager::Brush(m_palette.accent));
            heading.Margin(ThicknessHelper::FromLengths(0, 4, 0, 2));
            lines.Children().Append(heading);
        };
        auto addRow = [&](std::wstring const& labelText, std::wstring const& valueText, bool selectable = true)
        {
            if (valueText.empty()) return;
            Grid row;
            row.ColumnSpacing(12);
            ColumnDefinition c0; c0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
            ColumnDefinition c1; c1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
            row.ColumnDefinitions().Append(c0);
            row.ColumnDefinitions().Append(c1);
            TextBlock label;
            label.Text(winrt::hstring(labelText));
            label.FontSize(12);
            label.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            label.VerticalAlignment(VerticalAlignment::Top);
            label.MinWidth(104);
            Grid::SetColumn(label, 0);
            row.Children().Append(label);
            TextBlock value;
            value.Text(winrt::hstring(valueText));
            value.FontSize(12.5);
            value.Foreground(asako::ThemeManager::Brush(m_palette.ink));
            value.TextWrapping(TextWrapping::Wrap);
            value.IsTextSelectionEnabled(selectable);
            Grid::SetColumn(value, 1);
            row.Children().Append(value);
            lines.Children().Append(row);
        };

        addHeading(L"基本信息");
        addRow(L"文件名", fileName);
        addRow(L"完整路径", fullPath);
        addRow(L"类型", std::wstring(asako::DocumentTypes::Classify(fileName).categoryLabel.c_str()) + (extension.empty() ? L"" : L"（" + extension + L"）"));
        {
            std::wstring dims = std::to_wstring(s->imgPixelW) + L" × " + std::to_wstring(s->imgPixelH) + L" px";
            addRow(L"图像尺寸", dims);
        }
        addRow(L"文件大小", FormatBytes(s->imgFileSize));
        if (s->imgFolderFiles.size() > 1 && s->imgFolderIndex >= 0)
        {
            addRow(L"同目录序号", std::to_wstring(s->imgFolderIndex + 1) + L" / " + std::to_wstring(s->imgFolderFiles.size()));
        }
        {
            const double scale = s->imgZoomMode == 2 ? 1.0 : ComputeImageDisplayScale(s);
            const int percent = static_cast<int>(std::round(scale * 100.0));
            const wchar_t* mode = s->imgZoomMode == 0 ? L"适应窗口" : s->imgZoomMode == 1 ? L"适应宽度" : s->imgZoomMode == 2 ? L"实际大小" : L"手动缩放";
            addRow(L"当前缩放", std::wstring(mode) + L"（" + std::to_wstring(percent) + L"%）");
        }
        {
            wchar_t angle[64]{};
            swprintf_s(angle, L"%.1f°", s->imgRotationAngle);
            std::wstring view(angle);
            if (s->imgFlipH) view += L" · 水平镜像";
            if (s->imgFlipV) view += L" · 垂直镜像";
            addRow(L"旋转/镜像", view);
        }
        addRow(L"解码方式", s->imgDecodeLabel.empty() ? L"XAML / WIC 或 asakoview-image" : s->imgDecodeLabel, false);

        addHeading(L"拍摄参数（系统照片属性 / EXIF）");
        int metadataRows = 0;
        auto addMeta = [&](std::wstring const& label, std::wstring const& value)
        {
            if (value.empty()) return;
            addRow(label, value);
            ++metadataRows;
        };
        if (metadataRead)
        {
            addMeta(L"相机", camera);
            addMeta(L"拍摄时间", MetadataText(props, L"System.Photo.DateTaken"));
            const auto iso = MetadataText(props, L"System.Photo.ISOSpeed");
            if (!iso.empty()) addMeta(L"ISO", iso);
            double value = 0.0;
            if (TryMetadataDouble(props, L"System.Photo.ExposureTime", value) && value > 0.0)
            {
                if (value < 1.0) addMeta(L"曝光时间", L"1/" + std::to_wstring(std::max(1, static_cast<int>(std::round(1.0 / value)))) + L" s");
                else addMeta(L"曝光时间", FormatMetadataNumber(value, 2) + L" s");
            }
            if (TryMetadataDouble(props, L"System.Photo.FNumber", value) && value > 0.0)
            {
                addMeta(L"光圈", L"f/" + FormatMetadataNumber(value, 1));
            }
            if (TryMetadataDouble(props, L"System.Photo.FocalLength", value) && value > 0.0)
            {
                addMeta(L"焦距", FormatMetadataNumber(value, 1) + L" mm");
            }
        }
        if (hasCoordinates)
        {
            addMeta(L"GPS", FormatMetadataNumber(latitude, 6) + L", " + FormatMetadataNumber(longitude, 6));
        }
        if (hasAltitude)
        {
            addMeta(L"海拔", FormatMetadataNumber(altitude, 1) + L" m");
        }
        if (hasDirection)
        {
            addMeta(L"拍摄方向", FormatMetadataNumber(direction, 1) + L"°");
        }
        if (metadataRows == 0)
        {
            TextBlock none;
            none.Text(L"未读取到相机、拍摄时间或 GPS 等照片属性（文件可能不含 EXIF，或系统缺少对应属性处理程序）。");
            none.FontSize(12);
            none.TextWrapping(TextWrapping::Wrap);
            none.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            lines.Children().Append(none);
        }
        if (hasCoordinates)
        {
            TextBlock privacy;
            privacy.Text(L"坐标仅在本机显示。只有点击“在 OpenStreetMap 查看”时才会把经纬度交给系统浏览器和 OpenStreetMap。");
            privacy.FontSize(11.5);
            privacy.TextWrapping(TextWrapping::Wrap);
            privacy.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            privacy.Margin(ThicknessHelper::FromLengths(0, 4, 0, 0));
            lines.Children().Append(privacy);
        }

        StackPanel actions;
        actions.Orientation(Orientation::Horizontal);
        actions.Spacing(8);
        Button folderBtn;
        folderBtn.Content(box_value(L"打开所在目录"));
        folderBtn.Background(asako::ThemeManager::Brush(m_palette.surface));
        folderBtn.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        folderBtn.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        folderBtn.BorderThickness(ThicknessHelper::FromUniformLength(1));
        folderBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(7));
        folderBtn.Padding(ThicknessHelper::FromLengths(12, 6, 12, 6));
        folderBtn.Click([fullPath](IInspectable const&, RoutedEventArgs const&)
        {
            const auto pos = fullPath.find_last_of(L"\\/");
            if (pos == std::wstring::npos) return;
            try { (void)Launcher::LaunchFolderPathAsync(hstring(fullPath.substr(0, pos))); }
            catch (...) {}
        });
        actions.Children().Append(folderBtn);
        if (hasCoordinates)
        {
            Button mapBtn;
            mapBtn.Content(box_value(L"在 OpenStreetMap 查看"));
            mapBtn.Background(asako::ThemeManager::Brush(m_palette.accent));
            mapBtn.Foreground(asako::ThemeManager::Brush(m_palette.OnAccent()));
            mapBtn.BorderThickness(ThicknessHelper::FromUniformLength(0));
            mapBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(7));
            mapBtn.Padding(ThicknessHelper::FromLengths(12, 7, 12, 7));
            mapBtn.Click([latitude, longitude](IInspectable const&, RoutedEventArgs const&)
            {
                std::wostringstream url;
                url << L"https://www.openstreetmap.org/?mlat=" << std::fixed << std::setprecision(6) << latitude
                    << L"&mlon=" << longitude << L"#map=15/" << latitude << L"/" << longitude;
                try { (void)Launcher::LaunchUriAsync(Uri(winrt::hstring(url.str()))); }
                catch (...) {}
            });
            actions.Children().Append(mapBtn);
        }

        StackPanel body;
        body.Spacing(10);
        ScrollViewer infoScroll;
        infoScroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        infoScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
        infoScroll.MaxHeight(470);
        infoScroll.Content(lines);
        body.Children().Append(infoScroll);
        body.Children().Append(actions);

        ContentDialog dlg;
        dlg.Title(box_value(L"图片信息"));
        dlg.PrimaryButtonText(L"重命名…");
        dlg.SecondaryButtonText(L"复制完整路径");
        dlg.CloseButtonText(L"关闭");
        dlg.DefaultButton(ContentDialogButton::Close);
        dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
        dlg.Content(body);
        SetWideDialogSizeResources(780.0, 820.0);
        ContentDialogResult result = ContentDialogResult::None;
        try
        {
            result = co_await dlg.ShowAsync();
        }
        catch (hresult_error const& ex)
        {
            ShowToast(hstring(L"打开图片信息窗口失败：") + ex.message());
        }
        ClearWideDialogSizeResources();
        if (result == ContentDialogResult::Primary)
        {
            RenameActiveTabAsync(s);
        }
        else if (result == ContentDialogResult::Secondary)
        {
            try
            {
                DataPackage package;
                package.SetText(winrt::hstring(fullPath));
                Clipboard::SetContent(package);
                ShowToast(L"已复制完整路径");
            }
            catch (...)
            {
                ShowToast(L"复制完整路径失败");
            }
        }
    }

    winrt::fire_and_forget MainPage::ShowImageDecodeFailureAsync(
        StorageFile file,
        std::wstring xamlError,
        std::wstring rustError,
        bool rustOnly)
    {
        auto lifetime = get_strong();
        if (!file) co_return;
        uint64_t size = 0;
        try
        {
            auto props = co_await file.GetBasicPropertiesAsync();
            size = props.Size();
        }
        catch (...) {}
        const std::wstring name(file.Name());
        const std::wstring ext = asako::DocumentTypes::LowerExt(name);
        const auto contains = [](std::wstring const& text, wchar_t const* needle)
        {
            return text.find(needle) != std::wstring::npos;
        };
        const bool likelyOptionalCodec = asako::imageformats::IsRustDecodedRaster(ext);
        const bool likelyWebOrScript =
            ext == L"html" || ext == L"htm" || ext == L"php" || ext == L"asp" ||
            ext == L"aspx" || ext == L"js" || ext == L"css" || ext == L"json";
        std::wstring suggestion;
        if (size == 0)
        {
            suggestion = L"文件为空（0 字节）。请确认文件已完整下载或保存，然后重新打开。";
        }
        else if (contains(xamlError, L"0x80070005") || contains(rustError, L"0x80070005") ||
                 contains(xamlError, L"Access is denied") || contains(xamlError, L"拒绝访问"))
        {
            suggestion = L"系统拒绝了文件访问。请检查文件权限、应用的文件系统权限，或把文件复制到本机文档/图片文件夹后重试。";
        }
        else if (contains(xamlError, L"0x80070020") || contains(rustError, L"0x80070020") ||
                 contains(xamlError, L"being used by another process") || contains(xamlError, L"正在被另一进程使用"))
        {
            suggestion = L"文件似乎正被其他程序占用。请关闭占用它的程序，稍后重新打开。";
        }
        else if (likelyWebOrScript)
        {
            suggestion = L"该扩展名更像是网页、脚本或数据文件而不是图片；可能被错误改名，或文件本身并不是图像。";
        }
        else if (likelyOptionalCodec)
        {
            suggestion = L"该格式/变体通常依赖 Windows 可选图像扩展或系统 WIC 编解码器（例如 HEIF/HEVC、AV1/HEIF、JPEG XL、RAW）。1.12.0 已内置 HEIC / AVIF / JPEG XL 解码；若仍失败，文件可能使用未支持的变体或已损坏，也可安装对应扩展、更新 Windows，或先转换为 PNG/JPEG/WebP；网络文件请确认已完整下载。";
        }
        else if (size > 512ull * 1024ull * 1024ull)
        {
            suggestion = L"文件超过 512 MiB，可能超出当前预览/解码预算。请确认文件有效，或先在有更多内存/专业解码器的环境中转换格式。";
        }
        else
        {
            suggestion = L"文件可能损坏、使用了当前系统不支持的编码变体，或不是有效的图片内容。可确认它在其他查看器/桌面版中能否打开；如果能，请安装相应 Windows 图像扩展或转换为 PNG/JPEG/WebP。";
        }

        const std::wstring stage1 = rustOnly
            ? L"此扩展名被分派到 Rust 解码路径，未尝试 XAML/WIC。"
            : (xamlError.empty() ? L"XAML/WIC 未返回具体错误。" : xamlError);
        const std::wstring stage2 = rustError.empty() ? L"Rust asakoview-image 未返回具体错误。" : rustError;
        StackPanel body;
        body.Spacing(8);
        TextBlock summary;
        summary.Text(name + L"  ·  " + FormatBytes(size) + L"  ·  " +
            (ext.empty() ? L"无扩展名" : L"." + ext));
        summary.FontSize(13);
        summary.TextWrapping(TextWrapping::Wrap);
        summary.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        body.Children().Append(summary);
        TextBlock stages;
        stages.FontSize(12);
        stages.TextWrapping(TextWrapping::Wrap);
        stages.IsTextSelectionEnabled(true);
        stages.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        stages.Text(L"阶段 1 · XAML / WIC\n" + stage1 + L"\n\n阶段 2 · Rust asakoview-image 1.12.0\n" + stage2);
        body.Children().Append(stages);
        TextBlock advice;
        advice.FontSize(12);
        advice.TextWrapping(TextWrapping::Wrap);
        advice.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        advice.Text(L"建议\n" + suggestion);
        body.Children().Append(advice);
        TextBlock privacy;
        privacy.FontSize(11.5);
        privacy.TextWrapping(TextWrapping::Wrap);
        privacy.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        privacy.Text(L"“复制脱敏诊断”只包含扩展名、字节数、错误阶段和建议；本地路径/文件名会被隐藏。");
        body.Children().Append(privacy);
        ScrollViewer scroll;
        scroll.MaxHeight(470);
        scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
        scroll.Content(body);

        ContentDialog dlg;
        dlg.Title(box_value(L"无法打开图片"));
        dlg.PrimaryButtonText(L"复制脱敏诊断");
        dlg.CloseButtonText(L"关闭");
        dlg.DefaultButton(ContentDialogButton::Close);
        dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
        dlg.Content(scroll);

        wchar_t sizeText[64]{};
        swprintf_s(sizeText, L"%llu", static_cast<unsigned long long>(size));
        const std::wstring diagnostic =
            L"AsakoView UWP 图片解码诊断\n扩展名: " + (ext.empty() ? L"（无）" : L"." + ext) +
            L"\n字节数: " + sizeText +
            L"\n阶段 1 XAML/WIC: " + RedactDiagnosticPaths(stage1) +
            L"\n阶段 2 Rust asakoview-image: " + RedactDiagnosticPaths(stage2) +
            L"\n建议: " + suggestion;

        SetWideDialogSizeResources(760.0, 740.0);
        ContentDialogResult result = ContentDialogResult::None;
        try
        {
            result = co_await dlg.ShowAsync();
        }
        catch (...) {}
        ClearWideDialogSizeResources();
        if (result == ContentDialogResult::Primary)
        {
            try
            {
                DataPackage package;
                package.SetText(winrt::hstring(diagnostic));
                Clipboard::SetContent(package);
                ShowToast(L"已复制脱敏诊断信息");
            }
            catch (...)
            {
                ShowToast(L"复制诊断信息失败");
            }
        }
    }

    void MainPage::NavigateImageOffset(std::shared_ptr<TabSession> const& s, int delta)
    {
        if (!s || s->imgEditing) return;
        if (s->imgIsGallery)
        {
            const int n = static_cast<int>(s->imgGalleryPages.size());
            if (n <= 0 || s->imgGalleryIndex < 0) return;
            const int next = s->imgGalleryIndex + delta;
            if (next < 0 || next >= n)
            {
                // 1.13: the in-canvas capsule replaces the global toast while the
                // boundary hint is on. UWP galleries do not wrap, so the toast
                // stays as the fallback when the hint is switched off.
                if (asako::AppPreferences::PictureBoundaryHint()) ShowImageBoundaryHintAsync(s, delta < 0);
                else ShowToast(delta < 0 ? L"已经是第一页了" : L"已经是最后一页了");
                return;
            }
        HideImageBoundaryHint(s);
        s->imgGalleryIndex = next;
        UpdateTopPageCounter(s);
        LoadGalleryPageAsync(s);
        return;
        }
        if (s->imgFolderFiles.size() <= 1)
        {
            ShowToast(L"当前目录下没有其他图片可切换（提示：使用“打开文件夹”或在系统设置开启文件系统权限以自动连看同目录）");
            return;
        }
        int n = static_cast<int>(s->imgFolderFiles.size());
        NavigateImageToIndex(s, ((s->imgFolderIndex + delta) % n + n) % n);
    }

    void MainPage::NavigateImageToIndex(std::shared_ptr<TabSession> const& s, int index)
    {
        if (!s || s->imgEditing) return;
        if (s->imgIsGallery)
        {
            const int n = static_cast<int>(s->imgGalleryPages.size());
            if (index < 0 || index >= n || index == s->imgGalleryIndex) return;
            HideImageBoundaryHint(s);
            s->imgGalleryIndex = index;
            UpdateTopPageCounter(s);
            LoadGalleryPageAsync(s);
            return;
        }
        const int n = static_cast<int>(s->imgFolderFiles.size());
        if (index < 0 || index >= n) return;
        const int from = s->imgFolderIndex;
        HideImageBoundaryHint(s);
        s->imgFolderIndex = index;
        auto next = s->imgFolderFiles[index];
        if (!next) return;
        s->file = next;
        s->title = next.Name().c_str();
        s->path = next.Path().c_str();
        UpdateTopPageCounter(s);
        InitializeImageZoomForSession(s);
        UpdateTabHeader(s);
        UpdateImageFilmstripHighlight(s);
        LoadImageIntoSessionAsync(s, next);
        // 1.13: only a newly reached visible edge hints; single-image folders
        // and in-place jumps never do.
        if (asako::AppPreferences::PictureBoundaryHint() && from != index && n > 1)
        {
            if (index == 0) ShowImageBoundaryHintAsync(s, true);
            else if (index + 1 == n) ShowImageBoundaryHintAsync(s, false);
        }
    }

    void MainPage::RebuildImageFilmstrip(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->imgFilmstripPanel || !s->imgFilmstripScroller) return;
        ++s->imgFilmstripToken;
        const uint64_t token = s->imgFilmstripToken;
        s->imgFilmstripButtons.clear();
        s->imgFilmstripImages.clear();
        s->imgFilmstripThumbState.clear();

        StackPanel list;
        list.Orientation(Orientation::Horizontal);
        list.Spacing(6);
        list.VerticalAlignment(VerticalAlignment::Center);
        const int count = static_cast<int>(s->imgFolderFiles.size());
        if (count <= 0)
        {
            TextBlock loading;
            loading.Text(L"同目录图片加载中…");
            loading.FontSize(12);
            loading.VerticalAlignment(VerticalAlignment::Center);
            loading.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            list.Children().Append(loading);
        }
        else
        {
            s->imgFilmstripButtons.reserve(count);
            s->imgFilmstripImages.reserve(count);
            s->imgFilmstripThumbState.assign(count, 0);
            std::weak_ptr<TabSession> ws = s;
            for (int i = 0; i < count; ++i)
            {
                auto const& file = s->imgFolderFiles[i];
                Button button;
                button.Width(56);
                button.Height(56);
                button.MinWidth(0);
                button.Padding(ThicknessHelper::FromUniformLength(0));
                button.Background(asako::ThemeManager::Brush(Colors::Transparent()));
                button.BorderThickness(ThicknessHelper::FromUniformLength(1));
                button.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
                button.CornerRadius(CornerRadiusHelper::FromUniformRadius(8));
                button.Tag(box_value(i));
                button.HorizontalContentAlignment(HorizontalAlignment::Center);
                button.VerticalContentAlignment(VerticalAlignment::Center);
                if (file) ToolTipService::SetToolTip(button, box_value(hstring(file.Name())));

                Image thumb;
                thumb.Width(48);
                thumb.Height(48);
                thumb.Stretch(Stretch::UniformToFill);
                button.Content(thumb);
                button.Click([this, ws, i](IInspectable const&, RoutedEventArgs const&)
                {
                    if (auto live = ws.lock(); live && i != live->imgFolderIndex) NavigateImageToIndex(live, i);
                });
                list.Children().Append(button);
                s->imgFilmstripButtons.push_back(button);
                s->imgFilmstripImages.push_back(thumb);
            }
        }
        s->imgFilmstripScroller.Content(list);
        UpdateImageFilmstripHighlight(s);

        if (s->imgFilmstripVisible && count > 0)
        {
            auto weak = get_weak();
            auto existingToken = token;
            Dispatcher().RunAsync(CoreDispatcherPriority::Low, [weak, s, existingToken]()
            {
                auto self = weak.get();
                if (!self) return;
                const int n = static_cast<int>(s->imgFolderFiles.size());
                if (n <= 0 || static_cast<int>(s->imgFilmstripThumbState.size()) != n) return;
                const int center = std::clamp(s->imgFolderIndex, 0, n - 1);
                auto scroller = s->imgFilmstripScroller;
                const double pitch = 62.0;
                const double offset = scroller ? scroller.HorizontalOffset() : 0.0;
                const double viewport = scroller ? scroller.ViewportWidth() : 0.0;
                int first; int last;
                if (viewport <= 1.0)
                {
                    first = std::max(0, center - 12);
                    last = std::min(n - 1, center + 12);
                }
                else
                {
                    first = std::clamp(static_cast<int>(offset / pitch) - 3, 0, n - 1);
                    last = std::clamp(static_cast<int>((offset + viewport) / pitch) + 3, 0, n - 1);
                }
                self->LoadImageFilmstripThumbnailsAsync(s, existingToken, first, last);
            });
        }
    }

    winrt::fire_and_forget MainPage::LoadImageFilmstripThumbnailsAsync(std::shared_ptr<TabSession> s, uint64_t token, int first, int last)
    {
        auto lifetime = get_strong();
        if (!s) co_return;
        const int n = static_cast<int>(s->imgFolderFiles.size());
        if (n <= 0 || static_cast<int>(s->imgFilmstripThumbState.size()) != n) co_return;
        first = std::clamp(first, 0, n - 1);
        last = std::clamp(last, 0, n - 1);
        if (last < first) co_return;

        std::vector<Windows::Storage::StorageFile> files;
        std::vector<int> indices;
        files.reserve(static_cast<size_t>(last - first + 1));
        indices.reserve(files.capacity());
        for (int i = first; i <= last; ++i)
        {
            if (s->imgFilmstripThumbState[i] != 0) continue;
            s->imgFilmstripThumbState[i] = 1;
            files.push_back(s->imgFolderFiles[i]);
            indices.push_back(i);
        }
        if (files.empty()) co_return;

        auto dispatcher = Dispatcher();
        for (size_t k = 0; k < files.size(); ++k)
        {
            if (token != s->imgFilmstripToken) co_return;
            if (!files[k]) continue;
            Windows::Storage::FileProperties::StorageItemThumbnail thumb{ nullptr };
            bool failed = false;
            try
            {
                using namespace winrt::Windows::Storage::FileProperties;
                thumb = co_await files[k].GetThumbnailAsync(ThumbnailMode::PicturesView, 96, ThumbnailOptions::UseCurrentScale);
            }
            catch (...)
            {
                failed = true;
            }
            co_await winrt::resume_foreground(dispatcher);
            if (token != s->imgFilmstripToken) co_return;
            if (k >= indices.size()) continue;
            const int index = indices[k];
            if (index < 0 || index >= static_cast<int>(s->imgFilmstripImages.size()) ||
                index >= static_cast<int>(s->imgFilmstripThumbState.size()))
            {
                continue;
            }
            if (!failed && thumb)
            {
                try
                {
                    BitmapImage bmp;
                    co_await bmp.SetSourceAsync(thumb);
                    if (token == s->imgFilmstripToken && index < static_cast<int>(s->imgFilmstripImages.size()))
                    {
                        s->imgFilmstripImages[index].Source(bmp);
                    }
                }
                catch (...) {}
            }
            if (token == s->imgFilmstripToken && index < static_cast<int>(s->imgFilmstripThumbState.size()))
            {
                s->imgFilmstripThumbState[index] = 2;
            }
        }
    }

    winrt::fire_and_forget MainPage::LoadImageHoverThumbnailAsync(std::shared_ptr<TabSession> s, uint64_t token, int index)
    {
        auto lifetime = get_strong();
        if (!s || index < 0 || index >= static_cast<int>(s->imgFolderFiles.size())) co_return;
        const StorageFile file = s->imgFolderFiles[index];
        if (!file) co_return;
        auto dispatcher = Dispatcher();
        Windows::Storage::FileProperties::StorageItemThumbnail thumb{ nullptr };
        bool failed = false;
        try
        {
            using namespace winrt::Windows::Storage::FileProperties;
            thumb = co_await file.GetThumbnailAsync(ThumbnailMode::PicturesView, 160, ThumbnailOptions::UseCurrentScale);
        }
        catch (...)
        {
            failed = true;
        }
        co_await winrt::resume_foreground(dispatcher);
        if (token != s->imgHoverThumbToken || !s->imgFolderHoverImage) co_return;
        if (!failed && thumb)
        {
            try
            {
                BitmapImage bmp;
                co_await bmp.SetSourceAsync(thumb);
                if (token == s->imgHoverThumbToken && s->imgFolderHoverImage)
                {
                    s->imgFolderHoverImage.Source(bmp);
                }
            }
            catch (...) {}
        }
        else
        {
            s->imgFolderHoverImage.Source(ImageSource{ nullptr });
        }
    }

    void MainPage::UpdateImageFilmstripHighlight(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        for (size_t i = 0; i < s->imgFilmstripButtons.size(); ++i)
        {
            auto button = s->imgFilmstripButtons[i];
            if (!button) continue;
            const bool current = static_cast<int>(i) == s->imgFolderIndex;
            button.BorderBrush(asako::ThemeManager::Brush(current ? m_palette.accent : m_palette.line));
        }
        if (s->imgFilmstripVisible && s->imgFilmstripScroller && s->imgFolderIndex >= 0)
        {
            try
            {
                const double pitch = 62.0;
                const double wanted = static_cast<double>(s->imgFolderIndex) * pitch;
                const double view = s->imgFilmstripScroller.ViewportWidth();
                const double offset = s->imgFilmstripScroller.HorizontalOffset();
                if (wanted < offset || wanted + 56.0 > offset + view)
                {
                    s->imgFilmstripScroller.ChangeView(wanted, nullptr, nullptr, true);
                }
            }
            catch (...) {}
        }
        if (s->imgFolderSlider)
        {
            const int count = static_cast<int>(s->imgFolderFiles.size());
            s->imgFolderSlider.Visibility(count > 1 ? Visibility::Visible : Visibility::Collapsed);
            if (count > 1)
            {
                s->imgFolderSlider.Maximum(static_cast<double>(count - 1));
                s->imgFolderSlider.Value(static_cast<double>(std::clamp(s->imgFolderIndex, 0, count - 1)));
            }
        }
    }

    winrt::fire_and_forget MainPage::ProbeImagePsdLayersAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->imgIsGallery || s->path.empty()) co_return;
        const auto ext = asako::DocumentTypes::LowerExt(s->path);
        if (ext != L"psd" && ext != L"psb") co_return;
        const uint64_t token = ++s->imgPsdProbeToken;
        s->imgPsdLayersAvailable = false;
        s->imgPsdLayers.clear();
        s->imgPsdVisibility.clear();
        if (s->imgPsdLayersButton) s->imgPsdLayersButton.Visibility(Visibility::Collapsed);
        const std::string path8 = WideToUtf8Str(s->path);
        auto dispatcher = Dispatcher();
        co_await winrt::resume_background();
        auto result = asako::RustFfi::Instance().ProbePsdLayersJson(path8);
        co_await winrt::resume_foreground(dispatcher);
        if (token != s->imgPsdProbeToken || !result.first) co_return;
        try
        {
            auto root = JsonObject::Parse(hstring(Utf8ToWideStr(result.second)));
            if (!root.GetNamedBoolean(L"available", false) || !root.GetNamedBoolean(L"multiple", false)) co_return;
            std::vector<ImagePsdLayerInfo> layers;
            auto array = root.GetNamedArray(L"layers");
            for (auto const& value : array)
            {
                auto object = value.GetObject();
                ImagePsdLayerInfo layer;
                layer.id = static_cast<uint32_t>(object.GetNamedNumber(L"id", 0));
                layer.name = std::wstring(object.GetNamedString(L"name", L""));
                layer.visible = object.GetNamedBoolean(L"visible", true);
                layer.depth = static_cast<uint32_t>(object.GetNamedNumber(L"depth", 0));
                layer.blend = std::wstring(object.GetNamedString(L"blend", L""));
                const auto kind = std::wstring(object.GetNamedString(L"kind", L"normal"));
                layer.groupStart = kind == L"group_start";
                layer.groupEnd = kind == L"group_end";
                layer.adjustment = kind == L"adjustment";
                layers.push_back(std::move(layer));
            }
            if (layers.size() < 2) co_return;
            s->imgPsdLayers = std::move(layers);
            s->imgPsdLayersAvailable = true;
            if (s->imgPsdLayersButton) s->imgPsdLayersButton.Visibility(Visibility::Visible);
        }
        catch (...) {}
    }

    winrt::fire_and_forget MainPage::RenderImagePsdLayersAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->path.empty() || !s->imgPsdLayersAvailable || s->imgPsdLayers.empty()) co_return;
        const uint64_t token = ++s->imgPsdRenderToken;
        JsonObject visibility;
        for (auto const& [id, visible] : s->imgPsdVisibility)
        {
            visibility.Insert(winrt::to_hstring(id), JsonValue::CreateBooleanValue(visible));
        }
        const std::wstring visibilityWide(visibility.Stringify());
        const std::string visibility8 = WideToUtf8Str(visibilityWide);
        const std::string path8 = WideToUtf8Str(s->path);
        auto dispatcher = Dispatcher();
        co_await winrt::resume_background();
        auto preview = asako::RustFfi::Instance().RenderPsdLayers(path8, visibility8, 4096);
        co_await winrt::resume_foreground(dispatcher);
        if (token != s->imgPsdRenderToken) co_return;
        if (!preview.ok)
        {
            if (s->imgPsdStatusText) s->imgPsdStatusText.Text(L"图层预览失败：" + winrt::hstring(Utf8ToWideStr(preview.error)));
            ShowToast(L"PSD 图层预览失败：" + winrt::hstring(Utf8ToWideStr(preview.error)));
            co_return;
        }
        if (!s->imgControl) co_return;
        WriteableBitmap bitmap(static_cast<int>(preview.width), static_cast<int>(preview.height));
        auto access = bitmap.PixelBuffer().as<::Windows::Storage::Streams::IBufferByteAccess>();
        byte* dst = nullptr;
        check_hresult(access->Buffer(&dst));
        std::memcpy(dst, preview.bgra.data(), preview.bgra.size());
        bitmap.Invalidate();
        s->imgControl.Source(bitmap);
        s->imgPixelW = preview.width;
        s->imgPixelH = preview.height;
        s->imgPsdApproximate = preview.approximate;
        if (s->imgPsdStatusText)
        {
            s->imgPsdStatusText.Text(preview.approximate
                ? L"当前为近似合成：可见的调整层/特效未完全重放。"
                : L"图层合成已更新。");
        }
        UpdateImageLayout(s);
    }

    winrt::fire_and_forget MainPage::LoadImageIntoSessionAsync(std::shared_ptr<TabSession> s, StorageFile file)
    {
        auto lifetime = get_strong();
        if (!s) co_return;
        if (s->imgSvgSourcePath != s->path)
        {
            s->imgSvgSourceMode = false;
            s->imgSvgSourceToken++;
            s->imgSvgSourceText.clear();
            s->imgSvgSourcePath = s->path;
        }
        ApplySvgSourceMode(s);
        s->imgPsdProbeToken++;
        s->imgPsdRenderToken++;
        s->imgPsdLayers.clear();
        s->imgPsdVisibility.clear();
        s->imgPsdLayersAvailable = false;
        s->imgPsdStatusText = nullptr;
        if (s->imgPsdLayersButton) s->imgPsdLayersButton.Visibility(Visibility::Collapsed);
        try
        {
            auto props = co_await file.GetBasicPropertiesAsync();
            s->imgFileSize = props.Size();
            bool usedRustFallback = false;
            bool primaryDecodeFailed = false;
            std::wstring xamlError;
            try
            {
                auto stream = co_await file.OpenAsync(FileAccessMode::Read);
                BitmapImage bmp;
                co_await bmp.SetSourceAsync(stream);
                s->imgPixelW = static_cast<uint32_t>(bmp.PixelWidth());
                s->imgPixelH = static_cast<uint32_t>(bmp.PixelHeight());
                s->imgDecodeLabel = L"XAML / WIC";
                if (s->imgControl) s->imgControl.Source(bmp);
            }
            catch (hresult_error const& ex)
            {
                xamlError = DescribeHresult(ex);
                primaryDecodeFailed = true;
            }
            catch (...)
            {
                xamlError = L"XAML/WIC 返回未知错误。";
                primaryDecodeFailed = true;
            }
            if (primaryDecodeFailed)
            {
                // 1.10.0 格式兼容：XAML/WIC 缺少可选编解码器或拒绝异常容器时，
        // 使用 asakoview-image 1.12.0 的内建解码与受控 WIC 回退生成预览。
                auto buf = co_await FileIO::ReadBufferAsync(file);
                std::vector<uint8_t> bytes(buf.Length());
                if (!bytes.empty())
                {
                    auto reader = DataReader::FromBuffer(buf);
                    reader.ReadBytes(bytes);
                }
                std::optional<asako::FfiBitmap> decoded;
                asako::FfiBytesResult detailed;
                const auto ext8 = WideToUtf8Str(asako::DocumentTypes::LowerExt(file.Name()));
                auto dispatcher = Dispatcher();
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
                    ShowImageDecodeFailureAsync(file, xamlError, rustError, false);
                    co_return;
                }
                s->imgPixelW = decoded->width;
                s->imgPixelH = decoded->height;
                s->imgDecodeLabel = L"Rust asakoview-image（回退预览）";
                if (s->imgControl)
                {
                    WriteableBitmap wb(static_cast<int>(decoded->width), static_cast<int>(decoded->height));
                    auto access = wb.PixelBuffer().as<::Windows::Storage::Streams::IBufferByteAccess>();
                    byte* dst = nullptr;
                    check_hresult(access->Buffer(&dst));
                    std::memcpy(dst, decoded->bgra.data(), decoded->bgra.size());
                    wb.Invalidate();
                    s->imgControl.Source(wb);
                }
                usedRustFallback = true;
            }
            if (s->imgControl) UpdateImageLayout(s);
            if (s->imgInfoText)
            {
                wchar_t buf[256]{};
                const wchar_t* suffix = usedRustFallback ? L"  ·  Rust 回退" : L"";
                if (s->imgFolderFiles.size() > 1 && s->imgFolderIndex >= 0)
                {
                    swprintf_s(buf, L"%d / %zu  ·  %u × %u px  ·  %s%s",
                        s->imgFolderIndex + 1, s->imgFolderFiles.size(),
                        s->imgPixelW, s->imgPixelH, FormatBytes(s->imgFileSize).c_str(), suffix);
                }
                else
                {
                    swprintf_s(buf, L"%u × %u px  ·  %s%s",
                        s->imgPixelW, s->imgPixelH, FormatBytes(s->imgFileSize).c_str(), suffix);
                }
                s->imgInfoText.Text(buf);
            }
            UpdateImageFilmstripHighlight(s);
            const auto ext = asako::DocumentTypes::LowerExt(s->path);
            if (ext == L"psd" || ext == L"psb") ProbeImagePsdLayersAsync(s);
        }
        catch (hresult_error const& ex)
        {
            ShowImageDecodeFailureAsync(file, DescribeHresult(ex), L"读取源文件后未能进入解码阶段。", false);
        }
    }

    winrt::fire_and_forget MainPage::PopulateSiblingImagesAsync(std::shared_ptr<TabSession> s, StorageFile file)
    {
        auto lifetime = get_strong();
        try
        {
            StorageFolder parent{ nullptr };
            if (m_rootFolder)
            {
                std::wstring fPath(file.Path());
                std::wstring rPath(m_rootFolder.Path());
                if (!rPath.empty() && fPath.rfind(rPath, 0) == 0)
                {
                    parent = m_rootFolder;
                }
            }
            if (!parent)
            {
                parent = co_await file.GetParentAsync();
            }
            if (!parent) co_return;

            auto files = co_await parent.GetFilesAsync();
            std::vector<StorageFile> imgs;
            for (auto const& f : files)
            {
                if (asako::DocumentTypes::IsImageExtension(f.Name().c_str()))
                {
                    imgs.push_back(f);
                }
            }
            std::sort(imgs.begin(), imgs.end(), [](StorageFile const& a, StorageFile const& b)
            {
                return std::wstring_view(a.Name()) < std::wstring_view(b.Name());
            });

            int found = -1;
            for (size_t i = 0; i < imgs.size(); ++i)
            {
                if (imgs[i].Path() == file.Path())
                {
                    found = static_cast<int>(i);
                    break;
                }
            }
        s->imgFolderFiles = std::move(imgs);
        s->imgFolderIndex = found;
        UpdateTopPageCounter(s);
            if (s->imgInfoText && s->imgFolderFiles.size() > 1 && s->imgFolderIndex >= 0)
            {
                wchar_t buf[256]{};
                swprintf_s(buf, L"%d / %zu  ·  %u × %u px  ·  %s",
                    s->imgFolderIndex + 1, s->imgFolderFiles.size(),
                    s->imgPixelW, s->imgPixelH, FormatBytes(s->imgFileSize).c_str());
                s->imgInfoText.Text(buf);
            }
            RebuildImageFilmstrip(s);
        }
        catch (...)
        {
            // Expected inside AppContainer if broadFileSystemAccess is disabled or user picked a single file
        }
    }

    // ------------------------------------------------------------------------
    // Text / Markdown / Code View
    // ------------------------------------------------------------------------
}
