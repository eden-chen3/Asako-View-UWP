#pragma once

#include "pch.h"
#include "Paper.h"
#include <atomic>

namespace asako
{
    enum class PdfBackend
    {
        None,
        Pdfium,
        WinRtPdf,
    };

    enum class PdfBackendPreference : int
    {
        Auto = 0,     // Prefer PDFium, auto-fallback to Windows.Data.Pdf
        Pdfium = 1,   // Force PDFium
        WinRtPdf = 2, // Force system Windows.Data.Pdf.PdfDocument
    };

    struct PdfBookmarkItem
    {
        std::wstring title;
        int pageIndex = -1; // 0-based
        int depth = 0;
    };

    struct PdfPageSize
    {
        float widthPt = 595.0f;
        float heightPt = 842.0f;
    };

    struct PdfRenderedBitmap
    {
        int width = 0;
        int height = 0;
        std::vector<uint8_t> bgra; // BGRA8 pixels ready for WriteableBitmap
    };

    // Text-layer geometry in PDF page coordinates (points, origin bottom-left).
    struct PdfTextChar
    {
        uint32_t codepoint = 0;
        double left = 0;
        double bottom = 0;
        double right = 0;
        double top = 0;
    };

    struct PdfTextPage
    {
        int pageIndex = 0;
        float widthPt = 0;
        float heightPt = 0;
        // Page box and intrinsic /Rotate. PDFium text/link rectangles are
        // returned in raw PDF coordinates; these values map them into the
        // cropped, intrinsic-rotated page that RenderPage displays.
        float cropLeft = 0;
        float cropBottom = 0;
        float cropWidth = 0;
        float cropHeight = 0;
        int intrinsicRotation = 0; // 0=0°, 1=90° CW, 2=180°, 3=270° CW
        std::vector<PdfTextChar> chars;
    };

    // One clickable /Link annotation. Rectangles are normalized (0..1) to the
    // cropped, intrinsic-rotated page with a top-left origin, matching the
    // page orientation produced by FPDF_GetPageWidth/Height and RenderPage.
    struct PdfPageLink
    {
        struct Rect
        {
            double left = 0;
            double top = 0;
            double right = 0;
            double bottom = 0;
        };
        std::vector<Rect> rects;
        int targetPage = -1; // 0-based internal page destination, or -1
        std::wstring uri;    // safe http/https/mailto target, or empty
    };

    struct PdfSearchHit
    {
        int pageIndex = 0;
        int startChar = 0;
        int charCount = 0;
        std::wstring snippet;
    };

    class PdfEngine
    {
    public:
        static PdfEngine& Instance();

        static PdfBackendPreference LoadSavedPreference();
        static void SavePreference(PdfBackendPreference pref);
        void SetPreference(PdfBackendPreference pref);
        PdfBackendPreference GetPreference() const;

        bool EnsureLoaded();
        bool IsLoaded() const { return m_loaded; }
        PdfBackend ActiveBackend() const;
        PdfBackend GetDocumentBackend(uint64_t docId) const;
        // 1.14 optional PDFium component: uninstall is only safe once no
        // open document is still backed by the PDFium module.
        bool HasOpenPdfiumDocuments() const;
        void UnloadPdfiumForComponentRemoval();
        winrt::hstring BackendLabel() const;
        winrt::hstring DocumentBackendLabel(uint64_t docId) const;
        winrt::hstring StatusText() const;

        // Opens PDF from in-memory bytes (call on background thread so WinRtPdf fallback never blocks UI).
        uint64_t OpenFromMemory(std::vector<uint8_t>&& bytes, const std::string& password = {});
        void CloseDocument(uint64_t docId);

        int GetPageCount(uint64_t docId);
        PdfPageSize GetPageSize(uint64_t docId, int pageIndex);
        std::vector<PdfBookmarkItem> GetBookmarks(uint64_t docId);

        // Text layer (PDFium backend only; returns empty page on Windows.Data.Pdf fallback).
        PdfTextPage GetPageText(uint64_t docId, int pageIndex);
        // Native /Link annotations (PDFium backend only; empty on fallback).
        std::vector<PdfPageLink> GetPageLinks(uint64_t docId, int pageIndex);
        // Pages are scanned off the UI thread; cancel is polled at page
        // boundaries and periodically inside long pages. When cancelled the
        // returned vector may contain partial hits, so callers must re-check
        // their own cancellation/token before presenting results.
        std::vector<PdfSearchHit> SearchText(
            uint64_t docId,
            std::wstring const& query,
            int maxHits = 500,
            std::atomic_bool const* cancel = nullptr);

        // rotationQuarter: 0=0°, 1=90° CW, 2=180°, 3=270° CW
        PdfRenderedBitmap RenderPage(
            uint64_t docId,
            int pageIndex,
            int targetWidthPx,
            int targetHeightPx,
            int rotationQuarter = 0,
            PaperStyle paper = {});

        ~PdfEngine();

    private:
        PdfEngine() = default;
        bool TryLoadPdfiumLocked();

        struct DocSlot
        {
            std::vector<uint8_t> backingBytes;
            void* handle = nullptr;
            winrt::Windows::Data::Pdf::PdfDocument winrtDoc{ nullptr };
        };

        void CollectBookmarks(void* docHandle, void* parentBookmark, int depth, std::vector<PdfBookmarkItem>& out, int& guardCount);

        struct PageGeometry
        {
            float cropLeft = 0;
            float cropBottom = 0;
            float cropWidth = 0;
            float cropHeight = 0;
            float rotatedWidth = 0;
            float rotatedHeight = 0;
            int intrinsicRotation = 0;
        };
        PageGeometry ReadPageGeometry(void* page);

        mutable std::mutex m_mutex;
        HMODULE m_module = nullptr;
        bool m_loaded = false;
        bool m_pdfiumReady = false;
        PdfBackendPreference m_pref = PdfBackendPreference::Auto;
        PdfBackend m_backend = PdfBackend::None;
        std::wstring m_pdfiumFallbackReason;
        std::wstring m_error;
        uint64_t m_nextId = 1;
        std::unordered_map<uint64_t, std::unique_ptr<DocSlot>> m_docs;

        // Dynamic PDFium function pointers (on-demand component in LocalState,
        // with a packaged fallback for developer builds)
        using FnInitLibrary = void(__cdecl*)();
        using FnDestroyLibrary = void(__cdecl*)();
        using FnLoadMemDocument64 = void*(__cdecl*)(const void*, size_t, const char*);
        using FnCloseDocument = void(__cdecl*)(void*);
        using FnGetPageCount = int(__cdecl*)(void*);
        using FnLoadPage = void*(__cdecl*)(void*, int);
        using FnClosePage = void(__cdecl*)(void*);
        using FnGetPageWidth = double(__cdecl*)(void*);
        using FnGetPageHeight = double(__cdecl*)(void*);
        using FnGetPageSizeByIndexF = int(__cdecl*)(void*, int, struct FsSizeF*);
        using FnBitmapCreateEx = void*(__cdecl*)(int, int, int, void*, int);
        using FnBitmapDestroy = void(__cdecl*)(void*);
        using FnBitmapFillRect = void(__cdecl*)(void*, int, int, int, int, uint32_t);
        using FnRenderPageBitmap = void(__cdecl*)(void*, void*, int, int, int, int, int, int);
        using FnBookmarkGetFirstChild = void*(__cdecl*)(void*, void*);
        using FnBookmarkGetNextSibling = void*(__cdecl*)(void*, void*);
        using FnBookmarkGetTitle = unsigned long(__cdecl*)(void*, void*, unsigned long);
        using FnBookmarkGetDest = void*(__cdecl*)(void*, void*);
        using FnDestGetDestPageIndex = int(__cdecl*)(void*, void*);
        using FnTextLoadPage = void*(__cdecl*)(void*);
        using FnTextClosePage = void(__cdecl*)(void*);
        using FnTextCountChars = int(__cdecl*)(void*);
        using FnTextGetUnicode = unsigned int(__cdecl*)(void*, int);
        using FnTextGetCharBox = int(__cdecl*)(void*, int, double*, double*, double*, double*);
        using FnPageGetRotation = int(__cdecl*)(void*);
        using FnPageGetCropBox = int(__cdecl*)(void*, float*, float*, float*, float*);
        using FnLinkEnumerate = int(__cdecl*)(void*, int*, void**);
        using FnLinkCountQuadPoints = int(__cdecl*)(void*);
        using FnLinkGetQuadPoints = int(__cdecl*)(void*, int, struct FsQuadPointsF*);
        using FnLinkGetAnnotRect = int(__cdecl*)(void*, struct FsRectF*);
        using FnLinkGetDest = void*(__cdecl*)(void*, void*);
        using FnLinkGetAction = void*(__cdecl*)(void*);
        using FnActionGetType = unsigned long(__cdecl*)(void*);
        using FnActionGetDest = void*(__cdecl*)(void*, void*);
        using FnActionGetUriPath = unsigned long(__cdecl*)(void*, void*, void*, unsigned long);

        FnInitLibrary fnInit = nullptr;
        FnDestroyLibrary fnDestroy = nullptr;
        FnLoadMemDocument64 fnLoadMem64 = nullptr;
        FnCloseDocument fnCloseDoc = nullptr;
        FnGetPageCount fnGetPageCount = nullptr;
        FnLoadPage fnLoadPage = nullptr;
        FnClosePage fnClosePage = nullptr;
        FnGetPageWidth fnGetPageWidth = nullptr;
        FnGetPageHeight fnGetPageHeight = nullptr;
        FnGetPageSizeByIndexF fnGetPageSizeByIndexF = nullptr;
        FnBitmapCreateEx fnBitmapCreateEx = nullptr;
        FnBitmapDestroy fnBitmapDestroy = nullptr;
        FnBitmapFillRect fnBitmapFillRect = nullptr;
        FnRenderPageBitmap fnRenderPageBitmap = nullptr;
        FnBookmarkGetFirstChild fnBookmarkFirst = nullptr;
        FnBookmarkGetNextSibling fnBookmarkNext = nullptr;
        FnBookmarkGetTitle fnBookmarkTitle = nullptr;
        FnBookmarkGetDest fnBookmarkDest = nullptr;
        FnDestGetDestPageIndex fnDestPageIndex = nullptr;
        FnTextLoadPage fnTextLoadPage = nullptr;
        FnTextClosePage fnTextClosePage = nullptr;
        FnTextCountChars fnTextCountChars = nullptr;
        FnTextGetUnicode fnTextGetUnicode = nullptr;
        FnTextGetCharBox fnTextGetCharBox = nullptr;
        FnPageGetRotation fnPageGetRotation = nullptr;
        FnPageGetCropBox fnPageGetCropBox = nullptr;
        FnLinkEnumerate fnLinkEnumerate = nullptr;
        FnLinkCountQuadPoints fnLinkCountQuadPoints = nullptr;
        FnLinkGetQuadPoints fnLinkGetQuadPoints = nullptr;
        FnLinkGetAnnotRect fnLinkGetAnnotRect = nullptr;
        FnLinkGetDest fnLinkGetDest = nullptr;
        FnLinkGetAction fnLinkGetAction = nullptr;
        FnActionGetType fnActionGetType = nullptr;
        FnActionGetDest fnActionGetDest = nullptr;
        FnActionGetUriPath fnActionGetUriPath = nullptr;
    };
}
