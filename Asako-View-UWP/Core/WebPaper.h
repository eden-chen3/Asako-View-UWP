#pragma once

// Screen-only paper styling for local HTML previews and the colors passed to
// the WebView2 editors. The injected function is adapted from Asako View
// 1.12.0's webhost/document/paper.js: it never touches source files, uses
// structural selectors and a stylesheet with media="screen", and removes the
// generated style completely when the user returns to the original display.

#include "ReadingPaletteData.h"

#include <cstdint>
#include <string>

namespace asako
{
    struct WebPaperColors
    {
        bool active = false;
        uint32_t paper = 0xFFFFFFu;
        uint32_t ink = 0x000000u;
        uint32_t selected = 0xE5E9F0u;
        uint32_t link = 0x0B57D0u;
        uint32_t code = 0xF0F1F3u;
    };

    inline std::wstring WebPaperHex(uint32_t rgb)
    {
        static wchar_t const digits[] = L"0123456789ABCDEF";
        std::wstring out;
        out.reserve(7);
        out.push_back(L'#');
        for (int shift = 20; shift >= 0; shift -= 4)
        {
            out.push_back(digits[(rgb >> shift) & 0xFu]);
        }
        return out;
    }

    inline WebPaperColors BuildWebPaperColors(PaperStyle const& style, uint32_t baseAccent)
    {
        WebPaperColors colors;
        if (!style.active) return colors;
        const auto palette = BuildReadingPaletteRgb(style, baseAccent);
        colors.active = true;
        colors.paper = palette.surface;
        colors.ink = palette.ink;
        colors.selected = palette.soft;
        colors.link = palette.accent;
        colors.code = palette.chrome;
        return colors;
    }

    inline wchar_t const* WebPaperScriptFunction()
    {
        return LR"ASKAOPAPERJS(
(colors, revision) => {
    // Runs only inside the verified local preview page. The host supplies RGB
    // values; the script never sees filenames or reads document text.
    const key = Symbol.for("asakoview.document.paper.v1");
    const previous = window[key];
    if (previous && previous.revision > revision) return true;
    if (previous) previous.dispose();
    if (!colors) return true;

    const [paper, ink, selected, link, code] = colors;
    const style = document.createElementNS("http://www.w3.org/1999/xhtml", "style");
    style.media = "screen";
    // Structural selectors only: never rewrite author class names, inline
    // styles, form attributes or datasets.
    function selector(node) {
        const parts = [];
        while (node && node !== document.documentElement) {
            if (parts.length > 40) return null;
            parts.push(":nth-child(" + (Array.prototype.indexOf.call(node.parentElement.children, node) + 1) + ")");
            node = node.parentElement;
        }
        return ":root" + parts.reverse().map(p => ">" + p).join("");
    }
    function neutral(color) {
        const rgb = /^rgb\((\d+), (\d+), (\d+)\)$/.exec(color);
        if (!rgb) return false;
        const v = rgb.slice(1).map(Number);
        return Math.max(...v) - Math.min(...v) <= 24;
    }
    function refresh() {
        if (window[key]?.style !== style) return;
        // Restore the author layer first, sample in one batch, then commit once.
        style.disabled = true;
        const skip = new WeakSet();
        const rules = [];
        const nodes = document.querySelectorAll("html, body, body *");
        for (let i = 0; i < Math.min(nodes.length, 6000); i++) {
            const el = nodes[i];
            if (skip.has(el.parentElement)) { skip.add(el); continue; }
            if (el.matches("style,script,template,meta,link,br,hr,img")) continue;
            const s = getComputedStyle(el), bg = s.backgroundColor, fg = s.color;
            const clear = bg === "rgba(0, 0, 0, 0)";
            const excluded = el.matches("input,button,textarea,select,form,svg,canvas,video,audio,iframe,picture,object,embed,[contenteditable],[role=img]")
                || s.backgroundImage !== "none" || (!clear && !neutral(bg));
            const path = selector(el);
            if (!path) continue;
            if (excluded) {
                skip.add(el);
                if (/^rgba?\([\d., ]+\)$/.test(fg)) rules.push(path + "{color:" + fg + "!important}");
                continue;
            }
            const isLink = el.matches("a:any-link");
            const isCode = el.matches("pre,code,kbd,samp");
            const back = isCode ? code : (!clear || el.matches("html,body")) ? paper : null;
            const front = isLink ? link : neutral(fg) ? ink : null;
            if (front || back) rules.push(path + "{" + (front ? "color:" + front + "!important;" : "") +
                (back ? "background-color:" + back + "!important;" : "") + "}");
        }
        rules.push("::selection{background-color:" + selected + "!important;color:" + ink + "!important}");
        style.textContent = "@media screen{" + rules.join("\n") + "}";
        style.disabled = false;
    }
    // Hot-linked stylesheets refresh the sample after the old sheet is removed.
    const loaded = e => { if (e.target?.matches?.('link[rel~="stylesheet" i]')) queueMicrotask(refresh); };
    function dispose() {
        document.removeEventListener("load", loaded, true);
        document.removeEventListener("error", loaded, true);
        style.remove();
        if (window[key]?.style === style) delete window[key];
    }
    try {
        window[key] = { style, revision, dispose };
        (document.head || document.documentElement).append(style);
        refresh();
        if (!style.sheet || !style.sheet.cssRules.length) { dispose(); return false; }
        document.addEventListener("load", loaded, true);
        document.addEventListener("error", loaded, true);
        return true;
    } catch {
        dispose();
        return false;
    }
}
)ASKAOPAPERJS";
    }

    inline std::wstring BuildWebPaperScript(WebPaperColors const& colors, uint64_t revision)
    {
        std::wstring args;
        if (!colors.active)
        {
            args = L"null";
        }
        else
        {
            args = L"[\"" + WebPaperHex(colors.paper) + L"\",\"" +
                WebPaperHex(colors.ink) + L"\",\"" +
                WebPaperHex(colors.selected) + L"\",\"" +
                WebPaperHex(colors.link) + L"\",\"" +
                WebPaperHex(colors.code) + L"\"]";
        }
        return std::wstring(L"(") + WebPaperScriptFunction() + L")(" + args + L"," +
            std::to_wstring(revision) + L");";
    }
}
