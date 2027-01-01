#include "pch.h"
#include "PdfEngine.h"
#include "PdfTextSearch.h"
#include "Core/PdfiumComponent.h"

using namespace winrt::Windows::Data::Pdf;
using namespace winrt::Windows::Graphics::Imaging;
using namespace winrt::Windows::Storage;
using namespace winrt::Windows::Storage::Streams;
using namespace winrt::Windows::UI;

namespace asako
{
    struct FsSizeF
    {
        float width;
        float height;
    };

    namespace
    {
        constexpr int kFPDFBitmap_BGRA = 4;
        constexpr int kFPDF_ANNOT = 0x01;
        constexpr int kFPDF_LCD_TEXT = 0x02;
        constexpr const wchar_t* kKeyPdfBackendPref = L"PdfBackendPref";

        PdfRenderedBitmap RotateBgraQuarter(const std::vector<uint8_t>& src, int w, int h, int quarter)
        {
            quarter &= 3;
            PdfRenderedBitmap out{};
            if (quarter == 0)
            {
                out.width = w;
                out.height = h;
                out.bgra = src;
                return out;
            }
            const bool swap = (quarter & 1) != 0;
            out.width = swap ? h : w;
            out.height = swap ? w : h;
            out.bgra.resize(static_cast<size_t>(out.width) * out.height * 4);
            for (int y = 0; y < h; ++y)
            {
                for (int x = 0; x < w; ++x)
                {
                    int dx = x, dy = y;
                    if (quarter == 1) { dx = h - 1 - y; dy = x; }
                    else if (quarter == 2) { dx = w - 1 - x; dy = h - 1 - y; }
                    else if (quarter == 3) { dx = y; dy = w - 1 - x; }
                    const size_t si = (static_cast<size_t>(y) * w + x) * 4;
                    const size_t di = (static_cast<size_t>(dy) * out.width + dx) * 4;
                    std::memcpy(out.bgra.data() + di, src.data() + si, 4);
                }
            }
            return out;
        }
    }

    PdfEngine& PdfEngine::Instance()
    {
        static PdfEngine s_engine;
        s_engine.m_pref = LoadSavedPreference();
        return s_engine;
    }

    PdfBackendPreference PdfEngine::LoadSavedPreference()
    {
        try
        {
            auto values = ApplicationData::Current().LocalSettings().Values();
            if (auto v = values.TryLookup(kKeyPdfBackendPref))
            {
                int i = winrt::unbox_value_or<int>(v, 0);
                if (i >= 0 && i <= 2) return static_cast<PdfBackendPreference>(i);
            }
        }
        catch (...) {}
        return PdfBackendPreference::Auto;
    }

    void PdfEngine::SavePreference(PdfBackendPreference pref)
    {
        try
        {
            ApplicationData::Current().LocalSettings().Values().Insert(
                kKeyPdfBackendPref, winrt::box_value(static_cast<int>(pref)));
        }
        catch (...) {}
    }

    void PdfEngine::SetPreference(PdfBackendPreference pref)
    {
        SavePreference(pref);
        std::lock_guard lock(m_mutex);
        m_pref = pref;
        if (pref == PdfBackendPreference::WinRtPdf)
        {
            m_backend = PdfBackend::WinRtPdf;
            m_loaded = true;
            m_error.clear();
        }
        else if (pref == PdfBackendPreference::Pdfium)
        {
            if (m_pdfiumReady || TryLoadPdfiumLocked())
            {
                m_backend = PdfBackend::Pdfium;
                m_loaded = true;
                m_error.clear();
            }
            else
            {
                m_backend = PdfBackend::None;
                m_loaded = false;
                m_error = m_pdfiumFallbackReason;
            }
        }
        else
        {
            if (m_pdfiumReady || TryLoadPdfiumLocked())
            {
                m_backend = PdfBackend::Pdfium;
            }
            else
            {
                m_backend = PdfBackend::WinRtPdf;
            }
            m_loaded = true;
            m_error.clear();
        }
    }

    PdfBackendPreference PdfEngine::GetPreference() const
    {
        std::lock_guard lock(m_mutex);
        return m_pref;
    }

    PdfEngine::~PdfEngine()
    {
        std::lock_guard lock(m_mutex);
        if (m_pdfiumReady && fnCloseDoc)
        {
            for (auto& [id, slot] : m_docs)
            {
                if (slot && slot->handle) fnCloseDoc(slot->handle);
            }
        }
        m_docs.clear();
        if (m_pdfiumReady && fnDestroy)
        {
            fnDestroy();
        }
        m_pdfiumReady = false;
        m_loaded = false;
        m_backend = PdfBackend::None;
        if (m_module)
        {
            FreeLibrary(m_module);
            m_module = nullptr;
        }
    }

    bool PdfEngine::TryLoadPdfiumLocked()
    {
        if (m_pdfiumReady) return true;
        if (!m_module)
        {
            const std::wstring localDll = PdfiumComponent::DllPath();
            std::wstring localError;
            if (!localDll.empty() &&
                GetFileAttributesW(localDll.c_str()) != INVALID_FILE_ATTRIBUTES)
            {
                m_module = LoadLibraryExW(
                    localDll.c_str(),
                    nullptr,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
                if (!m_module)
                {
                    const DWORD err = GetLastError();
                    localError = L"PDFium 按需组件加载失败 (err=" + std::to_wstring(err) + L")";
                }
            }
            if (!m_module)
            {
                // Kept only as a developer/upgrade fallback; release packages
                // no longer contain pdfium.dll.
                m_module = LoadPackagedLibrary(L"pdfium.dll", 0);
                if (!m_module)
                {
                    const DWORD err = GetLastError();
                    if (!localError.empty())
                    {
                        m_pdfiumFallbackReason = localError;
                    }
                    else if (PdfiumComponent::IsInstalled())
                    {
                        m_pdfiumFallbackReason = L"PDFium 组件已安装但无法加载 (err=" +
                            std::to_wstring(err) + L")";
                    }
                    else
                    {
                        m_pdfiumFallbackReason = L"PDFium 组件未安装（设置 → 组件）";
                    }
                    return false;
                }
            }
        }

        auto loadProc = [this](const char* name) -> FARPROC {
            return GetProcAddress(m_module, name);
        };

        fnInit = reinterpret_cast<FnInitLibrary>(loadProc("FPDF_InitLibrary"));
        fnDestroy = reinterpret_cast<FnDestroyLibrary>(loadProc("FPDF_DestroyLibrary"));
        fnLoadMem64 = reinterpret_cast<FnLoadMemDocument64>(loadProc("FPDF_LoadMemDocument64"));
        fnCloseDoc = reinterpret_cast<FnCloseDocument>(loadProc("FPDF_CloseDocument"));
        fnGetPageCount = reinterpret_cast<FnGetPageCount>(loadProc("FPDF_GetPageCount"));
        fnLoadPage = reinterpret_cast<FnLoadPage>(loadProc("FPDF_LoadPage"));
        fnClosePage = reinterpret_cast<FnClosePage>(loadProc("FPDF_ClosePage"));
        fnGetPageWidth = reinterpret_cast<FnGetPageWidth>(loadProc("FPDF_GetPageWidth"));
        fnGetPageHeight = reinterpret_cast<FnGetPageHeight>(loadProc("FPDF_GetPageHeight"));
        fnGetPageSizeByIndexF = reinterpret_cast<FnGetPageSizeByIndexF>(loadProc("FPDF_GetPageSizeByIndexF"));
        fnBitmapCreateEx = reinterpret_cast<FnBitmapCreateEx>(loadProc("FPDFBitmap_CreateEx"));
        fnBitmapDestroy = reinterpret_cast<FnBitmapDestroy>(loadProc("FPDFBitmap_Destroy"));
        fnBitmapFillRect = reinterpret_cast<FnBitmapFillRect>(loadProc("FPDFBitmap_FillRect"));
        fnRenderPageBitmap = reinterpret_cast<FnRenderPageBitmap>(loadProc("FPDF_RenderPageBitmap"));

        fnBookmarkFirst = reinterpret_cast<FnBookmarkGetFirstChild>(loadProc("FPDFBookmark_GetFirstChild"));
        fnBookmarkNext = reinterpret_cast<FnBookmarkGetNextSibling>(loadProc("FPDFBookmark_GetNextSibling"));
        fnBookmarkTitle = reinterpret_cast<FnBookmarkGetTitle>(loadProc("FPDFBookmark_GetTitle"));
        fnBookmarkDest = reinterpret_cast<FnBookmarkGetDest>(loadProc("FPDFBookmark_GetDest"));
        fnDestPageIndex = reinterpret_cast<FnDestGetDestPageIndex>(loadProc("FPDFDest_GetDestPageIndex"));
        fnTextLoadPage = reinterpret_cast<FnTextLoadPage>(loadProc("FPDFText_LoadPage"));
        fnTextClosePage = reinterpret_cast<FnTextClosePage>(loadProc("FPDFText_ClosePage"));
        fnTextCountChars = reinterpret_cast<FnTextCountChars>(loadProc("FPDFText_CountChars"));
        fnTextGetUnicode = reinterpret_cast<FnTextGetUnicode>(loadProc("FPDFText_GetUnicode"));
        fnTextGetCharBox = reinterpret_cast<FnTextGetCharBox>(loadProc("FPDFText_GetCharBox"));

        if (!fnInit || !fnDestroy || !fnLoadMem64 || !fnCloseDoc || !fnGetPageCount ||
            !fnLoadPage || !fnClosePage || !fnBitmapCreateEx || !fnBitmapDestroy ||
            !fnBitmapFillRect || !fnRenderPageBitmap)
        {
            m_pdfiumFallbackReason = L"pdfium.dll 导出符号不完整";
            FreeLibrary(m_module);
            m_module = nullptr;
            return false;
        }

        fnInit();
        m_pdfiumReady = true;
        m_pdfiumFallbackReason.clear();
        return true;
    }

    bool PdfEngine::EnsureLoaded()
    {
        std::lock_guard lock(m_mutex);
        if (m_pref == PdfBackendPreference::WinRtPdf)
        {
            m_backend = PdfBackend::WinRtPdf;
            m_loaded = true;
            m_error.clear();
            return true;
        }
        if (m_pref == PdfBackendPreference::Pdfium)
        {
            if (TryLoadPdfiumLocked())
            {
                m_backend = PdfBackend::Pdfium;
                m_loaded = true;
                m_error.clear();
                return true;
            }
            m_backend = PdfBackend::None;
            m_loaded = false;
            m_error = m_pdfiumFallbackReason;
            return false;
        }

        // Auto mode
        if (TryLoadPdfiumLocked())
        {
            m_backend = PdfBackend::Pdfium;
        }
        else
        {
            m_backend = PdfBackend::WinRtPdf;
        }
        m_loaded = true;
        m_error.clear();
        return true;
    }

    PdfBackend PdfEngine::ActiveBackend() const
    {
        std::lock_guard lock(m_mutex);
        return m_backend;
    }

    PdfBackend PdfEngine::GetDocumentBackend(uint64_t docId) const
    {
        std::lock_guard lock(m_mutex);
        auto it = m_docs.find(docId);
        if (it == m_docs.end()) return m_backend;
        return it->second->handle ? PdfBackend::Pdfium : PdfBackend::WinRtPdf;
    }

    bool PdfEngine::HasOpenPdfiumDocuments() const
    {
        std::lock_guard lock(m_mutex);
        for (auto const& [id, slot] : m_docs)
        {
            (void)id;
            if (slot && slot->handle) return true;
        }
        return false;
    }

    void PdfEngine::UnloadPdfiumForComponentRemoval()
    {
        std::lock_guard lock(m_mutex);
        const bool hadPdfiumDocs = [&]()
        {
            for (auto const& [id, slot] : m_docs)
            {
                (void)id;
                if (slot && slot->handle) return true;
            }
            return false;
        }();
        if (hadPdfiumDocs) return;
        if (m_pdfiumReady && fnDestroy) fnDestroy();
        m_pdfiumReady = false;
        if (m_module)
        {
            FreeLibrary(m_module);
            m_module = nullptr;
        }
        m_pdfiumFallbackReason = L"PDFium 组件未安装（设置 → 组件）";
        if (m_pref == PdfBackendPreference::Pdfium)
        {
            m_backend = PdfBackend::None;
            m_loaded = false;
            m_error = m_pdfiumFallbackReason;
        }
        else
        {
            m_backend = PdfBackend::WinRtPdf;
            m_loaded = true;
            m_error.clear();
        }
    }

    winrt::hstring PdfEngine::BackendLabel() const
    {
        std::lock_guard lock(m_mutex);
        switch (m_backend)
        {
        case PdfBackend::Pdfium: return L"PDFium";
        case PdfBackend::WinRtPdf: return L"Windows.Data.Pdf";
        default: return L"未加载";
        }
    }

    winrt::hstring PdfEngine::DocumentBackendLabel(uint64_t docId) const
    {
        auto b = GetDocumentBackend(docId);
        if (b == PdfBackend::Pdfium) return L"PDFium";
        if (b == PdfBackend::WinRtPdf) return L"Windows.Data.Pdf (系统原生)";
        return L"未知";
    }

    winrt::hstring PdfEngine::StatusText() const
    {
        std::lock_guard lock(m_mutex);
        if (m_backend == PdfBackend::Pdfium)
            return L"PDFium 已就绪（按需组件）";
        if (m_backend == PdfBackend::WinRtPdf)
        {
            if (m_pref == PdfBackendPreference::WinRtPdf)
                return L"Windows.Data.Pdf.PdfDocument（用户手动选择系统原生后端）";
            return winrt::hstring(L"已自动回退至 Windows.Data.Pdf.PdfDocument（" + m_pdfiumFallbackReason + L"）");
        }
        if (!m_error.empty())
            return winrt::hstring(m_error);
        return L"尚未加载（主后端 PDFium，不可用时自动回退 Windows.Data.Pdf）";
    }

    uint64_t PdfEngine::OpenFromMemory(std::vector<uint8_t>&& bytes, const std::string& password)
    {
        if (!EnsureLoaded() || bytes.empty()) return 0;

        PdfBackend activeBackend;
        {
            std::lock_guard lock(m_mutex);
            activeBackend = m_backend;
        }

        if (activeBackend == PdfBackend::Pdfium)
        {
            std::lock_guard lock(m_mutex);
            auto slot = std::make_unique<DocSlot>();
            slot->backingBytes = std::move(bytes);
            slot->handle = fnLoadMem64(
                slot->backingBytes.data(),
                slot->backingBytes.size(),
                password.empty() ? nullptr : password.c_str());

            if (!slot->handle) return 0;
            uint64_t id = m_nextId++;
            m_docs.emplace(id, std::move(slot));
            return id;
        }

        // WinRtPdf backend (called off UI thread)
        try
        {
            InMemoryRandomAccessStream stream;
            DataWriter writer(stream);
            writer.WriteBytes(winrt::array_view<const uint8_t>(bytes));
            writer.StoreAsync().get();
            writer.FlushAsync().get();
            writer.DetachStream();
            stream.Seek(0);

            PdfDocument doc = password.empty()
                ? PdfDocument::LoadFromStreamAsync(stream).get()
                : PdfDocument::LoadFromStreamAsync(stream, winrt::to_hstring(password)).get();
            if (!doc) return 0;

            std::lock_guard lock(m_mutex);
            auto slot = std::make_unique<DocSlot>();
            slot->winrtDoc = std::move(doc);
            uint64_t id = m_nextId++;
            m_docs.emplace(id, std::move(slot));
            return id;
        }
        catch (winrt::hresult_error const& ex)
        {
            std::lock_guard lock(m_mutex);
            m_error = L"Windows.Data.Pdf 打开失败：" + std::wstring(ex.message());
            return 0;
        }
        catch (...)
        {
            return 0;
        }
    }

    void PdfEngine::CloseDocument(uint64_t docId)
    {
        std::lock_guard lock(m_mutex);
        auto it = m_docs.find(docId);
        if (it == m_docs.end()) return;
        if (it->second && it->second->handle && fnCloseDoc)
        {
            fnCloseDoc(it->second->handle);
        }
        m_docs.erase(it);
    }

    int PdfEngine::GetPageCount(uint64_t docId)
    {
        std::lock_guard lock(m_mutex);
        auto it = m_docs.find(docId);
        if (it == m_docs.end()) return 0;
        if (it->second->handle && fnGetPageCount)
            return fnGetPageCount(it->second->handle);
        if (it->second->winrtDoc)
            return static_cast<int>(it->second->winrtDoc.PageCount());
        return 0;
    }

    PdfPageSize PdfEngine::GetPageSize(uint64_t docId, int pageIndex)
    {
        PdfPageSize sz{};
        PdfDocument winrtDoc{ nullptr };
        {
            std::lock_guard lock(m_mutex);
            auto it = m_docs.find(docId);
            if (it == m_docs.end()) return sz;

            if (it->second->handle)
            {
                if (fnGetPageSizeByIndexF)
                {
                    FsSizeF raw{};
                    if (fnGetPageSizeByIndexF(it->second->handle, pageIndex, &raw) && raw.width > 0 && raw.height > 0)
                    {
                        sz.widthPt = raw.width;
                        sz.heightPt = raw.height;
                        return sz;
                    }
                }
                void* page = fnLoadPage(it->second->handle, pageIndex);
                if (page)
                {
                    if (fnGetPageWidth) sz.widthPt = static_cast<float>(fnGetPageWidth(page));
                    if (fnGetPageHeight) sz.heightPt = static_cast<float>(fnGetPageHeight(page));
                    fnClosePage(page);
                }
                return sz;
            }
            winrtDoc = it->second->winrtDoc;
        }

        if (winrtDoc)
        {
            try
            {
                auto page = winrtDoc.GetPage(static_cast<uint32_t>(pageIndex));
                auto dims = page.Size();
                sz.widthPt = dims.Width * 0.75f;
                sz.heightPt = dims.Height * 0.75f;
            }
            catch (...) {}
        }
        return sz;
    }

    void PdfEngine::CollectBookmarks(void* docHandle, void* parentBookmark, int depth, std::vector<PdfBookmarkItem>& out, int& guardCount)
    {
        if (!fnBookmarkFirst || !fnBookmarkNext || !fnBookmarkTitle || depth > 8) return;
        void* bm = fnBookmarkFirst(docHandle, parentBookmark);
        while (bm && guardCount < 2000)
        {
            ++guardCount;
            PdfBookmarkItem item{};
            item.depth = depth;

            unsigned long byteLen = fnBookmarkTitle(bm, nullptr, 0);
            if (byteLen >= 2)
            {
                std::vector<uint8_t> buf(byteLen);
                fnBookmarkTitle(bm, buf.data(), byteLen);
                size_t chars = byteLen / 2;
                if (chars > 0 && reinterpret_cast<wchar_t*>(buf.data())[chars - 1] == L'\0')
                    --chars;
                item.title.assign(reinterpret_cast<const wchar_t*>(buf.data()), chars);
            }
            if (fnBookmarkDest && fnDestPageIndex)
            {
                void* dest = fnBookmarkDest(docHandle, bm);
                if (dest) item.pageIndex = fnDestPageIndex(docHandle, dest);
            }
            if (!item.title.empty()) out.push_back(std::move(item));

            CollectBookmarks(docHandle, bm, depth + 1, out, guardCount);
            bm = fnBookmarkNext(docHandle, bm);
        }
    }

    std::vector<PdfBookmarkItem> PdfEngine::GetBookmarks(uint64_t docId)
    {
        std::lock_guard lock(m_mutex);
        std::vector<PdfBookmarkItem> result;
        auto it = m_docs.find(docId);
        if (it == m_docs.end() || !it->second->handle) return result;
        int guard = 0;
        CollectBookmarks(it->second->handle, nullptr, 0, result, guard);
        return result;
    }

    PdfTextPage PdfEngine::GetPageText(uint64_t docId, int pageIndex)
    {
        PdfTextPage result{};
        result.pageIndex = pageIndex;
        std::lock_guard lock(m_mutex);
        auto it = m_docs.find(docId);
        if (it == m_docs.end() || !it->second->handle) return result;
        if (!fnTextLoadPage || !fnTextGetUnicode || !fnTextGetCharBox || !fnTextCountChars) return result;

        void* page = fnLoadPage(it->second->handle, pageIndex);
        if (!page) return result;
        result.widthPt = static_cast<float>(fnGetPageWidth ? fnGetPageWidth(page) : 0.0);
        result.heightPt = static_cast<float>(fnGetPageHeight ? fnGetPageHeight(page) : 0.0);
        void* textPage = fnTextLoadPage(page);
        if (textPage)
        {
            int count = fnTextCountChars(textPage);
            if (count > 0)
            {
                result.chars.reserve(static_cast<size_t>(count));
                for (int i = 0; i < count; ++i)
                {
                    unsigned int cp = fnTextGetUnicode(textPage, i);
                    double left = 0, right = 0, bottom = 0, top = 0;
                    // PDFium order is (left, right, bottom, top), not
                    // (left, bottom, right, top).
                    fnTextGetCharBox(textPage, i, &left, &right, &bottom, &top);
                    PdfTextChar ch{};
                    ch.codepoint = cp;
                    ch.left = left;
                    ch.bottom = bottom;
                    ch.right = right;
                    ch.top = top;
                    result.chars.push_back(ch);
                }
            }
            fnTextClosePage(textPage);
        }
        fnClosePage(page);
        return result;
    }

    std::vector<PdfSearchHit> PdfEngine::SearchText(
        uint64_t docId, std::wstring const& query, int maxHits, std::atomic_bool const* cancel)
    {
        std::vector<PdfSearchHit> hits;
        if (query.empty() || maxHits <= 0) return hits;
        auto isCancelled = [cancel]()
        {
            return cancel && cancel->load(std::memory_order_relaxed);
        };
        if (isCancelled()) return hits;
        const auto q = pdftext::NormalizeQuery(query);
        if (q.empty()) return hits;

        int pageCount = GetPageCount(docId);
        for (int pageIndex = 0; pageIndex < pageCount && static_cast<int>(hits.size()) < maxHits; ++pageIndex)
        {
            if (isCancelled()) break;
            PdfTextPage pageText = GetPageText(docId, pageIndex);
            if (isCancelled()) break;
            if (!pdftext::ScanPage(pageText.chars, q, pageIndex, maxHits, hits, isCancelled))
            {
                break;
            }
        }
        return hits;
    }

    PdfRenderedBitmap PdfEngine::RenderPage(
        uint64_t docId,
        int pageIndex,
        int targetWidthPx,
        int targetHeightPx,
        int rotationQuarter,
        PaperStyle paper)
    {
        PdfRenderedBitmap out{};
        if (targetWidthPx <= 0 || targetHeightPx <= 0) return out;

        targetWidthPx = std::min(targetWidthPx, 4096);
        targetHeightPx = std::min(targetHeightPx, 4096);

        PdfDocument winrtDoc{ nullptr };
        {
            std::lock_guard lock(m_mutex);
            auto it = m_docs.find(docId);
            if (it == m_docs.end()) return out;

            if (it->second->handle)
            {
                void* page = fnLoadPage(it->second->handle, pageIndex);
                if (!page) return out;

                const int stride = targetWidthPx * 4;
                out.width = targetWidthPx;
                out.height = targetHeightPx;
                out.bgra.resize(static_cast<size_t>(stride) * targetHeightPx, 0xFF);

                void* bmp = fnBitmapCreateEx(targetWidthPx, targetHeightPx, kFPDFBitmap_BGRA, out.bgra.data(), stride);
                if (bmp)
                {
                    fnBitmapFillRect(bmp, 0, 0, targetWidthPx, targetHeightPx, 0xFFFFFFFFu);
                    fnRenderPageBitmap(
                        bmp,
                        page,
                        0,
                        0,
                        targetWidthPx,
                        targetHeightPx,
                        rotationQuarter & 3,
                        kFPDF_ANNOT | kFPDF_LCD_TEXT);
                    fnBitmapDestroy(bmp);
                    ApplyPaperMap(out.bgra, out.width, out.height, paper);
                }
                else
                {
                    out = {};
                }
                fnClosePage(page);
                return out;
            }
            winrtDoc = it->second->winrtDoc;
        }

        if (!winrtDoc) return out;
        try
        {
            auto page = winrtDoc.GetPage(static_cast<uint32_t>(pageIndex));
            const bool swap = (rotationQuarter & 1) != 0;
            const uint32_t renderW = static_cast<uint32_t>(swap ? targetHeightPx : targetWidthPx);
            const uint32_t renderH = static_cast<uint32_t>(swap ? targetWidthPx : targetHeightPx);

            PdfPageRenderOptions opts;
            opts.DestinationWidth(renderW);
            opts.DestinationHeight(renderH);
            opts.BackgroundColor(Colors::White());

            InMemoryRandomAccessStream stream;
            page.RenderToStreamAsync(stream, opts).get();
            stream.Seek(0);

            auto decoder = BitmapDecoder::CreateAsync(stream).get();
            auto pixelProvider = decoder.GetPixelDataAsync(
                BitmapPixelFormat::Bgra8,
                BitmapAlphaMode::Premultiplied,
                BitmapTransform(),
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::DoNotColorManage).get();
            auto rawPixels = pixelProvider.DetachPixelData();
            int actualW = static_cast<int>(decoder.PixelWidth());
            int actualH = static_cast<int>(decoder.PixelHeight());

            std::vector<uint8_t> pixels(rawPixels.begin(), rawPixels.end());
            ApplyPaperMap(pixels, actualW, actualH, paper);
            out = RotateBgraQuarter(pixels, actualW, actualH, rotationQuarter);
        }
        catch (...)
        {
            out = {};
        }
        return out;
    }
}
