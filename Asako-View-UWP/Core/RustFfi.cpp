#include "pch.h"
#include "RustFfi.h"

namespace asako
{
    namespace
    {
        std::string CrashLogPathUtf8(std::wstring const& value)
        {
            if (value.empty()) return {};
            const int size = WideCharToMultiByte(
                CP_UTF8, 0, value.data(), static_cast<int>(value.size()), nullptr, 0, nullptr, nullptr);
            if (size <= 0) return {};
            std::string text(static_cast<size_t>(size), '\0');
            WideCharToMultiByte(
                CP_UTF8, 0, value.data(), static_cast<int>(value.size()), text.data(), size, nullptr, nullptr);
            return text;
        }
    }

    RustFfi& RustFfi::Instance()
    {
        static RustFfi s_ffi;
        return s_ffi;
    }

    RustFfi::~RustFfi()
    {
        ShutdownPluginHost();
        std::lock_guard lock(m_mutex);
        if (m_module)
        {
            FreeLibrary(m_module);
            m_module = nullptr;
        }
        m_loaded = false;
    }

    bool RustFfi::EnsureLoaded()
    {
        std::lock_guard lock(m_mutex);
        if (m_loaded) return true;

        m_module = LoadPackagedLibrary(L"asakoview_ffi.dll", 0);
        if (!m_module)
        {
            DWORD err = GetLastError();
            m_error = L"LoadPackagedLibrary(asakoview_ffi.dll) 不可用，错误码: " + std::to_wstring(err);
            return false;
        }

        auto load = [this](const char* name) { return GetProcAddress(m_module, name); };
        fnAbiVersion = reinterpret_cast<FnAbiVersion>(load("asako_ffi_abi_version"));
        fnAllocBuffer = reinterpret_cast<FnAllocBuffer>(load("asako_ffi_alloc_buffer"));
        fnFreeBuffer = reinterpret_cast<FnFreeBuffer>(load("asako_ffi_free_buffer"));
        fnDetectEncoding = reinterpret_cast<FnDetectEncoding>(load("asako_text_detect_encoding"));
        fnRenderMathSvg = reinterpret_cast<FnRenderMathSvg>(load("asako_markdown_render_svg_math"));
        fnRenderMathBgra = reinterpret_cast<FnRenderMathBgra>(load("asako_markdown_render_math_bgra"));
        fnPptxToPdf = reinterpret_cast<FnPptxToPdf>(load("asako_office_pptx_to_pdf_bytes"));
        fnOfficeOpenJson = reinterpret_cast<FnOpenWithExt>(load("asako_office_open_json"));
        fnOfficeSave = reinterpret_cast<FnOfficeSave>(load("asako_office_save_bytes"));
        fnHighlightCode = reinterpret_cast<FnHighlightCode>(load("asako_text_highlight_code_json"));
        fnAnnotationLoad = reinterpret_cast<FnAnnotationLoad>(load("asako_annotation_load_json"));
        fnAnnotationSave = reinterpret_cast<FnAnnotationSave>(load("asako_annotation_save_json"));
        fnEbookOpenJson = reinterpret_cast<FnOpenWithExt>(load("asako_ebook_open_json"));
        fnEbookExtractAsset = reinterpret_cast<FnOpenWithExt>(load("asako_ebook_extract_asset"));
        fnDecodeBgra = reinterpret_cast<FnDecodeBgra>(load("asako_image_decode_bgra_preview"));
        fnImageEditPreview = reinterpret_cast<FnImageEditPreview>(load("asako_image_edit_preview_png"));
        fnImageEditExport = reinterpret_cast<FnImageEditExport>(load("asako_image_edit_export"));
        fnImageEncodeBgra = reinterpret_cast<FnImageEncodeBgra>(load("asako_image_encode_bgra"));
        fnBuildImagePdf = reinterpret_cast<FnBuildImagePdf>(load("asako_pdf_build_image_pdf"));
        fnBuildPdfDocx = reinterpret_cast<FnBuildPdfDocx>(load("asako_pdf_build_docx"));
        fnPsdLayers = reinterpret_cast<FnPsdLayers>(load("asako_image_psd_layers_json"));
        fnPsdRender = reinterpret_cast<FnPsdRender>(load("asako_image_psd_render_bgra"));
fnGalleryFetch = reinterpret_cast<FnGalleryFetch>(load("asako_plugin_gallery_fetch"));
fnPdfiumInstall = reinterpret_cast<FnPdfiumComponent>(load("asako_pdfium_install_component"));
fnPdfiumUninstall = reinterpret_cast<FnPdfiumComponent>(load("asako_pdfium_uninstall_component"));
fnPluginInit = reinterpret_cast<FnPluginInit>(load("asako_plugin_init_host"));
        fnPluginShutdown = reinterpret_cast<FnPluginShutdown>(load("asako_plugin_shutdown_host"));
        fnPluginScan = reinterpret_cast<FnOutJson>(load("asako_plugin_scan_json"));
        fnPluginRunCmd = reinterpret_cast<FnRunCmd>(load("asako_plugin_run_command"));
        fnMarketDiscover = reinterpret_cast<FnOutJson>(load("asako_plugin_market_discover_json"));
        fnMarketInstallEx = reinterpret_cast<FnMarketInstallEx>(load("asako_plugin_market_install_ex"));
        fnPluginUninstall = reinterpret_cast<FnUninstall>(load("asako_plugin_uninstall"));
        fnInstallCrashLog = reinterpret_cast<FnInstallCrashLog>(load("asako_diagnostics_install_crash_log"));

        if (!fnAbiVersion || !fnFreeBuffer)
        {
            m_error = L"asakoview_ffi.dll 缺少基础导出符号";
            FreeLibrary(m_module);
            m_module = nullptr;
            return false;
        }

        m_abiVersion = fnAbiVersion();
        m_loaded = true;
        m_error.clear();
        TryInstallCrashLogLocked();
        return true;
    }

    void RustFfi::SetCrashLogPath(std::wstring path)
    {
        std::lock_guard lock(m_mutex);
        m_crashLogPath = std::move(path);
        if (m_loaded) TryInstallCrashLogLocked();
    }

    void RustFfi::TryInstallCrashLogLocked()
    {
        if (m_crashLogInstalled || !fnInstallCrashLog || m_crashLogPath.empty()) return;
        const auto utf8 = CrashLogPathUtf8(m_crashLogPath);
        if (utf8.empty()) return;
        fnInstallCrashLog(reinterpret_cast<const uint8_t*>(utf8.data()), utf8.size());
        m_crashLogInstalled = true;
    }

    AsakoBuffer RustFfi::AllocRustBuffer(const uint8_t* data, size_t len)
    {
        AsakoBuffer buf{};
        if (!fnAllocBuffer || len == 0) return buf;
        buf = fnAllocBuffer(len);
        if (buf.ptr && data)
        {
            std::memcpy(buf.ptr, data, len);
        }
        return buf;
    }

    winrt::hstring RustFfi::StatusText() const
    {
        std::lock_guard lock(m_mutex);
        if (m_loaded)
        {
            return L"已连接（asakoview_ffi.dll · ABI v" + winrt::to_hstring(m_abiVersion) +
                L" · core / text / office / image / ebook / plugin）";
        }
        if (!m_error.empty()) return winrt::hstring(m_error);
        return L"未加载（按需加载 asakoview_ffi.dll）";
    }

    std::optional<std::string> RustFfi::DetectEncodingLabel(const std::vector<uint8_t>& bytes)
    {
        if (!EnsureLoaded() || !fnDetectEncoding) return std::nullopt;
        AsakoBuffer out{};
        AsakoStatus st = fnDetectEncoding(bytes.data(), bytes.size(), &out);
        if (st != ASAKO_OK || !out.ptr) return std::nullopt;
        std::string label(reinterpret_cast<const char*>(out.ptr), out.len);
        fnFreeBuffer(out);
        return label;
    }

    std::optional<FfiBitmap> RustFfi::RenderMathBgra(std::string_view texUtf8, bool displayMode, uint32_t inkRgb, float fontSizePx)
    {
        if (texUtf8.empty() || !EnsureLoaded() || !fnRenderMathBgra) return std::nullopt;
        AsakoBuffer out{};
        uint32_t w = 0, h = 0;
        AsakoStatus st = fnRenderMathBgra(
            reinterpret_cast<const uint8_t*>(texUtf8.data()),
            texUtf8.size(),
            displayMode ? 1 : 0,
            inkRgb,
            fontSizePx,
            &out,
            &w,
            &h);
        if (st != ASAKO_OK || !out.ptr || w == 0 || h == 0)
        {
            if (out.ptr) fnFreeBuffer(out);
            return std::nullopt;
        }
        FfiBitmap bmp{};
        bmp.width = w;
        bmp.height = h;
        bmp.bgra.assign(out.ptr, out.ptr + out.len);
        fnFreeBuffer(out);
        return bmp;
    }

    std::optional<std::vector<uint8_t>> RustFfi::ConvertPresentationToPdf(const std::vector<uint8_t>& bytes)
    {
        if (bytes.empty() || !EnsureLoaded() || !fnPptxToPdf) return std::nullopt;
        AsakoBuffer out{};
        AsakoStatus st = fnPptxToPdf(bytes.data(), bytes.size(), &out);
        if (st != ASAKO_OK || !out.ptr || out.len == 0)
        {
            if (out.ptr) fnFreeBuffer(out);
            return std::nullopt;
        }
        std::vector<uint8_t> pdf(out.ptr, out.ptr + out.len);
        fnFreeBuffer(out);
        return pdf;
    }

    std::pair<bool, std::string> RustFfi::OpenOfficeJson(const std::vector<uint8_t>& bytes, std::string_view extUtf8)
    {
        if (bytes.empty() || !EnsureLoaded() || !fnOfficeOpenJson) return { false, "office ffi unavailable" };
        AsakoBuffer out{};
        AsakoStatus st = fnOfficeOpenJson(
            bytes.data(), bytes.size(),
            reinterpret_cast<const uint8_t*>(extUtf8.data()), extUtf8.size(),
            &out);
        std::string body;
        if (out.ptr)
        {
            body.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        return { st == ASAKO_OK, body };
    }

    std::pair<bool, std::string> RustFfi::OpenEbookJson(const std::vector<uint8_t>& bytes, std::string_view extUtf8)
    {
        if (bytes.empty() || !EnsureLoaded() || !fnEbookOpenJson) return { false, "ebook ffi unavailable" };
        AsakoBuffer out{};
        AsakoStatus st = fnEbookOpenJson(
            bytes.data(), bytes.size(),
            reinterpret_cast<const uint8_t*>(extUtf8.data()), extUtf8.size(),
            &out);
        std::string body;
        if (out.ptr)
        {
            body.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        return { st == ASAKO_OK, body };
    }

    std::optional<std::vector<uint8_t>> RustFfi::ExtractEbookAsset(const std::vector<uint8_t>& epubBytes, std::string_view assetPathUtf8)
    {
        if (epubBytes.empty() || assetPathUtf8.empty() || !EnsureLoaded() || !fnEbookExtractAsset) return std::nullopt;
        AsakoBuffer out{};
        AsakoStatus st = fnEbookExtractAsset(
            epubBytes.data(), epubBytes.size(),
            reinterpret_cast<const uint8_t*>(assetPathUtf8.data()), assetPathUtf8.size(),
            &out);
        if (st != ASAKO_OK || !out.ptr || out.len == 0)
        {
            if (out.ptr) fnFreeBuffer(out);
            return std::nullopt;
        }
        std::vector<uint8_t> data(out.ptr, out.ptr + out.len);
        fnFreeBuffer(out);
        return data;
    }

    FfiBytesResult RustFfi::SaveOfficeBytes(const std::vector<uint8_t>& bytes, std::string_view extUtf8, std::string_view textUtf8)
    {
        FfiBytesResult result{};
        if (bytes.empty() || !EnsureLoaded() || !fnOfficeSave)
        {
            result.error = "office save ffi unavailable";
            return result;
        }
        AsakoBuffer out{};
        AsakoStatus st = fnOfficeSave(
            bytes.data(), bytes.size(),
            reinterpret_cast<const uint8_t*>(extUtf8.data()), extUtf8.size(),
            reinterpret_cast<const uint8_t*>(textUtf8.data()), textUtf8.size(),
            &out);
        if (out.ptr)
        {
            if (st == ASAKO_OK)
            {
                result.bytes.assign(out.ptr, out.ptr + out.len);
                result.ok = true;
            }
            else
            {
                result.error.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            }
            fnFreeBuffer(out);
        }
        if (!result.ok && result.error.empty()) result.error = "office save failed";
        return result;
    }

    std::optional<std::string> RustFfi::HighlightCodeJson(std::string_view lang, std::string_view codeUtf8)
    {
        if (codeUtf8.empty()) return std::string(R"({"spans":[]})");
        if (!EnsureLoaded() || !fnHighlightCode) return std::nullopt;
        AsakoBuffer out{};
        AsakoStatus st = fnHighlightCode(
            reinterpret_cast<const uint8_t*>(lang.data()), lang.size(),
            reinterpret_cast<const uint8_t*>(codeUtf8.data()), codeUtf8.size(),
            &out);
        if (st != ASAKO_OK || !out.ptr)
        {
            if (out.ptr) fnFreeBuffer(out);
            return std::nullopt;
        }
        std::string json(reinterpret_cast<const char*>(out.ptr), out.len);
        fnFreeBuffer(out);
        return json;
    }

    std::pair<bool, std::string> RustFfi::LoadAnnotationsJson(std::string_view notebookPathUtf8, std::string_view bookKeyUtf8)
    {
        if (!EnsureLoaded() || !fnAnnotationLoad) return { false, "annotation ffi unavailable" };
        AsakoBuffer out{};
        AsakoStatus st = fnAnnotationLoad(
            reinterpret_cast<const uint8_t*>(notebookPathUtf8.data()), notebookPathUtf8.size(),
            reinterpret_cast<const uint8_t*>(bookKeyUtf8.data()), bookKeyUtf8.size(),
            &out);
        std::string body;
        if (out.ptr)
        {
            body.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        return { st == ASAKO_OK, body };
    }

    std::pair<bool, std::string> RustFfi::SaveAnnotationsJson(std::string_view notebookPathUtf8, std::string_view bookKeyUtf8, std::string_view marksJsonUtf8)
    {
        if (!EnsureLoaded() || !fnAnnotationSave) return { false, "annotation ffi unavailable" };
        AsakoBuffer out{};
        AsakoStatus st = fnAnnotationSave(
            reinterpret_cast<const uint8_t*>(notebookPathUtf8.data()), notebookPathUtf8.size(),
            reinterpret_cast<const uint8_t*>(bookKeyUtf8.data()), bookKeyUtf8.size(),
            reinterpret_cast<const uint8_t*>(marksJsonUtf8.data()), marksJsonUtf8.size(),
            &out);
        std::string body;
        if (out.ptr)
        {
            body.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        return { st == ASAKO_OK, body };
    }

    std::optional<FfiBitmap> RustFfi::DecodeImagePreviewBgra(const std::vector<uint8_t>& bytes, uint32_t maxEdge)
    {
        if (bytes.empty() || !EnsureLoaded() || !fnDecodeBgra) return std::nullopt;
        AsakoBuffer out{};
        uint32_t w = 0, h = 0;
        AsakoStatus st = fnDecodeBgra(bytes.data(), bytes.size(), maxEdge, &out, &w, &h);
        if (st != ASAKO_OK || !out.ptr || w == 0 || h == 0)
        {
            if (out.ptr) fnFreeBuffer(out);
            return std::nullopt;
        }
        FfiBitmap bmp{};
        bmp.width = w;
        bmp.height = h;
        bmp.bgra.assign(out.ptr, out.ptr + out.len);
        fnFreeBuffer(out);
        return bmp;
    }

    std::optional<std::vector<uint8_t>> RustFfi::PreviewImageEditPng(const std::vector<uint8_t>& bytes, std::string_view extUtf8)
    {
        if (bytes.empty() || !EnsureLoaded() || !fnImageEditPreview) return std::nullopt;
        AsakoBuffer out{};
        AsakoStatus st = fnImageEditPreview(
            bytes.data(), bytes.size(),
            reinterpret_cast<const uint8_t*>(extUtf8.data()), extUtf8.size(),
            &out);
        if (st != ASAKO_OK || !out.ptr)
        {
            if (out.ptr) fnFreeBuffer(out);
            return std::nullopt;
        }
        std::vector<uint8_t> png(out.ptr, out.ptr + out.len);
        fnFreeBuffer(out);
        return png;
    }

    FfiBytesResult RustFfi::PreviewImageEditPngDetailed(const std::vector<uint8_t>& bytes, std::string_view extUtf8)
    {
        FfiBytesResult result;
        if (bytes.empty() || !EnsureLoaded() || !fnImageEditPreview)
        {
            result.error = "Rust 图片预览接口不可用（asakoview_ffi.dll 过旧或未加载）";
            return result;
        }
        AsakoBuffer out{};
        AsakoStatus st = fnImageEditPreview(
            bytes.data(), bytes.size(),
            reinterpret_cast<const uint8_t*>(extUtf8.data()), extUtf8.size(),
            &out);
        if (out.ptr)
        {
            if (st == ASAKO_OK)
            {
                result.bytes.assign(out.ptr, out.ptr + out.len);
                result.ok = true;
            }
            else
            {
                result.error.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            }
            fnFreeBuffer(out);
        }
        if (!result.ok && result.error.empty()) result.error = "Rust 图片预览失败";
        return result;
    }

    FfiBytesResult RustFfi::ExportImageEditCopy(
        const std::vector<uint8_t>& bytes,
        std::string_view extUtf8,
        std::string_view opsJsonUtf8,
        std::string_view formatUtf8,
        uint32_t quality)
    {
        FfiBytesResult result{};
        if (bytes.empty() || !EnsureLoaded() || !fnImageEditExport)
        {
            result.error = "image edit ffi unavailable";
            return result;
        }
        AsakoBuffer out{};
        AsakoStatus st = fnImageEditExport(
            bytes.data(), bytes.size(),
            reinterpret_cast<const uint8_t*>(extUtf8.data()), extUtf8.size(),
            reinterpret_cast<const uint8_t*>(opsJsonUtf8.data()), opsJsonUtf8.size(),
            reinterpret_cast<const uint8_t*>(formatUtf8.data()), formatUtf8.size(),
            quality,
            &out);
        if (out.ptr)
        {
            if (st == ASAKO_OK)
            {
                result.bytes.assign(out.ptr, out.ptr + out.len);
                result.ok = true;
            }
            else
            {
                result.error.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            }
            fnFreeBuffer(out);
        }
        if (!result.ok && result.error.empty()) result.error = "image export failed";
        return result;
    }

    FfiBytesResult RustFfi::EncodeImageBgra(
        const std::vector<uint8_t>& bgra,
        uint32_t width,
        uint32_t height,
        std::string_view formatUtf8,
        uint32_t quality)
    {
        FfiBytesResult result{};
        if (bgra.empty() || width == 0 || height == 0 || !EnsureLoaded() || !fnImageEncodeBgra)
        {
            result.error = "image encode ffi unavailable";
            return result;
        }
        AsakoBuffer out{};
        AsakoStatus st = fnImageEncodeBgra(
            bgra.data(), bgra.size(), width, height,
            reinterpret_cast<const uint8_t*>(formatUtf8.data()), formatUtf8.size(),
            quality, &out);
        if (out.ptr)
        {
            if (st == ASAKO_OK)
            {
                result.bytes.assign(out.ptr, out.ptr + out.len);
                result.ok = true;
            }
            else
            {
                result.error.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            }
            fnFreeBuffer(out);
        }
        if (!result.ok && result.error.empty()) result.error = "image encode failed";
        return result;
    }

    FfiBytesResult RustFfi::BuildImagePdf(const std::vector<uint8_t>& pagesContainer)
    {
        FfiBytesResult result{};
        if (pagesContainer.empty() || !EnsureLoaded() || !fnBuildImagePdf)
        {
            result.error = "image PDF ffi unavailable";
            return result;
        }
        AsakoBuffer out{};
        AsakoStatus st = fnBuildImagePdf(pagesContainer.data(), pagesContainer.size(), &out);
        if (out.ptr)
        {
            if (st == ASAKO_OK)
            {
                result.bytes.assign(out.ptr, out.ptr + out.len);
                result.ok = true;
            }
            else
            {
                result.error.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            }
            fnFreeBuffer(out);
        }
        if (!result.ok && result.error.empty()) result.error = "image PDF build failed";
        return result;
    }

    FfiBytesResult RustFfi::BuildPdfDocx(const std::vector<uint8_t>& blocksContainer)
    {
        FfiBytesResult result{};
        if (blocksContainer.empty() || !EnsureLoaded() || !fnBuildPdfDocx)
        {
            result.error = "PDF DOCX ffi unavailable";
            return result;
        }
        AsakoBuffer out{};
        AsakoStatus st = fnBuildPdfDocx(blocksContainer.data(), blocksContainer.size(), &out);
        if (out.ptr)
        {
            if (st == ASAKO_OK)
            {
                result.bytes.assign(out.ptr, out.ptr + out.len);
                result.ok = true;
            }
            else
            {
                result.error.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            }
            fnFreeBuffer(out);
        }
        if (!result.ok && result.error.empty()) result.error = "PDF DOCX build failed";
        return result;
    }

    std::pair<bool, std::string> RustFfi::ProbePsdLayersJson(std::string_view pathUtf8)
    {
        if (pathUtf8.empty() || !EnsureLoaded() || !fnPsdLayers)
        {
            return { false, "PSD 图层接口不可用（asakoview_ffi.dll 过旧或未加载）" };
        }
        AsakoBuffer out{};
        AsakoStatus st = fnPsdLayers(
            reinterpret_cast<const uint8_t*>(pathUtf8.data()), pathUtf8.size(), &out);
        std::string text;
        if (out.ptr)
        {
            text.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        if (st != ASAKO_OK)
        {
            if (text.empty()) text = "PSD 图层探测失败";
            return { false, text };
        }
        return { true, text };
    }

    FfiPsdPreview RustFfi::RenderPsdLayers(
        std::string_view pathUtf8,
        std::string_view visibilityJsonUtf8,
        uint32_t maxEdge)
    {
        FfiPsdPreview result;
        if (pathUtf8.empty() || !EnsureLoaded() || !fnPsdRender)
        {
            result.error = "PSD 图层合成接口不可用（asakoview_ffi.dll 过旧或未加载）";
            return result;
        }
        AsakoBuffer out{};
        uint32_t width = 0;
        uint32_t height = 0;
        uint32_t approximate = 0;
        AsakoStatus st = fnPsdRender(
            reinterpret_cast<const uint8_t*>(pathUtf8.data()), pathUtf8.size(),
            reinterpret_cast<const uint8_t*>(visibilityJsonUtf8.data()), visibilityJsonUtf8.size(),
            maxEdge,
            &out, &width, &height, &approximate);
        if (out.ptr)
        {
            if (st == ASAKO_OK)
            {
                result.bgra.assign(out.ptr, out.ptr + out.len);
                result.width = width;
                result.height = height;
                result.approximate = approximate != 0;
                result.ok = width != 0 && height != 0;
            }
            else
            {
                result.error.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            }
            fnFreeBuffer(out);
        }
        if (!result.ok && result.error.empty()) result.error = "PSD 图层合成失败";
        return result;
    }

    FfiBytesResult RustFfi::FetchGalleryImage(std::string_view urlUtf8, std::string_view headersJsonUtf8, std::string_view proxyUtf8)
    {
        FfiBytesResult result{};
        headersJsonUtf8 = headersJsonUtf8.empty() ? std::string_view("{}") : headersJsonUtf8;
        if (urlUtf8.empty() || !EnsureLoaded() || !fnGalleryFetch)
        {
            result.error = "图集图片抓取不可用（asakoview_ffi.dll 过旧或未加载）";
            return result;
        }
        AsakoBuffer out{};
        AsakoStatus st = fnGalleryFetch(
            reinterpret_cast<const uint8_t*>(urlUtf8.data()), urlUtf8.size(),
            reinterpret_cast<const uint8_t*>(headersJsonUtf8.data()), headersJsonUtf8.size(),
            reinterpret_cast<const uint8_t*>(proxyUtf8.data()), proxyUtf8.size(),
            &out);
        if (out.ptr)
        {
            if (st == ASAKO_OK)
            {
                result.bytes.assign(out.ptr, out.ptr + out.len);
                result.ok = true;
            }
            else
            {
                result.error.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            }
            fnFreeBuffer(out);
        }
        if (!result.ok && result.error.empty()) result.error = "图集图片抓取失败";
        return result;
    }

    std::pair<bool, std::string> RustFfi::InstallPdfiumComponent(std::string_view componentsRootUtf8)
    {
        if (componentsRootUtf8.empty() || !EnsureLoaded() || !fnPdfiumInstall)
            return { false, "PDFium 组件安装接口不可用（asakoview_ffi.dll 过旧或未加载）" };
        AsakoBuffer out{};
        AsakoStatus st = fnPdfiumInstall(
            reinterpret_cast<const uint8_t*>(componentsRootUtf8.data()),
            componentsRootUtf8.size(), &out);
        std::string message;
        if (out.ptr)
        {
            message.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        if (message.empty()) message = st == ASAKO_OK ? "PDFium 组件已安装" : "PDFium 组件安装失败";
        return { st == ASAKO_OK, message };
    }

    std::pair<bool, std::string> RustFfi::UninstallPdfiumComponent(std::string_view componentsRootUtf8)
    {
        if (componentsRootUtf8.empty() || !EnsureLoaded() || !fnPdfiumUninstall)
            return { false, "PDFium 组件卸载接口不可用（asakoview_ffi.dll 过旧或未加载）" };
        AsakoBuffer out{};
        AsakoStatus st = fnPdfiumUninstall(
            reinterpret_cast<const uint8_t*>(componentsRootUtf8.data()),
            componentsRootUtf8.size(), &out);
        std::string message;
        if (out.ptr)
        {
            message.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        if (message.empty()) message = st == ASAKO_OK ? "PDFium 组件已卸载" : "PDFium 组件卸载失败";
        return { st == ASAKO_OK, message };
    }

    bool RustFfi::InitPluginHost(std::string_view localPluginsDirUtf8, const AsakoUwpHostCallbacks* callbacks)
    {
        if (!EnsureLoaded() || !fnPluginInit) return false;
        std::string zDir(localPluginsDirUtf8);
        return fnPluginInit(zDir.c_str(), callbacks) == ASAKO_OK;
    }

    void RustFfi::ShutdownPluginHost()
    {
        if (m_loaded && fnPluginShutdown) fnPluginShutdown();
    }

    std::optional<std::string> RustFfi::ScanPluginsJson()
    {
        if (!EnsureLoaded() || !fnPluginScan) return std::nullopt;
        AsakoBuffer out{};
        if (fnPluginScan(&out) != ASAKO_OK || !out.ptr)
        {
            if (out.ptr) fnFreeBuffer(out);
            return std::nullopt;
        }
        std::string json(reinterpret_cast<const char*>(out.ptr), out.len);
        fnFreeBuffer(out);
        return json;
    }

    std::pair<bool, std::string> RustFfi::RunPluginCommand(std::string_view pluginId, std::string_view cmdId, std::string_view ctxJson)
    {
        if (!EnsureLoaded() || !fnPluginRunCmd) return { false, "plugin runtime unavailable" };
        AsakoBuffer out{};
        AsakoStatus st = fnPluginRunCmd(
            reinterpret_cast<const uint8_t*>(pluginId.data()), pluginId.size(),
            reinterpret_cast<const uint8_t*>(cmdId.data()), cmdId.size(),
            reinterpret_cast<const uint8_t*>(ctxJson.data()), ctxJson.size(),
            &out);
        std::string body;
        if (out.ptr)
        {
            body.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        return { st == ASAKO_OK, body };
    }

    std::optional<std::string> RustFfi::MarketDiscoverJson()
    {
        if (!EnsureLoaded() || !fnMarketDiscover) return std::nullopt;
        AsakoBuffer out{};
        if (fnMarketDiscover(&out) != ASAKO_OK || !out.ptr)
        {
            if (out.ptr) fnFreeBuffer(out);
            return std::nullopt;
        }
        std::string json(reinterpret_cast<const char*>(out.ptr), out.len);
        fnFreeBuffer(out);
        return json;
    }

    std::pair<bool, std::string> RustFfi::MarketInstall(std::string_view repoOrId, std::string_view branch, uint32_t mirrorMode)
    {
        if (!EnsureLoaded() || !fnMarketInstallEx) return { false, "plugin market unavailable" };
        AsakoBuffer out{};
        AsakoStatus st = fnMarketInstallEx(
            reinterpret_cast<const uint8_t*>(repoOrId.data()), repoOrId.size(),
            reinterpret_cast<const uint8_t*>(branch.data()), branch.size(),
            mirrorMode,
            &out);
        std::string msg;
        if (out.ptr)
        {
            msg.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        return { st == ASAKO_OK, msg };
    }

    std::pair<bool, std::string> RustFfi::UninstallPlugin(std::string_view pluginId)
    {
        if (!EnsureLoaded() || !fnPluginUninstall) return { false, "plugin uninstall unavailable" };
        AsakoBuffer out{};
        AsakoStatus st = fnPluginUninstall(
            reinterpret_cast<const uint8_t*>(pluginId.data()), pluginId.size(),
            &out);
        std::string msg;
        if (out.ptr)
        {
            msg.assign(reinterpret_cast<const char*>(out.ptr), out.len);
            fnFreeBuffer(out);
        }
        return { st == ASAKO_OK, msg };
    }
}
