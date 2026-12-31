#pragma once

#include "pch.h"
#include "MainPage.xaml.h"
#include "Core/MarkdownRenderer.h"
#include "Core/RustFfi.h"
#include "Core/FontManager.h"
#include "Core/ThemeManager.h"
#include "Core/PdfEngine.h"
#include "Core/AppPreferences.h"
#include <robuffer.h>
#include <future>

using namespace winrt;
using namespace winrt::Windows::ApplicationModel::Core;
using namespace winrt::Windows::ApplicationModel::DataTransfer;
using namespace winrt::Windows::Data::Json;
using namespace winrt::Windows::Foundation;
using namespace winrt::Windows::Security::Cryptography;
using namespace winrt::Windows::Security::Cryptography::DataProtection;
using namespace winrt::Windows::Storage;
using namespace winrt::Windows::Storage::AccessCache;
using namespace winrt::Windows::Storage::Pickers;
using namespace winrt::Windows::Storage::Streams;
using namespace winrt::Windows::System;
using namespace winrt::Windows::System::Threading;
using namespace winrt::Windows::UI;
using namespace winrt::Windows::UI::Core;
using namespace winrt::Windows::UI::ViewManagement;
using namespace winrt::Windows::UI::Xaml;
using namespace winrt::Windows::UI::Xaml::Controls;
using namespace winrt::Windows::UI::Xaml::Input;
using namespace winrt::Windows::UI::Xaml::Media;
using namespace winrt::Windows::UI::Xaml::Media::Imaging;
namespace muxc = winrt::Microsoft::UI::Xaml::Controls;
namespace wv2 = winrt::Microsoft::Web::WebView2::Core;

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        constexpr const wchar_t* kRecentSettingKey = L"RecentFilesV1";
        constexpr size_t kMaxRecents = 16;
        constexpr uint64_t kHexPageBytes = 16ull * 1024ull;

        uint64_t HexPageCountForSize(uint64_t size)
        {
            return size == 0 ? 1 : (size + kHexPageBytes - 1) / kHexPageBytes;
        }

        uint64_t Fnv1a64(const uint8_t* data, size_t len)
        {
            uint64_t hash = 1469598103934665603ull;
            for (size_t i = 0; i < len; ++i)
            {
                hash ^= data[i];
                hash *= 1099511628211ull;
            }
            return hash;
        }

        std::wstring NormalizeEditorNewlines(std::wstring_view raw)
        {
            std::wstring out;
            out.reserve(raw.size());
            for (size_t i = 0; i < raw.size(); ++i)
            {
                if (raw[i] == L'\r')
                {
                    if (i + 1 < raw.size() && raw[i + 1] == L'\n') ++i;
                    out.push_back(L'\n');
                }
                else
                {
                    out.push_back(raw[i]);
                }
            }
            return out;
        }

        std::wstring FormatBytes(uint64_t bytes)
        {
            wchar_t buf[64]{};
            if (bytes < 1024) swprintf_s(buf, L"%llu B", bytes);
            else if (bytes < 1024 * 1024) swprintf_s(buf, L"%.1f KB", bytes / 1024.0);
            else if (bytes < 1024ULL * 1024 * 1024) swprintf_s(buf, L"%.1f MB", bytes / (1024.0 * 1024.0));
            else swprintf_s(buf, L"%.2f GB", bytes / (1024.0 * 1024.0 * 1024.0));
            return buf;
        }

        std::wstring SanitizeDelimited(std::wstring_view s)
        {
            std::wstring out;
            out.reserve(s.size());
            for (wchar_t ch : s)
            {
                if (ch != L'\t' && ch != L'\n' && ch != L'\r') out.push_back(ch);
            }
            return out;
        }

        std::vector<std::wstring> SplitTabs(std::wstring_view line)
        {
            std::vector<std::wstring> parts;
            size_t start = 0;
            while (start <= line.size())
            {
                size_t tab = line.find(L'\t', start);
                if (tab == std::wstring_view::npos)
                {
                    parts.emplace_back(line.substr(start));
                    break;
                }
                parts.emplace_back(line.substr(start, tab - start));
                start = tab + 1;
            }
            return parts;
        }

        std::string WideToUtf8Str(std::wstring_view w)
        {
            if (w.empty()) return {};
            int n = WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), nullptr, 0, nullptr, nullptr);
            if (n <= 0) return {};
            std::string s(n, '\0');
            WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), s.data(), n, nullptr, nullptr);
            return s;
        }

        std::wstring Utf8ToWideStr(std::string_view s)
        {
            if (s.empty()) return {};
            int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
            if (n <= 0) return {};
            std::wstring w(n, L'\0');
            MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), w.data(), n);
            return w;
        }

        std::wstring ToLowerWide(std::wstring_view s)
        {
            std::wstring out(s);
            for (auto& ch : out)
            {
                if (ch >= L'A' && ch <= L'Z') ch = static_cast<wchar_t>(ch - L'A' + L'a');
            }
            return out;
        }

        // ContentDialog's stock template reads these two resources from the
        // application theme scope; overriding them only on the dialog instance
        // is not reliable in UWP. No other code in this app sets either key.
        void SetWideDialogSizeResources(double maxWidth, double maxHeight)
        {
            try
            {
                auto resources = Application::Current().Resources();
                resources.Insert(box_value(L"ContentDialogMaxWidth"), box_value(maxWidth));
                resources.Insert(box_value(L"ContentDialogMaxHeight"), box_value(maxHeight));
            }
            catch (...) {}
        }

        void ClearWideDialogSizeResources()
        {
            try
            {
                auto resources = Application::Current().Resources();
                resources.Remove(box_value(L"ContentDialogMaxWidth"));
                resources.Remove(box_value(L"ContentDialogMaxHeight"));
            }
            catch (...) {}
        }

        std::wstring ColorToHexStr(Color c)
        {
            wchar_t buf[16]{};
            swprintf_s(buf, L"#%02x%02x%02x", c.R, c.G, c.B);
            return buf;
        }

        Button MakeToolbarButton(wchar_t const* glyph, wchar_t const* label, wchar_t const* tooltip, asako::ThemePalette const& p)
        {
            Button btn;
            btn.Background(asako::ThemeManager::Brush(Colors::Transparent()));
            btn.BorderThickness(ThicknessHelper::FromUniformLength(0));
            btn.Padding(ThicknessHelper::FromLengths(8, 5, 8, 5));
            btn.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
            if (tooltip && *tooltip) ToolTipService::SetToolTip(btn, box_value(tooltip));

            StackPanel sp;
            sp.Orientation(Orientation::Horizontal);
            sp.Spacing(5);
            sp.VerticalAlignment(VerticalAlignment::Center);

            if (glyph && *glyph)
            {
                FontIcon icon;
                icon.Glyph(glyph);
                icon.FontSize(13.5);
                icon.Foreground(asako::ThemeManager::Brush(p.ink));
                sp.Children().Append(icon);
            }
            if (label && *label)
            {
                TextBlock tb;
                tb.Text(label);
                tb.FontSize(12.5);
                tb.Foreground(asako::ThemeManager::Brush(p.ink));
                tb.VerticalAlignment(VerticalAlignment::Center);
                sp.Children().Append(tb);
            }
            btn.Content(sp);
            return btn;
        }

        bool IsKeyDown(VirtualKey key)
        {
            auto state = CoreWindow::GetForCurrentThread().GetKeyState(key);
            return (state & CoreVirtualKeyStates::Down) == CoreVirtualKeyStates::Down;
        }

        WriteableBitmap BytesToWriteableBitmap(asako::PdfRenderedBitmap const& rendered)
        {
            WriteableBitmap wb(rendered.width, rendered.height);
            auto access = wb.PixelBuffer().as<::Windows::Storage::Streams::IBufferByteAccess>();
            byte* dst = nullptr;
            check_hresult(access->Buffer(&dst));
            std::memcpy(dst, rendered.bgra.data(), rendered.bgra.size());
            wb.Invalidate();
            return wb;
        }
    }
}
