#pragma once

#include "pch.h"
#include "Native/asakoview_ffi.h"

namespace asako
{
    struct FfiBitmap
    {
        uint32_t width = 0;
        uint32_t height = 0;
        std::vector<uint8_t> bgra; // Premultiplied BGRA8 ready for XAML WriteableBitmap
    };

    struct FfiBytesResult
    {
        bool ok = false;
        std::vector<uint8_t> bytes;
        std::string error;
    };

    struct FfiPsdPreview
    {
        bool ok = false;
        bool approximate = false;
        uint32_t width = 0;
        uint32_t height = 0;
        std::vector<uint8_t> bgra; // Premultiplied BGRA8 for WriteableBitmap
        std::string error;
    };

    class RustFfi
    {
    public:
        static RustFfi& Instance();

        bool EnsureLoaded();
        bool IsLoaded() const { return m_loaded; }
        uint32_t AbiVersion() const { return m_abiVersion; }
        winrt::hstring StatusText() const;
        // Installs the one-time Rust panic and native SEH handlers for LocalState crash.log.
        void SetCrashLogPath(std::wstring path);

        // Allocates a Rust-owned buffer (used by host callbacks returning strings/bytes to Rust).
        AsakoBuffer AllocRustBuffer(const uint8_t* data, size_t len);

        // asakoview-text: encoding detection
        std::optional<std::string> DetectEncodingLabel(const std::vector<uint8_t>& bytes);

        // asakoview-text (RaTeX) + asakoview-image (resvg): LaTeX -> premultiplied BGRA8
        std::optional<FfiBitmap> RenderMathBgra(std::string_view texUtf8, bool displayMode, uint32_t inkRgb, float fontSizePx);

        // asakoview-office: PPTX/PPT -> PDF bytes (then displayed via PdfEngine!)
        std::optional<std::vector<uint8_t>> ConvertPresentationToPdf(const std::vector<uint8_t>& bytes);
        // asakoview-office: DOCX / XLSX -> structured JSON
        std::pair<bool, std::string> OpenOfficeJson(const std::vector<uint8_t>& bytes, std::string_view extUtf8);
        // asakoview-office: DOCX / XLSX safe round-trip save (text is the same TSV/newline layout returned by open).
        FfiBytesResult SaveOfficeBytes(const std::vector<uint8_t>& bytes, std::string_view extUtf8, std::string_view textUtf8);
        // asakoview-text::highlight -> JSON spans {spans:[{text,kind}]} for the whole code block.
        std::optional<std::string> HighlightCodeJson(std::string_view lang, std::string_view codeUtf8);
        // asakoview-core::annotation TOML notebook bridge (sidecar, keyed by book key).
        std::pair<bool, std::string> LoadAnnotationsJson(std::string_view notebookPathUtf8, std::string_view bookKeyUtf8);
        std::pair<bool, std::string> SaveAnnotationsJson(std::string_view notebookPathUtf8, std::string_view bookKeyUtf8, std::string_view marksJsonUtf8);
        // Native pure-Rust EPUB / KEPUB / FB2 / CBZ / MOBI / AZW / AZW3 / PRC -> chapter JSON
        std::pair<bool, std::string> OpenEbookJson(const std::vector<uint8_t>& bytes, std::string_view extUtf8);
        std::optional<std::vector<uint8_t>> ExtractEbookAsset(const std::vector<uint8_t>& epubBytes, std::string_view assetPathUtf8);

        // asakoview-image: SVG/SVGZ/PSD/PSB/TGA/QOI/PNM/DDS/HDR -> premultiplied BGRA8
        std::optional<FfiBitmap> DecodeImagePreviewBgra(const std::vector<uint8_t>& bytes, uint32_t maxEdge = 2048);
    // asakoview-image 1.12.0 PSD/PSB layer tree and bounded preview.
        std::pair<bool, std::string> ProbePsdLayersJson(std::string_view pathUtf8);
        FfiPsdPreview RenderPsdLayers(
            std::string_view pathUtf8,
            std::string_view visibilityJsonUtf8,
            uint32_t maxEdge = 4096);
        // asakoview-image 1.9 edit engine: PNG preview + full-resolution export copy.
        std::optional<std::vector<uint8_t>> PreviewImageEditPng(const std::vector<uint8_t>& bytes, std::string_view extUtf8);
        FfiBytesResult PreviewImageEditPngDetailed(const std::vector<uint8_t>& bytes, std::string_view extUtf8);
        FfiBytesResult ExportImageEditCopy(
            const std::vector<uint8_t>& bytes,
            std::string_view extUtf8,
            std::string_view opsJsonUtf8,
            std::string_view formatUtf8,
            uint32_t quality = 0);
        // asakoview-image: raw tightly packed BGRA -> encoded image bytes.
        // quality: 0 = JPEG default / lossless WebP; 1..=100 for JPEG/WebP.
        FfiBytesResult EncodeImageBgra(
            const std::vector<uint8_t>& bgra,
            uint32_t width,
            uint32_t height,
            std::string_view formatUtf8,
            uint32_t quality = 90);
        // Builds an image-only PDF from the ASKOIMG1 JPEG-page container.
        FfiBytesResult BuildImagePdf(const std::vector<uint8_t>& pagesContainer);
        // Builds a minimal DOCX from the ASKODOC1 text-block container.
        FfiBytesResult BuildPdfDocx(const std::vector<uint8_t>& blocksContainer);
// asakoview-plugin open_gallery: HTTPS-only image fetch (≤32 MiB, 3 redirects, 45 s).
FfiBytesResult FetchGalleryImage(std::string_view urlUtf8, std::string_view headersJsonUtf8, std::string_view proxyUtf8);
// 1.14 optional PDFium component installed under the app-local components folder.
std::pair<bool, std::string> InstallPdfiumComponent(std::string_view componentsRootUtf8);
std::pair<bool, std::string> UninstallPdfiumComponent(std::string_view componentsRootUtf8);

        // AppContainer-safe Rhai plugin runtime & GitHub market
        bool InitPluginHost(std::string_view localPluginsDirUtf8, const AsakoUwpHostCallbacks* callbacks);
        void ShutdownPluginHost();
        std::optional<std::string> ScanPluginsJson();
        std::pair<bool, std::string> RunPluginCommand(std::string_view pluginId, std::string_view cmdId, std::string_view ctxJson);
        std::optional<std::string> MarketDiscoverJson();
        // mirrorMode: 0=国内优先 (gh-proxy.org -> ghfast.top -> GitHub), 1=仅直连, 2=仅加速镜像
        std::pair<bool, std::string> MarketInstall(std::string_view repoOrId, std::string_view branch = "", uint32_t mirrorMode = 0);
        std::pair<bool, std::string> UninstallPlugin(std::string_view pluginId);

        ~RustFfi();

    private:
        RustFfi() = default;

        mutable std::mutex m_mutex;
        HMODULE m_module = nullptr;
        bool m_loaded = false;
        uint32_t m_abiVersion = 0;
        std::wstring m_error;
        std::wstring m_crashLogPath;
        bool m_crashLogInstalled = false;

        void TryInstallCrashLogLocked();

        using FnAbiVersion = uint32_t(__cdecl*)();
        using FnAllocBuffer = AsakoBuffer(__cdecl*)(size_t);
        using FnFreeBuffer = void(__cdecl*)(AsakoBuffer);
        using FnDetectEncoding = AsakoStatus(__cdecl*)(const uint8_t*, size_t, AsakoBuffer*);
        using FnRenderMathSvg = AsakoStatus(__cdecl*)(const uint8_t*, size_t, uint8_t, uint32_t, AsakoBuffer*);
        using FnRenderMathBgra = AsakoStatus(__cdecl*)(const uint8_t*, size_t, uint8_t, uint32_t, float, AsakoBuffer*, uint32_t*, uint32_t*);
        using FnPptxToPdf = AsakoStatus(__cdecl*)(const uint8_t*, size_t, AsakoBuffer*);
        using FnOpenWithExt = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, AsakoBuffer*);
        using FnOfficeSave = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, const uint8_t*, size_t, AsakoBuffer*);
        using FnHighlightCode = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, AsakoBuffer*);
        using FnAnnotationLoad = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, AsakoBuffer*);
        using FnAnnotationSave = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, const uint8_t*, size_t, AsakoBuffer*);
        using FnDecodeBgra = AsakoStatus(__cdecl*)(const uint8_t*, size_t, uint32_t, AsakoBuffer*, uint32_t*, uint32_t*);
        using FnImageEditPreview = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, AsakoBuffer*);
        using FnImageEditExport = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, const uint8_t*, size_t, const uint8_t*, size_t, uint32_t, AsakoBuffer*);
        using FnImageEncodeBgra = AsakoStatus(__cdecl*)(const uint8_t*, size_t, uint32_t, uint32_t, const uint8_t*, size_t, uint32_t, AsakoBuffer*);
        using FnBuildImagePdf = AsakoStatus(__cdecl*)(const uint8_t*, size_t, AsakoBuffer*);
        using FnBuildPdfDocx = AsakoStatus(__cdecl*)(const uint8_t*, size_t, AsakoBuffer*);
        using FnPsdLayers = AsakoStatus(__cdecl*)(const uint8_t*, size_t, AsakoBuffer*);
        using FnPsdRender = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, uint32_t, AsakoBuffer*, uint32_t*, uint32_t*, uint32_t*);
using FnGalleryFetch = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, const uint8_t*, size_t, AsakoBuffer*);
using FnPdfiumComponent = AsakoStatus(__cdecl*)(const uint8_t*, size_t, AsakoBuffer*);
        using FnPluginInit = AsakoStatus(__cdecl*)(const char*, const AsakoUwpHostCallbacks*);
        using FnPluginShutdown = void(__cdecl*)();
        using FnOutJson = AsakoStatus(__cdecl*)(AsakoBuffer*);
        using FnRunCmd = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, const uint8_t*, size_t, AsakoBuffer*);
        using FnMarketInstallEx = AsakoStatus(__cdecl*)(const uint8_t*, size_t, const uint8_t*, size_t, uint32_t, AsakoBuffer*);
        using FnUninstall = AsakoStatus(__cdecl*)(const uint8_t*, size_t, AsakoBuffer*);
        using FnInstallCrashLog = AsakoStatus(__cdecl*)(const uint8_t*, size_t);

        FnAbiVersion fnAbiVersion = nullptr;
        FnAllocBuffer fnAllocBuffer = nullptr;
        FnFreeBuffer fnFreeBuffer = nullptr;
        FnDetectEncoding fnDetectEncoding = nullptr;
        FnRenderMathSvg fnRenderMathSvg = nullptr;
        FnRenderMathBgra fnRenderMathBgra = nullptr;
        FnPptxToPdf fnPptxToPdf = nullptr;
        FnOpenWithExt fnOfficeOpenJson = nullptr;
        FnOfficeSave fnOfficeSave = nullptr;
        FnHighlightCode fnHighlightCode = nullptr;
        FnAnnotationLoad fnAnnotationLoad = nullptr;
        FnAnnotationSave fnAnnotationSave = nullptr;
        FnOpenWithExt fnEbookOpenJson = nullptr;
        FnOpenWithExt fnEbookExtractAsset = nullptr;
        FnDecodeBgra fnDecodeBgra = nullptr;
        FnImageEditPreview fnImageEditPreview = nullptr;
        FnImageEditExport fnImageEditExport = nullptr;
        FnImageEncodeBgra fnImageEncodeBgra = nullptr;
        FnBuildImagePdf fnBuildImagePdf = nullptr;
        FnBuildPdfDocx fnBuildPdfDocx = nullptr;
        FnPsdLayers fnPsdLayers = nullptr;
        FnPsdRender fnPsdRender = nullptr;
FnGalleryFetch fnGalleryFetch = nullptr;
FnPdfiumComponent fnPdfiumInstall = nullptr;
FnPdfiumComponent fnPdfiumUninstall = nullptr;
        FnPluginInit fnPluginInit = nullptr;
        FnPluginShutdown fnPluginShutdown = nullptr;
        FnOutJson fnPluginScan = nullptr;
        FnRunCmd fnPluginRunCmd = nullptr;
        FnOutJson fnMarketDiscover = nullptr;
        FnMarketInstallEx fnMarketInstallEx = nullptr;
        FnUninstall fnPluginUninstall = nullptr;
        FnInstallCrashLog fnInstallCrashLog = nullptr;
    };
}
