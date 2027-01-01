#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"
#include "Core/PdfTextLayout.h"
#include "Core/PdfMarkdownLayout.h"
#include "Core/PdfDocxContainer.h"
#include "Core/PdfPageImageLayout.h"
#include "Core/PdfPageExportPlan.h"
#include "Core/PdfImagePdfWriter.h"

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        struct PdfDisplayRect
        {
            double x = 0;
            double y = 0;
            double w = 0;
            double h = 0;
            bool valid = false;
        };

        void AppendPdfCodepoint(std::wstring& out, uint32_t cp)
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

        std::wstring FormatPdfTextPage(asako::PdfTextPage const& page)
        {
            std::vector<asako::PdfLayoutGlyph> glyphs;
            glyphs.reserve(page.chars.size());
            for (auto const& ch : page.chars)
            {
                glyphs.push_back({ ch.codepoint, ch.left, ch.bottom, ch.right, ch.top });
            }
            return asako::FormatPdfPageText(glyphs, page.heightPt);
        }

        std::wstring FormatPdfMarkdownPage(asako::PdfTextPage const& page)
        {
            std::vector<asako::PdfLayoutGlyph> glyphs;
            glyphs.reserve(page.chars.size());
            for (auto const& ch : page.chars)
            {
                glyphs.push_back({ ch.codepoint, ch.left, ch.bottom, ch.right, ch.top });
            }
            return asako::FormatPdfPageMarkdown(glyphs, page.heightPt);
        }

        std::vector<asako::PdfMarkdownBlock> BuildPdfMarkdownPageBlocks(asako::PdfTextPage const& page)
        {
            std::vector<asako::PdfLayoutGlyph> glyphs;
            glyphs.reserve(page.chars.size());
            for (auto const& ch : page.chars)
            {
                glyphs.push_back({ ch.codepoint, ch.left, ch.bottom, ch.right, ch.top });
            }
            return asako::BuildPdfMarkdownBlocks(glyphs, page.heightPt);
        }

        Windows::UI::Color PdfAnnotationColor(int index, uint8_t alpha = 255)
        {
            switch (index)
            {
            case 1: return ColorHelper::FromArgb(alpha, 116, 198, 138); // Sage
            case 2: return ColorHelper::FromArgb(alpha, 104, 178, 232); // Sky
            case 3: return ColorHelper::FromArgb(alpha, 235, 134, 146); // Rose
            default: return ColorHelper::FromArgb(alpha, 245, 200, 76); // Amber
            }
        }

        Windows::UI::Color PdfAnnotationColor(PdfAnnotationData const& a, uint8_t alpha = 255)
        {
            if (a.customColor)
            {
                return ColorHelper::FromArgb(
                    alpha,
                    static_cast<uint8_t>((a.customRgb >> 16) & 0xFF),
                    static_cast<uint8_t>((a.customRgb >> 8) & 0xFF),
                    static_cast<uint8_t>(a.customRgb & 0xFF));
            }
            return PdfAnnotationColor(a.color, alpha);
        }

        std::wstring PdfAnnotationKindName(int kind)
        {
            switch (kind)
            {
            case 1: return L"下划线";
            case 2: return L"删除线";
            case 3: return L"墨迹";
            case 4: return L"便签";
            default: return L"高亮";
            }
        }

        std::wstring PdfBookKey(std::shared_ptr<TabSession> const& s)
        {
            if (!s) return {};
            return !s->path.empty() ? s->path : s->title;
        }

        std::wstring GetPdfNotebookPath()
        {
            try
            {
                return std::wstring(ApplicationData::Current().LocalFolder().Path()) + L"\\annotations\\notebook.toml";
            }
            catch (...)
            {
                return {};
            }
        }

        // Stored annotation rects use unrotated page points with a top-left origin,
        // matching asakoview-core::annotation and the desktop reader's sidecar.
        PdfDisplayRect PdfPageRectToDisplayRect(
            double x,
            double yTop,
            double w,
            double h,
            float pageW,
            float pageH,
            int rotQuarter,
            double dispW,
            double dispH)
        {
            PdfDisplayRect out{};
            if (w <= 0 || h <= 0 || pageW <= 0 || pageH <= 0 || dispW <= 0 || dispH <= 0) return out;
            auto mapPoint = [&](double nx, double ny) -> std::pair<double, double>
            {
                double dx = nx, dy = ny;
                switch (rotQuarter & 3)
                {
                case 1: dx = 1.0 - ny; dy = nx; break;
                case 2: dx = 1.0 - nx; dy = 1.0 - ny; break;
                case 3: dx = ny; dy = 1.0 - nx; break;
                default: break;
                }
                return { dx * dispW, dy * dispH };
            };
            double nx1 = x / pageW, ny1 = yTop / pageH;
            double nx2 = (x + w) / pageW, ny2 = (yTop + h) / pageH;
            auto [ax, ay] = mapPoint(nx1, ny1);
            auto [bx, by] = mapPoint(nx2, ny2);
            auto [cx, cy] = mapPoint(nx1, ny2);
            auto [dx, dy] = mapPoint(nx2, ny1);
            out.x = std::min({ ax, bx, cx, dx });
            out.y = std::min({ ay, by, cy, dy });
            out.w = std::max({ ax, bx, cx, dx }) - out.x;
            out.h = std::max({ ay, by, cy, dy }) - out.y;
            out.valid = (out.w > 0.05 && out.h > 0.05);
            return out;
        }

        // Stored annotations use unrotated crop-relative page points (top-left
        // origin), matching asakoview-core. Apply the PDF page's intrinsic
        // /Rotate first, then the user's viewing rotation.
        PdfDisplayRect PdfPageSpaceRectToDisplayRect(
            double x,
            double yTop,
            double w,
            double h,
            float cropWidth,
            float cropHeight,
            int intrinsicRot,
            float rotatedWidth,
            float rotatedHeight,
            int userRot,
            double dispW,
            double dispH)
        {
            if (w <= 0 || h <= 0 || cropWidth <= 0 || cropHeight <= 0 ||
                rotatedWidth <= 0 || rotatedHeight <= 0)
            {
                return {};
            }
            double rx = x, ry = yTop, rw = w, rh = h;
            switch (intrinsicRot & 3)
            {
            case 1: rx = cropHeight - yTop - h; ry = x; rw = h; rh = w; break;
            case 2: rx = cropWidth - x - w; ry = cropHeight - yTop - h; rw = w; rh = h; break;
            case 3: rx = yTop; ry = cropWidth - x - w; rw = h; rh = w; break;
            default: break;
            }
            return PdfPageRectToDisplayRect(
                rx, ry, rw, rh, rotatedWidth, rotatedHeight, userRot, dispW, dispH);
        }

        Windows::Foundation::Point PdfPageSpacePointToDisplay(
            double x,
            double yTop,
            float cropWidth,
            float cropHeight,
            int intrinsicRot,
            float rotatedWidth,
            float rotatedHeight,
            int userRot,
            double dispW,
            double dispH)
        {
            if (cropWidth <= 0 || cropHeight <= 0 || rotatedWidth <= 0 || rotatedHeight <= 0)
            {
                return Windows::Foundation::Point{ 0.0f, 0.0f };
            }
            double nx = x / cropWidth;
            double ny = yTop / cropHeight;
            double dx = nx, dy = ny;
            switch (intrinsicRot & 3)
            {
            case 1: dx = 1.0 - ny; dy = nx; break;
            case 2: dx = 1.0 - nx; dy = 1.0 - ny; break;
            case 3: dx = ny; dy = 1.0 - nx; break;
            default: break;
            }
            double ux = dx, uy = dy;
            switch (userRot & 3)
            {
            case 1: ux = 1.0 - dy; uy = dx; break;
            case 2: ux = 1.0 - dx; uy = 1.0 - dy; break;
            case 3: ux = dy; uy = 1.0 - dx; break;
            default: break;
            }
            return Windows::Foundation::Point{
                static_cast<float>(ux * dispW), static_cast<float>(uy * dispH) };
        }

        // Convert a raw PDFium rectangle (bottom-left origin, page/user space)
        // through the crop box and intrinsic rotation into display DIPs.
        PdfDisplayRect PdfRawRectToDisplayRect(
            double left,
            double bottom,
            double right,
            double top,
            asako::PdfTextPage const& text,
            int userRot,
            double dispW,
            double dispH)
        {
            if (right <= left || top <= bottom) return {};
            if (!(text.cropWidth > 0) || !(text.cropHeight > 0))
            {
                // Older/unknown geometry: assume PDFium already returned
                // coordinates in the displayed page space.
                return PdfPageRectToDisplayRect(
                    left, text.heightPt - top, right - left, top - bottom,
                    text.widthPt, text.heightPt, userRot, dispW, dispH);
            }
            return PdfPageSpaceRectToDisplayRect(
                left - text.cropLeft,
                (text.cropBottom + text.cropHeight) - top,
                right - left,
                top - bottom,
                text.cropWidth,
                text.cropHeight,
                text.intrinsicRotation,
                text.widthPt,
                text.heightPt,
                userRot,
                dispW,
                dispH);
        }

        PdfDisplayRect PdfCharToDisplayRect(
            asako::PdfTextChar const& ch,
            asako::PdfTextPage const& text,
            int rotQuarter,
            double dispW,
            double dispH)
        {
            return PdfRawRectToDisplayRect(
                ch.left, ch.bottom, ch.right, ch.top, text, rotQuarter, dispW, dispH);
        }

        std::pair<double, double> DisplayPointToPageNormalized(
            double x,
            double y,
            double dispW,
            double dispH,
            int rotQuarter)
        {
            double u = (dispW > 0) ? x / dispW : 0.0;
            double v = (dispH > 0) ? y / dispH : 0.0;
            u = std::clamp(u, 0.0, 1.0);
            v = std::clamp(v, 0.0, 1.0);
            switch (rotQuarter & 3)
            {
            case 1: return { v, 1.0 - u };     // inverse of clockwise 90°
            case 2: return { 1.0 - u, 1.0 - v };
            case 3: return { 1.0 - v, u };
            default: return { u, v };
            }
        }

        Windows::Foundation::Point PageNormalizedToDisplay(
            double nx,
            double ny,
            int rotQuarter,
            double dispW,
            double dispH)
        {
            double dx = nx, dy = ny;
            switch (rotQuarter & 3)
            {
            case 1: dx = 1.0 - ny; dy = nx; break;
            case 2: dx = 1.0 - nx; dy = 1.0 - ny; break;
            case 3: dx = ny; dy = 1.0 - nx; break;
            default: break;
            }
            return Windows::Foundation::Point{ static_cast<float>(dx * dispW), static_cast<float>(dy * dispH) };
        }

        bool BuildPdfSelectionAnnotationGeometry(
            asako::PdfTextPage const& text,
            int from,
            int to,
            std::vector<PdfAnnotRect>& rects,
            std::wstring& excerpt)
        {
            rects.clear();
            excerpt.clear();
            if (text.chars.empty() || text.widthPt <= 0 || text.heightPt <= 0) return false;
            from = std::max(0, from);
            to = std::min<int>(static_cast<int>(text.chars.size()) - 1, to);
            if (to < from) return false;

            for (int i = from; i <= to; ++i)
            {
                auto const& ch = text.chars[i];
                if (ch.codepoint == L'\r' || ch.codepoint == L'\n' || ch.codepoint == L'\t')
                {
                    if (!excerpt.empty() && excerpt.back() != L' ') excerpt.push_back(L' ');
                    continue;
                }
                AppendPdfCodepoint(excerpt, ch.codepoint);
                double w = static_cast<double>(ch.right) - ch.left;
                double h = static_cast<double>(ch.top) - ch.bottom;
                if (w <= 0.01 || h <= 0.01) continue;
                PdfAnnotRect nr;
                if (text.cropWidth > 0 && text.cropHeight > 0)
                {
                    nr.x = ch.left - text.cropLeft;
                    nr.y = (text.cropBottom + text.cropHeight) - ch.top;
                }
                else
                {
                    nr.x = ch.left;
                    nr.y = text.heightPt - ch.top;
                }
                nr.width = w;
                nr.height = h;

                bool merged = false;
                for (auto& old : rects)
                {
                    double oldCenter = old.y + old.height * 0.5;
                    double newCenter = nr.y + nr.height * 0.5;
                    double gap = nr.x - (old.x + old.width);
                    if (std::abs(oldCenter - newCenter) <= std::max(old.height, nr.height) * 0.45 &&
                        gap <= std::max(12.0, std::max(old.height, nr.height) * 2.0))
                    {
                        double left = std::min(old.x, nr.x);
                        double right = std::max(old.x + old.width, nr.x + nr.width);
                        double top = std::min(old.y, nr.y);
                        double bottom = std::max(old.y + old.height, nr.y + nr.height);
                        old.x = left;
                        old.y = top;
                        old.width = right - left;
                        old.height = bottom - top;
                        merged = true;
                        break;
                    }
                }
                if (!merged) rects.push_back(nr);
            }

            while (!excerpt.empty() && (excerpt.front() == L' ' || excerpt.front() == L'\t')) excerpt.erase(excerpt.begin());
            while (!excerpt.empty() && (excerpt.back() == L' ' || excerpt.back() == L'\t')) excerpt.pop_back();
            if (excerpt.size() > 200) excerpt = excerpt.substr(0, 200) + L"…";
            return !rects.empty();
        }

        std::wstring PdfJsonNumber(double value)
        {
            wchar_t buf[64]{};
            swprintf_s(buf, L"%.15g", value);
            return buf;
        }

        std::wstring PdfJsonQuote(std::wstring_view value)
        {
            return std::wstring(JsonValue::CreateStringValue(winrt::hstring(std::wstring(value))).Stringify());
        }

        std::wstring BuildPdfAnnotationsJson(std::vector<PdfAnnotationData> const& annotations)
        {
            std::wstring json = L"[";
            for (size_t i = 0; i < annotations.size(); ++i)
            {
                auto const& a = annotations[i];
                if (i > 0) json.push_back(L',');
                std::wstring colorJson;
                if (a.customColor)
                {
                    // 1.9.0 的 Color::Custom 是 externally-tagged 枚举：
                    // {"Custom":[r,g,b]}。必须按原值回写，避免把桌面端自定义色降级为预设。
                    colorJson = L"{\"Custom\":[" +
                        std::to_wstring((a.customRgb >> 16) & 0xFF) + L"," +
                        std::to_wstring((a.customRgb >> 8) & 0xFF) + L"," +
                        std::to_wstring(a.customRgb & 0xFF) + L"]}";
                }
                else
                {
                    const wchar_t* colors[4] = { L"Amber", L"Sage", L"Sky", L"Rose" };
                    const wchar_t* color = colors[std::clamp(a.color, 0, 3)];
                    colorJson = PdfJsonQuote(color);
                }
                json += L"{\"annotation\":{\"id\":" + std::to_wstring(a.id) +
                    L",\"page\":" + std::to_wstring(a.page) +
                    L",\"color\":" + colorJson + L",\"mark\":";
                if (a.kind >= 0 && a.kind <= 2)
                {
                    const wchar_t* markName = a.kind == 1 ? L"Underline" : (a.kind == 2 ? L"Strikeout" : L"Highlight");
                    json += L"{" + PdfJsonQuote(markName) + L":[";
                    for (size_t r = 0; r < a.rects.size(); ++r)
                    {
                        auto const& rc = a.rects[r];
                        if (r > 0) json.push_back(L',');
                        json += L"{\"x\":" + PdfJsonNumber(rc.x) + L",\"y\":" + PdfJsonNumber(rc.y) +
                            L",\"width\":" + PdfJsonNumber(rc.width) + L",\"height\":" + PdfJsonNumber(rc.height) + L"}";
                    }
                    json += L"]}";
                }
                else if (a.kind == 3)
                {
                    json += L"{\"Ink\":{\"strokes\":[";
                    for (size_t st = 0; st < a.strokes.size(); ++st)
                    {
                        if (st > 0) json.push_back(L',');
                        json.push_back(L'[');
                        auto const& stroke = a.strokes[st];
                        for (size_t pi = 0; pi < stroke.size(); ++pi)
                        {
                            if (pi > 0) json.push_back(L',');
                            json += L"[" + PdfJsonNumber(stroke[pi].first) + L"," + PdfJsonNumber(stroke[pi].second) + L"]";
                        }
                        json.push_back(L']');
                    }
                    json += L"],\"width\":" + PdfJsonNumber(a.inkWidth) + L"}}";
                }
                else
                {
                    json += L"{\"Note\":{\"position\":[" + PdfJsonNumber(a.noteX) + L"," + PdfJsonNumber(a.noteY) +
                        L"],\"text\":" + PdfJsonQuote(a.noteText) + L"}}";
                }
                json += L"},\"excerpt\":" + PdfJsonQuote(a.excerpt) + L"}";
            }
            json += L"]";
            return json;
        }
    }


    // ------------------------------------------------------------------------
    // PDF Viewer View
    // ------------------------------------------------------------------------
    FrameworkElement MainPage::BuildPdfView(std::shared_ptr<TabSession> const& s)
    {
        if (!s->pdfAnnotLoaded) LoadPdfAnnotations(s);
        if (!s->bottomBarFoldInitialized)
        {
            s->bottomBarFolded = asako::AppPreferences::PdfHudFolded();
            s->bottomBarFoldInitialized = true;
        }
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

        Grid layout;
        RowDefinition r0; r0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r1; r1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r2; r2.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        RowDefinition r3; r3.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        layout.RowDefinitions().Append(r0);
        layout.RowDefinitions().Append(r1);
        layout.RowDefinitions().Append(r2);
        layout.RowDefinitions().Append(r3);

        // Toolbar
        Border toolbar;
        toolbar.Background(asako::ThemeManager::Brush(m_palette.surface));
        toolbar.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        toolbar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        toolbar.Padding(ThicknessHelper::FromLengths(10, 5, 10, 5));

        StackPanel bar;
        bar.Orientation(Orientation::Horizontal);
        bar.Spacing(4);

        std::weak_ptr<TabSession> ws = s;
        auto prevBtn = MakeToolbarButton(L"\uE76B", L"上一页", L"上一页 (←)", m_palette);
        prevBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            int step = s->pdfDoublePage ? 2 : 1;
            if (s->pdfPageIndex > 0)
            {
                NavigatePdfToPage(s, s->pdfPageIndex - step);
            }
        });
        auto nextBtn = MakeToolbarButton(L"\uE76C", L"下一页", L"下一页 (→)", m_palette);
        nextBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            int step = s->pdfDoublePage ? 2 : 1;
            if (s->pdfPageIndex + step < s->pdfPageCount)
            {
                NavigatePdfToPage(s, s->pdfPageIndex + step);
            }
        });

        auto zoomOutBtn = MakeToolbarButton(L"\uE71F", L"", L"缩小 (Ctrl+-)", m_palette);
        zoomOutBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->pdfZoomMode >= 0) { s->pdfZoom = EffectivePdfZoom(s); s->pdfZoomMode = -1; }
            s->pdfZoom = std::max(0.25, s->pdfZoom * 0.85);
            RenderPdfSessionAsync(s);
            RecordPdfManualZoom(s);
        });

        TextBlock zoomTb;
        zoomTb.FontSize(12.5);
        zoomTb.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        zoomTb.VerticalAlignment(VerticalAlignment::Center);
        zoomTb.MinWidth(68);
        zoomTb.TextAlignment(TextAlignment::Center);
        wchar_t zbuf[32]{};
        if (s->pdfZoomMode == 0) wcscpy_s(zbuf, L"适应");
        else if (s->pdfZoomMode == 1) wcscpy_s(zbuf, L"适宽");
        else if (s->pdfZoomMode == 2) wcscpy_s(zbuf, L"100%");
        else swprintf_s(zbuf, L"%d%%", static_cast<int>(std::round(s->pdfZoom * 100.0)));
        zoomTb.Text(zbuf);
        s->pdfZoomText = zoomTb;

        auto zoomInBtn = MakeToolbarButton(L"\uE8A3", L"", L"放大 (Ctrl+=)", m_palette);
        zoomInBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->pdfZoomMode >= 0) { s->pdfZoom = EffectivePdfZoom(s); s->pdfZoomMode = -1; }
            s->pdfZoom = std::min(4.0, s->pdfZoom * 1.18);
            RenderPdfSessionAsync(s);
            RecordPdfManualZoom(s);
        });

        auto fitResetBtn = MakeToolbarButton(L"\uE740", L"适应", L"自适应窗口 (Ctrl+0)", m_palette);
        fitResetBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            ChoosePdfZoomMode(s, 0);
        });
        auto fitWidthBtn = MakeToolbarButton(L"", L"适宽", L"适应宽度 (Ctrl+1)", m_palette);
        fitWidthBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            ChoosePdfZoomMode(s, 1);
        });
        auto actualSizeBtn = MakeToolbarButton(L"", L"100%", L"实际大小 (Ctrl+2)", m_palette);
        actualSizeBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            ChoosePdfZoomMode(s, 2);
        });

        auto spreadBtn = MakeToolbarButton(L"\uE736", s->pdfDoublePage ? L"单页" : L"双页对开", L"切换单页 / 双页对开", m_palette);
        spreadBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            s->pdfDoublePage = !s->pdfDoublePage;
            s->view = BuildPdfView(s);
            if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
            RenderPdfSessionAsync(s);
        });

        auto rotateBtn = MakeToolbarButton(L"\uE7AD", L"旋转", L"顺时针旋转 90°", m_palette);
        rotateBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            s->pdfRotation = (s->pdfRotation + 1) & 3;
            RenderPdfSessionAsync(s);
        });

        const std::wstring paperLabel = std::wstring(L"纸面：") + s->readingPaper.name;
        auto paperBtn = MakeToolbarButton(L"\uE790",
            paperLabel.c_str(),
            L"选择纸面颜色预设（内置或自定义）：仅映射中性纸墨，彩色插图保持原色", m_palette);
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
                    live->view = BuildPdfView(live);
                    if (GetActiveSession() == live) TabContentPresenter().Content(live->view);
                    RenderPdfSessionAsync(live);
                });
                fly.Items().Append(item);
            }
            fly.ShowAt(anchor);
        });

        auto outlineBtn = MakeToolbarButton(L"\uE8FD", L"目录", L"查看 PDF 书签大纲", m_palette);
        outlineBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            auto marks = asako::PdfEngine::Instance().GetBookmarks(s->pdfDocId);
            MenuFlyout fly;
            if (marks.empty())
            {
                MenuFlyoutItem empty;
                empty.Text(asako::PdfEngine::Instance().ActiveBackend() == asako::PdfBackend::WinRtPdf
                    ? L"Windows.Data.Pdf 只读回退后端暂不支持书签目录"
                    : L"此 PDF 没有嵌入书签目录");
                empty.IsEnabled(false);
                fly.Items().Append(empty);
            }
            else
            {
                size_t limit = std::min<size_t>(marks.size(), 80);
                for (size_t i = 0; i < limit; ++i)
                {
                    auto const& m = marks[i];
                    MenuFlyoutItem mi;
                    std::wstring indent(static_cast<size_t>(m.depth) * 2, L' ');
                    mi.Text(indent + m.title);
                    if (m.pageIndex >= 0)
                    {
                        mi.Click([this, ws, pg = m.pageIndex](IInspectable const&, RoutedEventArgs const&)
                        {
                            auto inner = ws.lock();
                            if (!inner) return;
                            NavigatePdfToPage(inner, pg);
                        });
                    }
                    else
                    {
                        mi.IsEnabled(false);
                    }
                    fly.Items().Append(mi);
                }
            }
            fly.ShowAt(anchor);
        });

        auto colorBtn = MakeToolbarButton(L"\uE790", L"标注颜色", L"选择高亮 / 下划线 / 删除线 / 便签 / 墨迹颜色", m_palette);
        colorBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            MenuFlyout fly;
            const wchar_t* names[4] = { L"琥珀", L"鼠尾草", L"天青", L"蔷薇" };
            for (int i = 0; i < 4; ++i)
            {
                ToggleMenuFlyoutItem item;
                item.Text(names[i]);
                item.IsChecked(s->pdfAnnotColor == i);
                item.Click([this, ws, i](IInspectable const&, RoutedEventArgs const&)
                {
                    if (auto live = ws.lock()) live->pdfAnnotColor = i;
                });
                fly.Items().Append(item);
            }
            fly.ShowAt(anchor);
        });

        auto highlightBtn = MakeToolbarButton(L"\uE7E6", L"高亮", L"用当前颜色高亮选中的 PDF 文本", m_palette);
        highlightBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) AddPdfTextAnnotation(s, 0);
        });
        auto underlineBtn = MakeToolbarButton(L"\uE738", L"下划线", L"给选中的 PDF 文本添加下划线", m_palette);
        underlineBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) AddPdfTextAnnotation(s, 1);
        });
        auto strikeBtn = MakeToolbarButton(L"\uEDE0", L"删除线", L"给选中的 PDF 文本添加删除线", m_palette);
        strikeBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) AddPdfTextAnnotation(s, 2);
        });
        auto noteBtn = MakeToolbarButton(L"\uE70B", L"便签", L"在当前页或选区处添加便签", m_palette);
        noteBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) AddPdfNoteAsync(s);
        });
        auto inkBtn = MakeToolbarButton(L"\uE70F", s->pdfInkMode ? L"墨迹：开" : L"墨迹", L"开启后用鼠标在页面上手写墨迹", m_palette);
        if (auto sp = inkBtn.Content().try_as<StackPanel>(); sp && sp.Children().Size() >= 2)
        {
            s->pdfInkBtnLabel = sp.Children().GetAt(1).try_as<TextBlock>();
        }
        inkBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            s->pdfInkMode = !s->pdfInkMode;
            s->pdfInkDraft.clear();
            s->pdfInkDraftPage = -1;
            if (s->pdfInkBtnLabel) s->pdfInkBtnLabel.Text(s->pdfInkMode ? L"墨迹：开" : L"墨迹");
            UpdatePdfOverlays(s);
            ShowToast(s->pdfInkMode ? L"墨迹模式已开启：在页面上按住并拖动书写" : L"墨迹模式已关闭");
        });
        auto annotListBtn = MakeToolbarButton(L"\uE8A5", L"标注", L"查看、跳转或删除本书的侧车标注", m_palette);
        annotListBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            MenuFlyout fly;
            if (s->pdfAnnotations.empty())
            {
                MenuFlyoutItem empty;
                empty.Text(L"本书还没有标注");
                empty.IsEnabled(false);
                fly.Items().Append(empty);
            }
            else
            {
                size_t cap = std::min<size_t>(s->pdfAnnotations.size(), 80);
                for (size_t i = 0; i < cap; ++i)
                {
                    auto const& a = s->pdfAnnotations[i];
                    std::wstring excerpt = a.kind == 4 ? a.noteText : a.excerpt;
                    if (excerpt.size() > 30) excerpt = excerpt.substr(0, 30) + L"…";
                    MenuFlyoutSubItem item;
                    item.Text(L"第 " + std::to_wstring(a.page + 1) + L" 页 · " + PdfAnnotationKindName(a.kind) +
                        (excerpt.empty() ? L"" : L" · " + excerpt));
                    MenuFlyoutItem jump;
                    jump.Text(L"跳转到此页");
                    jump.Click([this, ws, page = a.page](IInspectable const&, RoutedEventArgs const&)
                    {
                        if (auto live = ws.lock())
                        {
                            NavigatePdfToPage(live, page);
                        }
                    });
                    item.Items().Append(jump);
                    MenuFlyoutItem del;
                    del.Text(L"删除此标注");
                    del.Click([this, ws, id = a.id](IInspectable const&, RoutedEventArgs const&)
                    {
                        if (auto live = ws.lock()) RemovePdfAnnotationById(live, id);
                    });
                    item.Items().Append(del);
                    fly.Items().Append(item);
                }
            }
            fly.ShowAt(anchor);
        });
        auto saveAsBtn = MakeToolbarButton(L"\uE792", L"另存为", L"另存 PDF 副本并复制侧车批注 (Ctrl+Shift+S)", m_palette);
        saveAsBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) SaveTabCopyAsync(s);
        });
        auto exportTextBtn = MakeToolbarButton(L"\uE74E", L"导出文本", L"导出 PDF 全文为 UTF-8 TXT、Markdown 或 Word（按文本层重排标题/段落/表格，不含图片）", m_palette);
        exportTextBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) ExportPdfTextAsync(s);
        });
        auto exportImageBtn = MakeToolbarButton(L"\uE91B", L"导出页图", L"将当前页导出为 PNG/JPEG/WebP/BMP/TIFF（按设置 DPI，不含当前纸面预设映射与侧车批注）", m_palette);
        exportImageBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) ExportPdfPageImageAsync(s);
        });
        auto exportPagesBtn = MakeToolbarButton(L"\uE8B9", L"逐页导出", L"选择页码范围、格式与 DPI，逐页导出为图片到文件夹（可取消）", m_palette);
        exportPagesBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) ExportPdfPagesAsync(s);
        });
        auto exportImagePdfBtn = MakeToolbarButton(L"\uE8A5", L"图片 PDF", L"将所选页生成为一个纯图片 PDF（无文字层，可取消）", m_palette);
        exportImagePdfBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) ExportPdfImagePdfAsync(s);
        });

        bar.Children().Append(prevBtn);
        bar.Children().Append(nextBtn);
        bar.Children().Append(zoomOutBtn);
        bar.Children().Append(zoomTb);
        bar.Children().Append(zoomInBtn);
        bar.Children().Append(fitResetBtn);
        bar.Children().Append(fitWidthBtn);
        bar.Children().Append(actualSizeBtn);
        bar.Children().Append(BuildTopPageCounter(s));
        bar.Children().Append(spreadBtn);
        bar.Children().Append(rotateBtn);
        bar.Children().Append(paperBtn);
        bar.Children().Append(outlineBtn);
        bar.Children().Append(colorBtn);
        bar.Children().Append(highlightBtn);
        bar.Children().Append(underlineBtn);
        bar.Children().Append(strikeBtn);
        bar.Children().Append(noteBtn);
        bar.Children().Append(inkBtn);
        bar.Children().Append(annotListBtn);
        bar.Children().Append(saveAsBtn);
        bar.Children().Append(exportTextBtn);
        bar.Children().Append(exportImageBtn);
        bar.Children().Append(exportPagesBtn);
        bar.Children().Append(exportImagePdfBtn);
        auto immersiveBtn = MakeToolbarButton(L"", L"沉浸", L"沉浸全屏 (Ctrl+Shift+F11)", m_palette);
        immersiveBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { ToggleImmersiveFullscreen(); });
        bar.Children().Append(immersiveBtn);
        auto foldBtn = MakeToolbarButton(L"\uE70E", L"", L"收起顶部工具栏（鼠标移至标题栏正下方即可展开）", m_palette);
        foldBtn.Visibility(asako::AppPreferences::ShowToolbarCollapseButton() ? Visibility::Visible : Visibility::Collapsed);
        foldBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { SetDocumentToolbarFolded(true); });
        s->topBarFoldButton = foldBtn;
        bar.Children().Append(foldBtn);
        ScrollViewer barScroll;
        barScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        barScroll.VerticalScrollBarVisibility(ScrollBarVisibility::Disabled);
        barScroll.Content(bar);
        toolbar.Child(barScroll);
        Grid::SetRow(toolbar, 0);
        layout.Children().Append(toolbar);

        // PDF text search bar (PDFium text layer)
        Border searchBar;
        searchBar.Background(asako::ThemeManager::Brush(m_palette.chrome));
        searchBar.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        searchBar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        searchBar.Padding(ThicknessHelper::FromLengths(10, 4, 10, 4));
        StackPanel searchRow;
        searchRow.Orientation(Orientation::Horizontal);
        searchRow.Spacing(4);
        TextBox searchBox;
        searchBox.PlaceholderText(L"PDF 全文查找 (Ctrl+F)");
        searchBox.Width(220);
        searchBox.Text(s->pdfSearchQuery);
        searchBox.KeyDown([this, ws](IInspectable const& sender, KeyRoutedEventArgs const& e)
        {
            if (e.Key() != VirtualKey::Enter) return;
            auto s = ws.lock();
            auto tb = sender.try_as<TextBox>();
            if (!s || !tb) return;
            std::wstring q(tb.Text());
            if (!q.empty() && q == s->pdfSearchQuery && !s->pdfSearchHits.empty())
            {
                JumpToPdfSearchHit(s, (s->pdfSearchHitIndex + 1) % static_cast<int>(s->pdfSearchHits.size()));
            }
            else
            {
                RunPdfSearchAsync(s, q);
            }
            e.Handled(true);
        });
        s->pdfSearchBox = searchBox;
        auto runFindBtn = MakeToolbarButton(L"\uE721", L"查找", L"在当前 PDF 全文查找", m_palette);
        runFindBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (s && s->pdfSearchBox) RunPdfSearchAsync(s, std::wstring(s->pdfSearchBox.Text()));
        });
        auto prevHitBtn = MakeToolbarButton(L"\uE74A", L"", L"上一处命中", m_palette);
        prevHitBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || s->pdfSearchHits.empty()) return;
            int n = static_cast<int>(s->pdfSearchHits.size());
            int prev = ((s->pdfSearchHitIndex <= 0 ? n : s->pdfSearchHitIndex) - 1) % n;
            JumpToPdfSearchHit(s, prev);
        });
        auto nextHitBtn = MakeToolbarButton(L"\uE74B", L"", L"下一处命中", m_palette);
        nextHitBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || s->pdfSearchHits.empty()) return;
            int n = static_cast<int>(s->pdfSearchHits.size());
            JumpToPdfSearchHit(s, (s->pdfSearchHitIndex + 1) % n);
        });
        auto hitsBtn = MakeToolbarButton(L"\uE8FD", L"命中", L"查看命中结果列表", m_palette);
        hitsBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            MenuFlyout fly;
            if (s->pdfSearchHits.empty())
            {
                MenuFlyoutItem empty;
                empty.Text(s->pdfSearchQuery.empty() ? L"输入关键词后按 Enter 查找" : L"未找到匹配项");
                empty.IsEnabled(false);
                fly.Items().Append(empty);
            }
            else
            {
                size_t cap = std::min<size_t>(s->pdfSearchHits.size(), 80);
                for (size_t i = 0; i < cap; ++i)
                {
                    auto const& h = s->pdfSearchHits[i];
                    MenuFlyoutItem mi;
                    mi.Text(L"第 " + std::to_wstring(h.pageIndex + 1) + L" 页  " + h.snippet);
                    mi.Click([this, ws, idx = static_cast<int>(i)](IInspectable const&, RoutedEventArgs const&)
                    {
                        if (auto inner = ws.lock()) JumpToPdfSearchHit(inner, idx);
                    });
                    fly.Items().Append(mi);
                }
            }
            fly.ShowAt(anchor);
        });
        TextBlock pdfSearchStatus;
        pdfSearchStatus.FontSize(12);
        pdfSearchStatus.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        pdfSearchStatus.VerticalAlignment(VerticalAlignment::Center);
        if (!s->pdfSearchHits.empty() && s->pdfSearchHitIndex >= 0)
        {
            wchar_t sb[48]{};
            swprintf_s(sb, L"%d / %zu", s->pdfSearchHitIndex + 1, s->pdfSearchHits.size());
            pdfSearchStatus.Text(sb);
        }
        s->pdfSearchStatusText = pdfSearchStatus;
        TextBlock selHint;
        selHint.Text(L"拖动页面文字可划词复制");
        selHint.FontSize(11.5);
        selHint.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        selHint.VerticalAlignment(VerticalAlignment::Center);
        selHint.Margin(ThicknessHelper::FromLengths(8, 0, 0, 0));
        searchRow.Children().Append(searchBox);
        searchRow.Children().Append(runFindBtn);
        searchRow.Children().Append(prevHitBtn);
        searchRow.Children().Append(nextHitBtn);
        searchRow.Children().Append(hitsBtn);
        searchRow.Children().Append(pdfSearchStatus);
        searchRow.Children().Append(selHint);
        searchBar.Child(searchRow);
        Grid::SetRow(searchBar, 1);
        layout.Children().Append(searchBar);

        // Paper Stage
        ScrollViewer scroller;
        scroller.Background(asako::ThemeManager::Brush(m_palette.canvas));
        scroller.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.HorizontalScrollMode(ScrollMode::Enabled);
        scroller.VerticalScrollMode(ScrollMode::Enabled);
        scroller.SizeChanged([this, ws](IInspectable const&, SizeChangedEventArgs const& e)
        {
            auto s = ws.lock();
            if (!s || (s->pdfZoomMode != 0 && s->pdfZoomMode != 1)) return;
            auto nw = e.NewSize().Width;
            auto nh = e.NewSize().Height;
            if (nw < 60 || nh < 60) return;
            if (std::abs(nw - s->pdfLastViewW) >= 16.0 || std::abs(nh - s->pdfLastViewH) >= 16.0)
            {
                s->pdfLastViewW = nw;
                s->pdfLastViewH = nh;
                RenderPdfSessionAsync(s);
            }
        });
        s->pdfScroller = scroller;

        StackPanel spreadRow;
        spreadRow.Orientation(Orientation::Horizontal);
        spreadRow.Spacing(14);
        spreadRow.HorizontalAlignment(HorizontalAlignment::Center);
        spreadRow.VerticalAlignment(VerticalAlignment::Center);
        spreadRow.Margin(ThicknessHelper::FromUniformLength(24));

        Border leftFrame;
        leftFrame.Background(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(s->readingPaper.paperRgb)));
        leftFrame.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        leftFrame.BorderThickness(ThicknessHelper::FromUniformLength(1));
        leftFrame.CornerRadius(CornerRadiusHelper::FromUniformRadius(3));
        Grid leftPageHost;
        Image imgL;
        imgL.Stretch(Stretch::Uniform);
        leftPageHost.Children().Append(imgL);
        Canvas overlayL;
        overlayL.Background(asako::ThemeManager::Brush(Colors::Transparent()));
        overlayL.HorizontalAlignment(HorizontalAlignment::Left);
        overlayL.VerticalAlignment(VerticalAlignment::Top);
        auto wireOverlay = [this, ws](Canvas const& ov, bool rightSide)
        {
            ov.PointerPressed([this, ws, rightSide](IInspectable const& sender, PointerRoutedEventArgs const& e)
            {
                if (auto s = ws.lock())
                {
                    int pg = rightSide ? (s->pdfPageIndex + 1) : s->pdfPageIndex;
                    OnPdfCanvasPointerPressed(s, pg, sender, e);
                }
            });
            ov.PointerMoved([this, ws, rightSide](IInspectable const& sender, PointerRoutedEventArgs const& e)
            {
                if (auto s = ws.lock())
                {
                    int pg = rightSide ? (s->pdfPageIndex + 1) : s->pdfPageIndex;
                    OnPdfCanvasPointerMoved(s, pg, sender, e);
                }
            });
            ov.PointerReleased([this, ws, rightSide](IInspectable const& sender, PointerRoutedEventArgs const& e)
            {
                if (auto s = ws.lock())
                {
                    int pg = rightSide ? (s->pdfPageIndex + 1) : s->pdfPageIndex;
                    OnPdfCanvasPointerReleased(s, pg, sender, e);
                }
            });
        };
        wireOverlay(overlayL, false);
        leftPageHost.Children().Append(overlayL);
        s->pdfOverlayLeft = overlayL;
        leftFrame.Child(leftPageHost);
        s->pdfImageLeft = imgL;
        spreadRow.Children().Append(leftFrame);

        Border rightFrame;
        rightFrame.Background(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(s->readingPaper.paperRgb)));
        rightFrame.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        rightFrame.BorderThickness(ThicknessHelper::FromUniformLength(1));
        rightFrame.CornerRadius(CornerRadiusHelper::FromUniformRadius(3));
        rightFrame.Visibility(Visibility::Collapsed);
        Grid rightPageHost;
        Image imgR;
        imgR.Stretch(Stretch::Uniform);
        rightPageHost.Children().Append(imgR);
        Canvas overlayR;
        overlayR.Background(asako::ThemeManager::Brush(Colors::Transparent()));
        overlayR.HorizontalAlignment(HorizontalAlignment::Left);
        overlayR.VerticalAlignment(VerticalAlignment::Top);
        wireOverlay(overlayR, true);
        rightPageHost.Children().Append(overlayR);
        s->pdfOverlayRight = overlayR;
        rightFrame.Child(rightPageHost);
        s->pdfImageRight = imgR;
        s->pdfFrameRight = rightFrame;
        spreadRow.Children().Append(rightFrame);

        scroller.Content(spreadRow);
        Grid::SetRow(scroller, 2);
        layout.Children().Append(scroller);

        // 1.14 floating reading HUD: page jump, pin and per-tab fold.
        Border bottom;
        bottom.Background(asako::ThemeManager::Brush(m_palette.elevated));
        bottom.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        bottom.BorderThickness(ThicknessHelper::FromUniformLength(1));
        bottom.CornerRadius(CornerRadiusHelper::FromUniformRadius(12));
        bottom.Padding(ThicknessHelper::FromLengths(12, 4, 12, 4));
        bottom.Margin(ThicknessHelper::FromLengths(10, 0, 10, 8));
        bottom.HorizontalAlignment(HorizontalAlignment::Stretch);
        bottom.VerticalAlignment(VerticalAlignment::Bottom);

        Grid bottomGrid;
        ColumnDefinition bc0; bc0.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
        ColumnDefinition bc1; bc1.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        ColumnDefinition bc2; bc2.Width(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        bottomGrid.ColumnDefinitions().Append(bc0);
        bottomGrid.ColumnDefinitions().Append(bc1);
        bottomGrid.ColumnDefinitions().Append(bc2);

        StackPanel centerStack;
        centerStack.Orientation(Orientation::Horizontal);
        centerStack.Spacing(6);
        centerStack.VerticalAlignment(VerticalAlignment::Center);
        Grid::SetColumn(centerStack, 1);

        Button pageButton;
        pageButton.Background(asako::ThemeManager::Brush(Colors::Transparent()));
        pageButton.BorderThickness(ThicknessHelper::FromUniformLength(0));
        pageButton.Padding(ThicknessHelper::FromLengths(8, 2, 8, 2));
        pageButton.MinWidth(0);
        TextBlock pageInfo;
        pageInfo.FontSize(12.5);
        pageInfo.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        pageInfo.Text(L"正在准备 PDFium 页面…");
        pageButton.Content(pageInfo);
        ToolTipService::SetToolTip(pageButton, box_value(L"点击输入页码，滚轮翻页"));
        pageButton.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) ShowPdfPageInput(live, true);
        });
        pageButton.PointerWheelChanged([this, ws](IInspectable const&, PointerRoutedEventArgs const& e)
        {
            auto live = ws.lock();
            if (!live) return;
            const int delta = e.GetCurrentPoint(nullptr).Properties().MouseWheelDelta();
            if (delta == 0) return;
            NavigatePdfOffset(live, delta < 0 ? 1 : -1);
            e.Handled(true);
        });
        s->bottomPageInfoText = pageInfo;
        s->bottomPageButton = pageButton;
        centerStack.Children().Append(pageButton);

        TextBox pageInput;
        pageInput.Width(88);
        pageInput.FontSize(12.5);
        pageInput.Padding(ThicknessHelper::FromLengths(6, 2, 6, 2));
        pageInput.PlaceholderText(L"页码");
        pageInput.Visibility(Visibility::Collapsed);
        pageInput.VerticalAlignment(VerticalAlignment::Center);
        pageInput.KeyDown([this, ws](IInspectable const& sender, KeyRoutedEventArgs const& e)
        {
            auto live = ws.lock();
            auto box = sender.try_as<TextBox>();
            if (!live || !box) return;
            if (e.Key() == VirtualKey::Enter)
            {
                CommitPdfPageInput(live, std::wstring(box.Text()));
                e.Handled(true);
            }
            else if (e.Key() == VirtualKey::Escape)
            {
                ShowPdfPageInput(live, false);
                e.Handled(true);
            }
        });
        pageInput.LostFocus([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto live = ws.lock();
            if (live && live->bottomPageInput &&
                live->bottomPageInput.Visibility() == Visibility::Visible)
            {
                ShowPdfPageInput(live, false);
            }
        });
        s->bottomPageInput = pageInput;
        centerStack.Children().Append(pageInput);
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
        Button bottomFoldBtn = MakeToolbarButton(L"\uE70D", L"", L"收起底栏（鼠标移至底部任意位置可展开）", m_palette);
        bottomFoldBtn.Visibility(asako::AppPreferences::ShowBottomBarCollapseButton() ? Visibility::Visible : Visibility::Collapsed);
        bottomFoldBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto live = ws.lock()) SetReaderBottomFolded(live, true);
        });
        s->bottomBarFoldButton = bottomFoldBtn;
        rightStack.Children().Append(bottomFoldBtn);
        bottomGrid.Children().Append(rightStack);

        bottom.Child(bottomGrid);
        Grid::SetRow(bottom, 2);
        Canvas::SetZIndex(bottom, 20);
        layout.Children().Append(bottom);
        s->readingBottomBar = bottom;
        s->immersiveBottomBars.push_back(bottom);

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
        Grid::SetRow(expandHandle, 2);
        layout.Children().Append(expandHandle);
        s->bottomBarExpandHandle = expandHandle;

        s->immersiveTopBars.push_back(toolbar);
        ApplyImmersiveBarsAndOverlays();
        return layout;
    }

    double MainPage::ComputePdfFitZoom(std::shared_ptr<TabSession> const& s, bool widthOnly) const
    {
        if (!s || s->pdfDocId == 0 || s->pdfPageCount <= 0) return 1.0;
        double viewW = s->pdfScroller ? s->pdfScroller.ActualWidth() : 0.0;
        double viewH = s->pdfScroller ? s->pdfScroller.ActualHeight() : 0.0;
        if (viewW < 80.0 || viewH < 80.0) return 1.0;

        const int leftPage = std::clamp(s->pdfPageIndex, 0, s->pdfPageCount - 1);
        const bool showRight = s->pdfDoublePage && (leftPage + 1 < s->pdfPageCount);
        const int rot = s->pdfRotation;

        auto szL = asako::PdfEngine::Instance().GetPageSize(s->pdfDocId, leftPage);
        double wL = ((rot & 1) ? szL.heightPt : szL.widthPt) * 1.333333;
        double hL = ((rot & 1) ? szL.widthPt : szL.heightPt) * 1.333333;
        double totalW = wL;
        double maxH = hL;
        if (showRight)
        {
            auto szR = asako::PdfEngine::Instance().GetPageSize(s->pdfDocId, leftPage + 1);
            double wR = ((rot & 1) ? szR.heightPt : szR.widthPt) * 1.333333;
            double hR = ((rot & 1) ? szR.widthPt : szR.heightPt) * 1.333333;
            totalW += wR + 14.0;
            maxH = std::max(maxH, hR);
        }
        if (totalW <= 1.0 || maxH <= 1.0) return 1.0;
        double availW = std::max(64.0, viewW - 56.0);
        double availH = std::max(64.0, viewH - 56.0);
        if (widthOnly) return std::clamp(availW / totalW, 0.15, 3.5);
        return std::clamp(std::min(availW / totalW, availH / maxH), 0.15, 3.5);
    }

    double MainPage::EffectivePdfZoom(std::shared_ptr<TabSession> const& s) const
    {
        if (!s) return 1.0;
        switch (s->pdfZoomMode)
        {
        case 0: return ComputePdfFitZoom(s);
        case 1: return ComputePdfFitZoom(s, true);
        case 2: return 1.0;
        default: return std::clamp(s->pdfZoom, 0.25, 4.0);
        }
    }

    bool MainPage::RecordPdfManualZoom(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->path.empty() || s->pdfZoomMode != -1) return false;
        if (!asako::AppPreferences::RememberFileZoom()) return false;
        if (!std::isfinite(s->pdfZoom) || s->pdfZoom <= 0.0) return false;
        asako::AppPreferences::RememberFileZoom(s->path, asako::ZoomSlot::Page, s->pdfZoom);
        return true;
    }

    void MainPage::ChoosePdfZoomMode(std::shared_ptr<TabSession> const& s, int mode)
    {
        if (!s) return;
        s->pdfZoomMode = std::clamp(mode, 0, 2);
        s->pdfZoom = 1.0;
        // 1.13: an explicit fit choice clears this file's remembered ratio.
        if (!s->path.empty()) asako::AppPreferences::ForgetFileZoom(s->path, asako::ZoomSlot::Page);
        RenderPdfSessionAsync(s);
    }

    void MainPage::InitializePdfZoomForSession(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        s->pdfZoomMode = static_cast<int>(asako::AppPreferences::PdfDefaultZoomMode());
        s->pdfZoom = 1.0;
        if (asako::AppPreferences::RememberFileZoom() && !s->path.empty())
        {
            if (auto factor = asako::AppPreferences::RememberedFileZoom(s->path, asako::ZoomSlot::Page, true))
            {
                s->pdfZoomMode = -1;
                s->pdfZoom = std::clamp(*factor, 0.25, 4.0);
            }
        }
    }

    void MainPage::NavigatePdfOffset(std::shared_ptr<TabSession> const& s, int delta)
    {
        if (!s || s->kind != TabKind::Pdf || s->pdfPageCount <= 0) return;
        const int step = (s->pdfDoublePage ? 2 : 1) * (delta < 0 ? -1 : 1);
        const int next = s->pdfPageIndex + step;
        if (next < 0 || next >= s->pdfPageCount) return;
        NavigatePdfToPage(s, next);
    }

    void MainPage::NavigatePdfToPage(
        std::shared_ptr<TabSession> const& s,
        int target,
        bool recordHistory,
        bool forceRender)
    {
        if (!s || s->kind != TabKind::Pdf || s->pdfPageCount <= 0) return;
        target = std::clamp(target, 0, s->pdfPageCount - 1);
        const bool changed = target != s->pdfPageIndex;
        if (!changed && !forceRender) return;
        if (changed && recordHistory)
        {
            if (s->pdfHistoryBack.empty() || s->pdfHistoryBack.back() != s->pdfPageIndex)
            {
                s->pdfHistoryBack.push_back(s->pdfPageIndex);
                if (s->pdfHistoryBack.size() > 64)
                    s->pdfHistoryBack.erase(s->pdfHistoryBack.begin());
            }
            s->pdfHistoryForward.clear();
        }
        s->pdfPageIndex = target;
        RenderPdfSessionAsync(s);
    }

    void MainPage::GoBackPdfHistory(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->kind != TabKind::Pdf || s->pdfHistoryBack.empty()) return;
        const int target = s->pdfHistoryBack.back();
        s->pdfHistoryBack.pop_back();
        s->pdfHistoryForward.push_back(s->pdfPageIndex);
        if (s->pdfHistoryForward.size() > 64)
            s->pdfHistoryForward.erase(s->pdfHistoryForward.begin());
        s->pdfPageIndex = std::clamp(target, 0, std::max(0, s->pdfPageCount - 1));
        RenderPdfSessionAsync(s);
        ShowToast(winrt::hstring(L"返回第 " + std::to_wstring(s->pdfPageIndex + 1) + L" 页"));
    }

    void MainPage::GoForwardPdfHistory(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->kind != TabKind::Pdf || s->pdfHistoryForward.empty()) return;
        const int target = s->pdfHistoryForward.back();
        s->pdfHistoryForward.pop_back();
        s->pdfHistoryBack.push_back(s->pdfPageIndex);
        if (s->pdfHistoryBack.size() > 64)
            s->pdfHistoryBack.erase(s->pdfHistoryBack.begin());
        s->pdfPageIndex = std::clamp(target, 0, std::max(0, s->pdfPageCount - 1));
        RenderPdfSessionAsync(s);
        ShowToast(winrt::hstring(L"前进到第 " + std::to_wstring(s->pdfPageIndex + 1) + L" 页"));
    }

    winrt::fire_and_forget MainPage::RenderPdfSessionAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->pdfDocId == 0 || s->pdfPageCount <= 0) co_return;

        const uint64_t seq = ++s->pdfRenderSeq;
        const uint64_t docId = s->pdfDocId;
        const int leftPage = std::clamp(s->pdfPageIndex, 0, s->pdfPageCount - 1);
        const bool showRight = s->pdfDoublePage && (leftPage + 1 < s->pdfPageCount);
        const int rightPage = leftPage + 1;
        const double zoom = EffectivePdfZoom(s);
        s->pdfLastRenderedZoom = zoom;
        const int rot = s->pdfRotation;
        const auto paper = s->readingPaper;

        // 1.333x converts PDF points (72 DPI) to crisp 96 DIP baseline before zoom
        const double baseScale = 1.333333 * zoom * 1.25;
        auto szL = asako::PdfEngine::Instance().GetPageSize(docId, leftPage);
        int wL = std::max(64, static_cast<int>(std::round(((rot & 1) ? szL.heightPt : szL.widthPt) * baseScale)));
        int hL = std::max(64, static_cast<int>(std::round(((rot & 1) ? szL.widthPt : szL.heightPt) * baseScale)));

        int wR = 0, hR = 0;
        if (showRight)
        {
            auto szR = asako::PdfEngine::Instance().GetPageSize(docId, rightPage);
            wR = std::max(64, static_cast<int>(std::round(((rot & 1) ? szR.heightPt : szR.widthPt) * baseScale)));
            hR = std::max(64, static_cast<int>(std::round(((rot & 1) ? szR.widthPt : szR.heightPt) * baseScale)));
        }

        // Render off the UI thread so scrolling/UI stays responsive
        auto dispatcher = Dispatcher();
        asako::PdfRenderedBitmap bmpL;
        asako::PdfRenderedBitmap bmpR;
        asako::PdfTextPage textL;
        asako::PdfTextPage textR;
        std::vector<asako::PdfPageLink> linksL;
        std::vector<asako::PdfPageLink> linksR;
        bool needTextL = (s->pdfTextCache.find(leftPage) == s->pdfTextCache.end());
        bool needTextR = showRight && (s->pdfTextCache.find(rightPage) == s->pdfTextCache.end());
        bool needLinksL = (s->pdfLinkCache.find(leftPage) == s->pdfLinkCache.end());
        bool needLinksR = showRight && (s->pdfLinkCache.find(rightPage) == s->pdfLinkCache.end());
        co_await winrt::resume_background();
        bmpL = asako::PdfEngine::Instance().RenderPage(docId, leftPage, wL, hL, rot, paper);
        if (showRight)
        {
            bmpR = asako::PdfEngine::Instance().RenderPage(docId, rightPage, wR, hR, rot, paper);
        }
        if (needTextL) textL = asako::PdfEngine::Instance().GetPageText(docId, leftPage);
        if (needTextR) textR = asako::PdfEngine::Instance().GetPageText(docId, rightPage);
        if (needLinksL) linksL = asako::PdfEngine::Instance().GetPageLinks(docId, leftPage);
        if (needLinksR) linksR = asako::PdfEngine::Instance().GetPageLinks(docId, rightPage);
        co_await winrt::resume_foreground(dispatcher);

        if (seq != s->pdfRenderSeq || !s->pdfImageLeft) co_return;
        if (needTextL) s->pdfTextCache[leftPage] = std::move(textL);
        if (needTextR) s->pdfTextCache[rightPage] = std::move(textR);
        if (needLinksL) s->pdfLinkCache[leftPage] = std::move(linksL);
        if (needLinksR) s->pdfLinkCache[rightPage] = std::move(linksR);

        if (!bmpL.bgra.empty())
        {
            s->pdfImageLeft.Source(BytesToWriteableBitmap(bmpL));
            s->pdfImageLeft.Width(bmpL.width / 1.25);
            s->pdfImageLeft.Height(bmpL.height / 1.25);
            if (s->pdfOverlayLeft)
            {
                s->pdfOverlayLeft.Width(bmpL.width / 1.25);
                s->pdfOverlayLeft.Height(bmpL.height / 1.25);
            }
        }
        if (showRight && !bmpR.bgra.empty() && s->pdfImageRight && s->pdfFrameRight)
        {
            s->pdfImageRight.Source(BytesToWriteableBitmap(bmpR));
            s->pdfImageRight.Width(bmpR.width / 1.25);
            s->pdfImageRight.Height(bmpR.height / 1.25);
            s->pdfFrameRight.Visibility(Visibility::Visible);
            if (s->pdfOverlayRight)
            {
                s->pdfOverlayRight.Width(bmpR.width / 1.25);
                s->pdfOverlayRight.Height(bmpR.height / 1.25);
            }
        }
        else if (s->pdfFrameRight)
        {
            s->pdfFrameRight.Visibility(Visibility::Collapsed);
        }
        UpdatePdfOverlays(s);

        if (s->pdfZoomText)
        {
            wchar_t zb[48]{};
            int pct = static_cast<int>(std::round(zoom * 100.0));
            if (s->pdfZoomMode == 0) swprintf_s(zb, L"适应 %d%%", pct);
            else if (s->pdfZoomMode == 1) swprintf_s(zb, L"适宽 %d%%", pct);
            else swprintf_s(zb, L"%d%%", pct);
            s->pdfZoomText.Text(zb);
        }
        if (s->bottomPageInfoText)
        {
            std::wstring backendName(asako::PdfEngine::Instance().DocumentBackendLabel(docId));
            wchar_t pb[64]{};
            if (showRight)
                swprintf_s(pb, L"%d–%d / %d", leftPage + 1, rightPage + 1, s->pdfPageCount);
            else
                swprintf_s(pb, L"%d / %d", leftPage + 1, s->pdfPageCount);
            s->bottomPageInfoText.Text(pb);
            if (s->bottomPageButton)
            {
                std::wstring tip = L"第 ";
                tip += showRight
                    ? (std::to_wstring(leftPage + 1) + L"–" + std::to_wstring(rightPage + 1))
                    : std::to_wstring(leftPage + 1);
                tip += L" / " + std::to_wstring(s->pdfPageCount) + L" 页 · " + backendName +
                    L" (" + paper.name + L") · 点击输入页码，滚轮翻页";
                ToolTipService::SetToolTip(s->bottomPageButton, box_value(winrt::hstring(tip)));
            }
        }
        UpdateTopPageCounter(s);
        const int pageKey = leftPage;
        if (s->bottomBarPulsePageKey >= 0 && s->bottomBarPulsePageKey != pageKey)
            PulseReaderBottomBar(s);
        s->bottomBarPulsePageKey = pageKey;
    }

    winrt::fire_and_forget MainPage::ExportPdfTextAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->kind != TabKind::Pdf || s->pdfDocId == 0 || s->pdfPageCount <= 0) co_return;
        if (s->pdfTextExporting)
        {
            ShowToast(L"正在导出 PDF 文本，请稍候");
            co_return;
        }
        s->pdfTextExporting = true;
        struct ExportGuard
        {
            std::shared_ptr<TabSession> tab;
            ~ExportGuard()
            {
                if (tab) tab->pdfTextExporting = false;
            }
        } guard{ s };

        try
        {
            FileSavePicker picker;
            std::wstring suggested = s->title;
            auto dot = suggested.find_last_of(L'.');
            if (dot != std::wstring::npos && dot > 0) suggested.resize(dot);
            suggested += L"-全文";
            picker.SuggestedFileName(winrt::hstring(suggested));
            picker.FileTypeChoices().Insert(L"纯文本 TXT",
                winrt::single_threaded_vector<hstring>({ hstring(L".txt") }));
            picker.FileTypeChoices().Insert(L"Markdown（文本层，不含图片）",
                winrt::single_threaded_vector<hstring>({ hstring(L".md") }));
            picker.FileTypeChoices().Insert(L"Word 文档（文本层，不含图片）",
                winrt::single_threaded_vector<hstring>({ hstring(L".docx") }));
            auto target = co_await picker.PickSaveFileAsync();
            if (!target) co_return;
            const auto targetExt = asako::DocumentTypes::LowerExt(std::wstring(target.Name()));
            const bool markdown = targetExt == L"md" || targetExt == L"markdown";
            const bool word = targetExt == L"docx";
            if (targetExt != L"txt" && !markdown && !word)
            {
                ShowToast(L"请选择 .txt、.md 或 .docx 文件，PDF 原文件不会被改写");
                co_return;
            }
            if (word && static_cast<size_t>(s->pdfPageCount) > asako::PdfDocxMaxPages)
            {
                ShowToast(winrt::hstring(
                    L"当前 PDF 共 " + std::to_wstring(s->pdfPageCount) +
                    L" 页，超过 Word 导出上限 " + std::to_wstring(asako::PdfDocxMaxPages) + L" 页"));
                co_return;
            }
            const auto targetKey = ToLowerWide(std::wstring(target.Path()));
            if (targetKey == ToLowerWide(s->path))
            {
                ShowToast(L"PDF 文本导出不能覆盖原 PDF 文件");
                co_return;
            }
            for (auto const& entry : m_tabs)
            {
                auto const& other = entry.second;
                if (!other || other.get() == s.get() || other->path.empty()) continue;
                if (ToLowerWide(other->path) == targetKey)
                {
                    ShowToast(L"目标文本文件已在另一个标签页中打开，请先关闭该标签页");
                    co_return;
                }
            }

            const auto dispatcher = Dispatcher();
            const uint64_t docId = s->pdfDocId;
            const int pageCount = s->pdfPageCount;
            constexpr size_t kTextExportLimit = 128ull * 1024 * 1024;
            std::string utf8;
            std::optional<asako::PdfDocxContainerWriter> docx;
            if (word) docx.emplace(static_cast<size_t>(pageCount));
            bool anyText = false;
            bool tooLarge = false;
            bool wordDataFailed = false;
            co_await winrt::resume_background();
            for (int pageIndex = 0; pageIndex < pageCount; ++pageIndex)
            {
                auto page = asako::PdfEngine::Instance().GetPageText(docId, pageIndex);
                if (word)
                {
                    auto blocks = BuildPdfMarkdownPageBlocks(page);
                    if (!blocks.empty()) anyText = true;
                    if (!docx->BeginPage(blocks.size()))
                    {
                        wordDataFailed = true;
                        break;
                    }
                    for (auto const& block : blocks)
                    {
                        if (!docx->AppendBlock(block))
                        {
                            wordDataFailed = true;
                            break;
                        }
                    }
                    if (wordDataFailed) break;
                    if (!docx->EndPage())
                    {
                        wordDataFailed = true;
                        break;
                    }
                    if (docx->Bytes().size() > kTextExportLimit)
                    {
                        tooLarge = true;
                        break;
                    }
                    continue;
                }
                auto formatted = markdown ? FormatPdfMarkdownPage(page) : FormatPdfTextPage(page);
                if (!formatted.empty()) anyText = true;
                if (!markdown && pageIndex > 0) utf8 += "\n\n";
                utf8 += WideToUtf8Str(formatted);
                if (utf8.size() > kTextExportLimit)
                {
                    tooLarge = true;
                    break;
                }
            }
            co_await winrt::resume_foreground(dispatcher);
            if (tooLarge)
            {
                ShowToast(L"PDF 文本导出内容超过 128 MiB，未导出");
                co_return;
            }
            if (wordDataFailed || (word && (!docx || !docx->Complete())))
            {
                ShowToast(L"生成 Word 导出数据失败（文本块或中间数据超过上限），未导出");
                co_return;
            }
            if (!anyText)
            {
                ShowToast(L"当前 PDF 没有可提取的文字（可能为扫描件或系统渲染后端）");
                co_return;
            }
            std::vector<uint8_t> bytes;
            if (word)
            {
                asako::FfiBytesResult built;
                co_await winrt::resume_background();
                built = asako::RustFfi::Instance().BuildPdfDocx(docx->Bytes());
                co_await winrt::resume_foreground(dispatcher);
                if (!built.ok || built.bytes.empty())
                {
                    ShowToast(winrt::hstring(L"生成 Word 文档失败：" + Utf8ToWideStr(built.error)));
                    co_return;
                }
                bytes = std::move(built.bytes);
            }
            else
            {
                bytes.assign(utf8.begin(), utf8.end());
            }
            co_await FileIO::WriteBytesAsync(target, winrt::array_view<const uint8_t>(bytes));
            AddRecentFile(target, asako::DocumentTypes::Classify(std::wstring(target.Name())));
            ShowToast(winrt::hstring(
                (word ? L"已导出 PDF 为 Word 文档：" : (markdown ? L"已导出 PDF Markdown：" : L"已导出 PDF 全文：")) +
                std::wstring(target.Name().c_str())));
        }
        catch (hresult_error const& ex)
        {
            ShowToast(winrt::hstring(L"PDF 文本导出失败：" + std::wstring(ex.message().c_str())));
        }
        catch (...)
        {
            ShowToast(L"PDF 文本导出失败（未知错误）");
        }
    }

    winrt::fire_and_forget MainPage::ExportPdfPageImageAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->kind != TabKind::Pdf || s->pdfDocId == 0 || s->pdfPageCount <= 0) co_return;
        if (s->pdfImageExporting)
        {
            ShowToast(L"正在导出 PDF 页面图片，请稍候");
            co_return;
        }
        s->pdfImageExporting = true;
        struct ExportGuard
        {
            std::shared_ptr<TabSession> tab;
            ~ExportGuard()
            {
                if (tab) tab->pdfImageExporting = false;
            }
        } guard{ s };

        try
        {
            using winrt::Windows::Graphics::Imaging::BitmapAlphaMode;
            using winrt::Windows::Graphics::Imaging::BitmapEncoder;
            using winrt::Windows::Graphics::Imaging::BitmapPixelFormat;
            using winrt::Windows::Graphics::Imaging::SoftwareBitmap;

            const int pageIndex = std::clamp(s->pdfPageIndex, 0, s->pdfPageCount - 1);
            FileSavePicker picker;
            std::wstring suggested = s->title;
            auto dot = suggested.find_last_of(L'.');
            if (dot != std::wstring::npos && dot > 0) suggested.resize(dot);
            wchar_t pageSuffix[32]{};
            swprintf_s(pageSuffix, L"-第%03d页", pageIndex + 1);
            suggested += pageSuffix;
            picker.SuggestedFileName(winrt::hstring(suggested));
            picker.FileTypeChoices().Insert(L"PNG 图片",
                winrt::single_threaded_vector<hstring>({ hstring(L".png") }));
            picker.FileTypeChoices().Insert(L"JPEG 图片",
                winrt::single_threaded_vector<hstring>({ hstring(L".jpg") }));
            picker.FileTypeChoices().Insert(L"WebP 图片",
                winrt::single_threaded_vector<hstring>({ hstring(L".webp") }));
            picker.FileTypeChoices().Insert(L"BMP 图片",
                winrt::single_threaded_vector<hstring>({ hstring(L".bmp") }));
            picker.FileTypeChoices().Insert(L"TIFF 图片",
                winrt::single_threaded_vector<hstring>({ hstring(L".tif") }));
            auto target = co_await picker.PickSaveFileAsync();
            if (!target) co_return;

            const auto ext = asako::DocumentTypes::LowerExt(std::wstring(target.Name()));
            const bool rustEncoded = ext == L"jpg" || ext == L"jpeg" || ext == L"webp";
            winrt::guid encoderId{ BitmapEncoder::PngEncoderId() };
            if (ext == L"png") encoderId = BitmapEncoder::PngEncoderId();
            else if (ext == L"bmp") encoderId = BitmapEncoder::BmpEncoderId();
            else if (ext == L"tif" || ext == L"tiff") encoderId = BitmapEncoder::TiffEncoderId();
            else if (!rustEncoded)
            {
                ShowToast(L"请选择 .png、.jpg、.webp、.bmp 或 .tif 文件，PDF 原文件不会被改写");
                co_return;
            }

            const auto targetKey = ToLowerWide(std::wstring(target.Path()));
            if (targetKey == ToLowerWide(s->path))
            {
                ShowToast(L"PDF 页面图片导出不能覆盖原 PDF 文件");
                co_return;
            }
            for (auto const& entry : m_tabs)
            {
                auto const& other = entry.second;
                if (!other || other.get() == s.get() || other->path.empty()) continue;
                if (ToLowerWide(other->path) == targetKey)
                {
                    ShowToast(L"目标图片文件已在另一个标签页中打开，请先关闭该标签页");
                    co_return;
                }
            }

            const auto dispatcher = Dispatcher();
            const uint64_t docId = s->pdfDocId;
            const int rotation = ((s->pdfRotation % 4) + 4) % 4;
            const int dpi = asako::AppPreferences::PdfPageImageDpi();
            const int quality = asako::AppPreferences::PdfPageImageQuality();
            const auto pageSize = asako::PdfEngine::Instance().GetPageSize(docId, pageIndex);
            const auto dims = asako::PdfPageImageDimensions(pageSize.widthPt, pageSize.heightPt, dpi, rotation);
            if (!dims.valid)
            {
                ShowToast(winrt::hstring(
                    L"当前页在 " + std::to_wstring(dpi) +
                    L" DPI 下超过 4096 像素或参数无效，未导出；请在阅读设置中降低 PDF 页面图片 DPI 后重试"));
                co_return;
            }

            // Render with the same page rotation as the on-screen view, without
            // the current paper-preset mapping. Sidecar annotations are UWP overlays and
            // are not baked into the rendered page.
            asako::PdfRenderedBitmap bitmap;
            co_await winrt::resume_background();
            bitmap = asako::PdfEngine::Instance().RenderPage(docId, pageIndex, dims.width, dims.height, rotation, asako::PaperStyle{});
            if (bitmap.width != dims.width || bitmap.height != dims.height ||
                bitmap.bgra.size() < static_cast<size_t>(dims.width) * static_cast<size_t>(dims.height) * 4)
            {
                bitmap = {};
            }
            co_await winrt::resume_foreground(dispatcher);
            if (bitmap.width <= 0 || bitmap.height <= 0 || bitmap.bgra.empty())
            {
                ShowToast(L"PDF 页面渲染失败，未导出");
                co_return;
            }

            if (rustEncoded)
            {
                const std::string_view rustFormat = ext == L"webp" ? "webp" : "jpeg";
                co_await winrt::resume_background();
                auto encoded = asako::RustFfi::Instance().EncodeImageBgra(
                    bitmap.bgra,
                    static_cast<uint32_t>(bitmap.width),
                    static_cast<uint32_t>(bitmap.height),
                    rustFormat,
                    static_cast<uint32_t>(quality));
                co_await winrt::resume_foreground(dispatcher);
                if (!encoded.ok || encoded.bytes.empty())
                {
                    ShowToast(winrt::hstring(L"PDF 页面图片编码失败：" + Utf8ToWideStr(encoded.error)));
                    co_return;
                }
                co_await FileIO::WriteBytesAsync(target, winrt::array_view<const uint8_t>(encoded.bytes));
            }
            else
            {
                auto stream = co_await target.OpenAsync(FileAccessMode::ReadWrite);
                auto buffer = CryptographicBuffer::CreateFromByteArray(
                    winrt::array_view<const uint8_t>(bitmap.bgra));
                auto software = SoftwareBitmap::CreateCopyFromBuffer(
                    buffer, BitmapPixelFormat::Bgra8, bitmap.width, bitmap.height, BitmapAlphaMode::Premultiplied);
                auto encoder = co_await BitmapEncoder::CreateAsync(encoderId, stream);
                encoder.SetSoftwareBitmap(software);
                co_await encoder.FlushAsync();
            }

            AddRecentFile(target, asako::DocumentTypes::Classify(std::wstring(target.Name())));
            std::wstring exportedMessage =
                L"已导出第 " + std::to_wstring(pageIndex + 1) + L" 页（" +
                std::to_wstring(bitmap.width) + L"×" + std::to_wstring(bitmap.height) +
                L" 像素，" + std::to_wstring(dpi) + L" DPI";
            if (rustEncoded) exportedMessage += L"，质量 " + std::to_wstring(quality);
            exportedMessage += L"）：" + std::wstring(target.Name().c_str());
            ShowToast(winrt::hstring(exportedMessage));
        }
        catch (hresult_error const& ex)
        {
            ShowToast(winrt::hstring(L"PDF 页面图片导出失败：" + std::wstring(ex.message().c_str())));
        }
        catch (...)
        {
            ShowToast(L"PDF 页面图片导出失败（未知错误）");
        }
    }

    winrt::fire_and_forget MainPage::ExportPdfPagesAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->kind != TabKind::Pdf || s->pdfDocId == 0 || s->pdfPageCount <= 0) co_return;
        if (s->pdfBatchExporting)
        {
            ShowToast(L"正在逐页导出 PDF 页面图片，请稍候");
            co_return;
        }
        s->pdfBatchExporting = true;
        s->pdfBatchCancelRequested = false;
        struct ExportGuard
        {
            std::shared_ptr<TabSession> tab;
            ~ExportGuard()
            {
                if (tab)
                {
                    tab->pdfBatchExporting = false;
                    tab->pdfBatchCancelRequested = false;
                }
            }
        } guard{ s };

        try
        {
            using winrt::Windows::Graphics::Imaging::BitmapAlphaMode;
            using winrt::Windows::Graphics::Imaging::BitmapEncoder;
            using winrt::Windows::Graphics::Imaging::BitmapPixelFormat;
            using winrt::Windows::Graphics::Imaging::SoftwareBitmap;

            const int pageCount = s->pdfPageCount;

            ContentDialog optionsDlg;
            optionsDlg.Title(box_value(L"逐页导出 PDF 页面图片"));
            optionsDlg.PrimaryButtonText(L"选择文件夹并导出");
            optionsDlg.CloseButtonText(L"取消");
            optionsDlg.DefaultButton(ContentDialogButton::Primary);
            optionsDlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);

            StackPanel body;
            body.Spacing(8);
            TextBlock intro;
            intro.TextWrapping(TextWrapping::Wrap);
            intro.FontSize(12.5);
            intro.Text(L"将所选页按当前阅读方向逐页导出为图片，每页一个文件，写入下一步选择的文件夹。不会修改 PDF；不会覆盖已有文件（重名时自动生成新文件名）。");
            body.Children().Append(intro);

            RadioButton allRadio;
            allRadio.GroupName(L"pdfBatchScope");
            allRadio.Content(box_value(winrt::hstring(L"全部页（" + std::to_wstring(pageCount) + L" 页）")));
            allRadio.IsChecked(true);
            body.Children().Append(allRadio);

            RadioButton customRadio;
            customRadio.GroupName(L"pdfBatchScope");
            customRadio.Content(box_value(L"自定义页码"));
            body.Children().Append(customRadio);

            TextBox rangeBox;
            rangeBox.PlaceholderText(L"例如 1-3,5；支持逗号、分号或空格分隔");
            rangeBox.IsEnabled(false);
            body.Children().Append(rangeBox);

            ComboBox formatBox;
            formatBox.Header(box_value(L"图片格式"));
            formatBox.Items().Append(box_value(L"PNG"));
            formatBox.Items().Append(box_value(L"JPEG"));
            formatBox.Items().Append(box_value(L"BMP"));
            formatBox.Items().Append(box_value(L"TIFF"));
            formatBox.Items().Append(box_value(L"WebP"));
            formatBox.SelectedIndex(0);
            body.Children().Append(formatBox);

            const int preferredDpi = asako::AppPreferences::PdfPageImageDpi();
            ComboBox dpiBox;
            dpiBox.Header(box_value(L"分辨率"));
            dpiBox.Items().Append(box_value(L"150 DPI"));
            dpiBox.Items().Append(box_value(L"200 DPI"));
            dpiBox.Items().Append(box_value(L"300 DPI"));
            dpiBox.SelectedIndex(preferredDpi == 150 ? 0 : (preferredDpi == 300 ? 2 : 1));
            body.Children().Append(dpiBox);

            TextBlock errorText;
            errorText.FontSize(12);
            errorText.TextWrapping(TextWrapping::Wrap);
            errorText.Foreground(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(0xE5484D)));
            errorText.Visibility(Visibility::Collapsed);
            body.Children().Append(errorText);

            TextBlock footnote;
            footnote.FontSize(11.5);
            footnote.TextWrapping(TextWrapping::Wrap);
            footnote.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            footnote.Text(L"不含当前纸面预设映射与 UWP 侧车批注；任一页在所选 DPI 下超过 4096 像素时会先提示并中止。JPEG/WebP 质量取自阅读设置；取消导出时，已写入的页面会保留。");
            body.Children().Append(footnote);

            optionsDlg.Content(body);

            customRadio.Checked([rangeBox](IInspectable const&, RoutedEventArgs const&)
            {
                rangeBox.IsEnabled(true);
                try { rangeBox.Focus(FocusState::Programmatic); } catch (...) {}
            });
            allRadio.Checked([rangeBox](IInspectable const&, RoutedEventArgs const&)
            {
                rangeBox.IsEnabled(false);
            });
            optionsDlg.PrimaryButtonClick([customRadio, rangeBox, errorText, pageCount](ContentDialog const&, ContentDialogButtonClickEventArgs const& args)
            {
                errorText.Visibility(Visibility::Collapsed);
                auto checked = customRadio.IsChecked();
                if (checked && checked.Value())
                {
                    auto parsed = asako::ParsePdfPageSelection(std::wstring(rangeBox.Text()), pageCount);
                    if (!parsed.error.empty())
                    {
                        errorText.Text(parsed.error);
                        errorText.Visibility(Visibility::Visible);
                        args.Cancel(true);
                    }
                }
            });

            ContentDialogResult optionsResult = ContentDialogResult::None;
            try
            {
                optionsResult = co_await optionsDlg.ShowAsync();
            }
            catch (hresult_error const& ex)
            {
                ShowToast(winrt::hstring(L"无法打开逐页导出窗口：" + std::wstring(ex.message().c_str())));
                co_return;
            }
            if (optionsResult != ContentDialogResult::Primary) co_return;

            auto customChecked = customRadio.IsChecked();
            const bool useCustom = customChecked && customChecked.Value();
            std::vector<int> pages;
            if (useCustom)
            {
                auto parsed = asako::ParsePdfPageSelection(std::wstring(rangeBox.Text()), pageCount);
                if (!parsed.error.empty())
                {
                    ShowToast(winrt::hstring(parsed.error));
                    co_return;
                }
                pages = std::move(parsed.pages);
            }
            else
            {
                if (static_cast<size_t>(pageCount) > asako::PdfPageExportMaxPages)
                {
                    ShowToast(winrt::hstring(L"当前 PDF 共 " + std::to_wstring(pageCount) + L" 页，超过单次导出上限 " +
                        std::to_wstring(asako::PdfPageExportMaxPages) + L" 页；请改用自定义页码分段导出"));
                    co_return;
                }
                pages.resize(static_cast<size_t>(pageCount));
                for (int i = 0; i < pageCount; ++i) pages[static_cast<size_t>(i)] = i;
            }

            const int formatIndex = std::clamp(static_cast<int>(formatBox.SelectedIndex()), 0, 4);
            const int dpiIndex = std::clamp(static_cast<int>(dpiBox.SelectedIndex()), 0, 2);
            const int dpi = dpiIndex == 0 ? 150 : (dpiIndex == 2 ? 300 : 200);
            const int quality = asako::AppPreferences::PdfPageImageQuality();
            asako::AppPreferences::SavePdfPageImageDpi(dpi);
            static wchar_t const* const kExtensions[] = { L"png", L"jpg", L"bmp", L"tif", L"webp" };
            const wchar_t* extension = kExtensions[formatIndex];
            const bool rustEncoded = formatIndex == 1 || formatIndex == 4;
            winrt::guid encoderId = BitmapEncoder::PngEncoderId();
            switch (formatIndex)
            {
            case 2: encoderId = BitmapEncoder::BmpEncoderId(); break;
            case 3: encoderId = BitmapEncoder::TiffEncoderId(); break;
            default: break;
            }

            const uint64_t docId = s->pdfDocId;
            const int rotation = ((s->pdfRotation % 4) + 4) % 4;
            std::vector<asako::PdfImageDimensions> targets;
            targets.reserve(pages.size());
            for (int pageIndex : pages)
            {
                const auto pageSize = asako::PdfEngine::Instance().GetPageSize(docId, pageIndex);
                const auto dims = asako::PdfPageImageDimensions(pageSize.widthPt, pageSize.heightPt, dpi, rotation);
                if (!dims.valid)
                {
                    ShowToast(winrt::hstring(
                        L"第 " + std::to_wstring(pageIndex + 1) + L" 页在 " + std::to_wstring(dpi) +
                        L" DPI 下超过 4096 像素或参数无效，未导出；请选择更低 DPI 或缩小页范围"));
                    co_return;
                }
                targets.push_back(dims);
            }

            FolderPicker folderPicker;
            folderPicker.SuggestedStartLocation(PickerLocationId::PicturesLibrary);
            folderPicker.CommitButtonText(L"导出到此文件夹");
            folderPicker.FileTypeFilter().Append(L"*");
            auto folder = co_await folderPicker.PickSingleFolderAsync();
            if (!folder)
            {
                ShowToast(L"已取消文件夹选择，未导出");
                co_return;
            }

            std::wstring stemSource = s->title;
            auto dot = stemSource.find_last_of(L'.');
            if (dot != std::wstring::npos && dot > 0) stemSource.resize(dot);
            const std::wstring stem = asako::SanitizePdfExportStem(stemSource);

            ContentDialog progressDlg;
            progressDlg.Title(box_value(L"正在导出 PDF 页面图片"));
            progressDlg.CloseButtonText(L"取消导出");
            progressDlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);

            StackPanel progressBody;
            progressBody.Spacing(10);
            TextBlock progressText;
            progressText.TextWrapping(TextWrapping::Wrap);
            progressText.Text(winrt::hstring(L"准备导出 " + std::to_wstring(pages.size()) + L" 页…"));
            progressBody.Children().Append(progressText);
            ProgressBar progressBar;
            progressBar.Minimum(0.0);
            progressBar.Maximum(static_cast<double>(pages.size()));
            progressBar.Value(0.0);
            progressBody.Children().Append(progressBar);
            progressDlg.Content(progressBody);

            auto exportFinished = std::make_shared<bool>(false);
            auto dialogOpen = std::make_shared<bool>(true);
            progressDlg.Closed([s, exportFinished, dialogOpen](ContentDialog const&, ContentDialogClosedEventArgs const&)
            {
                *dialogOpen = false;
                if (!*exportFinished) s->pdfBatchCancelRequested = true;
            });
            auto progressOperation = progressDlg.ShowAsync();
            (void)progressOperation;

            const auto dispatcher = Dispatcher();
            int written = 0;
            int failedPage = -1;
            bool canceled = false;
            std::wstring failureText;
            try
            {
                for (size_t i = 0; i < pages.size(); ++i)
                {
                    if (s->pdfBatchCancelRequested)
                    {
                        canceled = true;
                        break;
                    }
                    if (m_tabs.find(s->id) == m_tabs.end())
                    {
                        failureText = L"标签页已关闭，导出停止";
                        break;
                    }
                    const int pageIndex = pages[i];
                    const auto dims = targets[i];
                    progressText.Text(winrt::hstring(
                        L"正在导出第 " + std::to_wstring(pageIndex + 1) + L" 页（" +
                        std::to_wstring(i + 1) + L"/" + std::to_wstring(pages.size()) + L"，" +
                        std::to_wstring(dims.width) + L"×" + std::to_wstring(dims.height) + L" 像素）…"));

                    asako::PdfRenderedBitmap bitmap;
                    bool renderThrew = false;
                    co_await winrt::resume_background();
                    try
                    {
                        bitmap = asako::PdfEngine::Instance().RenderPage(docId, pageIndex, dims.width, dims.height, rotation, asako::PaperStyle{});
                    }
                    catch (...)
                    {
                        renderThrew = true;
                    }
                    co_await winrt::resume_foreground(dispatcher);
                    if (s->pdfBatchCancelRequested)
                    {
                        canceled = true;
                        break;
                    }
                    if (renderThrew || bitmap.width != dims.width || bitmap.height != dims.height ||
                        bitmap.bgra.size() < static_cast<size_t>(dims.width) * static_cast<size_t>(dims.height) * 4)
                    {
                        failedPage = pageIndex;
                        break;
                    }
                    if (m_tabs.find(s->id) == m_tabs.end())
                    {
                        failureText = L"标签页已关闭，导出停止";
                        break;
                    }

                    const std::wstring fileName = asako::PdfPageImageFileName(stem, pageIndex, extension);
                    if (rustEncoded)
                    {
                        const std::string_view rustFormat = formatIndex == 4 ? "webp" : "jpeg";
                        co_await winrt::resume_background();
                        auto encoded = asako::RustFfi::Instance().EncodeImageBgra(
                            bitmap.bgra,
                            static_cast<uint32_t>(bitmap.width),
                            static_cast<uint32_t>(bitmap.height),
                            rustFormat,
                            static_cast<uint32_t>(quality));
                        co_await winrt::resume_foreground(dispatcher);
                        if (s->pdfBatchCancelRequested)
                        {
                            canceled = true;
                            break;
                        }
                        if (!encoded.ok || encoded.bytes.empty())
                        {
                            failureText = L"第 " + std::to_wstring(pageIndex + 1) + L" 页图片编码失败：" +
                                Utf8ToWideStr(encoded.error);
                            break;
                        }
                        auto file = co_await folder.CreateFileAsync(winrt::hstring(fileName), CreationCollisionOption::GenerateUniqueName);
                        co_await FileIO::WriteBytesAsync(file, winrt::array_view<const uint8_t>(encoded.bytes));
                    }
                    else
                    {
                        auto file = co_await folder.CreateFileAsync(winrt::hstring(fileName), CreationCollisionOption::GenerateUniqueName);
                        auto stream = co_await file.OpenAsync(FileAccessMode::ReadWrite);
                        auto buffer = CryptographicBuffer::CreateFromByteArray(
                            winrt::array_view<const uint8_t>(bitmap.bgra));
                        auto software = SoftwareBitmap::CreateCopyFromBuffer(
                            buffer, BitmapPixelFormat::Bgra8, bitmap.width, bitmap.height, BitmapAlphaMode::Premultiplied);
                        auto encoder = co_await BitmapEncoder::CreateAsync(encoderId, stream);
                        encoder.SetSoftwareBitmap(software);
                        co_await encoder.FlushAsync();
                    }

                    ++written;
                    progressBar.Value(static_cast<double>(written));
                    progressText.Text(winrt::hstring(L"已导出 " + std::to_wstring(written) + L" / " +
                        std::to_wstring(pages.size()) + L" 页…"));
                }
            }
            catch (hresult_error const& ex)
            {
                failureText = L"逐页导出失败：" + std::wstring(ex.message().c_str());
            }
            catch (...)
            {
                failureText = L"逐页导出失败（未知错误）";
            }

            *exportFinished = true;
            if (*dialogOpen)
            {
                try { progressDlg.Hide(); } catch (...) {}
            }

            const std::wstring folderName(folder.Name().c_str());
            if (!failureText.empty())
            {
                std::wstring message = failureText;
                if (written > 0) message += L"；已写入 " + std::to_wstring(written) + L" 页，文件保留在 " + folderName;
                ShowToast(winrt::hstring(message));
                co_return;
            }
            if (failedPage >= 0)
            {
                ShowToast(winrt::hstring(
                    L"第 " + std::to_wstring(failedPage + 1) + L" 页渲染失败；已写入 " +
                    std::to_wstring(written) + L" 页，文件保留在 " + folderName));
                co_return;
            }
            if (canceled)
            {
                ShowToast(winrt::hstring(
                    L"已取消逐页导出；已写入 " + std::to_wstring(written) + L" 页，文件保留在 " + folderName));
                co_return;
            }
            std::wstring doneMessage =
                L"已导出 " + std::to_wstring(written) + L" 页（" + extension +
                L"，" + std::to_wstring(dpi) + L" DPI";
            if (rustEncoded) doneMessage += L"，质量 " + std::to_wstring(quality);
            doneMessage += L"）到 " + folderName;
            ShowToast(winrt::hstring(doneMessage));
        }
        catch (hresult_error const& ex)
        {
            ShowToast(winrt::hstring(L"逐页导出失败：" + std::wstring(ex.message().c_str())));
        }
        catch (...)
        {
            ShowToast(L"逐页导出失败（未知错误）");
        }
    }

    winrt::fire_and_forget MainPage::ExportPdfImagePdfAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || s->kind != TabKind::Pdf || s->pdfDocId == 0 || s->pdfPageCount <= 0) co_return;
        if (s->pdfBatchExporting)
        {
            ShowToast(L"正在导出 PDF 页面，请稍候");
            co_return;
        }
        s->pdfBatchExporting = true;
        s->pdfBatchCancelRequested = false;
        struct ExportGuard
        {
            std::shared_ptr<TabSession> tab;
            ~ExportGuard()
            {
                if (tab)
                {
                    tab->pdfBatchExporting = false;
                    tab->pdfBatchCancelRequested = false;
                }
            }
        } guard{ s };

        try
        {
            const int pageCount = s->pdfPageCount;

            ContentDialog optionsDlg;
            optionsDlg.Title(box_value(L"导出为纯图片 PDF"));
            optionsDlg.PrimaryButtonText(L"开始生成");
            optionsDlg.CloseButtonText(L"取消");
            optionsDlg.DefaultButton(ContentDialogButton::Primary);
            optionsDlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);

            StackPanel body;
            body.Spacing(8);
            TextBlock intro;
            intro.TextWrapping(TextWrapping::Wrap);
            intro.FontSize(12.5);
            intro.Text(L"将所选页面按当前阅读方向渲染后合成为一个 PDF。页面内只有 JPEG 图片，没有文字层，不包含当前纸面预设映射与 UWP 侧车批注；不会修改原 PDF。");
            body.Children().Append(intro);

            RadioButton allRadio;
            allRadio.GroupName(L"pdfImagePdfScope");
            allRadio.Content(box_value(winrt::hstring(L"全部页（" + std::to_wstring(pageCount) + L" 页）")));
            allRadio.IsChecked(true);
            body.Children().Append(allRadio);

            RadioButton customRadio;
            customRadio.GroupName(L"pdfImagePdfScope");
            customRadio.Content(box_value(L"自定义页码"));
            body.Children().Append(customRadio);

            TextBox rangeBox;
            rangeBox.PlaceholderText(L"例如 1-3,5；支持逗号、分号或空格分隔");
            rangeBox.IsEnabled(false);
            body.Children().Append(rangeBox);

            const int preferredDpi = asako::AppPreferences::PdfPageImageDpi();
            ComboBox dpiBox;
            dpiBox.Header(box_value(L"分辨率"));
            dpiBox.Items().Append(box_value(L"150 DPI"));
            dpiBox.Items().Append(box_value(L"200 DPI"));
            dpiBox.Items().Append(box_value(L"300 DPI"));
            dpiBox.SelectedIndex(preferredDpi == 150 ? 0 : (preferredDpi == 300 ? 2 : 1));
            body.Children().Append(dpiBox);

            TextBlock errorText;
            errorText.FontSize(12);
            errorText.TextWrapping(TextWrapping::Wrap);
            errorText.Foreground(asako::ThemeManager::Brush(asako::ThemeManager::ColorFromHex(0xE5484D)));
            errorText.Visibility(Visibility::Collapsed);
            body.Children().Append(errorText);

            const int currentQuality = asako::AppPreferences::PdfPageImageQuality();
            TextBlock footnote;
            footnote.FontSize(11.5);
            footnote.TextWrapping(TextWrapping::Wrap);
            footnote.Foreground(asako::ThemeManager::Brush(m_palette.muted));
            footnote.Text(winrt::hstring(
                L"页面图片使用 JPEG 压缩（质量取自阅读设置，当前 " + std::to_wstring(currentQuality) +
                L"）；单次最多 " + std::to_wstring(asako::PdfImagePdfMaxPages) +
                L" 页、页面图像中间数据最多 " +
                std::to_wstring(asako::PdfImagePdfMaxContainerBytes / (1024ull * 1024ull)) +
                L" MB，超过时请降低 DPI 或分段导出。取消导出不会生成文件。"));
            body.Children().Append(footnote);

            optionsDlg.Content(body);
            customRadio.Checked([rangeBox](IInspectable const&, RoutedEventArgs const&)
            {
                rangeBox.IsEnabled(true);
                try { rangeBox.Focus(FocusState::Programmatic); } catch (...) {}
            });
            allRadio.Checked([rangeBox](IInspectable const&, RoutedEventArgs const&)
            {
                rangeBox.IsEnabled(false);
            });
            optionsDlg.PrimaryButtonClick([customRadio, rangeBox, errorText, pageCount](ContentDialog const&, ContentDialogButtonClickEventArgs const& args)
            {
                errorText.Visibility(Visibility::Collapsed);
                size_t selectedCount = static_cast<size_t>(pageCount);
                auto checked = customRadio.IsChecked();
                if (checked && checked.Value())
                {
                    auto parsed = asako::ParsePdfPageSelection(std::wstring(rangeBox.Text()), pageCount);
                    if (!parsed.error.empty())
                    {
                        errorText.Text(winrt::hstring(parsed.error));
                        errorText.Visibility(Visibility::Visible);
                        args.Cancel(true);
                        return;
                    }
                    selectedCount = parsed.pages.size();
                }
                if (selectedCount == 0 || selectedCount > asako::PdfImagePdfMaxPages)
                {
                    errorText.Text(winrt::hstring(
                        L"单次最多导出 " + std::to_wstring(asako::PdfImagePdfMaxPages) +
                        L" 页；当前选择 " + std::to_wstring(selectedCount) +
                        L" 页，请缩小自定义页码范围后分段导出"));
                    errorText.Visibility(Visibility::Visible);
                    args.Cancel(true);
                }
            });

            ContentDialogResult optionsResult = ContentDialogResult::None;
            try
            {
                optionsResult = co_await optionsDlg.ShowAsync();
            }
            catch (hresult_error const& ex)
            {
                ShowToast(winrt::hstring(L"无法打开图片 PDF 导出窗口：" + std::wstring(ex.message().c_str())));
                co_return;
            }
            if (optionsResult != ContentDialogResult::Primary)
            {
                ShowToast(L"已取消导出，未生成 PDF");
                co_return;
            }

            auto customChecked = customRadio.IsChecked();
            const bool useCustom = customChecked && customChecked.Value();
            std::vector<int> pages;
            if (useCustom)
            {
                auto parsed = asako::ParsePdfPageSelection(std::wstring(rangeBox.Text()), pageCount);
                if (!parsed.error.empty())
                {
                    ShowToast(winrt::hstring(parsed.error));
                    co_return;
                }
                pages = std::move(parsed.pages);
            }
            else
            {
                if (static_cast<size_t>(pageCount) > asako::PdfImagePdfMaxPages)
                {
                    ShowToast(winrt::hstring(
                        L"当前 PDF 共 " + std::to_wstring(pageCount) + L" 页，单次最多导出 " +
                        std::to_wstring(asako::PdfImagePdfMaxPages) + L" 页；请改用自定义页码分段导出"));
                    co_return;
                }
                pages.resize(static_cast<size_t>(pageCount));
                for (int i = 0; i < pageCount; ++i) pages[static_cast<size_t>(i)] = i;
            }
            if (pages.empty() || pages.size() > asako::PdfImagePdfMaxPages)
            {
                ShowToast(winrt::hstring(
                    L"所选页数超出单次上限 " + std::to_wstring(asako::PdfImagePdfMaxPages) +
                    L" 页，请缩小页码范围后分段导出"));
                co_return;
            }

            const int dpiIndex = std::clamp(static_cast<int>(dpiBox.SelectedIndex()), 0, 2);
            const int dpi = dpiIndex == 0 ? 150 : (dpiIndex == 2 ? 300 : 200);
            const int quality = asako::AppPreferences::PdfPageImageQuality();
            asako::AppPreferences::SavePdfPageImageDpi(dpi);
            const uint64_t docId = s->pdfDocId;
            const int rotation = ((s->pdfRotation % 4) + 4) % 4;

            struct PagePlan
            {
                int pageIndex = 0;
                asako::PdfImageDimensions dims;
                double widthPt = 0.0;
                double heightPt = 0.0;
            };
            std::vector<PagePlan> plans;
            plans.reserve(pages.size());
            for (int pageIndex : pages)
            {
                const auto pageSize = asako::PdfEngine::Instance().GetPageSize(docId, pageIndex);
                const auto dims = asako::PdfPageImageDimensions(pageSize.widthPt, pageSize.heightPt, dpi, rotation);
                if (!dims.valid)
                {
                    ShowToast(winrt::hstring(
                        L"第 " + std::to_wstring(pageIndex + 1) + L" 页在 " + std::to_wstring(dpi) +
                        L" DPI 下超过 4096 像素或参数无效，未导出；请选择更低 DPI 或缩小页范围"));
                    co_return;
                }
                double widthPt = pageSize.widthPt;
                double heightPt = pageSize.heightPt;
                if ((rotation & 1) != 0) std::swap(widthPt, heightPt);
                PagePlan plan;
                plan.pageIndex = pageIndex;
                plan.dims = dims;
                plan.widthPt = widthPt;
                plan.heightPt = heightPt;
                plans.push_back(plan);
            }

            ContentDialog progressDlg;
            progressDlg.Title(box_value(L"正在生成纯图片 PDF"));
            progressDlg.CloseButtonText(L"取消导出");
            progressDlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);

            StackPanel progressBody;
            progressBody.Spacing(10);
            TextBlock progressText;
            progressText.TextWrapping(TextWrapping::Wrap);
            progressText.Text(winrt::hstring(L"准备处理 " + std::to_wstring(plans.size()) + L" 页…"));
            progressBody.Children().Append(progressText);
            ProgressBar progressBar;
            progressBar.Minimum(0.0);
            progressBar.Maximum(static_cast<double>(plans.size()));
            progressBar.Value(0.0);
            progressBody.Children().Append(progressBar);
            progressDlg.Content(progressBody);

            auto exportFinished = std::make_shared<bool>(false);
            auto dialogOpen = std::make_shared<bool>(true);
            progressDlg.Closed([s, exportFinished, dialogOpen](ContentDialog const&, ContentDialogClosedEventArgs const&)
            {
                *dialogOpen = false;
                if (!*exportFinished) s->pdfBatchCancelRequested = true;
            });
            auto progressOperation = progressDlg.ShowAsync();
            (void)progressOperation;

            const auto dispatcher = Dispatcher();
            asako::PdfImagePdfWriter writer(plans.size());
            int processed = 0;
            int failedPage = -1;
            bool canceled = false;
            std::wstring failureText;
            try
            {
                for (size_t i = 0; i < plans.size(); ++i)
                {
                    if (s->pdfBatchCancelRequested)
                    {
                        canceled = true;
                        break;
                    }
                    if (m_tabs.find(s->id) == m_tabs.end())
                    {
                        failureText = L"标签页已关闭，导出停止";
                        break;
                    }
                    const auto& plan = plans[i];
                    progressText.Text(winrt::hstring(
                        L"正在渲染第 " + std::to_wstring(plan.pageIndex + 1) + L" 页（" +
                        std::to_wstring(i + 1) + L"/" + std::to_wstring(plans.size()) + L"，" +
                        std::to_wstring(plan.dims.width) + L"×" + std::to_wstring(plan.dims.height) + L" 像素）…"));

                    asako::PdfRenderedBitmap bitmap;
                    bool renderThrew = false;
                    co_await winrt::resume_background();
                    try
                    {
                        bitmap = asako::PdfEngine::Instance().RenderPage(
                            docId, plan.pageIndex, plan.dims.width, plan.dims.height, rotation, asako::PaperStyle{});
                    }
                    catch (...)
                    {
                        renderThrew = true;
                    }
                    co_await winrt::resume_foreground(dispatcher);
                    if (s->pdfBatchCancelRequested)
                    {
                        canceled = true;
                        break;
                    }
                    if (renderThrew || bitmap.width != plan.dims.width || bitmap.height != plan.dims.height ||
                        bitmap.bgra.size() < static_cast<size_t>(plan.dims.width) * static_cast<size_t>(plan.dims.height) * 4)
                    {
                        failedPage = plan.pageIndex;
                        break;
                    }
                    if (m_tabs.find(s->id) == m_tabs.end())
                    {
                        failureText = L"标签页已关闭，导出停止";
                        break;
                    }

                    progressText.Text(winrt::hstring(
                        L"正在压缩第 " + std::to_wstring(plan.pageIndex + 1) + L" 页页图（" +
                        std::to_wstring(i + 1) + L"/" + std::to_wstring(plans.size()) + L"）…"));
                    asako::FfiBytesResult jpeg;
                    co_await winrt::resume_background();
                    jpeg = asako::RustFfi::Instance().EncodeImageBgra(
                        bitmap.bgra,
                        static_cast<uint32_t>(bitmap.width),
                        static_cast<uint32_t>(bitmap.height),
                        "jpeg",
                        static_cast<uint32_t>(quality));
                    co_await winrt::resume_foreground(dispatcher);
                    if (s->pdfBatchCancelRequested)
                    {
                        canceled = true;
                        break;
                    }
                    if (!jpeg.ok || jpeg.bytes.empty())
                    {
                        failureText = L"第 " + std::to_wstring(plan.pageIndex + 1) + L" 页 JPEG 编码失败：" +
                            Utf8ToWideStr(jpeg.error);
                        break;
                    }
                    if (!writer.AppendPage(plan.widthPt, plan.heightPt, jpeg.bytes))
                    {
                        failureText = L"第 " + std::to_wstring(plan.pageIndex + 1) +
                            L" 页加入导出数据失败：中间数据超过 " +
                            std::to_wstring(asako::PdfImagePdfMaxContainerBytes / (1024ull * 1024ull)) +
                            L" MB 或页面参数无效；请降低 DPI、减少页数或分段导出";
                        break;
                    }
                    ++processed;
                    progressBar.Value(static_cast<double>(processed));
                    progressText.Text(winrt::hstring(
                        L"已处理 " + std::to_wstring(processed) + L" / " +
                        std::to_wstring(plans.size()) + L" 页…"));
                }
            }
            catch (hresult_error const& ex)
            {
                failureText = L"生成页面图像失败：" + std::wstring(ex.message().c_str());
            }
            catch (...)
            {
                failureText = L"生成页面图像失败（未知错误）";
            }

            *exportFinished = true;
            if (*dialogOpen)
            {
                try { progressDlg.Hide(); } catch (...) {}
            }
            if (!failureText.empty())
            {
                ShowToast(winrt::hstring(failureText + L"；未生成 PDF"));
                co_return;
            }
            if (failedPage >= 0)
            {
                ShowToast(winrt::hstring(L"第 " + std::to_wstring(failedPage + 1) + L" 页渲染失败；未生成 PDF"));
                co_return;
            }
            if (canceled)
            {
                ShowToast(L"已取消导出，未生成 PDF");
                co_return;
            }
            if (!writer.Complete() || processed != static_cast<int>(plans.size()))
            {
                ShowToast(L"导出页面数据不完整，未生成 PDF");
                co_return;
            }
            if (m_tabs.find(s->id) == m_tabs.end())
            {
                ShowToast(L"标签页已关闭，未生成 PDF");
                co_return;
            }

            FileSavePicker picker;
            std::wstring suggested = s->title;
            auto dot = suggested.find_last_of(L'.');
            if (dot != std::wstring::npos && dot > 0) suggested.resize(dot);
            suggested += L"-纯图片";
            picker.SuggestedFileName(winrt::hstring(suggested));
            picker.FileTypeChoices().Insert(L"PDF 文档",
                winrt::single_threaded_vector<hstring>({ hstring(L".pdf") }));
            auto target = co_await picker.PickSaveFileAsync();
            if (!target)
            {
                ShowToast(L"已取消保存，未生成 PDF");
                co_return;
            }
            const auto ext = asako::DocumentTypes::LowerExt(std::wstring(target.Name()));
            if (ext != L"pdf")
            {
                ShowToast(L"请选择 .pdf 文件，PDF 原文件不会被改写");
                co_return;
            }
            const auto targetKey = ToLowerWide(std::wstring(target.Path()));
            if (targetKey == ToLowerWide(s->path))
            {
                ShowToast(L"纯图片 PDF 导出不能覆盖原 PDF 文件");
                co_return;
            }
            for (auto const& entry : m_tabs)
            {
                auto const& other = entry.second;
                if (!other || other.get() == s.get() || other->path.empty()) continue;
                if (ToLowerWide(other->path) == targetKey)
                {
                    ShowToast(L"目标文件已在另一个标签页中打开，请先关闭该标签页");
                    co_return;
                }
            }
            if (m_tabs.find(s->id) == m_tabs.end())
            {
                ShowToast(L"标签页已关闭，未生成 PDF");
                co_return;
            }

            asako::FfiBytesResult pdf;
            co_await winrt::resume_background();
            pdf = asako::RustFfi::Instance().BuildImagePdf(writer.Bytes());
            co_await winrt::resume_foreground(dispatcher);
            if (!pdf.ok || pdf.bytes.empty())
            {
                ShowToast(winrt::hstring(L"生成纯图片 PDF 失败：" + Utf8ToWideStr(pdf.error)));
                co_return;
            }
            if (m_tabs.find(s->id) == m_tabs.end())
            {
                ShowToast(L"标签页已关闭，未生成 PDF");
                co_return;
            }

            co_await FileIO::WriteBytesAsync(target, winrt::array_view<const uint8_t>(pdf.bytes));
            AddRecentFile(target, asako::DocumentTypes::Classify(std::wstring(target.Name())));
            ShowToast(winrt::hstring(
                L"已导出 " + std::to_wstring(processed) + L" 页为纯图片 PDF（" +
                std::to_wstring(dpi) + L" DPI，JPEG 质量 " + std::to_wstring(quality) + L"）：" +
                std::wstring(target.Name().c_str())));
        }
        catch (hresult_error const& ex)
        {
            ShowToast(winrt::hstring(L"纯图片 PDF 导出失败：" + std::wstring(ex.message().c_str())));
        }
        catch (...)
        {
            ShowToast(L"纯图片 PDF 导出失败（未知错误）");
        }
    }

    asako::PdfTextPage const& MainPage::GetPdfPageTextCached(std::shared_ptr<TabSession> const& s, int pageIndex)
    {
        static asako::PdfTextPage emptyPage;
        if (!s || pageIndex < 0 || pageIndex >= s->pdfPageCount) return emptyPage;
        auto it = s->pdfTextCache.find(pageIndex);
        if (it == s->pdfTextCache.end())
        {
            auto page = asako::PdfEngine::Instance().GetPageText(s->pdfDocId, pageIndex);
            it = s->pdfTextCache.emplace(pageIndex, std::move(page)).first;
        }
        return it->second;
    }

    int MainPage::FindPdfCharAt(std::shared_ptr<TabSession> const& s, int pageIndex, double x, double y, double width, double height)
    {
        auto const& text = GetPdfPageTextCached(s, pageIndex);
        if (text.chars.empty()) return -1;
        int best = -1;
        double bestDist = 1e18;
        for (size_t i = 0; i < text.chars.size(); ++i)
        {
            auto r = PdfCharToDisplayRect(text.chars[i], text, s->pdfRotation, width, height);
            if (!r.valid) continue;
            if (x >= r.x - 4 && x <= r.x + r.w + 4 && y >= r.y - 4 && y <= r.y + r.h + 4)
            {
                return static_cast<int>(i);
            }
            double cx = r.x + r.w * 0.5;
            double cy = r.y + r.h * 0.5;
            double d = (cx - x) * (cx - x) + (cy - y) * (cy - y);
            if (d < bestDist) { bestDist = d; best = static_cast<int>(i); }
        }
        if (bestDist <= 28.0 * 28.0) return best;
        return -1;
    }

    bool MainPage::HitTestPdfLink(
        std::shared_ptr<TabSession> const& s,
        int pageIndex,
        double x,
        double y,
        double width,
        double height,
        int& outIndex)
    {
        outIndex = -1;
        if (!s || s->kind != TabKind::Pdf || pageIndex < 0 || pageIndex >= s->pdfPageCount ||
            !(width > 0) || !(height > 0))
        {
            return false;
        }
        if (asako::PdfEngine::Instance().GetDocumentBackend(s->pdfDocId) != asako::PdfBackend::Pdfium)
        {
            return false;
        }
        auto it = s->pdfLinkCache.find(pageIndex);
        if (it == s->pdfLinkCache.end())
        {
            it = s->pdfLinkCache.emplace(
                pageIndex,
                asako::PdfEngine::Instance().GetPageLinks(s->pdfDocId, pageIndex)).first;
        }
        auto const& links = it->second;
        // PDFium enumerates annotations in z-order; later entries are on top.
        for (int i = static_cast<int>(links.size()) - 1; i >= 0; --i)
        {
            auto const& link = links[i];
            if (link.uri.empty() && link.targetPage < 0) continue;
            for (auto rIt = link.rects.rbegin(); rIt != link.rects.rend(); ++rIt)
            {
                auto const& rc = *rIt;
                auto r = PdfPageRectToDisplayRect(
                    rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top,
                    1.0, 1.0, s->pdfRotation, width, height);
                if (!r.valid) continue;
                if (x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
                {
                    outIndex = i;
                    return true;
                }
            }
        }
        return false;
    }

    void MainPage::FollowPdfLink(std::shared_ptr<TabSession> const& s, int pageIndex, int linkIndex)
    {
        if (!s || s->kind != TabKind::Pdf || s->pdfDocId == 0) return;
        auto it = s->pdfLinkCache.find(pageIndex);
        if (it == s->pdfLinkCache.end()) return;
        auto const& links = it->second;
        if (linkIndex < 0 || linkIndex >= static_cast<int>(links.size())) return;
        auto const& link = links[linkIndex];
        if (!link.uri.empty())
        {
            try
            {
                (void)Launcher::LaunchUriAsync(Uri(winrt::hstring(link.uri)));
            }
            catch (...)
            {
                ShowToast(L"无法打开此链接");
            }
            return;
        }
        if (link.targetPage < 0 || link.targetPage >= s->pdfPageCount) return;
        if (link.targetPage == s->pdfPageIndex) return;
        NavigatePdfToPage(s, link.targetPage);
    }

    void MainPage::UpdatePdfOverlays(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        auto drawForCanvas = [this, &s](Canvas const& canvas, int pageIndex)
        {
            if (!canvas) return;
            canvas.Children().Clear();
            double dispW = canvas.Width();
            double dispH = canvas.Height();
            if (!(dispW > 0) || !(dispH > 0) || pageIndex < 0 || pageIndex >= s->pdfPageCount) return;
            auto const& text = GetPdfPageTextCached(s, pageIndex);
            auto pageSize = asako::PdfEngine::Instance().GetPageSize(s->pdfDocId, pageIndex);
            float pageW = text.widthPt > 0 ? text.widthPt : pageSize.widthPt;
            float pageH = text.heightPt > 0 ? text.heightPt : pageSize.heightPt;
            if (pageW <= 0 || pageH <= 0) return;
            const float cropW = text.cropWidth > 0 ? text.cropWidth : pageW;
            const float cropH = text.cropHeight > 0 ? text.cropHeight : pageH;
            const int intrinsicRot = text.intrinsicRotation;
            auto storedToDisplay = [&](double x, double y, double w, double h)
            {
                return PdfPageSpaceRectToDisplayRect(
                    x, y, w, h, cropW, cropH, intrinsicRot,
                    pageW, pageH, s->pdfRotation, dispW, dispH);
            };

            auto addRect = [&](int start, int end, Color color)
            {
                if (start < 0 || end < start) return;
                int from = std::max(0, start);
                int to = std::min(static_cast<int>(text.chars.size()) - 1, end);
                for (int i = from; i <= to; ++i)
                {
                    auto r = PdfCharToDisplayRect(text.chars[i], text, s->pdfRotation, dispW, dispH);
                    if (!r.valid) continue;
                    Shapes::Rectangle rect;
                    rect.Width(r.w);
                    rect.Height(r.h);
                    rect.Fill(asako::ThemeManager::Brush(color));
                    rect.IsHitTestVisible(false);
                    Canvas::SetLeft(rect, r.x);
                    Canvas::SetTop(rect, r.y);
                    canvas.Children().Append(rect);
                }
            };

            auto addUnderline = [&](int start, int end, Color color)
            {
                if (start < 0 || end < start) return;
                int from = std::max(0, start);
                int to = std::min(static_cast<int>(text.chars.size()) - 1, end);
                for (int i = from; i <= to; ++i)
                {
                    auto r = PdfCharToDisplayRect(text.chars[i], text, s->pdfRotation, dispW, dispH);
                    if (!r.valid) continue;
                    Shapes::Rectangle rect;
                    rect.Width(r.w);
                    rect.Height(std::max(1.0, r.h * 0.08));
                    rect.Fill(asako::ThemeManager::Brush(color));
                    rect.IsHitTestVisible(false);
                    Canvas::SetLeft(rect, r.x);
                    Canvas::SetTop(rect, r.y + r.h * 0.92);
                    canvas.Children().Append(rect);
                }
            };

            auto toArgb = [](Color color) -> uint32_t
            {
                return (static_cast<uint32_t>(color.A) << 24) |
                    (static_cast<uint32_t>(color.R) << 16) |
                    (static_cast<uint32_t>(color.G) << 8) |
                    static_cast<uint32_t>(color.B);
            };
            auto fromArgb = [](uint32_t argb) -> Color
            {
                return ColorHelper::FromArgb(
                    static_cast<uint8_t>((argb >> 24) & 0xFF),
                    static_cast<uint8_t>((argb >> 16) & 0xFF),
                    static_cast<uint8_t>((argb >> 8) & 0xFF),
                    static_cast<uint8_t>(argb & 0xFF));
            };
            auto paperOverlay = [&s, &toArgb](Color base) -> asako::PaperOverlayColorResult
            {
                return asako::PaperOverlayColor(s->readingPaper, toArgb(base));
            };

            auto addSolidRect = [&](PdfDisplayRect r, Color color)
            {
                if (!r.valid) return;
                Shapes::Rectangle rect;
                rect.Width(r.w);
                rect.Height(r.h);
                rect.Fill(asako::ThemeManager::Brush(color));
                rect.IsHitTestVisible(false);
                Canvas::SetLeft(rect, r.x);
                Canvas::SetTop(rect, r.y);
                canvas.Children().Append(rect);
            };

            // Persisted sidecar annotations: highlight, underline, strikeout, ink.
            for (auto const& a : s->pdfAnnotations)
            {
                if (a.page != pageIndex) continue;
                if (a.kind >= 0 && a.kind <= 2)
                {
                    for (auto const& rc : a.rects)
                    {
                        if (a.kind == 0)
                        {
                            auto dr = storedToDisplay(rc.x, rc.y, rc.width, rc.height);
            addSolidRect(dr, PdfAnnotationColor(a, 92));
                        }
                        else
                        {
                            double lineH = std::max(1.1, rc.height * 0.065);
                            double lineY = a.kind == 1 ? (rc.y + rc.height - lineH * 0.7) : (rc.y + rc.height * 0.5 - lineH * 0.5);
                            auto dr = storedToDisplay(rc.x, lineY, rc.width, lineH);
            addSolidRect(dr, PdfAnnotationColor(a, 245));
                        }
                    }
                }
                else if (a.kind == 3)
                {
                    double rotatedWidthPt = (s->pdfRotation & 1) ? pageH : pageW;
                    double pxPerPt = rotatedWidthPt > 0 ? dispW / rotatedWidthPt : 1.0;
                    for (auto const& stroke : a.strokes)
                    {
                        if (stroke.size() < 2) continue;
                        Shapes::Polyline line;
                        for (auto const& pt : stroke)
                        {
                            line.Points().Append(PageNormalizedToDisplay(pt.first, pt.second, s->pdfRotation, dispW, dispH));
                        }
                line.Stroke(asako::ThemeManager::Brush(PdfAnnotationColor(a, 238)));
                        line.StrokeThickness(std::max(1.0, a.inkWidth * pxPerPt));
                        line.StrokeLineJoin(PenLineJoin::Round);
                        line.StrokeStartLineCap(PenLineCap::Round);
                        line.StrokeEndLineCap(PenLineCap::Round);
                        line.IsHitTestVisible(false);
                        canvas.Children().Append(line);
                    }
                }
            }

            // Highlight all search matches on this page (current hit stronger).
            for (size_t h = 0; h < s->pdfSearchHits.size(); ++h)
            {
                auto const& hit = s->pdfSearchHits[h];
                if (hit.pageIndex != pageIndex) continue;
                bool current = (static_cast<int>(h) == s->pdfSearchHitIndex);
                Color base = current
                    ? ColorHelper::FromArgb(0x80, 0xFF, 0xB3, 0x00)
                    : ColorHelper::FromArgb(0x38, 0xFF, 0xD5, 0x40);
                const auto resolved = paperOverlay(base);
                const Color color = fromArgb(resolved.argb);
                if (resolved.underline)
                    addUnderline(hit.startChar, hit.startChar + hit.charCount - 1, color);
                else
                    addRect(hit.startChar, hit.startChar + hit.charCount - 1, color);
            }
            // Active text selection overlay.
            if (s->pdfSelPage == pageIndex && s->pdfSelStart >= 0 && s->pdfSelEnd >= 0)
            {
                int a = std::min(s->pdfSelStart, s->pdfSelEnd);
                int b = std::max(s->pdfSelStart, s->pdfSelEnd);
                const auto resolved = paperOverlay(ColorHelper::FromArgb(0x66, 0x5B, 0x9E, 0xC2));
                const Color color = fromArgb(resolved.argb);
                if (resolved.underline)
                    addUnderline(a, b, color);
                else
                    addRect(a, b, color);
            }

            // Note pins are drawn last so they stay readable above search/selection tint.
            for (auto const& a : s->pdfAnnotations)
            {
                if (a.page != pageIndex || a.kind != 4) continue;
                auto center = PdfPageSpacePointToDisplay(
                    a.noteX, a.noteY, cropW, cropH, intrinsicRot,
                    pageW, pageH, s->pdfRotation, dispW, dispH);
                Border pin;
                pin.Width(22);
                pin.Height(22);
                pin.CornerRadius(CornerRadiusHelper::FromUniformRadius(4));
            pin.Background(asako::ThemeManager::Brush(PdfAnnotationColor(a)));
                pin.BorderBrush(asako::ThemeManager::Brush(m_palette.surface));
                pin.BorderThickness(ThicknessHelper::FromUniformLength(1));
                TextBlock glyph;
                glyph.Text(L"注");
                glyph.FontSize(11);
                glyph.Foreground(asako::ThemeManager::Brush(Colors::White()));
                glyph.HorizontalAlignment(HorizontalAlignment::Center);
                glyph.VerticalAlignment(VerticalAlignment::Center);
                pin.Child(glyph);
                pin.IsHitTestVisible(false);
                Canvas::SetLeft(pin, static_cast<double>(center.X) - 11.0);
                Canvas::SetTop(pin, static_cast<double>(center.Y) - 11.0);
                canvas.Children().Append(pin);
            }

            // Live ink draft while the pointer is down.
            if (s->pdfInkDraftPage == pageIndex && !s->pdfInkDraft.empty())
            {
                Shapes::Polyline line;
                for (auto const& pt : s->pdfInkDraft)
                {
                    line.Points().Append(PageNormalizedToDisplay(pt.first, pt.second, s->pdfRotation, dispW, dispH));
                }
                line.Stroke(asako::ThemeManager::Brush(PdfAnnotationColor(s->pdfAnnotColor, 220)));
                double rotatedWidthPt = (s->pdfRotation & 1) ? pageH : pageW;
                double pxPerPt = rotatedWidthPt > 0 ? dispW / rotatedWidthPt : 1.0;
                line.StrokeThickness(std::max(1.0, s->pdfInkWidth * pxPerPt));
                line.StrokeLineJoin(PenLineJoin::Round);
                line.StrokeStartLineCap(PenLineCap::Round);
                line.StrokeEndLineCap(PenLineCap::Round);
                line.IsHitTestVisible(false);
                canvas.Children().Append(line);
            }
        };
        drawForCanvas(s->pdfOverlayLeft, s->pdfPageIndex);
        if (s->pdfDoublePage && s->pdfPageIndex + 1 < s->pdfPageCount)
        {
            drawForCanvas(s->pdfOverlayRight, s->pdfPageIndex + 1);
        }
    }

    void MainPage::OnPdfCanvasPointerPressed(std::shared_ptr<TabSession> const& s, int pageIndex, IInspectable const& sender, PointerRoutedEventArgs const& e)
    {
        auto canvas = sender.try_as<Canvas>();
        if (!s || !canvas) return;
        auto pt = e.GetCurrentPoint(canvas);
        if (!pt.Properties().IsLeftButtonPressed()) return;
        s->pdfLinkPress = false;
        s->pdfLinkPressPage = -1;
        s->pdfLinkPressIndex = -1;
        s->pdfLinkPressAnchorChar = -1;
        if (s->pdfInkMode)
        {
            double w = canvas.ActualWidth();
            double h = canvas.ActualHeight();
            if (!(w > 0) || !(h > 0)) return;
            auto norm = DisplayPointToPageNormalized(pt.Position().X, pt.Position().Y, w, h, s->pdfRotation);
            s->pdfInkDraftPage = pageIndex;
            s->pdfInkDraft.clear();
            s->pdfInkDraft.push_back(norm);
            s->pdfSelPage = -1;
            s->pdfSelStart = -1;
            s->pdfSelEnd = -1;
            s->pdfSelDragging = false;
            canvas.CapturePointer(e.Pointer());
            UpdatePdfOverlays(s);
            e.Handled(true);
            return;
        }
        if (asako::PdfEngine::Instance().GetDocumentBackend(s->pdfDocId) != asako::PdfBackend::Pdfium)
        {
            ShowToast(L"当前为 Windows.Data.Pdf 系统原生后端，不支持文字层划词；请先在 设置 → 组件 下载安装 PDFium");
            return;
        }
        double w = canvas.ActualWidth();
        double h = canvas.ActualHeight();
        const double px = pt.Position().X;
        const double py = pt.Position().Y;
        const int mods = static_cast<int>(e.KeyModifiers());
        int linkIndex = -1;
        if ((mods & 7) == 0 && (w > 0) && (h > 0) &&
            HitTestPdfLink(s, pageIndex, px, py, w, h, linkIndex))
        {
            // A link press is provisional: dragging starts ordinary text
            // selection, while a clean press/release follows the link.
            s->pdfLinkPress = true;
            s->pdfLinkPressPage = pageIndex;
            s->pdfLinkPressIndex = linkIndex;
            s->pdfLinkPressAnchorChar = FindPdfCharAt(s, pageIndex, px, py, w, h);
            s->pdfLinkPressX = px;
            s->pdfLinkPressY = py;
            s->pdfSelDragging = false;
            s->pdfSelPage = -1;
            s->pdfSelStart = -1;
            s->pdfSelEnd = -1;
            s->pdfSelAnchor = -1;
            canvas.CapturePointer(e.Pointer());
            UpdatePdfOverlays(s);
            e.Handled(true);
            return;
        }
        int idx = FindPdfCharAt(s, pageIndex, px, py, w, h);
        if (idx < 0)
        {
            s->pdfSelPage = -1; s->pdfSelStart = -1; s->pdfSelEnd = -1; s->pdfSelAnchor = -1;
            UpdatePdfOverlays(s);
            return;
        }
        s->pdfSelDragging = true;
        s->pdfSelPage = pageIndex;
        s->pdfSelAnchor = idx;
        s->pdfSelStart = idx;
        s->pdfSelEnd = idx;
        canvas.CapturePointer(e.Pointer());
        UpdatePdfOverlays(s);
        e.Handled(true);
    }

    void MainPage::OnPdfCanvasPointerMoved(std::shared_ptr<TabSession> const& s, int pageIndex, IInspectable const& sender, PointerRoutedEventArgs const& e)
    {
        auto canvas = sender.try_as<Canvas>();
        if (!s || !canvas) return;
        auto pt = e.GetCurrentPoint(canvas);
        if (!pt.Properties().IsLeftButtonPressed())
        {
            if (!s->pdfInkMode && s->pdfLinkPressPage < 0 && canvas.ActualWidth() > 0 && canvas.ActualHeight() > 0)
            {
                int hit = -1;
                const bool found = HitTestPdfLink(
                    s, pageIndex, pt.Position().X, pt.Position().Y,
                    canvas.ActualWidth(), canvas.ActualHeight(), hit);
                if (found)
                {
                    if (s->pdfHoverPage != pageIndex || s->pdfHoverLink != hit)
                    {
                        s->pdfHoverPage = pageIndex;
                        s->pdfHoverLink = hit;
                        std::wstring tip;
                        auto it = s->pdfLinkCache.find(pageIndex);
                        if (it != s->pdfLinkCache.end() &&
                            hit >= 0 && hit < static_cast<int>(it->second.size()))
                        {
                            auto const& link = it->second[hit];
                            if (!link.uri.empty())
                            {
                                tip = link.uri;
                            }
                            else if (link.targetPage >= 0)
                            {
                                tip = L"跳转至第 " + std::to_wstring(link.targetPage + 1) + L" 页";
                            }
                        }
                        if (!tip.empty())
                            ToolTipService::SetToolTip(canvas, box_value(winrt::hstring(tip)));
                    }
                }
                else if (s->pdfHoverPage == pageIndex || s->pdfHoverLink >= 0)
                {
                    s->pdfHoverPage = -1;
                    s->pdfHoverLink = -1;
                    canvas.ClearValue(ToolTipService::ToolTipProperty());
                }
            }
            return;
        }
        if (s->pdfInkMode)
        {
            if (s->pdfInkDraftPage != pageIndex) return;
            double w = canvas.ActualWidth();
            double h = canvas.ActualHeight();
            if (!(w > 0) || !(h > 0)) return;
            auto norm = DisplayPointToPageNormalized(pt.Position().X, pt.Position().Y, w, h, s->pdfRotation);
            bool append = true;
            if (!s->pdfInkDraft.empty())
            {
                auto last = PageNormalizedToDisplay(s->pdfInkDraft.back().first, s->pdfInkDraft.back().second,
                    s->pdfRotation, w, h);
                double dx = static_cast<double>(last.X) - pt.Position().X;
                double dy = static_cast<double>(last.Y) - pt.Position().Y;
                if (dx * dx + dy * dy < 1.0) append = false;
            }
            if (append)
            {
                s->pdfInkDraft.push_back(norm);
                UpdatePdfOverlays(s);
            }
            e.Handled(true);
            return;
        }
        if (s->pdfLinkPress)
        {
            const double dx = pt.Position().X - s->pdfLinkPressX;
            const double dy = pt.Position().Y - s->pdfLinkPressY;
            if (dx * dx + dy * dy < 16.0) return;
            // Dragging off a link begins a normal text selection from the
            // character under the original press; the link click is cancelled.
            const int anchor = (s->pdfLinkPressPage == pageIndex) ? s->pdfLinkPressAnchorChar : -1;
            s->pdfLinkPress = false;
            s->pdfLinkPressPage = -1;
            s->pdfLinkPressIndex = -1;
            s->pdfLinkPressAnchorChar = -1;
            if (anchor < 0) return;
            s->pdfSelDragging = true;
            s->pdfSelPage = pageIndex;
            s->pdfSelAnchor = anchor;
            s->pdfSelStart = anchor;
            s->pdfSelEnd = anchor;
        }
        if (!s->pdfSelDragging || s->pdfSelAnchor < 0) return;
        int idx = FindPdfCharAt(s, pageIndex, pt.Position().X, pt.Position().Y, canvas.ActualWidth(), canvas.ActualHeight());
        if (idx < 0) return;
        s->pdfSelPage = pageIndex;
        if (idx >= s->pdfSelAnchor)
        {
            s->pdfSelStart = s->pdfSelAnchor;
            s->pdfSelEnd = idx;
        }
        else
        {
            s->pdfSelStart = idx;
            s->pdfSelEnd = s->pdfSelAnchor;
        }
        UpdatePdfOverlays(s);
        e.Handled(true);
    }

    void MainPage::OnPdfCanvasPointerReleased(std::shared_ptr<TabSession> const& s, int pageIndex, IInspectable const& sender, PointerRoutedEventArgs const& e)
    {
        auto canvas = sender.try_as<Canvas>();
        if (!s || !canvas) return;
        if (s->pdfInkMode)
        {
            if (s->pdfInkDraftPage == pageIndex)
            {
                auto pt = e.GetCurrentPoint(canvas);
                double w = canvas.ActualWidth();
                double h = canvas.ActualHeight();
                if (w > 0 && h > 0)
                {
                    auto norm = DisplayPointToPageNormalized(pt.Position().X, pt.Position().Y, w, h, s->pdfRotation);
                    if (s->pdfInkDraft.empty() || s->pdfInkDraft.back() != norm)
                    {
                        s->pdfInkDraft.push_back(norm);
                    }
                    if (s->pdfInkDraft.size() >= 2)
                    {
                        PdfAnnotationData a;
                        a.id = 1;
                        for (auto const& existing : s->pdfAnnotations) a.id = std::max(a.id, existing.id + 1);
                        a.page = pageIndex;
                        a.color = s->pdfAnnotColor;
                        a.kind = 3;
                        a.strokes.push_back(s->pdfInkDraft);
                        a.inkWidth = s->pdfInkWidth;
                        s->pdfAnnotations.push_back(std::move(a));
                        SavePdfAnnotations(s);
                        ShowToast(L"已添加手写墨迹（侧车标注）");
                    }
                }
            }
            s->pdfInkDraft.clear();
            s->pdfInkDraftPage = -1;
            canvas.ReleasePointerCaptures();
            UpdatePdfOverlays(s);
            e.Handled(true);
            return;
        }
        if (s->pdfLinkPress)
        {
            const bool samePage = s->pdfLinkPressPage == pageIndex;
            const int wanted = s->pdfLinkPressIndex;
            const auto pos = e.GetCurrentPoint(canvas).Position();
            s->pdfLinkPress = false;
            s->pdfLinkPressPage = -1;
            s->pdfLinkPressIndex = -1;
            s->pdfLinkPressAnchorChar = -1;
            canvas.ReleasePointerCaptures();
            int hit = -1;
            if (samePage &&
                HitTestPdfLink(s, pageIndex, pos.X, pos.Y, canvas.ActualWidth(), canvas.ActualHeight(), hit) &&
                hit == wanted)
            {
                e.Handled(true);
                FollowPdfLink(s, pageIndex, hit);
                return;
            }
            e.Handled(true);
            return;
        }
        if (!s->pdfSelDragging)
        {
            canvas.ReleasePointerCaptures();
            return;
        }
        int idx = FindPdfCharAt(s, pageIndex, e.GetCurrentPoint(canvas).Position().X, e.GetCurrentPoint(canvas).Position().Y,
            canvas.ActualWidth(), canvas.ActualHeight());
        if (idx >= 0 && s->pdfSelAnchor >= 0)
        {
            s->pdfSelPage = pageIndex;
            s->pdfSelStart = std::min(s->pdfSelAnchor, idx);
            s->pdfSelEnd = std::max(s->pdfSelAnchor, idx);
        }
        s->pdfSelDragging = false;
        canvas.ReleasePointerCaptures();
        UpdatePdfOverlays(s);
        CopyPdfSelection(s);
        e.Handled(true);
    }

    void MainPage::CopyPdfSelection(std::shared_ptr<TabSession> const& s)
    {
        if (!s || s->pdfSelPage < 0 || s->pdfSelStart < 0 || s->pdfSelEnd < 0) return;
        auto const& text = GetPdfPageTextCached(s, s->pdfSelPage);
        int from = std::min(s->pdfSelStart, s->pdfSelEnd);
        int to = std::min<int>(static_cast<int>(text.chars.size()) - 1, std::max(s->pdfSelStart, s->pdfSelEnd));
        if (from < 0 || to < from) return;
        std::wstring selected;
        selected.reserve(static_cast<size_t>(to - from + 1));
        for (int i = from; i <= to; ++i) AppendPdfCodepoint(selected, text.chars[i].codepoint);
        while (!selected.empty() && (selected.front() == L'\r' || selected.front() == L'\n')) selected.erase(selected.begin());
        while (!selected.empty() && (selected.back() == L'\r' || selected.back() == L'\n')) selected.pop_back();
        if (selected.empty()) return;
        try
        {
            DataPackage dp;
            dp.SetText(winrt::hstring(selected));
            Clipboard::SetContent(dp);
            ShowToast(L"已复制选区：" + winrt::to_hstring(selected.size()) + L" 字");
        }
        catch (...) {}
    }

    void MainPage::LoadPdfAnnotations(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        s->pdfAnnotLoaded = true;
        s->pdfAnnotations.clear();
        auto notebookPath = GetPdfNotebookPath();
        auto bookKey = PdfBookKey(s);
        if (notebookPath.empty() || bookKey.empty()) return;

        auto result = asako::RustFfi::Instance().LoadAnnotationsJson(WideToUtf8Str(notebookPath), WideToUtf8Str(bookKey));
        if (!result.first || result.second.empty()) return;
        try
        {
            auto marks = JsonArray::Parse(winrt::hstring(Utf8ToWideStr(result.second)));
            for (auto const& markValue : marks)
            {
                auto localMark = markValue.GetObject();
                auto ann = localMark.GetNamedObject(L"annotation");
                PdfAnnotationData a;
                a.id = static_cast<uint64_t>(ann.GetNamedNumber(L"id", 0));
                a.page = static_cast<int>(ann.GetNamedNumber(L"page", 0));
                if (ann.HasKey(L"color"))
                {
                    auto colorValue = ann.Lookup(L"color");
                    if (colorValue.ValueType() == JsonValueType::String)
                    {
                        std::wstring color = std::wstring(colorValue.GetString());
                        a.color = color == L"Sage" ? 1 : (color == L"Sky" ? 2 : (color == L"Rose" ? 3 : 0));
                    }
                    else if (colorValue.ValueType() == JsonValueType::Object)
                    {
                        auto colorObj = colorValue.GetObject();
                        if (colorObj.HasKey(L"Custom") && colorObj.Lookup(L"Custom").ValueType() == JsonValueType::Array)
                        {
                            auto rgb = colorObj.GetNamedArray(L"Custom");
                            if (rgb.Size() >= 3)
                            {
                                auto channel = [&rgb](uint32_t index) -> uint32_t
                                {
                                    auto value = rgb.GetAt(index);
                                    if (value.ValueType() != JsonValueType::Number) return 0;
                                    double number = value.GetNumber();
                                    if (!(number > 0.0)) return 0;
                                    return static_cast<uint32_t>(std::min(255.0, number));
                                };
                                a.customColor = true;
                                a.customRgb = (channel(0) << 16) | (channel(1) << 8) | channel(2);
                            }
                        }
                    }
                }
                auto mark = ann.GetNamedObject(L"mark");
                if (mark.HasKey(L"Highlight") || mark.HasKey(L"Underline") || mark.HasKey(L"Strikeout"))
                {
                    const wchar_t* markName = mark.HasKey(L"Highlight") ? L"Highlight" : (mark.HasKey(L"Underline") ? L"Underline" : L"Strikeout");
                    a.kind = markName == std::wstring_view(L"Highlight") ? 0 : (markName == std::wstring_view(L"Underline") ? 1 : 2);
                    for (auto const& rectValue : mark.GetNamedArray(markName))
                    {
                        auto ro = rectValue.GetObject();
                        PdfAnnotRect rc;
                        rc.x = ro.GetNamedNumber(L"x", 0);
                        rc.y = ro.GetNamedNumber(L"y", 0);
                        rc.width = ro.GetNamedNumber(L"width", 0);
                        rc.height = ro.GetNamedNumber(L"height", 0);
                        a.rects.push_back(rc);
                    }
                }
                else if (mark.HasKey(L"Ink"))
                {
                    a.kind = 3;
                    auto ink = mark.GetNamedObject(L"Ink");
                    a.inkWidth = ink.GetNamedNumber(L"width", 2.4);
                    for (auto const& strokeValue : ink.GetNamedArray(L"strokes"))
                    {
                        auto strokeArr = strokeValue.GetArray();
                        std::vector<std::pair<double, double>> stroke;
                        for (auto const& pointValue : strokeArr)
                        {
                            auto point = pointValue.GetArray();
                            if (point.Size() >= 2)
                                stroke.emplace_back(point.GetAt(0).GetNumber(), point.GetAt(1).GetNumber());
                        }
                        if (!stroke.empty()) a.strokes.push_back(std::move(stroke));
                    }
                }
                else if (mark.HasKey(L"Note"))
                {
                    a.kind = 4;
                    auto note = mark.GetNamedObject(L"Note");
                    auto position = note.GetNamedArray(L"position");
                    if (position.Size() >= 2)
                    {
                        a.noteX = position.GetAt(0).GetNumber();
                        a.noteY = position.GetAt(1).GetNumber();
                    }
                    a.noteText = std::wstring(note.GetNamedString(L"text", L"").c_str());
                }
                a.excerpt = std::wstring(localMark.GetNamedString(L"excerpt", L"").c_str());
                s->pdfAnnotations.push_back(std::move(a));
            }
            std::stable_sort(s->pdfAnnotations.begin(), s->pdfAnnotations.end(),
                [](PdfAnnotationData const& a, PdfAnnotationData const& b)
                {
                    return a.page != b.page ? a.page < b.page : a.id < b.id;
                });
        }
        catch (...)
        {
            s->pdfAnnotations.clear();
            ShowToast(L"PDF 标注侧车文件解析失败，已按空标注打开");
        }
    }

    void MainPage::SavePdfAnnotations(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        auto notebookPath = GetPdfNotebookPath();
        auto bookKey = PdfBookKey(s);
        if (notebookPath.empty() || bookKey.empty()) return;
        std::wstring json = BuildPdfAnnotationsJson(s->pdfAnnotations);
        auto result = asako::RustFfi::Instance().SaveAnnotationsJson(
            WideToUtf8Str(notebookPath),
            WideToUtf8Str(bookKey),
            WideToUtf8Str(json));
        if (!result.first)
        {
            ShowToast(winrt::hstring(L"标注侧车保存失败：" + Utf8ToWideStr(result.second)));
        }
    }

    bool MainPage::CopyPdfAnnotationsToPath(std::shared_ptr<TabSession> const& s, std::wstring const& targetPath)
    {
        if (!s || targetPath.empty()) return false;
        if (!s->pdfAnnotLoaded) LoadPdfAnnotations(s);
        auto notebookPath = GetPdfNotebookPath();
        if (notebookPath.empty())
        {
            ShowToast(L"PDF 副本已保存，但找不到批注侧车目录");
            return false;
        }
        std::wstring json = BuildPdfAnnotationsJson(s->pdfAnnotations);
        auto result = asako::RustFfi::Instance().SaveAnnotationsJson(
            WideToUtf8Str(notebookPath),
            WideToUtf8Str(targetPath),
            WideToUtf8Str(json));
        if (!result.first)
        {
            ShowToast(winrt::hstring(L"PDF 副本已保存，但批注侧车复制失败：" + Utf8ToWideStr(result.second)));
            return false;
        }
        return true;
    }

    void MainPage::AddPdfTextAnnotation(std::shared_ptr<TabSession> const& s, int kind)
    {
        if (!s) return;
        if (s->pdfSelPage < 0 || s->pdfSelStart < 0 || s->pdfSelEnd < 0)
        {
            ShowToast(L"请先在 PDF 文字层上拖动选中文字，再添加高亮 / 下划线 / 删除线");
            return;
        }
        auto const& text = GetPdfPageTextCached(s, s->pdfSelPage);
        int from = std::min(s->pdfSelStart, s->pdfSelEnd);
        int to = std::max(s->pdfSelStart, s->pdfSelEnd);
        std::vector<PdfAnnotRect> rects;
        std::wstring excerpt;
        if (!BuildPdfSelectionAnnotationGeometry(text, from, to, rects, excerpt))
        {
            ShowToast(L"当前选区没有可标注的文字框（可能来自系统回退后端）");
            return;
        }
        PdfAnnotationData a;
        a.id = 1;
        for (auto const& existing : s->pdfAnnotations) a.id = std::max(a.id, existing.id + 1);
        a.page = s->pdfSelPage;
        a.color = s->pdfAnnotColor;
        a.kind = kind;
        a.rects = std::move(rects);
        a.excerpt = excerpt;
        s->pdfAnnotations.push_back(std::move(a));
        s->pdfSelPage = -1;
        s->pdfSelStart = -1;
        s->pdfSelEnd = -1;
        s->pdfSelDragging = false;
        SavePdfAnnotations(s);
        UpdatePdfOverlays(s);
        ShowToast(winrt::hstring(L"已添加" + PdfAnnotationKindName(kind) + L"（侧车标注）"));
    }

    winrt::fire_and_forget MainPage::AddPdfNoteAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s) co_return;
        int page = std::max(0, s->pdfPageIndex);
        double x = 0.0, y = 0.0;
        std::wstring selectedExcerpt;

        if (s->pdfSelPage >= 0 && s->pdfSelStart >= 0 && s->pdfSelEnd >= 0)
        {
            auto const& text = GetPdfPageTextCached(s, s->pdfSelPage);
            std::vector<PdfAnnotRect> rects;
            if (BuildPdfSelectionAnnotationGeometry(text, std::min(s->pdfSelStart, s->pdfSelEnd),
                std::max(s->pdfSelStart, s->pdfSelEnd), rects, selectedExcerpt) && !rects.empty())
            {
                page = s->pdfSelPage;
                x = rects[0].x;
                y = rects[0].y;
            }
        }
        if (x <= 0.0 && y <= 0.0)
        {
            auto size = asako::PdfEngine::Instance().GetPageSize(s->pdfDocId, std::clamp(page, 0, std::max(0, s->pdfPageCount - 1)));
            x = size.widthPt * 0.5;
            y = size.heightPt * 0.35;
        }

        TextBlock tip;
        tip.TextWrapping(TextWrapping::Wrap);
        tip.Text(selectedExcerpt.empty()
            ? L"将在当前页插入一个便签图钉，可在「标注」列表中查看或删除。"
            : L"将在选区位置插入便签，选中文本会同时保存为摘录。");
        TextBox input;
        input.AcceptsReturn(true);
        input.TextWrapping(TextWrapping::Wrap);
        input.PlaceholderText(L"输入便签内容…");
        input.MinHeight(140);
        StackPanel panel;
        panel.Spacing(8);
        panel.Children().Append(tip);
        panel.Children().Append(input);

        ContentDialog dlg;
        dlg.Title(box_value(L"添加 PDF 便签"));
        dlg.PrimaryButtonText(L"保存");
        dlg.CloseButtonText(L"取消");
        dlg.DefaultButton(ContentDialogButton::Primary);
        dlg.RequestedTheme(m_palette.isDark ? ElementTheme::Dark : ElementTheme::Light);
        dlg.Content(panel);
        auto result = co_await dlg.ShowAsync();
        if (result != ContentDialogResult::Primary) co_return;

        std::wstring noteText(input.Text());
        while (!noteText.empty() && (noteText.front() == L' ' || noteText.front() == L'\r' || noteText.front() == L'\n')) noteText.erase(noteText.begin());
        while (!noteText.empty() && (noteText.back() == L' ' || noteText.back() == L'\r' || noteText.back() == L'\n')) noteText.pop_back();
        if (noteText.empty())
        {
            ShowToast(L"便签内容为空，未保存");
            co_return;
        }
        if (m_tabs.find(s->id) == m_tabs.end()) co_return;

        PdfAnnotationData a;
        a.id = 1;
        for (auto const& existing : s->pdfAnnotations) a.id = std::max(a.id, existing.id + 1);
        a.page = page;
        a.color = s->pdfAnnotColor;
        a.kind = 4;
        a.noteX = x;
        a.noteY = y;
        a.noteText = noteText;
        a.excerpt = selectedExcerpt.empty() ? (noteText.size() > 200 ? noteText.substr(0, 200) + L"…" : noteText) : selectedExcerpt;
        s->pdfAnnotations.push_back(std::move(a));
        s->pdfSelPage = -1;
        s->pdfSelStart = -1;
        s->pdfSelEnd = -1;
        s->pdfSelDragging = false;
        SavePdfAnnotations(s);
        UpdatePdfOverlays(s);
        ShowToast(L"已添加 PDF 便签");
    }

    void MainPage::RemovePdfAnnotationById(std::shared_ptr<TabSession> const& s, uint64_t id)
    {
        if (!s) return;
        auto it = std::find_if(s->pdfAnnotations.begin(), s->pdfAnnotations.end(),
            [id](PdfAnnotationData const& a) { return a.id == id; });
        if (it == s->pdfAnnotations.end()) return;
        s->pdfAnnotations.erase(it);
        SavePdfAnnotations(s);
        UpdatePdfOverlays(s);
        ShowToast(L"已删除标注");
    }

    winrt::fire_and_forget MainPage::RunPdfSearchAsync(std::shared_ptr<TabSession> s, std::wstring query)
    {
        auto lifetime = get_strong();
        if (!s) co_return;
        auto dispatcher = Dispatcher();
        uint64_t docId = s->pdfDocId;
        if (asako::PdfEngine::Instance().GetDocumentBackend(docId) != asako::PdfBackend::Pdfium)
        {
            if (s->pdfSearchStatusText) s->pdfSearchStatusText.Text(L"系统原生后端不支持文本查找");
            ShowToast(L"Windows.Data.Pdf 后端无文字层；请先在 设置 → 组件 下载安装 PDFium 后重新打开此 PDF");
            co_return;
        }
        const uint64_t token = ++s->pdfSearchToken;
        auto cancel = std::make_shared<std::atomic_bool>(false);
        if (s->pdfSearchCancel) s->pdfSearchCancel->store(true, std::memory_order_relaxed);
        s->pdfSearchCancel = cancel;
        std::vector<asako::PdfSearchHit> hits;
        if (!query.empty())
        {
            if (s->pdfSearchStatusText) s->pdfSearchStatusText.Text(L"正在查找…");
            co_await winrt::resume_background();
            hits = asako::PdfEngine::Instance().SearchText(docId, query, 500, cancel.get());
            co_await winrt::resume_foreground(dispatcher);
        }
        if (!s || m_tabs.find(s->id) == m_tabs.end() || s->pdfDocId != docId ||
            token != s->pdfSearchToken || cancel->load(std::memory_order_relaxed))
        {
            co_return;
        }
        s->pdfSearchQuery = query;
        s->pdfSearchHits = std::move(hits);
        s->pdfSearchHitIndex = -1;
        if (query.empty())
        {
            if (s->pdfSearchStatusText) s->pdfSearchStatusText.Text(L"");
            UpdatePdfOverlays(s);
            co_return;
        }
        if (s->pdfSearchHits.empty())
        {
            if (s->pdfSearchStatusText) s->pdfSearchStatusText.Text(L"0 命中");
            UpdatePdfOverlays(s);
            ShowToast(L"未找到：" + winrt::hstring(query));
            co_return;
        }
        JumpToPdfSearchHit(s, 0);
    }

    void MainPage::JumpToPdfSearchHit(std::shared_ptr<TabSession> const& s, int hitIndex)
    {
        if (!s || s->pdfSearchHits.empty()) return;
        int n = static_cast<int>(s->pdfSearchHits.size());
        hitIndex = ((hitIndex % n) + n) % n;
        s->pdfSearchHitIndex = hitIndex;
        auto const& hit = s->pdfSearchHits[hitIndex];
        s->pdfSelPage = hit.pageIndex;
        s->pdfSelStart = hit.startChar;
        s->pdfSelEnd = hit.startChar + hit.charCount - 1;
        if (s->pdfSearchStatusText)
        {
            wchar_t sb[64]{};
            swprintf_s(sb, L"%d / %d", hitIndex + 1, n);
            s->pdfSearchStatusText.Text(sb);
        }
        NavigatePdfToPage(s, hit.pageIndex, true, true);
    }

    // ------------------------------------------------------------------------
    // Image Viewer View
    // ------------------------------------------------------------------------
}
