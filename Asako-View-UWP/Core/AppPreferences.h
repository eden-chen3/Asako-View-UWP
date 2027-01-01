#pragma once

#include "pch.h"
#include "Paper.h"
#include "ImageBackground.h"
#include <optional>
#include <string>
#include <vector>

namespace asako
{
    enum class PictureZoomMode : int
    {
        FitWindow = 0,
        FitWidth = 1,
        ActualSize = 2,
    };

    enum class PictureZoomScope : int
    {
        Global = 0,
        PerImage = 1,
    };

    // 1.13 per-file manual zoom memory. A record keeps an optional fit mode
    // plus an optional manual ratio per view slot; a record with neither is
    // dropped. Ratios are stored as ticks (ratio * 10000) so the JSON stays
    // integral, matching the desktop configuration.
    enum class ZoomSlot : int
    {
        Page = 0,
        Reading = 1,
        Source = 2,
        Picture = 3,
    };

    // What a double click returns to when the picture is already at 100%.
    enum class DoubleClickReturn : int
    {
        FitWindow = 0,
        Previous = 1,
        FitWidth = 2,
    };

    // 1.13.2 "what Esc does" once every layer above the page is closed.
    enum class EscapeAction : int
    {
        CloseTabOrWindow = 0,
        CloseWindow = 1,
    };

    // UWP-only persisted preferences used by the rewritten settings window and
    // the readers that implement them. Theme/font preferences stay in their
    // dedicated managers.
    class AppPreferences
    {
    public:
        static bool SourceWordWrap();
        static void SaveSourceWordWrap(bool value);

        static bool PdfDefaultDoublePage();
        static void SavePdfDefaultDoublePage(bool value);

        // Resolved reading paper preset (built-in or user-defined) and the
        // current user preset catalogue. IDs are "original", "white", "dark",
        // "xuan", "green", or "custom:<name>".
        static PaperStyle DefaultReadingPaper();
        static void SaveDefaultReadingPaper(std::wstring const& id);
        static std::vector<PaperPresetInfo> CustomPaperPresets();
        static std::vector<PaperPresetInfo> AllPaperPresets();
        static std::pair<bool, std::wstring> AddCustomPaperPreset(
            std::wstring const& name, uint32_t paperRgb, bool autoInk, uint32_t inkRgb);
        static std::pair<bool, std::wstring> UpdateCustomPaperPreset(
            std::wstring const& id, std::wstring const& name, uint32_t paperRgb, bool autoInk, uint32_t inkRgb);
        static std::pair<bool, std::wstring> CopyCustomPaperPreset(std::wstring const& id);
        static bool DeleteCustomPaperPreset(std::wstring const& id);
        static PictureZoomMode PdfDefaultZoomMode();
        static void SavePdfDefaultZoomMode(PictureZoomMode mode);
        static int PdfPageImageDpi();
        static void SavePdfPageImageDpi(int dpi);
        static int PdfPageImageQuality();
        static void SavePdfPageImageQuality(int quality);

        static double VerticalTabsWidth();
        static void SaveVerticalTabsWidth(double width);

        // 1.10.1 picture viewer zoom modes. Per-image memory keeps at most 512
        // entries, most-recent first, in LocalState (never file handles).
        static PictureZoomMode PictureDefaultZoomMode();
        static void SavePictureDefaultZoomMode(PictureZoomMode mode);
        static PictureZoomScope PictureZoomScopeValue();
        static void SavePictureZoomScope(PictureZoomScope scope);
        static int RememberedPictureZoom(std::wstring const& path, bool touch = false);
        static void RememberPictureZoom(std::wstring const& path, PictureZoomMode mode);
        static void RenamePictureZoomMemory(std::wstring const& oldPath, std::wstring const& newPath);

        // 1.13 "remember each file's zoom": manual ratios are remembered per
        // file and view slot and take precedence over both fit-mode scopes.
        static bool RememberFileZoom();
        static void SaveRememberFileZoom(bool value);
        static std::optional<double> RememberedFileZoom(std::wstring const& path, ZoomSlot slot, bool touch = false);
        static void RememberFileZoom(std::wstring const& path, ZoomSlot slot, double factor);
        static bool ForgetFileZoom(std::wstring const& path, ZoomSlot slot);

        // 1.13 picture double-click return target and first/last boundary hint.
        static DoubleClickReturn PictureDoubleClickReturn();
        static void SavePictureDoubleClickReturn(DoubleClickReturn value);
        static bool PictureBoundaryHint();
        static void SavePictureBoundaryHint(bool value);

        // 1.13.2 Esc policy for a clean reading/browsing state. It lives with
        // the reading preferences, so restoring picture defaults never resets it.
        static EscapeAction ReaderEscapeAction();
        static void SaveReaderEscapeAction(EscapeAction value);

        // 1.13.1 immersive fullscreen: reveal the bottom reading bar while the
        // pointer rests near the bottom edge.
        static bool ImmersiveBottomBarHover();
        static void SaveImmersiveBottomBarHover(bool value);

        // 1.14 reading HUD and file tree preferences. HUD pinning is shared by
        // PDF tabs and by all e-book tabs respectively; manual folding remains
        // per tab. Page turns only wake the HUD when the user opts in.
        static bool ShowHudOnPageChange();
        static void SaveShowHudOnPageChange(bool value);
        static bool PdfHudPinned();
        static void SavePdfHudPinned(bool value);
        static bool EbookHudPinned();
        static void SaveEbookHudPinned(bool value);
        static bool ShowToolbarPageCounter();
        static void SaveShowToolbarPageCounter(bool value);
        static bool ShowToolbarCollapseButton();
        static void SaveShowToolbarCollapseButton(bool value);
        static bool ShowBottomBarCollapseButton();
        static void SaveShowBottomBarCollapseButton(bool value);
        static bool MarkdownFormatFolded();
        static void SaveMarkdownFormatFolded(bool value);
        static bool DocumentToolbarFolded();
        static void SaveDocumentToolbarFolded(bool value);
        static bool PdfHudFolded();
        static void SavePdfHudFolded(bool value);
        static bool EbookHudFolded();
        static void SaveEbookHudFolded(bool value);
        static bool ImageFilmstripOpen();
        static void SaveImageFilmstripOpen(bool value);
        static double FileTreeWidth();
        static void SaveFileTreeWidth(double width);

        // UWP can reliably remember the main window size, not its position or
        // maximized/full-screen state (the window is owned by the shell).
        static bool RememberWindowSize();
        static void SaveRememberWindowSize(bool value);
        static std::pair<double, double> SavedWindowSize();
        static void SaveWindowSize(double width, double height);
        static bool ImageHoverThumbnail();
        static void SaveImageHoverThumbnail(bool value);

        // Picture-viewer background preference, separate from the reading
        // paper preference. A user preset is stored by its stable ID.
        static ImageBackgroundPreference LoadImageBackground();
        static void SaveImageBackground(ImageBackgroundPreference const& pref);

        // Restores the reader/window preferences to their UWP defaults. Theme,
        // fonts, plugin preferences and user files are handled separately.
        static void ResetReaderDefaults();
    };
}
