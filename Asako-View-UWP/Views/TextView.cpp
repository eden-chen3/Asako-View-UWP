#include "pch.h"
#include "MainPage.xaml.h"
#include "MainPageShared.h"
#include "Core/ReadingPalette.h"
#include "Core/WebPaper.h"

namespace winrt::Asako_View_UWP::implementation
{
    namespace
    {
        std::wstring TrimTextViewLine(std::wstring_view s)
        {
            while (!s.empty() && (s.front() == L' ' || s.front() == L'\t' || s.front() == L'\r')) s.remove_prefix(1);
            while (!s.empty() && (s.back() == L' ' || s.back() == L'\t' || s.back() == L'\r')) s.remove_suffix(1);
            return std::wstring(s);
        }

        std::wstring EscapePreviewHtml(std::wstring_view s)
        {
            std::wstring out;
            out.reserve(s.size() + 16);
            for (wchar_t c : s)
            {
                switch (c)
                {
                case L'&': out += L"&amp;"; break;
                case L'<': out += L"&lt;"; break;
                case L'>': out += L"&gt;"; break;
                case L'"': out += L"&quot;"; break;
                case L'\'': out += L"&#39;"; break;
                default: out.push_back(c); break;
                }
            }
            return out;
        }

        // 1.13.2 Esc ownership for the offline HTML / Mermaid preview: only a
        // clean, unconsumed Esc is forwarded to the host close policy.
        constexpr wchar_t const* kTextWebEscapeScript = LR"ASAKO_ESC(
(() => {
  const port = window.chrome && window.chrome.webview;
  if (!port || window.__asakoEscWired) return;
  window.__asakoEscWired = true;
  const layers = 'dialog[open],:popover-open,[aria-modal=true],[role=dialog],[role=alertdialog],[role=menu],[role=listbox]';
  const editing = el => !!el && (el.isContentEditable ||
    (typeof el.matches === 'function' &&
     el.matches('input,textarea,select,iframe,[role=textbox],[role=combobox],[aria-expanded=true]')));
  const blocked = () => {
    if (document.fullscreenElement) return true;
    for (let el = document.activeElement; el; el = el.shadowRoot && el.shadowRoot.activeElement) {
      if (editing(el)) return true;
    }
    for (const el of document.querySelectorAll(layers)) {
      if (el.getClientRects().length && getComputedStyle(el).visibility === 'visible') return true;
    }
    return false;
  };
  let pending = null;
  window.addEventListener('keydown', event => {
    if (!event.isTrusted || event.key !== 'Escape' || event.repeat) return;
    pending = null;
    if (event.isComposing || event.composedPath().some(editing) || blocked()) return;
    pending = event;
  }, true);
  window.addEventListener('keydown', event => {
    if (event !== pending) return;
    pending = null;
    if (event.defaultPrevented || !document.hasFocus() || blocked()) return;
    try { port.postMessage('host_escape'); } catch (_) {}
  });
  window.addEventListener('blur', () => { pending = null; });
})();
)ASAKO_ESC";

        std::wstring InlineMarkdownPreviewHtml(std::wstring_view text)
        {
            std::wstring out;
            size_t i = 0;
            while (i < text.size())
            {
                if (text[i] == L'`')
                {
                    auto end = text.find(L'`', i + 1);
                    if (end != std::wstring_view::npos)
                    {
                        out += L"<code>" + EscapePreviewHtml(text.substr(i + 1, end - i - 1)) + L"</code>";
                        i = end + 1;
                        continue;
                    }
                }
                if (text.substr(i, 2) == L"**")
                {
                    auto end = text.find(L"**", i + 2);
                    if (end != std::wstring_view::npos)
                    {
                        out += L"<strong>" + EscapePreviewHtml(text.substr(i + 2, end - i - 2)) + L"</strong>";
                        i = end + 2;
                        continue;
                    }
                }
                if (text[i] == L'*')
                {
                    auto end = text.find(L'*', i + 1);
                    if (end != std::wstring_view::npos && end > i + 1)
                    {
                        out += L"<em>" + EscapePreviewHtml(text.substr(i + 1, end - i - 1)) + L"</em>";
                        i = end + 1;
                        continue;
                    }
                }
                if (text[i] == L'[')
                {
                    auto mid = text.find(L"](", i + 1);
                    if (mid != std::wstring_view::npos)
                    {
                        auto end = text.find(L')', mid + 2);
                        if (end != std::wstring_view::npos)
                        {
                            auto label = text.substr(i + 1, mid - i - 1);
                            auto url = text.substr(mid + 2, end - mid - 2);
                            std::wstring low = ToLowerWide(url.substr(0, std::min<size_t>(url.size(), 16)));
                            bool safe = low.rfind(L"javascript:", 0) != 0 && low.rfind(L"vbscript:", 0) != 0 &&
                                low.rfind(L"data:", 0) != 0 && low.rfind(L"file:", 0) != 0;
                            if (safe && !url.empty())
                            {
                                out += L"<a href=\"" + EscapePreviewHtml(url) + L"\" target=\"_blank\" rel=\"noopener\">" +
                                    EscapePreviewHtml(label) + L"</a>";
                            }
                            else
                            {
                                out += EscapePreviewHtml(label);
                            }
                            i = end + 1;
                            continue;
                        }
                    }
                }
                switch (text[i])
                {
                case L'&': out += L"&amp;"; break;
                case L'<': out += L"&lt;"; break;
                case L'>': out += L"&gt;"; break;
                case L'"': out += L"&quot;"; break;
                default: out.push_back(text[i]); break;
                }
                ++i;
            }
            return out;
        }

        std::wstring MarkdownPreviewHtml(std::wstring_view markdown)
        {
            std::vector<std::wstring> lines;
            size_t pos = 0;
            while (true)
            {
                auto nl = markdown.find(L'\n', pos);
                if (nl == std::wstring_view::npos)
                {
                    lines.emplace_back(markdown.substr(pos));
                    break;
                }
                lines.emplace_back(markdown.substr(pos, nl - pos));
                pos = nl + 1;
            }

            std::wstring out;
            bool inUl = false, inOl = false;
            auto closeLists = [&]()
            {
                if (inUl) { out += L"</ul>\n"; inUl = false; }
                if (inOl) { out += L"</ol>\n"; inOl = false; }
            };

            size_t i = 0;
            while (i < lines.size())
            {
                std::wstring trimmed = TrimTextViewLine(lines[i]);
                if (trimmed.empty())
                {
                    closeLists();
                    ++i;
                    continue;
                }
                if (trimmed.rfind(L"```", 0) == 0)
                {
                    closeLists();
                    std::wstring lang = TrimTextViewLine(std::wstring_view(trimmed).substr(3));
                    std::wstring code;
                    ++i;
                    while (i < lines.size() && TrimTextViewLine(lines[i]).rfind(L"```", 0) != 0)
                    {
                        if (!code.empty()) code.push_back(L'\n');
                        code += lines[i];
                        ++i;
                    }
                    if (i < lines.size()) ++i;
                    if (ToLowerWide(lang) == L"mermaid")
                    {
                        out += L"<pre class=\"mermaid\">" + EscapePreviewHtml(code) + L"</pre>\n";
                    }
                    else
                    {
                        out += L"<pre><code>" + EscapePreviewHtml(code) + L"</code></pre>\n";
                    }
                    continue;
                }
                if (trimmed[0] == L'#')
                {
                    size_t hashes = 0;
                    while (hashes < trimmed.size() && hashes < 6 && trimmed[hashes] == L'#') ++hashes;
                    if (hashes > 0 && hashes < trimmed.size() && trimmed[hashes] == L' ')
                    {
                        closeLists();
                        std::wstring h = L"h" + std::to_wstring(hashes);
                        out += L"<" + h + L">" + InlineMarkdownPreviewHtml(TrimTextViewLine(std::wstring_view(trimmed).substr(hashes + 1))) + L"</" + h + L">\n";
                        ++i;
                        continue;
                    }
                }
                if (trimmed == L"---" || trimmed == L"***" || trimmed == L"___")
                {
                    closeLists();
                    out += L"<hr>\n";
                    ++i;
                    continue;
                }
                if (trimmed[0] == L'>')
                {
                    closeLists();
                    out += L"<blockquote>" + InlineMarkdownPreviewHtml(TrimTextViewLine(std::wstring_view(trimmed).substr(1))) + L"</blockquote>\n";
                    ++i;
                    continue;
                }
                if (trimmed.size() >= 2 && (trimmed[0] == L'-' || trimmed[0] == L'*') && trimmed[1] == L' ')
                {
                    if (!inUl) { closeLists(); out += L"<ul>\n"; inUl = true; }
                    out += L"<li>" + InlineMarkdownPreviewHtml(trimmed.substr(2)) + L"</li>\n";
                    ++i;
                    continue;
                }
                size_t dot = trimmed.find(L". ");
                bool ordered = dot > 0 && dot <= 3;
                if (ordered)
                {
                    for (size_t k = 0; k < dot; ++k) if (trimmed[k] < L'0' || trimmed[k] > L'9') ordered = false;
                }
                if (ordered)
                {
                    if (!inOl) { closeLists(); out += L"<ol>\n"; inOl = true; }
                    out += L"<li>" + InlineMarkdownPreviewHtml(trimmed.substr(dot + 2)) + L"</li>\n";
                    ++i;
                    continue;
                }
                closeLists();
                out += L"<p>" + InlineMarkdownPreviewHtml(trimmed) + L"</p>\n";
                ++i;
            }
            closeLists();
            return out;
        }

        std::wstring BuildMermaidPreviewHtml(std::wstring_view markdown, asako::ThemePalette const& palette)
        {
            std::wstring html;
            html.reserve(markdown.size() * 2 + 4096);
            auto hex = [](winrt::Windows::UI::Color const& color)
            {
                wchar_t buf[8]{};
                swprintf_s(buf, L"#%02X%02X%02X", color.R, color.G, color.B);
                return std::wstring(buf);
            };
            html += LR"HTML(<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>AsakoView · Mermaid 预览</title>
<style>
)HTML";
            html += L":root { --bg:" + hex(palette.canvas) + L"; --paper:" + hex(palette.surface) +
                L"; --ink:" + hex(palette.ink) + L"; --muted:" + hex(palette.muted) +
                L"; --line:" + hex(palette.line) + L"; --accent:" + hex(palette.accent) +
                L"; --code:" + hex(palette.chrome) + L"; --link:" + hex(palette.accent) + L"; }\n";
            html += LR"HTML(
* { box-sizing: border-box; }
html, body { margin:0; padding:0; background:var(--bg); color:var(--ink); }
body { font-family: "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", sans-serif; font-size:16px; line-height:1.7; }
main { max-width: 1040px; margin: 0 auto; padding: 26px 28px 60px; }
h1,h2,h3,h4,h5,h6 { line-height:1.35; margin: 1.25em 0 .5em; color:var(--ink); }
h1 { font-size: 1.85em; } h2 { font-size: 1.5em; } h3 { font-size: 1.28em; }
p { margin: .7em 0; }
a { color: var(--link); }
code { font-family: "Cascadia Mono", Consolas, "Courier New", monospace; font-size: .92em; background: var(--code); padding: .12em .35em; border-radius: 4px; }
pre { background: var(--paper); border: 1px solid var(--line); border-radius: 9px; padding: 13px 15px; overflow: auto; font-size: 13.5px; line-height:1.55; }
pre code { background: transparent; padding: 0; font-size: inherit; }
pre.mermaid { background: transparent; border: 0; padding: 10px 0; text-align: center; overflow-x: auto; }
blockquote { margin: .9em 0; padding: .15em 1em; border-left: 3px solid var(--accent); color: var(--muted); background: var(--paper); border-radius: 0 6px 6px 0; }
hr { border: 0; border-top: 1px solid var(--line); margin: 1.4em 0; }
ul,ol { padding-left: 1.6em; }
#mermaid-status { color: #b45309; white-space: pre-wrap; margin: 8px 0; font-size: 13px; }
</style>
</head>)HTML";
            html += palette.isDark ? L"<body data-theme=\"dark\">\n<main>\n" : L"<body data-theme=\"light\">\n<main>\n";
            html += MarkdownPreviewHtml(markdown);
            html += LR"HTML(
</main>
<div id="mermaid-status" aria-live="polite"></div>
<script>
(async () => {
  const nodes = document.querySelectorAll('.mermaid');
  if (!nodes.length) return;
  const status = document.getElementById('mermaid-status');
  try {
    if (!window.DecompressionStream) throw new Error('需要较新的 WebView2 运行时（gzip 解压）');
    const res = await fetch('mermaid.min.js.gz', { cache: 'no-store' });
    if (!res.ok) throw new Error('未找到离线 Mermaid 资源');
    const js = await new Response(res.body.pipeThrough(new DecompressionStream('gzip'))).text();
    (0, eval)(js);
)HTML";
            html += palette.isDark
                ? L"    mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', theme: 'dark' });\n"
                : L"    mermaid.initialize({ startOnLoad: false, securityLevel: 'strict', theme: 'default' });\n";
            html += LR"HTML(    await mermaid.run({ querySelector: '.mermaid' });
  } catch (e) {
    status.textContent = 'Mermaid 渲染失败：' + (e && e.message ? e.message : e);
  }
})();
</script>
</body>
</html>)HTML";
            return html;
        }

        std::wstring UriEncodeFileName(std::wstring_view name)
        {
            std::string utf8 = WideToUtf8Str(name);
            std::wstring out;
            for (unsigned char c : utf8)
            {
                if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') ||
                    c == '-' || c == '_' || c == '.' || c == '~')
                {
                    out.push_back(static_cast<wchar_t>(c));
                }
                else
                {
                    wchar_t buf[8]{};
                    swprintf_s(buf, L"%%%02X", static_cast<unsigned>(c));
                    out += buf;
                }
            }
            return out;
        }

        bool IsHtmlPreviewName(std::wstring_view name)
        {
            std::wstring lower = ToLowerWide(name);
            return (lower.size() >= 5 && lower.rfind(L".html") == lower.size() - 5) ||
                (lower.size() >= 4 && lower.rfind(L".htm") == lower.size() - 4);
        }
    }

    // ------------------------------------------------------------------------
    // Text / Markdown / Code View
    // ------------------------------------------------------------------------
    FrameworkElement MainPage::BuildTextView(std::shared_ptr<TabSession> const& s)
    {
        s->immersiveTopBars.clear();
        s->immersiveBottomBars.clear();
        s->hostHidTopBars = false;
        s->hostHidBottomBars = false;
        Grid layout;
        RowDefinition r0; r0.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r1; r1.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Auto));
        RowDefinition r2; r2.Height(GridLengthHelper::FromValueAndType(1, GridUnitType::Star));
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
        if (s->isMarkdown || s->isCode || s->isDelimited)
        {
            std::wstring previewLabel = s->isDelimited ? L"表格视图" : (s->isMarkdown ? L"阅读预览" : L"语法高亮");
            auto modeBtn = MakeToolbarButton(L"\uE70F", s->isSourceMode ? previewLabel.c_str() : L"源码编辑", L"切换阅读/源码视图 (Ctrl+E)", m_palette);
            if (auto sp = modeBtn.Content().try_as<StackPanel>(); sp && sp.Children().Size() >= 2)
            {
                s->textModeBtnLabel = sp.Children().GetAt(1).try_as<TextBlock>();
            }
            modeBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
            {
                auto s = ws.lock();
                if (!s) return;
                if (s->isDelimited && !s->isSourceMode && s->tableWebView)
                {
                    RequestTableEditorAction(s, L"toggleSource");
                    return;
                }
                if (s->isSourceMode && s->textEditorBox) s->textContent = s->textEditorBox.Text();
                s->isSourceMode = !s->isSourceMode;
                RefreshTextViewMode(s);
            });
            bar.Children().Append(modeBtn);
        }

        if (s->isMarkdown || IsHtmlPreviewName(s->title) || IsHtmlPreviewName(s->path))
        {
            auto webBtn = MakeToolbarButton(
                L"\uE8A7",
                s->textWebMode ? L"返回原生视图" : (s->isMarkdown ? L"Mermaid 预览" : L"网页预览"),
                L"用离线 WebView2 预览 Mermaid 图表或本地网页",
                m_palette);
            webBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
            {
                auto s = ws.lock();
                if (!s) return;
                if (!s->textWebMode && (IsHtmlPreviewName(s->title) || IsHtmlPreviewName(s->path)) && s->isDirty)
                {
                    ShowToast(L"请先保存 HTML 修改，再打开网页预览（以便加载同目录 CSS / 图片 / 脚本）");
                    return;
                }
                if (s->textEditorBox) s->textContent = s->textEditorBox.Text();
                s->textWebMode = !s->textWebMode;
                s->textWebPaperWarned = false;
                s->view = BuildTextView(s);
                RefreshTextViewMode(s);
                if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
            });
            bar.Children().Append(webBtn);
        }

        const std::wstring paperLabel = std::wstring(L"纸面：") + s->readingPaper.name;
        auto paperBtn = MakeToolbarButton(L"\uE790", paperLabel.c_str(),
            L"为原生阅读/源码视图、HTML 与 Mermaid 网页预览及 CSV/TSV 表格视图选择纸面颜色；HTML 仅应用屏幕媒体样式，不修改文件、打印与网页脚本", m_palette);
        if (auto sp = paperBtn.Content().try_as<StackPanel>(); sp && sp.Children().Size() >= 2)
        {
            s->textPaperBtnLabel = sp.Children().GetAt(1).try_as<TextBlock>();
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
                    RefreshTextViewPaper(live);
                });
                fly.Items().Append(item);
            }
            fly.ShowAt(anchor);
        });
        bar.Children().Append(paperBtn);

        auto saveBtn = MakeToolbarButton(L"\uE74E", L"保存", L"保存 (Ctrl+S)", m_palette);
        saveBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock())
            {
                if (s->tableWebView) RequestTableEditorSave(s, false);
                else SaveTextSessionAsync(s, false);
            }
        });
        auto saveAsBtn = MakeToolbarButton(L"\uE792", L"另存为", L"另存副本 (Ctrl+Shift+S)", m_palette);
        saveAsBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock())
            {
                if (s->tableWebView) RequestTableEditorSave(s, true);
                else SaveTextSessionAsync(s, true);
            }
        });

        auto encBtn = MakeToolbarButton(L"\uE774", L"编码重开", L"以指定编码重新解码", m_palette);
        encBtn.Click([this, ws](IInspectable const& sender, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            auto anchor = sender.try_as<FrameworkElement>();
            if (!s || !anchor) return;
            MenuFlyout fly;
            for (auto enc : asako::TextEncoding::AllEncodings())
            {
                ToggleMenuFlyoutItem item;
                item.Text(asako::TextEncoding::DisplayName(enc));
                item.IsChecked(s->encoding == enc);
                item.Click([this, ws, enc](IInspectable const&, RoutedEventArgs const&)
                {
                    auto s = ws.lock();
                    if (!s) return;
                    if (!s->rawBytes.empty())
                    {
                        auto decoded = asako::TextEncoding::Decode(s->rawBytes, enc);
                        s->textContent = std::move(decoded.content);
                        s->encoding = enc;
                        s->lineEnding = decoded.lineEnding;
                        RefreshTextViewMode(s);
                        ShowToast(hstring(L"已使用 ") + asako::TextEncoding::DisplayName(enc) + L" 重新解码");
                    }
                    else
                    {
                        s->encoding = enc;
                        if (s->textEncodingText) s->textEncodingText.Text(asako::TextEncoding::DisplayName(enc));
                    }
                });
                fly.Items().Append(item);
            }
            fly.ShowAt(anchor);
        });

        TextBlock dirtyTb;
        dirtyTb.Text(s->isDirty ? L"未保存" : L"");
        dirtyTb.FontSize(12);
        dirtyTb.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        dirtyTb.VerticalAlignment(VerticalAlignment::Center);
        dirtyTb.Margin(ThicknessHelper::FromLengths(8, 0, 0, 0));
        s->textDirtyText = dirtyTb;

        bar.Children().Append(saveBtn);
        bar.Children().Append(saveAsBtn);
        bar.Children().Append(encBtn);

        auto findBtn = MakeToolbarButton(L"\uE721", L"查找", L"页内查找 (Ctrl+F)", m_palette);
        findBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (s->textWebMode)
            {
                ShowToast(L"网页预览模式请先切回原生视图再使用页内查找");
                return;
            }
            if (s->isDelimited && !s->isSourceMode && s->tableWebView)
            {
                ShowToast(L"请先切换到源码模式（Ctrl+E）再使用页内查找");
                return;
            }
            if (s->textFindBar) s->textFindBar.Visibility(Visibility::Visible);
            if (s->textSearchBox)
            {
                s->textSearchBox.Focus(FocusState::Programmatic);
                s->textSearchBox.SelectAll();
            }
        });
        bar.Children().Append(findBtn);
        bar.Children().Append(dirtyTb);
        auto immersiveBtn = MakeToolbarButton(L"", L"沉浸", L"沉浸全屏 (Ctrl+Shift+F11)", m_palette);
        immersiveBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { ToggleImmersiveFullscreen(); });
        bar.Children().Append(immersiveBtn);
        auto foldBtn = MakeToolbarButton(L"\uE70E", L"", L"收起顶部工具栏（鼠标移至标题栏正下方即可展开）", m_palette);
        foldBtn.Click([this](IInspectable const&, RoutedEventArgs const&) { SetDocumentToolbarFolded(true); });
        bar.Children().Append(foldBtn);
        toolbar.Child(bar);
        Grid::SetRow(toolbar, 0);
        layout.Children().Append(toolbar);

        // In-page find bar (auto-hides until Ctrl+F / toolbar search is used)
        Border findBar;
        findBar.Visibility(Visibility::Collapsed);
        findBar.Background(asako::ThemeManager::Brush(m_palette.chrome));
        findBar.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        findBar.BorderThickness(ThicknessHelper::FromLengths(0, 0, 0, 1));
        findBar.Padding(ThicknessHelper::FromLengths(10, 4, 10, 4));
        StackPanel findRow;
        findRow.Orientation(Orientation::Horizontal);
        findRow.Spacing(4);

        TextBox searchBox;
        searchBox.PlaceholderText(L"页内查找（Enter 下一个，F3 继续）");
        searchBox.Width(250);
        searchBox.Text(s->textSearchQuery);
        searchBox.KeyDown([this, ws](IInspectable const& sender, KeyRoutedEventArgs const& e)
        {
            if (e.Key() != VirtualKey::Enter) return;
            auto s = ws.lock();
            auto tb = sender.try_as<TextBox>();
            if (!s || !tb) return;
            std::wstring q(tb.Text());
            if (!q.empty() && q == s->textSearchQuery && !s->textSearchHits.empty())
            {
                JumpToTextSearchHit(s, (s->textSearchHitIndex + 1) % static_cast<int>(s->textSearchHits.size()));
            }
            else
            {
                RunTextSearch(s, q, true);
            }
            e.Handled(true);
        });
        Button prevBtn; prevBtn = MakeToolbarButton(L"\uE76B", L"", L"上一处 (Shift+F3)", m_palette);
        prevBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || s->textSearchHits.empty()) return;
            int n = static_cast<int>(s->textSearchHits.size());
            int prev = ((s->textSearchHitIndex <= 0 ? n : s->textSearchHitIndex) - 1) % n;
            JumpToTextSearchHit(s, prev);
        });
        Button nextBtn; nextBtn = MakeToolbarButton(L"\uE76C", L"", L"下一处 (F3)", m_palette);
        nextBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s) return;
            if (!s->textSearchHits.empty())
            {
                JumpToTextSearchHit(s, (s->textSearchHitIndex + 1) % static_cast<int>(s->textSearchHits.size()));
            }
            else if (s->textSearchBox)
            {
                RunTextSearch(s, std::wstring(s->textSearchBox.Text()), true);
            }
        });
        Button closeFindBtn; closeFindBtn = MakeToolbarButton(L"\uE711", L"", L"关闭查找并清除高亮 (Esc)", m_palette);
        closeFindBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) ClearTextSearch(s);
        });

        TextBlock searchStatus;
        searchStatus.FontSize(12);
        searchStatus.Margin(ThicknessHelper::FromLengths(8, 0, 0, 0));
        searchStatus.VerticalAlignment(VerticalAlignment::Center);
        searchStatus.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        if (!s->textSearchQuery.empty())
        {
            if (s->textSearchHits.empty()) searchStatus.Text(L"0 命中");
            else
            {
                wchar_t sbuf[64]{};
                swprintf_s(sbuf, L"%d / %d", std::max(0, s->textSearchHitIndex + 1), static_cast<int>(s->textSearchHits.size()));
                searchStatus.Text(sbuf);
            }
        }

        findRow.Children().Append(searchBox);
        findRow.Children().Append(prevBtn);
        findRow.Children().Append(nextBtn);
        findRow.Children().Append(closeFindBtn);
        findRow.Children().Append(searchStatus);
        findBar.Child(findRow);
        s->textFindBar = findBar;
        s->textSearchBox = searchBox;
        s->textSearchStatusText = searchStatus;
        Grid::SetRow(findBar, 1);
        layout.Children().Append(findBar);

        Border host;
        host.Background(asako::ThemeManager::Brush(m_palette.canvas));
        s->textHostContainer = host;
        Grid::SetRow(host, 2);
        layout.Children().Append(host);

        Border bottom;
        bottom.Background(asako::ThemeManager::Brush(m_palette.chrome));
        bottom.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        bottom.BorderThickness(ThicknessHelper::FromLengths(0, 1, 0, 0));
        bottom.Padding(ThicknessHelper::FromLengths(14, 5, 14, 5));

        StackPanel statusRow;
        statusRow.Orientation(Orientation::Horizontal);
        statusRow.Spacing(16);
        statusRow.HorizontalAlignment(HorizontalAlignment::Right);

        TextBlock encInfo;
        encInfo.Text(asako::TextEncoding::DisplayName(s->encoding));
        encInfo.FontSize(12);
        encInfo.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        s->textEncodingText = encInfo;

        TextBlock eolInfo;
        eolInfo.Text(s->lineEnding == asako::LineEnding::CRLF ? L"CRLF" : L"LF");
        eolInfo.FontSize(12);
        eolInfo.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        s->textEolText = eolInfo;

        statusRow.Children().Append(encInfo);
        statusRow.Children().Append(eolInfo);
        bottom.Child(statusRow);
        Grid::SetRow(bottom, 3);
        layout.Children().Append(bottom);

        s->immersiveTopBars.push_back(toolbar);
        s->immersiveBottomBars.push_back(bottom);
        ApplyImmersiveBarsAndOverlays();
        return layout;
    }

    void MainPage::RefreshTextViewMode(std::shared_ptr<TabSession> const& s)
    {
        if (!s || !s->textHostContainer) return;
        s->pluginSelectionCache.clear();
        ResetTableEditor(s);
        const bool useReadingPaper = !s->textWebMode && !(s->isDelimited && !s->isSourceMode);
        const auto readingPalette = useReadingPaper
            ? asako::BuildReadingPalette(m_palette, s->readingPaper)
            : m_palette;
        s->textHostContainer.Background(asako::ThemeManager::Brush(readingPalette.canvas));

        if (s->textEncodingText)
            s->textEncodingText.Text(asako::TextEncoding::DisplayName(s->encoding));
        if (s->textEolText)
            s->textEolText.Text(s->lineEnding == asako::LineEnding::CRLF ? L"CRLF" : L"LF");
        if (s->textModeBtnLabel)
        {
            if (s->isDelimited)
                s->textModeBtnLabel.Text(s->isSourceMode ? L"表格视图" : L"源码编辑");
            else
                s->textModeBtnLabel.Text(s->isSourceMode ? (s->isMarkdown ? L"阅读预览" : L"语法高亮") : L"源码编辑");
        }

        if (s->textWebMode)
        {
            s->textEditorBox = nullptr;
            auto webView = muxc::WebView2();
            s->textWebView = webView;
            s->textWebEscapeWired = false;
            s->textHostContainer.Child(webView);
            ShowTextWebPreviewAsync(s);
            return;
        }
        s->textWebView = nullptr;
        s->textWebEscapeWired = false;

        if (s->isDelimited && !s->isSourceMode)
        {
            s->textEditorBox = nullptr;
            StartTableEditorAsync(s, false);
            return;
        }

        if (s->isMarkdown && !s->isSourceMode)
        {
            s->textEditorBox = nullptr;
            ScrollViewer scroller;
            scroller.Background(asako::ThemeManager::Brush(readingPalette.canvas));
            scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
            asako::MarkdownRenderOptions opts{};
            opts.fontScale = m_uiScale;
            opts.fonts = m_fonts;
            opts.highlightQuery = s->textSearchQuery;
            scroller.Content(asako::MarkdownRenderer::BuildViewEx(s->textContent, readingPalette, opts));
            s->textHostContainer.Child(scroller);
        }
        else if (s->isCode && !s->isSourceMode)
        {
            s->textEditorBox = nullptr;
            asako::MarkdownRenderOptions opts{};
            opts.fontScale = m_uiScale;
            opts.fonts = m_fonts;
            std::wstring ext = asako::DocumentTypes::LowerExt(s->title);
            s->textHostContainer.Child(asako::MarkdownRenderer::BuildCodeView(s->textContent, ext, readingPalette, opts));
        }
        else
        {
            TextBox box;
            box.AcceptsReturn(true);
            box.TextWrapping(asako::AppPreferences::SourceWordWrap() ? TextWrapping::Wrap : TextWrapping::NoWrap);
            box.FontFamily(m_fonts.ResolvedFamily(asako::FontRole::Mono));
            box.FontSize(std::max(11.0, (m_fonts.contentFontSize - 1.5)) * m_uiScale);
            box.Background(asako::ThemeManager::Brush(readingPalette.surface));
            box.Foreground(asako::ThemeManager::Brush(readingPalette.ink));
            box.BorderThickness(ThicknessHelper::FromUniformLength(0));
            box.Padding(ThicknessHelper::FromLengths(20, 16, 20, 24));
            ScrollViewer::SetHorizontalScrollBarVisibility(box, ScrollBarVisibility::Auto);
            ScrollViewer::SetVerticalScrollBarVisibility(box, ScrollBarVisibility::Auto);
            box.Text(s->textContent);
            std::weak_ptr<TabSession> ws = s;
            box.TextChanged([this, ws](IInspectable const&, TextChangedEventArgs const&)
            {
                auto s = ws.lock();
                if (!s || !s->textEditorBox) return;
                s->textContent = s->textEditorBox.Text();
                if (!s->isDirty)
                {
                    s->isDirty = true;
                    UpdateTabHeader(s);
                }
            });
            s->textEditorBox = box;
            s->textHostContainer.Child(box);
        }
    }

    void MainPage::RefreshTextViewPaper(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        if (s->textPaperBtnLabel)
        {
            s->textPaperBtnLabel.Text(hstring(std::wstring(L"纸面：") + s->readingPaper.name));
        }
        const bool htmlWeb = s->textWebMode &&
            (IsHtmlPreviewName(s->title) || IsHtmlPreviewName(s->path));
        if (htmlWeb)
        {
            // Recolor the already loaded local page in place so its scroll
            // position, form input and scripts are preserved.
            ApplyTextWebPaperAsync(s);
            return;
        }
        if (s->isDelimited && !s->isSourceMode && s->tableWebView)
        {
            // Update the WebView table editor's CSS variables live; rebuilding
            // it would discard unsaved cell edits.
            ApplyTableEditorPaperTheme(s);
            return;
        }
        RefreshTextViewMode(s);
    }

    void MainPage::RunTextSearch(std::shared_ptr<TabSession> const& s, std::wstring const& query, bool jumpFirst)
    {
        if (!s) return;
        if (s->isDelimited && !s->isSourceMode && s->tableWebView)
        {
            if (s->textSearchStatusText) s->textSearchStatusText.Text(L"表格视图不支持页内查找");
            ShowToast(L"请先切换到源码模式（Ctrl+E）再使用页内查找");
            return;
        }
        if (s->textWebMode)
        {
            if (s->textSearchStatusText) s->textSearchStatusText.Text(L"网页预览模式不支持页内查找");
            ShowToast(L"请先切回原生视图，再使用页内查找");
            return;
        }
        if (s->textEditorBox) s->textContent = s->textEditorBox.Text();

        s->textSearchQuery = query;
        s->textSearchHits.clear();
        s->textSearchHitIndex = -1;
        if (!query.empty())
        {
            std::wstring lower = ToLowerWide(s->textContent);
            std::wstring qLower = ToLowerWide(query);
            size_t pos = 0;
            while (pos < lower.size() && s->textSearchHits.size() < 5000)
            {
                auto hit = lower.find(qLower, pos);
                if (hit == std::wstring::npos) break;
                s->textSearchHits.push_back(static_cast<int>(hit));
                pos = hit + std::max<size_t>(1, qLower.size());
            }
        }

        if (query.empty())
        {
            if (s->textSearchStatusText) s->textSearchStatusText.Text(L"");
            if (s->isMarkdown && !s->isSourceMode) RefreshTextViewMode(s);
            return;
        }
        if (s->textSearchHits.empty())
        {
            if (s->textSearchStatusText) s->textSearchStatusText.Text(L"0 命中");
            if (s->isMarkdown && !s->isSourceMode) RefreshTextViewMode(s);
            ShowToast(L"未找到：" + winrt::hstring(query));
            return;
        }
        if (jumpFirst)
        {
            JumpToTextSearchHit(s, 0);
        }
        else
        {
            if (s->textSearchStatusText)
            {
                wchar_t sbuf[64]{};
                swprintf_s(sbuf, L"%d / %d", 0, static_cast<int>(s->textSearchHits.size()));
                s->textSearchStatusText.Text(sbuf);
            }
        }
    }

    void MainPage::JumpToTextSearchHit(std::shared_ptr<TabSession> const& s, int hitIndex)
    {
        if (!s || s->textSearchHits.empty()) return;
        int n = static_cast<int>(s->textSearchHits.size());
        hitIndex = ((hitIndex % n) + n) % n;
        s->textSearchHitIndex = hitIndex;
        int start = s->textSearchHits[hitIndex];
        int length = static_cast<int>(s->textSearchQuery.size());

        if (!s->isSourceMode)
        {
            if (s->isMarkdown)
            {
                // Re-render the native preview with all occurrences highlighted.
                RefreshTextViewMode(s);
            }
            else if (s->isCode)
            {
                // A read-only RichTextBlock cannot expose a selection-caret jump;
                // switch to the source editor so the current hit can be selected.
                s->isSourceMode = true;
                RefreshTextViewMode(s);
            }
        }
        if (s->textEditorBox && start >= 0)
        {
            s->textEditorBox.Focus(FocusState::Programmatic);
            s->textEditorBox.Select(start, length);
        }
        if (s->textSearchStatusText)
        {
            wchar_t sbuf[64]{};
            swprintf_s(sbuf, L"%d / %d", hitIndex + 1, n);
            s->textSearchStatusText.Text(sbuf);
        }
    }

    void MainPage::ClearTextSearch(std::shared_ptr<TabSession> const& s)
    {
        if (!s) return;
        s->textSearchQuery.clear();
        s->textSearchHits.clear();
        s->textSearchHitIndex = -1;
        if (s->textSearchBox) s->textSearchBox.Text(L"");
        if (s->textSearchStatusText) s->textSearchStatusText.Text(L"");
        if (s->textFindBar) s->textFindBar.Visibility(Visibility::Collapsed);
        if (s->textEditorBox)
        {
            int caret = s->textEditorBox.SelectionStart();
            s->textEditorBox.Select(caret, 0);
        }
        if (!s->textWebMode && s->isMarkdown && !s->isSourceMode) RefreshTextViewMode(s);
    }

    winrt::Windows::Foundation::IAsyncAction MainPage::CopyHtmlPreviewFolderAsync(
        Windows::Storage::StorageFolder source,
        Windows::Storage::StorageFolder dest,
        int depth,
        std::shared_ptr<HtmlPreviewCopyState> state)
    {
        constexpr uint32_t kMaxPreviewFiles = 4000;
        constexpr uint64_t kMaxPreviewBytes = 256ull * 1024 * 1024;
        constexpr uint64_t kMaxSingleFileBytes = 64ull * 1024 * 1024;
        auto items = co_await source.GetItemsAsync();
        for (uint32_t i = 0; i < items.Size(); ++i)
        {
            if (state->files >= kMaxPreviewFiles || state->bytes >= kMaxPreviewBytes)
            {
                state->truncated = true;
                break;
            }
            auto item = items.GetAt(i);
            if (item.IsOfType(StorageItemTypes::File))
            {
                auto file = item.as<StorageFile>();
                auto props = co_await file.GetBasicPropertiesAsync();
                uint64_t fileSize = props.Size();
                if (fileSize > kMaxSingleFileBytes)
                {
                    state->truncated = true;
                    continue;
                }
                co_await file.CopyAsync(dest, file.Name(), NameCollisionOption::ReplaceExisting);
                state->files++;
                state->bytes += fileSize;
            }
            else if (item.IsOfType(StorageItemTypes::Folder) && depth > 0)
            {
                auto folder = item.as<StorageFolder>();
                auto sub = co_await dest.CreateFolderAsync(folder.Name(), CreationCollisionOption::OpenIfExists);
                co_await CopyHtmlPreviewFolderAsync(folder, sub, depth - 1, state);
            }
            else
            {
                state->truncated = true;
            }
        }
    }

    winrt::fire_and_forget MainPage::ShowTextWebPreviewAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->textWebView) co_return;
        auto web = s->textWebView;
        try
        {
            co_await web.EnsureCoreWebView2Async();
            if (!s || s->textWebView != web) co_return;
            auto core = web.CoreWebView2();
            if (!core)
            {
                ShowToast(L"WebView2 运行时不可用，无法打开网页预览");
                co_return;
            }

            if (!s->textWebEscapeWired)
            {
                s->textWebEscapeWired = true;
                std::weak_ptr<TabSession> ws = s;
                core.WebMessageReceived([weak = get_weak(), ws](
                    wv2::CoreWebView2 const&, wv2::CoreWebView2WebMessageReceivedEventArgs const& args)
                {
                    auto self = weak.get();
                    auto live = ws.lock();
                    if (!self || !live) return;
                    std::wstring text;
                    try { text = std::wstring(args.TryGetWebMessageAsString()); }
                    catch (...) { return; }
                    if (text != L"host_escape") return;
                    if (self->GetActiveSession() != live) return;
                    auto weakSelf = weak;
                    const uint64_t tabId = live->id;
                    self->Dispatcher().RunAsync(CoreDispatcherPriority::Normal,
                        [weakSelf, tabId]()
                        {
                            if (auto page = weakSelf.get()) page->ExecutePluginHostEscape(tabId);
                        });
                });
                try
                {
                    co_await core.AddScriptToExecuteOnDocumentCreatedAsync(winrt::hstring(kTextWebEscapeScript));
                }
                catch (...) {}
                if (!s || s->textWebView != web) co_return;
            }

            auto local = ApplicationData::Current().LocalFolder();
            auto previews = co_await local.CreateFolderAsync(L"previews", CreationCollisionOption::OpenIfExists);
            const bool isHtml = IsHtmlPreviewName(s->title) || IsHtmlPreviewName(s->path);
            if (isHtml)
            {
                if (!s->file)
                {
                    ShowToast(L"HTML 网页预览需要一个已保存的本地文件");
                    co_return;
                }
                std::wstring sourcePath(s->file.Path());
                auto slash = sourcePath.find_last_of(L"\\/");
                if (slash == std::wstring::npos || slash == 0)
                {
                    ShowToast(L"无法获取 HTML 所在目录");
                    co_return;
                }
                std::wstring sourceFolderPath = sourcePath.substr(0, slash);

                StorageFolder sourceFolder = s->htmlResourceFolder;
                if (!sourceFolder)
                {
                    try
                    {
                        sourceFolder = co_await StorageFolder::GetFolderFromPathAsync(sourceFolderPath);
                    }
                    catch (hresult_error const&)
                    {
                        sourceFolder = nullptr;
                    }
                }
                if (!sourceFolder)
                {
                    // UWP 的文件选择器只授予单个文件访问权；HTML 的同目录
                    // CSS/图片/脚本需要用户授权一次所在目录。
                    ShowToast(L"HTML 预览需要读取同目录资源，请在接下来选择它所在的文件夹");
                    FolderPicker picker;
                    picker.SuggestedStartLocation(PickerLocationId::DocumentsLibrary);
                    picker.CommitButtonText(L"使用此文件夹预览 HTML");
                    picker.FileTypeFilter().Append(L"*");
                    sourceFolder = co_await picker.PickSingleFolderAsync();
                    if (!sourceFolder)
                    {
                        ShowToast(L"已取消选择 HTML 资源目录，网页预览已关闭");
                        s->textWebMode = false;
                        s->view = BuildTextView(s);
                        RefreshTextViewMode(s);
                        if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
                        co_return;
                    }
                }
                auto htmlCandidate = co_await sourceFolder.TryGetItemAsync(s->file.Name());
                if (!htmlCandidate)
                {
                    ShowToast(L"所选目录中没有当前 HTML 文件，请选择包含它的文件夹后重试");
                    s->textWebMode = false;
                    s->view = BuildTextView(s);
                    RefreshTextViewMode(s);
                    if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
                    co_return;
                }
                s->htmlResourceFolder = sourceFolder;

                ShowToast(L"正在准备离线 HTML 预览…");
                auto htmlFolder = co_await previews.CreateFolderAsync(
                    L"html_" + std::to_wstring(s->id),
                    CreationCollisionOption::OpenIfExists);
                auto copyState = std::make_shared<HtmlPreviewCopyState>();
                co_await CopyHtmlPreviewFolderAsync(sourceFolder, htmlFolder, 6, copyState);
                if (!s || s->textWebView != web) co_return;
                if (copyState->truncated)
                {
                    ShowToast(L"HTML 所在目录过大，已复制前 4000 个文件用于预览（其余资源不可用）");
                }
                core.SetVirtualHostNameToFolderMapping(
                    L"asako-preview.invalid",
                    htmlFolder.Path(),
                    wv2::CoreWebView2HostResourceAccessKind::Allow);
                std::wstring url = L"https://asako-preview.invalid/" + UriEncodeFileName(s->file.Name());
                core.NavigationCompleted(
                    [weak = get_weak(), ws = std::weak_ptr<TabSession>(s)](
                        wv2::CoreWebView2 const& sender, wv2::CoreWebView2NavigationCompletedEventArgs const& args)
                    {
                        if (!args.IsSuccess()) return;
                        auto self = weak.get();
                        auto live = ws.lock();
                        if (!self || !live || !live->textWebView) return;
                        auto current = live->textWebView.CoreWebView2();
                        if (!current || current != sender) return;
                        self->ApplyTextWebPaperAsync(live);
                    });
                core.Navigate(winrt::hstring(url));
                co_return;
            }

            std::wstring fileName = L"md_" + std::to_wstring(s->id) + L".html";
            auto gz = co_await previews.TryGetItemAsync(L"mermaid.min.js.gz");
            if (!gz)
            {
                auto src = co_await Windows::ApplicationModel::Package::Current()
                    .InstalledLocation().GetFileAsync(L"Assets\\Mermaid\\mermaid.min.js.gz");
                co_await src.CopyAsync(previews, L"mermaid.min.js.gz", NameCollisionOption::ReplaceExisting);
            }
            const auto mermaidPalette = asako::BuildReadingPalette(m_palette, s->readingPaper);
            std::wstring documentText = BuildMermaidPreviewHtml(s->textContent, mermaidPalette);

            auto outFile = co_await previews.CreateFileAsync(fileName, CreationCollisionOption::ReplaceExisting);
            co_await FileIO::WriteTextAsync(outFile, winrt::hstring(documentText));
            if (!s || s->textWebView != web) co_return;

            core.SetVirtualHostNameToFolderMapping(
                L"asako-preview.invalid",
                previews.Path(),
                wv2::CoreWebView2HostResourceAccessKind::Allow);
            std::wstring url = L"https://asako-preview.invalid/" + UriEncodeFileName(fileName);
            core.Navigate(winrt::hstring(url));
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"网页预览初始化失败：" + ex.message());
        }
        catch (...)
        {
            ShowToast(L"网页预览初始化失败（未知错误）");
        }
    }

    winrt::fire_and_forget MainPage::ApplyTextWebPaperAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->textWebView) co_return;
        auto web = s->textWebView;
        auto core = web.CoreWebView2();
        if (!core) co_return;

        const uint64_t revision = ++s->textWebPaperRevision;
        const auto colors = asako::BuildWebPaperColors(
            s->readingPaper, asako::ReadingRgb(m_palette.accent));
        const auto script = asako::BuildWebPaperScript(colors, revision);
        try
        {
            const auto result = co_await core.ExecuteScriptAsync(winrt::hstring(script));
            if (!colors.active) co_return;
            if (!s || s->textWebView != web) co_return;
            const std::wstring text(result.c_str(), result.size());
            if (text != L"true" && !s->textWebPaperWarned)
            {
                s->textWebPaperWarned = true;
                ShowToast(L"当前网页无法完整应用纸面样式，已保留内容原样式");
            }
        }
        catch (...)
        {
        }
    }

    void MainPage::CreateNewDraftTab(std::wstring const& defaultName, std::wstring const& ext, std::wstring const& initialContent, bool isMd)
    {
        std::wstring lowerExt = asako::DocumentTypes::LowerExt(ext);
        const bool isDelimited = (lowerExt == L"csv" || lowerExt == L"tsv");
        auto s = CreateTab(TabKind::Text, defaultName, isMd ? L"\uE8A5" : (isDelimited ? L"\uE80A" : L"\uE8C4"));
        s->isMarkdown = isMd;
        s->isDelimited = isDelimited;
        s->isSourceMode = !(isMd || isDelimited);
        s->textContent = initialContent;
        s->encoding = asako::TextEncodingId::Utf8;
        s->lineEnding = asako::LineEnding::LF;
        s->isDirty = !initialContent.empty();
        s->view = BuildTextView(s);
        RefreshTextViewMode(s);
        UpdateTabHeader(s);
        SelectTab(s->id);
    }

    winrt::fire_and_forget MainPage::SaveTextSessionAsync(std::shared_ptr<TabSession> s, bool saveAs)
    {
        auto lifetime = get_strong();
        if (!s || s->kind != TabKind::Text) co_return;

        if (s->textEditorBox) s->textContent = s->textEditorBox.Text();
        StorageFile target = saveAs ? nullptr : s->file;

        try
        {
            if (!target)
            {
                FileSavePicker picker;
                picker.SuggestedFileName(s->title);
                auto ext = asako::DocumentTypes::LowerExt(s->title);
                if (ext.empty()) ext = L"txt";
                picker.FileTypeChoices().Insert(L"当前格式", winrt::single_threaded_vector<hstring>({ hstring(L"." + ext) }));
                picker.FileTypeChoices().Insert(L"纯文本", winrt::single_threaded_vector<hstring>({ L".txt" }));
                target = co_await picker.PickSaveFileAsync();
                if (!target) co_return;
            }

            auto bytes = asako::TextEncoding::Encode(s->textContent, s->encoding, s->lineEnding);
            co_await FileIO::WriteBytesAsync(target, winrt::array_view<const uint8_t>(bytes));

            s->file = target;
            s->title = target.Name().c_str();
            s->path = target.Path().c_str();
            s->rawBytes = std::move(bytes);
            s->isDirty = false;
            UpdateTabHeader(s);
            NotifyTableEditorSaved(s);
            AddRecentFile(target, asako::DocumentTypes::Classify(s->title));
            ShowToast(L"已保存：" + hstring(s->title));
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"保存失败：" + ex.message());
        }
    }

    // ------------------------------------------------------------------------
    // Unsupported Format Placeholder (awaiting Rust Core FFI crates)
    // ------------------------------------------------------------------------
    FrameworkElement MainPage::BuildUnsupportedView(std::shared_ptr<TabSession> const& s, asako::FormatInfo const& info)
    {
        Border card;
        card.MaxWidth(540);
        card.HorizontalAlignment(HorizontalAlignment::Center);
        card.VerticalAlignment(VerticalAlignment::Center);
        card.Background(asako::ThemeManager::Brush(m_palette.surface));
        card.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        card.BorderThickness(ThicknessHelper::FromUniformLength(1));
        card.CornerRadius(CornerRadiusHelper::FromUniformRadius(12));
        card.Padding(ThicknessHelper::FromUniformLength(28));

        StackPanel sp;
        sp.Spacing(12);
        FontIcon fi;
        fi.Glyph(asako::DocumentTypes::KindGlyph(info.kind));
        fi.FontSize(34);
        fi.Foreground(asako::ThemeManager::Brush(m_palette.accent));
        fi.HorizontalAlignment(HorizontalAlignment::Left);

        TextBlock title;
        title.Text(s->title + L"（" + std::wstring(info.categoryLabel) + L"）");
        title.FontSize(18 * m_uiScale);
        title.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
        title.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        title.TextWrapping(TextWrapping::Wrap);

        TextBlock desc;
        desc.Text(L"此格式当前没有可用的内置阅读器，原始文件不会被修改。\n\n对应引擎模块：" + std::wstring(info.rustCrateHint) +
            L"\n\n可以尝试纯文本试读，或打开只读十六进制视图查看原始字节。");
        desc.FontSize(13.5 * m_uiScale);
        desc.Foreground(asako::ThemeManager::Brush(m_palette.muted));
        desc.TextWrapping(TextWrapping::Wrap);

        std::weak_ptr<TabSession> ws = s;

        Button hexBtn;
        hexBtn.Content(box_value(L"以只读十六进制查看"));
        hexBtn.Background(asako::ThemeManager::Brush(m_palette.accent));
        hexBtn.Foreground(asako::ThemeManager::Brush(m_palette.OnAccent()));
        hexBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
        hexBtn.Padding(ThicknessHelper::FromLengths(14, 7, 14, 7));
        hexBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            auto s = ws.lock();
            if (!s || !s->file) return;
            s->kind = TabKind::Hex;
            s->hexLoadSeq++;
            s->hexFileSize = 0;
            s->hexOffset = 0;
            s->hexPageIndex = 0;
            s->hexPageCount = 0;
            s->hexPendingFocus = UINT64_MAX;
            s->view = BuildHexView(s);
            if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
            LoadHexPageAsync(s, 0);
        });

        Button tryTextBtn;
        tryTextBtn.Content(box_value(L"尝试以纯文本试读"));
        tryTextBtn.Background(asako::ThemeManager::Brush(m_palette.soft));
        tryTextBtn.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        tryTextBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
        tryTextBtn.Padding(ThicknessHelper::FromLengths(14, 7, 14, 7));
        tryTextBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) TryReadAsPlainTextAsync(s);
        });

        Button saveBtn;
        saveBtn.Content(box_value(L"另存副本"));
        saveBtn.Background(asako::ThemeManager::Brush(m_palette.surface));
        saveBtn.Foreground(asako::ThemeManager::Brush(m_palette.ink));
        saveBtn.BorderBrush(asako::ThemeManager::Brush(m_palette.line));
        saveBtn.BorderThickness(ThicknessHelper::FromUniformLength(1));
        saveBtn.CornerRadius(CornerRadiusHelper::FromUniformRadius(6));
        saveBtn.Padding(ThicknessHelper::FromLengths(14, 7, 14, 7));
        saveBtn.Click([this, ws](IInspectable const&, RoutedEventArgs const&)
        {
            if (auto s = ws.lock()) SaveTabCopyAsync(s);
        });

        sp.Children().Append(fi);
        sp.Children().Append(title);
        sp.Children().Append(desc);
        sp.Children().Append(hexBtn);
        sp.Children().Append(tryTextBtn);
        sp.Children().Append(saveBtn);
        card.Child(sp);
        return card;
    }

    winrt::fire_and_forget MainPage::TryReadAsPlainTextAsync(std::shared_ptr<TabSession> s)
    {
        auto lifetime = get_strong();
        if (!s || !s->file) co_return;
        s->hexLoadSeq++;
        s->hexScroller = nullptr;
        s->hexContentText = nullptr;
        s->hexInfoText = nullptr;
        s->hexJumpBox = nullptr;
        s->hexPendingFocus = UINT64_MAX;
        try
        {
            // Trial reading must not pull a multi-GB binary into memory; read at
            // most the first 2 MiB from a random-access stream.
            auto stream = co_await s->file.OpenAsync(FileAccessMode::Read);
            uint64_t len64 = std::min<uint64_t>(stream.Size(), 2ull * 1024 * 1024);
            uint32_t len = static_cast<uint32_t>(len64);
            std::vector<uint8_t> bytes;
            if (len > 0)
            {
                DataReader reader(stream.GetInputStreamAt(0));
                uint32_t got = co_await reader.LoadAsync(len);
                bytes.resize(got);
                if (got > 0) reader.ReadBytes(bytes);
            }
            auto decoded = asako::TextEncoding::Decode(bytes);
            s->kind = TabKind::Text;
            s->rawBytes = std::move(bytes);
            s->textContent = std::move(decoded.content);
            s->encoding = decoded.encoding;
            s->lineEnding = decoded.lineEnding;
            s->isMarkdown = false;
            s->isSourceMode = true;
            s->view = BuildTextView(s);
            RefreshTextViewMode(s);
            if (GetActiveSession() == s) TabContentPresenter().Content(s->view);
        }
        catch (hresult_error const& ex)
        {
            ShowToast(L"试读失败：" + ex.message());
        }
    }

    // ------------------------------------------------------------------------
    // Word (.docx) / Workbook (.xlsx) / Ebook (.epub, .kepub, .fb2) Views
    // ------------------------------------------------------------------------
}
