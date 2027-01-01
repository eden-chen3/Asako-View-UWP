#pragma once

#include "MainPage.g.h"
#include "Core/ThemeManager.h"
#include "Core/FontManager.h"
#include "Core/DocumentTypes.h"
#include "Core/TextEncoding.h"
#include "Core/PdfEngine.h"
#include "Core/ImageBackground.h"
#include "Core/WebFullscreen.h"
#include "Core/EbookDocument.h"
#include "Core/PluginViewControls.h"
#include "Core/PluginTabStyle.h"
#include <atomic>
#include <winrt/Windows.Storage.Streams.h>

namespace winrt::Asako_View_UWP::implementation
{
    enum class TabKind
    {
        Home,
        Pdf,
        Image,
        Text,
        Word,
        Workbook,
        Ebook,
        Hex,
        Unsupported,
        PluginView,
    };

    struct RecentEntry
    {
        std::wstring token;
        std::wstring name;
        std::wstring path;
        std::wstring kindLabel;
    };

    struct ImagePsdLayerInfo
    {
        uint32_t id = 0;
        std::wstring name;
        bool visible = true;
        bool groupStart = false;
        bool groupEnd = false;
        bool adjustment = false;
        uint32_t depth = 0;
        std::wstring blend;
    };

    struct EbookSearchHit
    {
        int chapterIndex = 0;
        size_t offset = 0;
        std::wstring chapterTitle;
        std::wstring snippet;
    };

    struct PdfAnnotRect
    {
        double x = 0.0;
        double y = 0.0;
        double width = 0.0;
        double height = 0.0;
    };

    struct PdfAnnotationData
    {
        uint64_t id = 0;
        int page = 0;
        int color = 0; // 0=Amber, 1=Sage, 2=Sky, 3=Rose
        bool customColor = false; // 1.9.0 Color::Custom([r,g,b])
        uint32_t customRgb = 0;   // 0xRRGGBB, used when customColor is true
        int kind = 0;  // 0=Highlight, 1=Underline, 2=Strikeout, 3=Ink, 4=Note
        std::vector<PdfAnnotRect> rects;
        std::vector<std::vector<std::pair<double, double>>> strokes; // normalized [0,1] on unrotated page, y down
        double inkWidth = 2.4; // PDF points
        double noteX = 0.0;
        double noteY = 0.0;
        std::wstring noteText;
        std::wstring excerpt;
    };

    struct HtmlPreviewCopyState
    {
        uint32_t files = 0;
        uint64_t bytes = 0;
        bool truncated = false;
    };

    // 1.13 native ebook highlight / note. Anchored to the rendered text block
    // ordinal and the UTF-16 offsets reported by the RichTextBlock selection,
    // which stay stable across font scale and paper changes because the
    // rendered character layout of a chapter is unchanged by them.
    struct EbookAnnotation
    {
        uint64_t id = 0;
        int chapterIndex = 0;
        int blockIndex = 0;
        int start = 0;
        int length = 0;
        int color = 0; // 0=Amber, 1=Sage, 2=Sky, 3=Rose
        std::wstring text; // selected text, for the annotation list
        std::wstring note;
    };

    // One page of a plugin-supplied gallery. Local pages carry a Windows path;
    // remote pages carry an HTTPS URL and a merged request-header JSON object.
    // Tokens/cookies in `headers` stay in memory and are never shown in the UI.
    struct GalleryPage
    {
        std::wstring localPath;
        std::string url;
        std::string headers;
    };

    struct TabSession
    {
        uint64_t id = 0;
        TabKind kind = TabKind::Home;
        std::wstring title;
        std::wstring glyph; // tab glyph, reused by the vertical tab strip
        std::wstring path;
        Windows::Storage::StorageFile file{ nullptr };
        Microsoft::UI::Xaml::Controls::TabViewItem tabItem{ nullptr };
        Windows::UI::Xaml::FrameworkElement view{ nullptr };

        // PDF state
        uint64_t pdfDocId = 0;
        int pdfPageIndex = 0;
        int pdfPageCount = 0;
        // 0 = fit window, 1 = fit width, 2 = actual size, -1 = manual zoom.
        int pdfZoomMode = 0;
        double pdfZoom = 1.0;
        int pdfRotation = 0;
        bool pdfDoublePage = false;
        asako::PaperStyle readingPaper;
        uint64_t pdfRenderSeq = 0;
        double pdfLastRenderedZoom = 0.0;
        double pdfLastViewW = 0.0;
        double pdfLastViewH = 0.0;
        bool pdfTextExporting = false;
        bool pdfImageExporting = false;
        bool pdfBatchExporting = false;
        bool pdfBatchCancelRequested = false;
        Windows::UI::Xaml::Controls::Image pdfImageLeft{ nullptr };
        Windows::UI::Xaml::Controls::Image pdfImageRight{ nullptr };
        Windows::UI::Xaml::Controls::Border pdfFrameRight{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock pdfZoomText{ nullptr };
        Windows::UI::Xaml::Controls::ScrollViewer pdfScroller{ nullptr };
        Windows::UI::Xaml::Controls::Canvas pdfOverlayLeft{ nullptr };
        Windows::UI::Xaml::Controls::Canvas pdfOverlayRight{ nullptr };
        Windows::UI::Xaml::Controls::TextBox pdfSearchBox{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock pdfSearchStatusText{ nullptr };
        std::unordered_map<int, asako::PdfTextPage> pdfTextCache;
        std::unordered_map<int, std::vector<asako::PdfPageLink>> pdfLinkCache;
        bool pdfLinkPress = false;
        int pdfLinkPressPage = -1;
        int pdfLinkPressIndex = -1;
        int pdfLinkPressAnchorChar = -1;
        double pdfLinkPressX = 0.0;
        double pdfLinkPressY = 0.0;
        int pdfHoverPage = -1;
        int pdfHoverLink = -1;
        std::vector<int> pdfHistoryBack;
        std::vector<int> pdfHistoryForward;
        std::wstring pdfSearchQuery;
        std::vector<asako::PdfSearchHit> pdfSearchHits;
        int pdfSearchHitIndex = -1;
        uint64_t pdfSearchToken = 0;
        std::shared_ptr<std::atomic_bool> pdfSearchCancel;
        int pdfSelPage = -1;
        int pdfSelStart = -1;
        int pdfSelEnd = -1;
        int pdfSelAnchor = -1;
        bool pdfSelDragging = false;
        bool pdfAnnotLoaded = false;
        std::vector<PdfAnnotationData> pdfAnnotations;
        int pdfAnnotColor = 0;
        bool pdfInkMode = false;
        double pdfInkWidth = 2.4;
        int pdfInkDraftPage = -1;
        std::vector<std::pair<double, double>> pdfInkDraft;
        Windows::UI::Xaml::Controls::TextBlock pdfInkBtnLabel{ nullptr };

        // Image state
        // -1 = transient manual zoom, 0 = fit window, 1 = fit width, 2 = actual size.
        int imgZoomMode = 0;
        double imgZoom = 1.0;
        double imgRotationAngle = 0.0;
        bool imgFlipH = false;
        bool imgFlipV = false;
        asako::ImageBackgroundChoice imgBackground = asako::ImageBackgroundChoice::Transparent;
        std::wstring imgBackgroundPaperId;
        std::vector<Windows::Storage::StorageFile> imgFolderFiles;
        int imgFolderIndex = -1;
        uint32_t imgPixelW = 0;
        uint32_t imgPixelH = 0;
        uint64_t imgFileSize = 0;
        Windows::UI::Xaml::Controls::Image imgControl{ nullptr };
        Windows::UI::Xaml::Controls::Canvas imgCanvasBg{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock imgInfoText{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock imgZoomText{ nullptr };
        Windows::UI::Xaml::Controls::ScrollViewer imgScroller{ nullptr };
        bool imgSvgSourceMode = false;
        std::wstring imgSvgSourcePath;
        std::wstring imgSvgSourceText;
        uint64_t imgSvgSourceToken = 0;
        Windows::UI::Xaml::Controls::ScrollViewer imgSvgSourcePanel{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock imgSvgSourceView{ nullptr };
        Windows::UI::Xaml::Controls::Button imgSvgSourceButton{ nullptr };
        double imgSvgPreviewHorizontalOffset = 0.0;
        double imgSvgPreviewVerticalOffset = 0.0;
        // 1.13 double-click inspection: the return point belongs to this
        // viewing only and never writes the zoom policy.
        bool imgInspectHasReturn = false;
        int imgInspectReturnMode = 0;
        double imgInspectReturnZoom = 1.0;
        double imgInspectReturnHorizontalOffset = 0.0;
        double imgInspectReturnVerticalOffset = 0.0;
        // 1.13 in-canvas first/last boundary capsule (never a global toast).
        uint64_t imgBoundaryHintToken = 0;
        Windows::UI::Xaml::Controls::Border imgBoundaryHint{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock imgBoundaryHintText{ nullptr };
        Windows::UI::Xaml::Controls::Slider imgFolderSlider{ nullptr };
        Windows::UI::Xaml::Controls::ToolTip imgFolderHoverTip{ nullptr };
        Windows::UI::Xaml::Controls::Image imgFolderHoverImage{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock imgFolderHoverText{ nullptr };
        uint64_t imgHoverThumbToken = 0;
        std::wstring imgDecodeLabel;
        bool imgFilmstripVisible = false;
        bool imgFilmstripInitialized = false;
        Windows::UI::Xaml::Controls::Border imgFilmstripPanel{ nullptr };
        Windows::UI::Xaml::Controls::ScrollViewer imgFilmstripScroller{ nullptr };
        std::vector<Windows::UI::Xaml::Controls::Button> imgFilmstripButtons;
        std::vector<Windows::UI::Xaml::Controls::Image> imgFilmstripImages;
        std::vector<uint8_t> imgFilmstripThumbState;
        uint64_t imgFilmstripToken = 0;
        std::vector<ImagePsdLayerInfo> imgPsdLayers;
        std::unordered_map<uint32_t, bool> imgPsdVisibility;
        bool imgPsdLayersAvailable = false;
        bool imgPsdApproximate = false;
        uint64_t imgPsdProbeToken = 0;
        uint64_t imgPsdRenderToken = 0;
        Windows::UI::Xaml::Controls::Button imgPsdLayersButton{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock imgPsdStatusText{ nullptr };
        Windows::UI::Xaml::Controls::Flyout imgPsdLayerFlyout{ nullptr };
        bool imgEditing = false;
        bool imgEditDirty = false;
        bool imgEditExporting = false;
        bool imgEditReady = false;
        bool imgPendingExport = false;
        bool imgPendingExit = false;
        uint64_t imgEditToken = 0;
        std::wstring imgEditOpsJson = L"[]";
        std::wstring imgEditPreviewName;
        Microsoft::UI::Xaml::Controls::WebView2 imgEditWebView{ nullptr };
        Windows::UI::Xaml::Controls::Border imgEditHostContainer{ nullptr };
        Windows::UI::Xaml::Media::ImageSource imgViewerSource{ nullptr };
        std::wstring imgViewerInfo;
        // Plugin open_gallery viewer (reuses the image tab shell)
        bool imgIsGallery = false;
        std::vector<GalleryPage> imgGalleryPages;
        int imgGalleryIndex = -1;
        uint64_t imgGalleryLoadSeq = 0;
        std::string imgGalleryProxy;
        std::wstring imgGalleryId;
        std::wstring imgGalleryPluginId;
        int imgGalleryNotified = -1;

        // Text / Markdown state
        std::vector<uint8_t> rawBytes;
        asako::TextEncodingId encoding = asako::TextEncodingId::Utf8;
        asako::LineEnding lineEnding = asako::LineEnding::LF;
        std::wstring textContent;
        bool isMarkdown = false;
        bool isCode = false;
        bool isDelimited = false; // CSV/TSV text tab: table grid is the default view
        bool isSourceMode = false;
        bool isDirty = false;
        bool textWebMode = false;
        bool markdownFormatFolded = false;
        bool markdownFormatFoldInitialized = false;
        Windows::UI::Xaml::Controls::Border textHostContainer{ nullptr };
        Windows::UI::Xaml::Controls::TextBox textEditorBox{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock textEncodingText{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock textEolText{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock textLineColText{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock textCountText{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock textModeBtnLabel{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock textPaperBtnLabel{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock textDirtyText{ nullptr };
        Windows::UI::Xaml::Controls::Border markdownFormatBar{ nullptr };
        Windows::UI::Xaml::Controls::Button markdownFormatToggleButton{ nullptr };
        Windows::UI::Xaml::Controls::Button markdownFormatCollapseButton{ nullptr };
        Windows::UI::Xaml::Controls::Border textFindBar{ nullptr };
        Windows::UI::Xaml::Controls::TextBox textSearchBox{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock textSearchStatusText{ nullptr };
        std::wstring textSearchQuery;
        std::vector<int> textSearchHits;
        int textSearchHitIndex = -1;
        std::wstring pluginSelectionCache;
        Microsoft::UI::Xaml::Controls::WebView2 textWebView{ nullptr };
        uint64_t textWebPaperRevision = 0;
        bool textWebPaperWarned = false;
        bool textWebEscapeWired = false;
        // 1.13 immersive fullscreen: bars the host hides and reveals on hover.
        std::vector<Windows::UI::Xaml::UIElement> immersiveTopBars;
        std::vector<Windows::UI::Xaml::UIElement> immersiveBottomBars;
        // Set while the host hides these bars, so restoring never overrides a
        // visibility the view itself manages.
        bool hostHidTopBars = false;
        bool hostHidBottomBars = false;
        Microsoft::UI::Xaml::Controls::WebView2 tableWebView{ nullptr };
        uint64_t tableEditorToken = 0;
        bool tableEditorReady = false;
        bool tablePendingSave = false;
        bool tablePendingSaveAs = false;
        std::wstring tablePendingAction;
        Windows::Storage::StorageFolder htmlResourceFolder{ nullptr };

        // Word / Workbook / Ebook structured JSON state (decoded via Rust FFI)
        std::wstring docJsonWide;
        bool officeEditing = false;
        bool officeDirty = false;
        bool officeSigned = false;
        uint64_t officeBaseHash = 0;
        uint64_t officeBaseSize = 0;
        std::wstring officeRawText;
        Windows::UI::Xaml::Controls::TextBox officeEditBox{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock officeDirtyText{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock officePaperBtnLabel{ nullptr };
        int sheetIndex = 0;
        int ebookChapterIndex = 0;
        std::vector<uint8_t> ebookBytes;
        std::shared_ptr<const std::vector<asako::EbookChapter>> ebookChapters;
        std::wstring ebookSearchQuery;
        std::vector<EbookSearchHit> ebookSearchHits;
        int ebookSearchHitIndex = -1;
        uint64_t ebookSearchToken = 0;
        std::shared_ptr<std::atomic_bool> ebookSearchCancel;
        bool ebookSuppressTocChange = false;
        Windows::UI::Xaml::Controls::TextBox ebookSearchBox{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock ebookSearchStatusText{ nullptr };
        Windows::UI::Xaml::Controls::ComboBox ebookTocBox{ nullptr };
        Windows::UI::Xaml::Controls::Button ebookHitsListBtn{ nullptr };
        Windows::UI::Xaml::Controls::Border docHostContainer{ nullptr };
        // 1.13 ebook bottom bar: estimated pages, jump boxes, zoom and fold.
        std::vector<uint32_t> ebookPagesBefore;
        uint32_t ebookTotalPages = 0;
        double ebookZoom = 1.0;
        // 1.14 reading HUD: PDF and e-book bars float over the content. Pin
        // preferences persist per reader kind; folding is per tab.
        bool bottomBarNear = false;
        bool bottomBarFolded = false;
        bool bottomBarFoldInitialized = false;
        bool bottomBarPageHeld = false;
        bool bottomBarMenuHeld = false;
        bool bottomBarPulsing = false;
        uint64_t bottomBarPulseToken = 0;
        int bottomBarPulsePageKey = -1;
        Windows::UI::Xaml::Controls::Border readingBottomBar{ nullptr };
        Windows::UI::Xaml::Controls::Button bottomPageButton{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock bottomPageInfoText{ nullptr };
        Windows::UI::Xaml::Controls::TextBox bottomPageInput{ nullptr };
        Windows::UI::Xaml::Controls::Button bottomBarLockButton{ nullptr };
        Windows::UI::Xaml::Controls::Button bottomBarFoldButton{ nullptr };
        Windows::UI::Xaml::Controls::Button bottomBarExpandHandle{ nullptr };
        Windows::UI::Xaml::Controls::Button topPagePrevButton{ nullptr };
        Windows::UI::Xaml::Controls::Button topPageButton{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock topPageText{ nullptr };
        Windows::UI::Xaml::Controls::TextBox topPageInput{ nullptr };
        Windows::UI::Xaml::Controls::Button topPageNextButton{ nullptr };
        Windows::UI::Xaml::Controls::Button topBarFoldButton{ nullptr };
        Windows::UI::Xaml::Controls::ScrollViewer ebookScroller{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock ebookZoomText{ nullptr };
        Windows::UI::Xaml::Controls::Border ebookJumpHost{ nullptr };
        Windows::UI::Xaml::Controls::TextBox ebookJumpInput{ nullptr };
        // 1.13 native ebook annotations (highlight + note), stored per book.
        std::vector<EbookAnnotation> ebookAnnotations;
        std::vector<std::vector<EbookAnnotation>> ebookUndoStack;
        std::vector<std::vector<EbookAnnotation>> ebookRedoStack;
        uint64_t ebookNextAnnotationId = 1;
        bool ebookAnnotationsLoaded = false;
        std::vector<Windows::UI::Xaml::Controls::RichTextBlock> ebookTextBlocks;
        int ebookSelBlock = -1;
        int ebookSelStart = 0;
        int ebookSelLength = 0;
        std::wstring ebookSelText;

        // Read-only hex viewer state
        uint64_t hexFileSize = 0;
        uint64_t hexOffset = 0;
        uint64_t hexPageIndex = 0;
        uint64_t hexPageCount = 0;
        uint64_t hexLoadSeq = 0;
        uint64_t hexPendingFocus = UINT64_MAX;
        double hexLineHeight = 0.0;
        Windows::UI::Xaml::Controls::ScrollViewer hexScroller{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock hexContentText{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock hexInfoText{ nullptr };
        Windows::UI::Xaml::Controls::TextBox hexJumpBox{ nullptr };

        // Full-screen plugin view tab (manifest [[views]] location = "tab", the
        // upstream default). Sidebar plugin views stay in the right-hand panel.
        Microsoft::UI::Xaml::Controls::WebView2 pluginWebView{ nullptr };
        Windows::UI::Xaml::Controls::Border pluginHost{ nullptr };
        uint64_t pluginToken = 0;
        std::wstring pluginId;
        std::wstring pluginViewId;
        std::wstring pluginDir;
        std::wstring pluginPageRel;
        std::wstring pluginHandler;
        uint32_t pluginApi = 1;
        asako::PluginViewControls viewControls;
        asako::PluginTabStyle pluginTabDefaults;
        asako::PluginTabStyle pluginTabLook;
    };

    struct TreeNodeEntry
    {
        Microsoft::UI::Xaml::Controls::TreeViewNode node{ nullptr };
        Windows::Storage::IStorageItem item{ nullptr };
        bool isFolder = false;
        bool loaded = false;
        std::wstring name;
        int depth = 0;
        Windows::UI::Xaml::Controls::TextBlock label{ nullptr };
    };

    struct TreeSearchRowEntry
    {
        Windows::UI::Xaml::Controls::Button openRow{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock name{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock path{ nullptr };
        std::wstring fileName;
        std::wstring parentPath;
    };

    struct PluginsDialogState
    {
        Windows::UI::Xaml::Controls::ContentDialog dlg{ nullptr };
        Windows::UI::Xaml::Controls::StackPanel installedList{ nullptr };
        Windows::UI::Xaml::Controls::StackPanel marketList{ nullptr };
        Windows::UI::Xaml::Controls::ComboBox mirrorBox{ nullptr };
        Windows::UI::Xaml::Controls::TextBox repoInput{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock marketStatusText{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock installedStatusText{ nullptr };
        Windows::UI::Core::CoreDispatcher dispatcher{ nullptr };
        // Last successful market catalogue and the installed ids/versions found
        // by ScanPluginsJson. Both lists use these to mark installed items and
        // offer "update to" actions without re-fetching the catalogue.
        std::string marketJson;
        std::unordered_map<std::wstring, bool> installedPluginIds;
        std::unordered_map<std::wstring, std::wstring> installedPluginVersions;
        bool closed = false;
    };

    struct SettingsDialogState
    {
        Windows::UI::Xaml::Controls::ContentDialog dlg{ nullptr };
        Windows::UI::Xaml::Controls::ScrollViewer scrollViewer{ nullptr };
        Windows::UI::Xaml::Controls::StackPanel fontList{ nullptr };
        Windows::UI::Xaml::Controls::TextBlock fontCountText{ nullptr };
        Windows::UI::Xaml::Controls::TextBox fontSearchBox{ nullptr };
        int page = 0;
        int fontPickerRole = -1;
        double scrollOffset = 0.0;
        double savedPageOffset = 0.0;
        bool scrollOverride = false;
        bool confirmReset = false;
        bool closed = false;
        bool openPluginsAfterClose = false;
        size_t pluginCount = 0;
        size_t fontCount = 0;
        std::wstring pluginPath;
        std::wstring dataPath;
        std::wstring editingPaperPresetId;
    };

    struct MainPage : MainPageT<MainPage>
    {
        MainPage();

        void OpenActivatedFiles(std::vector<Windows::Storage::StorageFile> const& files);

        // XAML event handlers
        void OnHomeNavClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnToggleTreeClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnOpenFileClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnOpenFolderClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnRefreshTreeClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnPluginsClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnPluginsRightTapped(IInspectable const&, Windows::UI::Xaml::Input::RightTappedRoutedEventArgs const&);
        void OnExtViewCloseClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnExtManageClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnSettingsClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);

        void OnAddTabClick(Microsoft::UI::Xaml::Controls::TabView const&, IInspectable const&);
        void OnTabCloseRequested(Microsoft::UI::Xaml::Controls::TabView const&, Microsoft::UI::Xaml::Controls::TabViewTabCloseRequestedEventArgs const&);
        void OnTabSelectionChanged(IInspectable const&, Windows::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnMainTabItemsChanged(Microsoft::UI::Xaml::Controls::TabView const&, Windows::Foundation::Collections::IVectorChangedEventArgs const&);
        void OnToggleVerticalTabsClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnVerticalTabsAddClick(IInspectable const&, Windows::UI::Xaml::RoutedEventArgs const&);
        void OnVerticalTabsSearchChanged(IInspectable const&, Windows::UI::Xaml::Controls::TextChangedEventArgs const&);

        void OnFileTreeExpanding(Microsoft::UI::Xaml::Controls::TreeView const&, Microsoft::UI::Xaml::Controls::TreeViewExpandingEventArgs const&);
        void OnFileTreeItemInvoked(Microsoft::UI::Xaml::Controls::TreeView const&, Microsoft::UI::Xaml::Controls::TreeViewItemInvokedEventArgs const&);
        void OnFileTreeSearchChanged(IInspectable const&, Windows::UI::Xaml::Controls::TextChangedEventArgs const&);

        void OnPageDragOver(IInspectable const&, Windows::UI::Xaml::DragEventArgs const&);
        void OnPageDrop(IInspectable const&, Windows::UI::Xaml::DragEventArgs const&);
        void OnPageKeyDown(IInspectable const&, Windows::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnTitleBarSizeChanged(IInspectable const&, Windows::UI::Xaml::SizeChangedEventArgs const&);
        void OnTabClipGridSizeChanged(IInspectable const&, Windows::UI::Xaml::SizeChangedEventArgs const&);
        void SaveRememberedWindowSize();

    private:
        void ConfigureTitleBar();
        void InitPluginHost();
        void UpdateTitleBarMetrics();
        void EnterPluginDomFullscreen(std::shared_ptr<TabSession> const& s);
        void ExitPluginDomFullscreen(uint64_t ownerTabId);
        void HostExitPluginDomFullscreen(uint64_t ownerTabId);
        bool IsPluginTitleBarHidden() const;
        void SetPluginTitleBarHidden(bool hidden);
        void ApplyPluginChromeState();
        void RebuildQuickThemeMenu();
        void ApplyTheme();
        void ShowToast(winrt::hstring const& message);

        std::shared_ptr<TabSession> CreateTab(TabKind kind, std::wstring const& title, winrt::hstring const& glyph);
        std::shared_ptr<TabSession> GetActiveSession() const;
        void SelectTab(uint64_t id);
        void SelectAdjacentTab(int delta);
        void ExecutePluginHostShortcut(uint64_t tabId, std::wstring const& action);
        void ExecuteSidebarHostShortcut(std::wstring const& viewKey, std::wstring const& action);
        void ExecuteGlobalHostShortcut(std::wstring const& action);
        void LeavePluginFullscreenForHostAction();
        void ExecutePluginHostEscape(uint64_t tabId);
        bool IsWebViewFocusedForSession(std::shared_ptr<TabSession> const& s) const;
        bool TryHandleEscapeBlockingState(std::shared_ptr<TabSession> const& s);
        void ExecuteEscapePolicy();
        winrt::fire_and_forget ConfirmDiscardAndEscapeAsync(std::shared_ptr<TabSession> s, bool closeWindow);
        void CloseWindowForEscape();
        void EnterImmersiveFullscreen();
        void ExitImmersiveFullscreen();
        void ToggleImmersiveFullscreen();
        void ApplyImmersiveState();
        void ApplyImmersiveBarsAndOverlays();
        void EnsureImmersiveOverlays();
        void UpdateImmersiveHover(Windows::Foundation::Point const& position);
        bool ImmersiveEdgeNavigationAvailable(std::shared_ptr<TabSession> const& s) const;
        void NavigateImmersiveEdge(std::shared_ptr<TabSession> const& s, bool left);
        void NavigatePdfOffset(std::shared_ptr<TabSession> const& s, int delta);
        void NavigatePdfToPage(std::shared_ptr<TabSession> const& s, int target, bool recordHistory = true, bool forceRender = false);
        void GoBackPdfHistory(std::shared_ptr<TabSession> const& s);
        void GoForwardPdfHistory(std::shared_ptr<TabSession> const& s);
        void ScrollReaderByScreen(std::shared_ptr<TabSession> const& s, bool forward);
        winrt::fire_and_forget ShowImmersiveHintAsync(uint64_t token);
        void UpdateHostHover(Windows::Foundation::Point const& position);
        void UpdateToolbarFoldHover(Windows::Foundation::Point const& position);
        void SetDocumentToolbarFolded(bool folded);
        void ToggleDocumentToolbarFolded();
        void EnsureToolbarFoldOverlay();
        void OnImmersivePointerPressed(Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e);
        void OnImmersivePointerMoved(Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e);
        void OnImmersivePointerReleased(Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e);
        bool IsImmersiveClickInteractive(Windows::UI::Xaml::DependencyObject const& source) const;
        winrt::fire_and_forget ToggleImmersiveBarsAfterClickAsync(uint64_t token);
        void CloseTab(uint64_t id);
        void UpdateTabHeader(std::shared_ptr<TabSession> const& session);
        void LoadVerticalTabsPreference();
        void SaveVerticalTabsPreference() const;
        void ApplyVerticalTabsMode();
        void RefreshVerticalTabs();

        Windows::UI::Xaml::FrameworkElement BuildHomeView();
        Windows::UI::Xaml::FrameworkElement BuildPdfView(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildImageView(std::shared_ptr<TabSession> const& s);
        void RefreshImageBackgroundAppearance(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildTextView(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildWordView(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildWorkbookView(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildEbookView(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildHexView(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildUnsupportedView(std::shared_ptr<TabSession> const& s, asako::FormatInfo const& info);
        winrt::fire_and_forget LoadHexPageAsync(std::shared_ptr<TabSession> s, uint64_t pageIndex);
        void JumpHexToOffset(std::shared_ptr<TabSession> const& s, winrt::hstring const& input);

        void CreateNewDraftTab(std::wstring const& defaultName, std::wstring const& ext, std::wstring const& initialContent, bool isMd);
        void RefreshTextViewMode(std::shared_ptr<TabSession> const& s);
        void RefreshTextViewPaper(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildMarkdownFormatBar(std::shared_ptr<TabSession> const& s);
        void UpdateMarkdownFormatBarState(std::shared_ptr<TabSession> const& s);
        void ToggleMarkdownFormatBar(std::shared_ptr<TabSession> const& s, bool folded);
        void ApplyMarkdownFormat(std::shared_ptr<TabSession> const& s, std::wstring const& action);
        void UpdateTextEditorStats(std::shared_ptr<TabSession> const& s);
        bool HandleMarkdownListContinuation(std::shared_ptr<TabSession> const& s,
            Windows::UI::Xaml::Controls::TextBox const& box,
            Windows::UI::Xaml::Input::KeyRoutedEventArgs const& e);
        void RunTextSearch(std::shared_ptr<TabSession> const& s, std::wstring const& query, bool jumpFirst);
        void JumpToTextSearchHit(std::shared_ptr<TabSession> const& s, int hitIndex);
        void ClearTextSearch(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget ShowTextWebPreviewAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget ApplyTextWebPaperAsync(std::shared_ptr<TabSession> s);
        Windows::Foundation::IAsyncAction CopyHtmlPreviewFolderAsync(
            Windows::Storage::StorageFolder source,
            Windows::Storage::StorageFolder dest,
            int depth,
            std::shared_ptr<HtmlPreviewCopyState> state);
        void RefreshActiveViewsTheme();
        void NavigateImageOffset(std::shared_ptr<TabSession> const& s, int delta);
        void NavigateImageToIndex(std::shared_ptr<TabSession> const& s, int index);
        bool IsSvgImageSession(std::shared_ptr<TabSession> const& s) const;
        void ToggleSvgSourceMode(std::shared_ptr<TabSession> const& s);
        void ApplySvgSourceMode(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget LoadSvgSourceTextAsync(std::shared_ptr<TabSession> s);
        double ComputeImageFitScale(std::shared_ptr<TabSession> const& s) const;
        double ComputeImageFitWidthScale(std::shared_ptr<TabSession> const& s) const;
        double ComputeImageDisplayScale(std::shared_ptr<TabSession> const& s) const;
        void ApplyImageZoomMode(std::shared_ptr<TabSession> const& s, int mode);
        void ChooseImageZoomMode(std::shared_ptr<TabSession> const& s, int mode);
        void InitializeImageZoomForSession(std::shared_ptr<TabSession> const& s);
        void SyncImageZoomPreferenceToOpenImages(bool applyToAll);
        int ResolveImageZoomMode(std::shared_ptr<TabSession> const& s, bool touch) const;
        void ApplyImageZoomPolicy(std::shared_ptr<TabSession> const& s, int mode, std::optional<double> manualFactor);
        void InspectImageZoom(std::shared_ptr<TabSession> const& s);
        bool RecordImageManualZoom(std::shared_ptr<TabSession> const& s);
        bool ClearImageManualZoom(std::shared_ptr<TabSession> const& s);
        void SyncImageZoomPeers(std::shared_ptr<TabSession> const& s);
        bool RecordPdfManualZoom(std::shared_ptr<TabSession> const& s);
        void ChoosePdfZoomMode(std::shared_ptr<TabSession> const& s, int mode);
        void InitializePdfZoomForSession(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget ShowImageBoundaryHintAsync(std::shared_ptr<TabSession> s, bool first);
        void HideImageBoundaryHint(std::shared_ptr<TabSession> const& s);
        void UpdateImageLayout(std::shared_ptr<TabSession> const& s);
        void UpdateImageTransform(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget ShowImageInfoAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget ShowImageDecodeFailureAsync(
            Windows::Storage::StorageFile file,
            std::wstring xamlError,
            std::wstring rustError,
            bool rustOnly);
        winrt::fire_and_forget RenameActiveTabAsync(std::shared_ptr<TabSession> s);
        void RebuildImageFilmstrip(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget LoadImageFilmstripThumbnailsAsync(std::shared_ptr<TabSession> s, uint64_t token, int first, int last);
        winrt::fire_and_forget LoadImageHoverThumbnailAsync(std::shared_ptr<TabSession> s, uint64_t token, int index);
        void UpdateImageFilmstripHighlight(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget ProbeImagePsdLayersAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget RenderImagePsdLayersAsync(std::shared_ptr<TabSession> s);
        void RestoreRememberedWindowSize();
        bool OpenPluginGalleryFromAction(Windows::Data::Json::JsonObject const& action, std::wstring const& sourcePluginId, std::wstring& error);
        winrt::fire_and_forget LoadGalleryPageAsync(std::shared_ptr<TabSession> s);
        void SetGalleryPageLoaded(std::shared_ptr<TabSession> const& s, Windows::UI::Xaml::Media::ImageSource const& source, uint32_t width, uint32_t height, uint64_t byteSize);
        void ShowGalleryLoadError(std::shared_ptr<TabSession> const& s, std::wstring const& message);
        void NotifyPluginGalleryEvent(std::shared_ptr<TabSession> const& s, bool closed);
        double ComputePdfFitZoom(std::shared_ptr<TabSession> const& s, bool widthOnly = false) const;
        double EffectivePdfZoom(std::shared_ptr<TabSession> const& s) const;
        asako::PdfTextPage const& GetPdfPageTextCached(std::shared_ptr<TabSession> const& s, int pageIndex);
        int FindPdfCharAt(std::shared_ptr<TabSession> const& s, int pageIndex, double x, double y, double width, double height);
        bool HitTestPdfLink(std::shared_ptr<TabSession> const& s, int pageIndex, double x, double y, double width, double height, int& outIndex);
        void FollowPdfLink(std::shared_ptr<TabSession> const& s, int pageIndex, int linkIndex);
        void UpdatePdfOverlays(std::shared_ptr<TabSession> const& s);
        void OnPdfCanvasPointerPressed(std::shared_ptr<TabSession> const& s, int pageIndex, IInspectable const& sender, Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e);
        void OnPdfCanvasPointerMoved(std::shared_ptr<TabSession> const& s, int pageIndex, IInspectable const& sender, Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e);
        void OnPdfCanvasPointerReleased(std::shared_ptr<TabSession> const& s, int pageIndex, IInspectable const& sender, Windows::UI::Xaml::Input::PointerRoutedEventArgs const& e);
        void CopyPdfSelection(std::shared_ptr<TabSession> const& s);
        void LoadPdfAnnotations(std::shared_ptr<TabSession> const& s);
        void SavePdfAnnotations(std::shared_ptr<TabSession> const& s);
        bool CopyPdfAnnotationsToPath(std::shared_ptr<TabSession> const& s, std::wstring const& targetPath);
        void AddPdfTextAnnotation(std::shared_ptr<TabSession> const& s, int kind);
        winrt::fire_and_forget AddPdfNoteAsync(std::shared_ptr<TabSession> s);
        void RemovePdfAnnotationById(std::shared_ptr<TabSession> const& s, uint64_t id);
        winrt::fire_and_forget RunPdfSearchAsync(std::shared_ptr<TabSession> s, std::wstring query);
        void JumpToPdfSearchHit(std::shared_ptr<TabSession> const& s, int hitIndex);
        void RenderWorkbookSheet(std::shared_ptr<TabSession> const& s);
        void EnsureOfficeRawText(std::shared_ptr<TabSession> const& s) const;
        void RenderWordView(std::shared_ptr<TabSession> const& s);
        void RebuildOfficeView(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget ExitOfficeEditingAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget SaveOfficeSessionAsync(std::shared_ptr<TabSession> s, bool saveAs);
        winrt::fire_and_forget SaveTabCopyAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget ExportPdfTextAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget ExportPdfPageImageAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget ExportPdfPagesAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget ExportPdfImagePdfAsync(std::shared_ptr<TabSession> s);
        void RenderEbookChapter(std::shared_ptr<TabSession> const& s, bool focusCurrentHit = false,
            size_t jumpOffset = static_cast<size_t>(-1));
        void EnsureEbookPageIndex(std::shared_ptr<TabSession> const& s);
        uint32_t CurrentEbookPage(std::shared_ptr<TabSession> const& s) const;
        void JumpToEbookPage(std::shared_ptr<TabSession> const& s, uint32_t page);
        void StepEbookPage(std::shared_ptr<TabSession> const& s, int delta);
        void UpdateEbookBottomBar(std::shared_ptr<TabSession> const& s);
        void ShowEbookPageInput(std::shared_ptr<TabSession> const& s, bool show);
        void CommitEbookPageInput(std::shared_ptr<TabSession> const& s, std::wstring const& text);
        void SetEbookZoom(std::shared_ptr<TabSession> const& s, double zoom);
        void RecordEbookZoom(std::shared_ptr<TabSession> const& s);
        void SetReaderBottomFolded(std::shared_ptr<TabSession> const& s, bool folded);
        void ApplyReaderBottomBarState(std::shared_ptr<TabSession> const& s);
        void ToggleReaderHudPin(std::shared_ptr<TabSession> const& s);
        void RefreshReaderHudStates();
        void UpdateReaderHudLockButton(std::shared_ptr<TabSession> const& s);
        void PulseReaderBottomBar(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget EndReaderBottomBarPulseAsync(std::shared_ptr<TabSession> s, uint64_t token);
        Windows::UI::Xaml::Controls::StackPanel BuildTopPageCounter(std::shared_ptr<TabSession> const& s);
        void UpdateTopPageCounter(std::shared_ptr<TabSession> const& s);
        void RefreshTopPageCounters();
        void RefreshToolbarFoldButtons();
        void ShowTopPageInput(std::shared_ptr<TabSession> const& s, bool show);
        void CommitTopPageInput(std::shared_ptr<TabSession> const& s, std::wstring const& text);
        void JumpToPdfPage(std::shared_ptr<TabSession> const& s, int page);
        void ShowPdfPageInput(std::shared_ptr<TabSession> const& s, bool show);
        void CommitPdfPageInput(std::shared_ptr<TabSession> const& s, std::wstring const& text);
        void WireEbookAnnotations(std::shared_ptr<TabSession> const& s, Windows::UI::Xaml::FrameworkElement const& root);
        void CollectEbookTextBlocks(std::shared_ptr<TabSession> const& s, Windows::UI::Xaml::DependencyObject const& node, int depth);
        void ApplyEbookAnnotations(std::shared_ptr<TabSession> const& s);
        void LoadEbookAnnotations(std::shared_ptr<TabSession> const& s);
        void SaveEbookAnnotations(std::shared_ptr<TabSession> const& s);
        void RenameEbookAnnotations(std::wstring const& oldPath, std::wstring const& newPath);
        void CommitEbookAnnotationChange(std::shared_ptr<TabSession> const& s);
        void UndoEbookAnnotation(std::shared_ptr<TabSession> const& s);
        void RedoEbookAnnotation(std::shared_ptr<TabSession> const& s);
        int FindEbookAnnotationAtSelection(std::shared_ptr<TabSession> const& s) const;
        void AddEbookHighlight(std::shared_ptr<TabSession> const& s, int color);
        winrt::fire_and_forget EditEbookNoteAsync(std::shared_ptr<TabSession> s);
        void RemoveEbookAnnotation(std::shared_ptr<TabSession> const& s);
        void ShowEbookAnnotationMenu(std::shared_ptr<TabSession> const& s, Windows::UI::Xaml::FrameworkElement const& anchor);
        void JumpToEbookAnnotation(std::shared_ptr<TabSession> const& s, int annotationIndex);
        void BringEbookBlockIntoView(std::shared_ptr<TabSession> const& s, int blockIndex);
        winrt::fire_and_forget RunEbookSearch(std::shared_ptr<TabSession> s, std::wstring query, bool jumpFirst);
        void JumpToEbookSearchHit(std::shared_ptr<TabSession> const& s, int hitIndex);
        winrt::fire_and_forget OpenFileInExternalAppAsync(Windows::Storage::StorageFile file);
        winrt::fire_and_forget InstallOfficialSampleAsync(std::string sampleId, std::function<void(bool, std::wstring)> onDone);
        Windows::UI::Xaml::Media::Imaging::WriteableBitmap MakeCheckerboardBitmap(bool dark);

        winrt::fire_and_forget PickAndOpenFileAsync();
        winrt::fire_and_forget PickAndOpenFolderAsync();
        winrt::fire_and_forget OpenFileAsync(Windows::Storage::StorageFile file, bool forceNewTab = false);
        winrt::fire_and_forget LoadFolderIntoTreeAsync(Windows::Storage::StorageFolder folder);
        winrt::fire_and_forget ExpandTreeNodeAsync(size_t entryIndex);
        Windows::Foundation::IAsyncAction SearchTreeFolderAsync(
            Windows::Storage::StorageFolder folder,
            std::wstring foldedQuery,
            std::wstring relative,
            uint64_t token);
        winrt::fire_and_forget RunFileTreeSearchAsync(std::wstring query, uint64_t token);
        void AppendTreeSearchResult(Windows::Storage::StorageFile file, std::wstring const& relative, uint64_t token);
        Windows::UI::Xaml::Controls::StackPanel BuildFileTreeRow(std::wstring const& name, bool isFolder,
            int depth, Windows::UI::Xaml::Controls::TextBlock& outLabel);
        void RefreshFileTreeLabels();
        void ApplySidebarLayout();
        void InitFileTreeResize();
        void UpdateSidebarResizeIndicator(bool show);
        double ComputeSidebarMaxWidth();
        winrt::fire_and_forget RenderPdfSessionAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget LoadImageIntoSessionAsync(std::shared_ptr<TabSession> s, Windows::Storage::StorageFile file);
        winrt::fire_and_forget PopulateSiblingImagesAsync(std::shared_ptr<TabSession> s, Windows::Storage::StorageFile file);
        winrt::fire_and_forget SaveTextSessionAsync(std::shared_ptr<TabSession> s, bool saveAs);
        winrt::fire_and_forget TryReadAsPlainTextAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget HandleDropAsync(Windows::UI::Xaml::DragEventArgs e, Windows::UI::Xaml::DragOperationDeferral defer);
        winrt::fire_and_forget OpenPluginsFolderAsync();
        winrt::fire_and_forget ShowPluginsDialogAsync();
        winrt::fire_and_forget PopulateInstalledPluginsAsync(std::shared_ptr<PluginsDialogState> ui);
        winrt::fire_and_forget LoadMarketInDialogAsync(std::shared_ptr<PluginsDialogState> ui);
        void RenderMarketList(std::shared_ptr<PluginsDialogState> const& ui, bool updateStatus);
        winrt::fire_and_forget RefreshMarketInstalledStateAsync(std::shared_ptr<PluginsDialogState> ui);
        winrt::fire_and_forget InstallPluginFromDialogAsync(std::shared_ptr<PluginsDialogState> ui, std::string spec, std::string branch, bool officialSample);
        winrt::fire_and_forget UninstallPluginFromDialogAsync(std::shared_ptr<PluginsDialogState> ui, std::string pluginId);
        winrt::fire_and_forget ShowSettingsDialogAsync();
        void RebuildSettingsContent(std::shared_ptr<SettingsDialogState> const& ui);
        void RefreshReadingPaperForOpenTabs(std::wstring const& presetId);
        Windows::UI::Xaml::FrameworkElement BuildSettingsAppearancePage(std::shared_ptr<SettingsDialogState> const& ui);
        Windows::UI::Xaml::FrameworkElement BuildSettingsReadingPage(std::shared_ptr<SettingsDialogState> const& ui);
        Windows::UI::Xaml::FrameworkElement BuildSettingsSystemPage(std::shared_ptr<SettingsDialogState> const& ui);
        Windows::UI::Xaml::FrameworkElement BuildSettingsPluginsPage(std::shared_ptr<SettingsDialogState> const& ui);
        Windows::UI::Xaml::FrameworkElement BuildSettingsAssociationsPage(std::shared_ptr<SettingsDialogState> const& ui);
        Windows::UI::Xaml::FrameworkElement BuildSettingsComponentsPage(std::shared_ptr<SettingsDialogState> const& ui);
        Windows::UI::Xaml::FrameworkElement BuildSettingsAboutPage(std::shared_ptr<SettingsDialogState> const& ui);
        Windows::UI::Xaml::FrameworkElement BuildSettingsShortcutsPage(std::shared_ptr<SettingsDialogState> const& ui);
        Windows::UI::Xaml::FrameworkElement BuildSettingsFontPickerPage(std::shared_ptr<SettingsDialogState> const& ui);
        void StartPdfiumComponentInstall(std::shared_ptr<SettingsDialogState> const& ui);
        void StartPdfiumComponentUninstall(std::shared_ptr<SettingsDialogState> const& ui);
        winrt::fire_and_forget InstallPdfiumComponentAsync(std::shared_ptr<SettingsDialogState> ui);
        winrt::fire_and_forget UninstallPdfiumComponentAsync(std::shared_ptr<SettingsDialogState> ui);
        void ResetSettingsDefaults();
        winrt::fire_and_forget OpenAppDataFolderAsync();
        void ApplyFontRole(asako::FontRole role, std::wstring const& familyName);
        void PopulateFontPickerList(Windows::UI::Xaml::Controls::StackPanel const& listPanel, Windows::UI::Xaml::Controls::TextBlock const& countLabel, asako::FontRole role, std::wstring const& query, std::function<void()> onDone);
        winrt::fire_and_forget RunPluginCommandAsync(std::string pluginId, std::string cmdId);
        std::wstring CaptureCurrentSelection(std::shared_ptr<TabSession> const& s);
        void CaptureActiveSelectionForPlugins();

        // Offline WebView2 editors (table / image editing on the current upstream engine)
        void ResetTableEditor(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget StartTableEditorAsync(std::shared_ptr<TabSession> s, bool workbook);
        void SendTableEditorInit(std::shared_ptr<TabSession> const& s, uint64_t token);
        void HandleTableEditorMessage(std::shared_ptr<TabSession> s, uint64_t token, winrt::Microsoft::Web::WebView2::Core::CoreWebView2WebMessageReceivedEventArgs const& args);
        void RequestTableEditorSave(std::shared_ptr<TabSession> const& s, bool saveAs);
        void RequestTableEditorAction(std::shared_ptr<TabSession> const& s, std::wstring const& action);
        void NotifyTableEditorSaved(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget ReadEditorClipboardAsync(winrt::Microsoft::Web::WebView2::Core::CoreWebView2 core, std::wstring reqId, std::shared_ptr<TabSession> s, uint64_t token);
        Windows::Data::Json::JsonObject BuildEditorThemeJson();
        Windows::Data::Json::JsonObject BuildEditorThemeJson(asako::ThemePalette const& palette);
        void ApplyTableEditorPaperTheme(std::shared_ptr<TabSession> const& s);
        Windows::UI::Xaml::FrameworkElement BuildImageEditorView(std::shared_ptr<TabSession> const& s);
        void ResetImageEditor(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget StartImageEditorAsync(std::shared_ptr<TabSession> s);
        void SendImageEditorInit(std::shared_ptr<TabSession> const& s, uint64_t token);
        void HandleImageEditorMessage(std::shared_ptr<TabSession> s, uint64_t token, winrt::Microsoft::Web::WebView2::Core::CoreWebView2WebMessageReceivedEventArgs const& args);
        void RequestImageEditorExport(std::shared_ptr<TabSession> const& s);
        void RequestImageEditorAction(std::shared_ptr<TabSession> const& s, std::wstring const& action);
        winrt::fire_and_forget ExitImageEditingAsync(std::shared_ptr<TabSession> s);
        winrt::fire_and_forget ExportImageEditorCopyAsync(std::shared_ptr<TabSession> s, std::wstring opsJson);
        winrt::fire_and_forget CopyImageEditorSelectionAsync(std::shared_ptr<TabSession> s, std::wstring opsJson);
        void RestoreImageViewAfterEdit(std::shared_ptr<TabSession> const& s);

        void AddRecentFile(Windows::Storage::StorageFile const& file, asako::FormatInfo const& info);
        std::vector<RecentEntry> LoadRecents() const;
        void SaveRecents(std::vector<RecentEntry> const& recents) const;
        void RemoveRecentByToken(std::wstring const& token);
        winrt::fire_and_forget OpenRecentAsync(RecentEntry entry);

        void SetSidebarOpen(bool open);
        void SetExtRailOpen(bool open);
        void SetExtViewOpen(bool open, double width = 360.0);
        winrt::fire_and_forget RefreshExtRailAsync(bool autoShowIfHasPlugins = false);
        winrt::fire_and_forget OpenPluginWebViewAsync(std::wstring pluginId, std::wstring pluginDir, std::wstring pageRel, std::wstring title, std::wstring handlerName, double preferredWidth);
        void OpenPluginView(std::wstring const& pluginId, std::wstring const& pluginDir, std::wstring const& viewId, std::wstring const& pageRel, std::wstring const& title, std::wstring const& handlerName, std::wstring const& location, double preferredWidth, uint32_t api, asako::PluginTabStyle const& tabDefaults, bool toggleSidebarIfSame = true);
        winrt::fire_and_forget OpenPluginViewTabAsync(std::wstring pluginId, std::wstring pluginDir, std::wstring viewId, std::wstring pageRel, std::wstring title, std::wstring handlerName, uint32_t api, asako::PluginTabStyle tabDefaults);
        Windows::UI::Xaml::FrameworkElement BuildPluginViewTab(std::shared_ptr<TabSession> const& s);
        winrt::fire_and_forget StartPluginTabAsync(std::shared_ptr<TabSession> s);
        void SendPluginTabContext(std::shared_ptr<TabSession> const& s, bool isInit);
        void NotifyPluginTabVisibility(std::shared_ptr<TabSession> const& s, bool active);
        void LoadPluginViewModes();
        void SavePluginViewModes() const;
        std::wstring GetPluginViewModePreference(std::wstring const& pluginId, std::wstring const& viewId) const;
        void SetPluginViewModePreference(std::wstring const& pluginId, std::wstring const& viewId, std::wstring const& mode);
        std::wstring ResolvePluginViewLocation(std::wstring const& pluginId, std::wstring const& viewId, std::wstring const& manifestLocation) const;
        winrt::fire_and_forget HandleExtWebMessageInvokeAsync(winrt::Microsoft::Web::WebView2::Core::CoreWebView2 core, std::wstring pluginId, std::wstring handlerName, std::wstring reqId, std::wstring dataJson);
        bool ApplyPluginActions(std::wstring const& rawJson, Windows::Data::Json::IJsonValue& replyData, std::wstring& error, std::wstring const& sourcePluginId = {});
        winrt::fire_and_forget OpenPluginExternalUrlAsync(std::wstring url);
        void SendExtWebViewThemeContext(bool isInit);

        asako::ThemeFamilyId m_themeFamily = asako::ThemeFamilyId::Obsidian;
        asako::AppearanceMode m_appearance = asako::AppearanceMode::System;
        double m_uiScale = 1.0;
        asako::ThemePalette m_palette{};
        asako::FontSettings m_fonts{};

        uint64_t m_nextTabId = 1;
        uint64_t m_activeTabId = 0;
        std::unordered_map<uint64_t, std::shared_ptr<TabSession>> m_tabs;
        bool m_suppressSelectionChange = false;
        bool m_verticalTabs = false;
        double m_verticalTabsWidth = 220.0;
        std::wstring m_recentQuery;
        std::unordered_map<std::wstring, std::wstring> m_pluginViewModes;

        bool m_sidebarOpen = false;
        double m_sidebarWidth = 268.0;
        bool m_sidebarResizing = false;
        uint32_t m_sidebarResizePointerId = 0;
        double m_sidebarResizeStartX = 0.0;
        double m_sidebarResizeStartWidth = 0.0;
        Windows::Storage::StorageFolder m_rootFolder{ nullptr };
        std::vector<TreeNodeEntry> m_treeEntries;
        std::vector<TreeSearchRowEntry> m_treeSearchRows;
        uint64_t m_treeSearchToken = 0;
        size_t m_treeSearchResultCount = 0;

        Windows::UI::Xaml::DispatcherTimer m_toastTimer{ nullptr };
        bool m_escapeConfirmOpen = false;
        bool m_immersiveFullscreen = false;
        bool m_immersiveBottomShown = false;
        bool m_immersiveCapsuleShown = false;
        bool m_immersiveLeftShown = false;
        bool m_immersiveRightShown = false;
        uint64_t m_immersiveHintToken = 0;
        // 1.13.1 click toggles the top/bottom bars in immersive fullscreen. The
        // action waits for the system double-click window so a double tap (image
        // zoom, text selection) never flashes the bars.
        bool m_immersiveBarsShown = false;
        bool m_immersiveClickEligible = false;
        uint32_t m_immersiveClickPointerId = 0;
        uint64_t m_immersiveClickToken = 0;
        uint64_t m_immersiveClickTabId = 0;
        Windows::Foundation::Point m_immersiveClickOrigin{ 0.0f, 0.0f };
        bool m_toolbarFolded = false;
        bool m_toolbarFoldNear = false;
        Windows::UI::Xaml::Controls::Button m_toolbarExpandHandle{ nullptr };
        Windows::UI::Xaml::Controls::Button m_immersiveExitCapsule{ nullptr };
        Windows::UI::Xaml::Controls::Button m_immersivePrevArrow{ nullptr };
        Windows::UI::Xaml::Controls::Button m_immersiveNextArrow{ nullptr };
        Windows::UI::ViewManagement::UISettings m_uiSettings;
        Windows::UI::ViewManagement::UISettings::ColorValuesChanged_revoker m_colorChangedRevoker;
        Windows::ApplicationModel::Core::CoreApplicationViewTitleBar::LayoutMetricsChanged_revoker m_titleBarMetricsRevoker;
        asako::WebFullscreenOwner m_domFullscreen;
        double m_savedTitleBarHeight = 40.0;
        bool m_pluginHostReady = false;
        bool m_pdfiumComponentBusy = false;
        std::wstring m_pdfiumComponentBusyLabel;
        std::wstring m_pdfiumComponentError;
        std::wstring m_pdfiumComponentNotice;
        bool m_extRailOpen = false;
        bool m_extViewOpen = false;
        double m_extViewWidth = 360.0;
        Microsoft::UI::Xaml::Controls::WebView2 m_extWebView{ nullptr };
        bool m_extWebViewEventsWired = false;
        std::wstring m_extActivePluginId;
        std::wstring m_extActiveViewKey;
        std::wstring m_extActivePluginDir;
        std::wstring m_extActiveHandler;
        Windows::Storage::Streams::InMemoryRandomAccessStream m_clipboardImageStream{ nullptr };
    };
}

namespace winrt::Asako_View_UWP::factory_implementation
{
    struct MainPage : MainPageT<MainPage, implementation::MainPage>
    {
    };
}
