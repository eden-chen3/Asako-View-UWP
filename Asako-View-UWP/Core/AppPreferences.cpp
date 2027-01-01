#include "pch.h"
#include "Core/AppPreferences.h"
#include <array>
#include <fstream>
#include <iterator>

using namespace winrt;
using namespace winrt::Windows::Data::Json;
using namespace winrt::Windows::Storage;

namespace asako
{
    namespace
    {
        constexpr wchar_t const* kKeySourceWordWrap = L"SourceWordWrap";
        constexpr wchar_t const* kKeyPdfDefaultDoublePage = L"PdfDefaultDoublePage";
        constexpr wchar_t const* kKeyPdfDefaultNightPaper = L"PdfDefaultNightPaper";
        constexpr wchar_t const* kKeyPdfDefaultPaper = L"PdfDefaultPaperPreset";
        constexpr wchar_t const* kKeyReadingPaperId = L"ReadingPaperPresetId";
        constexpr wchar_t const* kKeyPdfDefaultZoomMode = L"PdfDefaultZoomMode";
        constexpr wchar_t const* kKeyPdfPageImageDpi = L"PdfPageImageDpi";
        constexpr wchar_t const* kKeyPdfPageImageQuality = L"PdfPageImageQuality";
        constexpr wchar_t const* kKeyVerticalTabsWidth = L"VerticalTabsWidth";
        constexpr wchar_t const* kKeyPictureDefaultZoomMode = L"PictureDefaultZoomMode";
        constexpr wchar_t const* kKeyPictureZoomScope = L"PictureZoomScope";
        constexpr wchar_t const* kKeyRememberFileZoom = L"RememberFileZoom";
        constexpr wchar_t const* kKeyPictureDoubleClickReturn = L"PictureDoubleClickReturn";
        constexpr wchar_t const* kKeyPictureBoundaryHint = L"PictureBoundaryHint";
        constexpr wchar_t const* kKeyEscapeAction = L"EscapeAction";
        constexpr wchar_t const* kKeyImmersiveBottomBarHover = L"ImmersiveBottomBarHover";
        constexpr wchar_t const* kKeyShowHudOnPageChange = L"ShowHudOnPageChange";
        constexpr wchar_t const* kKeyPdfHudPinned = L"PdfHudPinned";
        constexpr wchar_t const* kKeyEbookHudPinned = L"EbookHudPinned";
        constexpr wchar_t const* kKeyShowToolbarPageCounter = L"ShowToolbarPageCounter";
        constexpr wchar_t const* kKeyShowToolbarCollapseButton = L"ShowToolbarCollapseButton";
        constexpr wchar_t const* kKeyShowBottomBarCollapseButton = L"ShowBottomBarCollapseButton";
        constexpr wchar_t const* kKeyMarkdownFormatFolded = L"MarkdownFormatFolded";
        constexpr wchar_t const* kKeyDocumentToolbarFolded = L"DocumentToolbarFolded";
        constexpr wchar_t const* kKeyPdfHudFolded = L"PdfHudFolded";
        constexpr wchar_t const* kKeyEbookHudFolded = L"EbookHudFolded";
        constexpr wchar_t const* kKeyImageFilmstripOpen = L"ImageFilmstripOpen";
        constexpr wchar_t const* kKeyFileTreeWidth = L"FileTreeWidth";
        constexpr double kFileTreeWidthDefault = 268.0;
        constexpr double kFileTreeWidthMin = 200.0;
        constexpr double kFileTreeWidthMax = 480.0;
        constexpr wchar_t const* kKeyRememberWindowSize = L"RememberWindowSize";
        constexpr wchar_t const* kKeySavedWindowWidth = L"SavedWindowWidth";
        constexpr wchar_t const* kKeySavedWindowHeight = L"SavedWindowHeight";
        constexpr wchar_t const* kKeyImageHoverThumbnail = L"ImageHoverThumbnail";
        constexpr wchar_t const* kKeyImageBackgroundChoice = L"ImageBackgroundChoice";
        constexpr wchar_t const* kKeyImageBackgroundPaperId = L"ImageBackgroundPaperId";
        constexpr wchar_t const* kPictureZoomMemoryFile = L"picture_zoom_modes.json";
        constexpr wchar_t const* kPaperPresetsFile = L"paper_presets.json";
        constexpr size_t kPictureZoomMemoryLimit = 512;
        constexpr size_t kPaperPresetLimit = 32;

        bool LoadBool(wchar_t const* key, bool fallback)
        {
            try
            {
                auto value = ApplicationData::Current().LocalSettings().Values().TryLookup(key);
                if (value) return unbox_value_or<bool>(value, fallback);
            }
            catch (...) {}
            return fallback;
        }

        void SaveBool(wchar_t const* key, bool value)
        {
            try
            {
                ApplicationData::Current().LocalSettings().Values().Insert(key, box_value(value));
            }
            catch (...) {}
        }

        int LoadInt(wchar_t const* key, int fallback)
        {
            try
            {
                auto value = ApplicationData::Current().LocalSettings().Values().TryLookup(key);
                if (value) return unbox_value_or<int>(value, fallback);
            }
            catch (...) {}
            return fallback;
        }

        void SaveInt(wchar_t const* key, int value)
        {
            try
            {
                ApplicationData::Current().LocalSettings().Values().Insert(key, box_value(value));
            }
            catch (...) {}
        }

        double LoadDouble(wchar_t const* key, double fallback)
        {
            try
            {
                auto value = ApplicationData::Current().LocalSettings().Values().TryLookup(key);
                if (value) return unbox_value_or<double>(value, fallback);
            }
            catch (...) {}
            return fallback;
        }

        void SaveDouble(wchar_t const* key, double value)
        {
            try
            {
                ApplicationData::Current().LocalSettings().Values().Insert(key, box_value(value));
            }
            catch (...) {}
        }

        std::wstring LoadString(wchar_t const* key, std::wstring fallback = {})
        {
            try
            {
                auto value = ApplicationData::Current().LocalSettings().Values().TryLookup(key);
                if (value)
                {
                    const auto text = unbox_value_or<winrt::hstring>(value, winrt::hstring{});
                    return std::wstring(text.c_str(), text.size());
                }
            }
            catch (...) {}
            return fallback;
        }

        void SaveString(wchar_t const* key, std::wstring const& value)
        {
            try
            {
                ApplicationData::Current().LocalSettings().Values().Insert(
                    key, box_value(winrt::hstring(value)));
            }
            catch (...) {}
        }

        std::wstring TrimPaperName(std::wstring const& text)
        {
            const auto isSpace = [](wchar_t c)
            {
                return c == L' ' || c == L'\t' || c == L'\r' || c == L'\n' || c == 0x3000;
            };
            size_t first = 0;
            size_t last = text.size();
            while (first < last && isSpace(text[first])) ++first;
            while (last > first && isSpace(text[last - 1])) --last;
            return text.substr(first, last - first);
        }

        bool ValidPaperName(wchar_t const* text, size_t length)
        {
            if (length == 0 || length > 40) return false;
            for (size_t i = 0; i < length; ++i)
            {
                const wchar_t c = text[i];
                if (c < 0x20 || c == 0x7F) return false;
            }
            return true;
        }

        bool SamePaperName(std::wstring const& a, std::wstring const& b)
        {
            return a.size() == b.size() &&
                CompareStringOrdinal(a.c_str(), static_cast<int>(a.size()),
                    b.c_str(), static_cast<int>(b.size()), TRUE) == CSTR_EQUAL;
        }

        bool ValidPaperId(std::wstring const& id)
        {
            if (id.rfind(L"custom:", 0) != 0) return false;
            const size_t suffixLength = id.size() - 7;
            if (suffixLength == 0 || suffixLength > 64) return false;
            for (size_t i = 7; i < id.size(); ++i)
            {
                const wchar_t c = id[i];
                if (c < 0x20 || c == 0x7F) return false;
            }
            return true;
        }

        std::wstring NewPaperPresetId(std::vector<PaperPresetInfo> const& existing)
        {
            static std::atomic<uint64_t> counter{ 0 };
            const uint64_t seed = static_cast<uint64_t>(GetTickCount64()) ^
                (static_cast<uint64_t>(GetCurrentProcessId()) << 32);
            for (int attempt = 0; attempt < 256; ++attempt)
            {
                const uint64_t value = seed ^
                    (counter.fetch_add(1, std::memory_order_relaxed) * 0x9E3779B97F4A7C15ull);
                wchar_t buffer[48]{};
                swprintf_s(buffer, L"custom:%016llX", static_cast<unsigned long long>(value));
                std::wstring id = buffer;
                bool used = false;
                for (const auto& info : existing)
                {
                    if (info.id == id) { used = true; break; }
                }
                if (!used) return id;
            }
            return {};
        }

        struct PaperPresetInput
        {
            std::wstring name;
            uint32_t paperRgb = 0;
            uint32_t inkRgb = 0;
            bool autoInk = true;
        };

        bool PreparePaperPresetInput(
            std::wstring const& rawName,
            uint32_t paperRgb,
            bool autoInk,
            uint32_t inkRgb,
            std::wstring const& skipId,
            PaperPresetInput& out,
            std::wstring& error)
        {
            const auto name = TrimPaperName(rawName);
            if (name.empty()) { error = L"请输入预设名称"; return false; }
            if (name.size() > 40) { error = L"预设名称不能超过 40 个字符"; return false; }
            if (!ValidPaperName(name.c_str(), name.size()))
            {
                error = L"预设名称不能包含控制字符";
                return false;
            }
            if (paperRgb > 0xFFFFFFu) { error = L"纸色无效，请使用 #RRGGBB"; return false; }
            if (!autoInk && inkRgb > 0xFFFFFFu)
            {
                error = L"文字色无效，请使用 #RRGGBB";
                return false;
            }
            uint32_t resolvedInk = inkRgb;
            if (autoInk)
            {
                resolvedInk = paper_color::AutomaticInk(paperRgb);
            }
            else if (paper_color::Contrast(paperRgb, inkRgb) < 1.5)
            {
                error = L"文字色与纸色对比度太低，请调整颜色";
                return false;
            }
            for (const auto& existing : AppPreferences::AllPaperPresets())
            {
                if (!skipId.empty() && existing.id == skipId) continue;
                if (SamePaperName(existing.name, name))
                {
                    error = L"已存在同名预设";
                    return false;
                }
            }
            out.name = name;
            out.paperRgb = paperRgb;
            out.inkRgb = resolvedInk;
            out.autoInk = autoInk;
            return true;
        }

        std::string WideToUtf8(std::wstring const& text)
        {
            if (text.empty()) return {};
            const int needed = WideCharToMultiByte(CP_UTF8, 0, text.data(), static_cast<int>(text.size()), nullptr, 0, nullptr, nullptr);
            if (needed <= 0) return {};
            std::string result(static_cast<size_t>(needed), '\0');
            WideCharToMultiByte(CP_UTF8, 0, text.data(), static_cast<int>(text.size()), result.data(), needed, nullptr, nullptr);
            return result;
        }

        std::wstring Utf8ToWide(std::string const& text)
        {
            if (text.empty()) return {};
            const int needed = MultiByteToWideChar(CP_UTF8, 0, text.data(), static_cast<int>(text.size()), nullptr, 0);
            if (needed <= 0) return {};
            std::wstring result(static_cast<size_t>(needed), L'\0');
            MultiByteToWideChar(CP_UTF8, 0, text.data(), static_cast<int>(text.size()), result.data(), needed);
            return result;
        }

        constexpr int kZoomSlotCount = 4;

        const wchar_t* ZoomSlotKey(ZoomSlot slot)
        {
            switch (slot)
            {
            case ZoomSlot::Page: return L"page";
            case ZoomSlot::Reading: return L"reading";
            case ZoomSlot::Source: return L"source";
            default: return L"picture";
            }
        }

        // Same acceptance ranges as the desktop configuration so a record
        // written by either side stays readable.
        bool ValidZoomTicks(ZoomSlot slot, uint32_t ticks)
        {
            switch (slot)
            {
            case ZoomSlot::Page: return ticks >= 1000 && ticks <= 640000;
            case ZoomSlot::Picture: return ticks >= 10 && ticks <= 640000;
            default: return ticks >= 2500 && ticks <= 50000;
            }
        }

        // 1.13: a record keeps an optional fit mode plus optional manual ratios
        // per view slot. A record with neither must not occupy a slot.
        struct PictureZoomMemoryEntry
        {
            std::wstring path;
            bool hasMode = false;
            int mode = 0;
            std::array<uint32_t, kZoomSlotCount> manualTicks{};
            std::array<bool, kZoomSlotCount> hasManual{};

            bool HasAnyManual() const
            {
                for (bool value : hasManual)
                {
                    if (value) return true;
                }
                return false;
            }

            bool Keepable() const { return hasMode || HasAnyManual(); }
        };

        std::wstring PictureZoomMemoryPath()
        {
            try
            {
                return std::wstring(ApplicationData::Current().LocalFolder().Path().c_str()) + L"\\" + kPictureZoomMemoryFile;
            }
            catch (...) {}
            return {};
        }

        std::vector<PictureZoomMemoryEntry> LoadPictureZoomMemory()
        {
            std::vector<PictureZoomMemoryEntry> entries;
            try
            {
                const auto path = PictureZoomMemoryPath();
                if (path.empty()) return entries;
                std::ifstream input(path, std::ios::binary);
                if (!input) return entries;
                const std::string text((std::istreambuf_iterator<char>(input)), std::istreambuf_iterator<char>());
                if (text.empty()) return entries;
                const auto wide = Utf8ToWide(text);
                auto array = JsonArray::Parse(hstring(wide));
                const uint32_t count = array.Size();
                for (uint32_t i = 0; i < count && entries.size() < kPictureZoomMemoryLimit; ++i)
                {
                    try
                    {
                        auto item = array.GetObjectAt(i);
                        PictureZoomMemoryEntry entry;
                        entry.path = std::wstring(item.GetNamedString(L"path", L""));
                        if (entry.path.empty()) continue;
                        if (item.HasKey(L"mode"))
                        {
                            const double mode = item.GetNamedNumber(L"mode", -1.0);
                            if (std::isfinite(mode) && mode >= 0.0 && mode <= 2.0 && std::floor(mode) == mode)
                            {
                                entry.hasMode = true;
                                entry.mode = static_cast<int>(mode);
                            }
                        }
                        if (item.HasKey(L"manual"))
                        {
                            auto manual = item.GetNamedObject(L"manual");
                            for (int slotIndex = 0; slotIndex < kZoomSlotCount; ++slotIndex)
                            {
                                const auto slot = static_cast<ZoomSlot>(slotIndex);
                                const wchar_t* key = ZoomSlotKey(slot);
                                if (!manual.HasKey(key)) continue;
                                const double ticks = manual.GetNamedNumber(key, 0.0);
                                if (!std::isfinite(ticks) || ticks < 1.0 || ticks > 4294967295.0 ||
                                    std::floor(ticks) != ticks)
                                {
                                    continue;
                                }
                                const uint32_t value = static_cast<uint32_t>(ticks);
                                if (!ValidZoomTicks(slot, value)) continue;
                                entry.manualTicks[slotIndex] = value;
                                entry.hasManual[slotIndex] = true;
                            }
                        }
                        if (!entry.Keepable()) continue;
                        bool duplicate = false;
                        for (auto const& existing : entries)
                        {
                            if (existing.path == entry.path)
                            {
                                duplicate = true;
                                break;
                            }
                        }
                        if (!duplicate) entries.push_back(std::move(entry));
                    }
                    catch (...) {}
                }
            }
            catch (...) {}
            return entries;
        }

        void SavePictureZoomMemory(std::vector<PictureZoomMemoryEntry> const& entries)
        {
            try
            {
                const auto path = PictureZoomMemoryPath();
                if (path.empty()) return;
                JsonArray array;
                size_t count = 0;
                for (const auto& entry : entries)
                {
                    if (count++ >= kPictureZoomMemoryLimit) break;
                    if (entry.path.empty() || !entry.Keepable()) continue;
                    JsonObject item;
                    item.Insert(L"path", JsonValue::CreateStringValue(hstring(entry.path)));
                    if (entry.hasMode) item.Insert(L"mode", JsonValue::CreateNumberValue(entry.mode));
                    if (entry.HasAnyManual())
                    {
                        JsonObject manual;
                        for (int slotIndex = 0; slotIndex < kZoomSlotCount; ++slotIndex)
                        {
                            if (!entry.hasManual[slotIndex]) continue;
                            manual.Insert(ZoomSlotKey(static_cast<ZoomSlot>(slotIndex)),
                                JsonValue::CreateNumberValue(static_cast<double>(entry.manualTicks[slotIndex])));
                        }
                        item.Insert(L"manual", manual);
                    }
                    array.Append(item);
                }
                const auto json = array.Stringify();
                const auto utf8 = WideToUtf8(std::wstring(json.c_str(), json.size()));
                std::ofstream output(path, std::ios::binary | std::ios::trunc);
                if (!output) return;
                output.write(utf8.data(), static_cast<std::streamsize>(utf8.size()));
            }
            catch (...) {}
        }

        std::wstring PaperPresetsPath()
        {
            try
            {
                return std::wstring(ApplicationData::Current().LocalFolder().Path().c_str()) + L"\\" + kPaperPresetsFile;
            }
            catch (...) {}
            return {};
        }

        std::vector<PaperPresetInfo> LoadCustomPaperPresets()
        {
            std::vector<PaperPresetInfo> presets;
            try
            {
                const auto path = PaperPresetsPath();
                if (path.empty()) return presets;
                std::ifstream input(path, std::ios::binary);
                if (!input) return presets;
                const std::string text((std::istreambuf_iterator<char>(input)), std::istreambuf_iterator<char>());
                if (text.empty()) return presets;
                const auto wide = Utf8ToWide(text);
                auto array = JsonArray::Parse(hstring(wide));
                const auto builtins = BuiltinPaperPresets();
                const uint32_t count = (std::min)(array.Size(), static_cast<uint32_t>(kPaperPresetLimit));
                for (uint32_t i = 0; i < count; ++i)
                {
                    try
                    {
                        auto item = array.GetObjectAt(i);
                        const auto rawName = std::wstring(item.GetNamedString(L"name", L""));
                        const auto name = TrimPaperName(rawName);
                        if (!ValidPaperName(name.c_str(), name.size())) continue;
                        const double paperValue = item.GetNamedNumber(L"paper", -1.0);
                        if (!std::isfinite(paperValue) || paperValue < 0.0 || paperValue > 16777215.0 ||
                            std::floor(paperValue) != paperValue)
                        {
                            continue;
                        }
                        const uint32_t paperRgb = static_cast<uint32_t>(paperValue);
                        const bool autoInk = item.GetNamedBoolean(L"autoInk", true);
                        uint32_t inkRgb = 0;
                        if (autoInk)
                        {
                            inkRgb = paper_color::AutomaticInk(paperRgb);
                        }
                        else
                        {
                            const double inkValue = item.GetNamedNumber(L"ink", -1.0);
                            if (!std::isfinite(inkValue) || inkValue < 0.0 || inkValue > 16777215.0 ||
                                std::floor(inkValue) != inkValue)
                            {
                                continue;
                            }
                            inkRgb = static_cast<uint32_t>(inkValue);
                            if (paper_color::Contrast(paperRgb, inkRgb) < 1.5) continue;
                        }
                        bool duplicate = false;
                        for (const auto& builtin : builtins)
                        {
                            if (SamePaperName(builtin.name, name)) { duplicate = true; break; }
                        }
                        if (!duplicate)
                        {
                            for (const auto& existing : presets)
                            {
                                if (SamePaperName(existing.name, name)) { duplicate = true; break; }
                            }
                        }
                        if (duplicate) continue;
                        std::wstring id;
                        try
                        {
                            const auto savedId = std::wstring(item.GetNamedString(L"id", L""));
                            if (ValidPaperId(savedId)) id = savedId;
                        }
                        catch (...) {}
                        if (id.empty()) id = L"custom:" + name;
                        bool duplicateId = false;
                        for (const auto& existing : presets)
                        {
                            if (existing.id == id) { duplicateId = true; break; }
                        }
                        if (duplicateId) continue;
                        PaperPresetInfo info;
                        info.id = std::move(id);
                        info.name = name;
                        info.paperRgb = paperRgb;
                        info.inkRgb = inkRgb;
                        info.custom = true;
                        info.autoInk = autoInk;
                        presets.push_back(std::move(info));
                    }
                    catch (...) {}
                }
            }
            catch (...) {}
            return presets;
        }

        void SaveCustomPaperPresets(std::vector<PaperPresetInfo> const& presets)
        {
            try
            {
                const auto path = PaperPresetsPath();
                if (path.empty()) return;
                JsonArray array;
                size_t count = 0;
                for (const auto& info : presets)
                {
                    if (count++ >= kPaperPresetLimit) break;
                    JsonObject item;
                    item.Insert(L"id", JsonValue::CreateStringValue(hstring(info.id)));
                    item.Insert(L"name", JsonValue::CreateStringValue(hstring(info.name)));
                    item.Insert(L"paper", JsonValue::CreateNumberValue(static_cast<double>(info.paperRgb)));
                    item.Insert(L"autoInk", JsonValue::CreateBooleanValue(info.autoInk));
                    item.Insert(L"ink", JsonValue::CreateNumberValue(static_cast<double>(info.inkRgb)));
                    array.Append(item);
                }
                const auto json = array.Stringify();
                const auto utf8 = WideToUtf8(std::wstring(json.c_str(), json.size()));
                std::ofstream output(path, std::ios::binary | std::ios::trunc);
                if (!output) return;
                output.write(utf8.data(), static_cast<std::streamsize>(utf8.size()));
            }
            catch (...) {}
        }
    }

    bool AppPreferences::SourceWordWrap()
    {
        return LoadBool(kKeySourceWordWrap, false);
    }

    void AppPreferences::SaveSourceWordWrap(bool value)
    {
        SaveBool(kKeySourceWordWrap, value);
    }

    bool AppPreferences::PdfDefaultDoublePage()
    {
        return LoadBool(kKeyPdfDefaultDoublePage, false);
    }

    void AppPreferences::SavePdfDefaultDoublePage(bool value)
    {
        SaveBool(kKeyPdfDefaultDoublePage, value);
    }

    PaperStyle AppPreferences::DefaultReadingPaper()
    {
        const auto findById = [](std::wstring const& id, PaperPresetInfo& found) -> bool
        {
            for (const auto& info : AllPaperPresets())
            {
                if (info.id == id) { found = info; return true; }
            }
            return false;
        };
        const auto savedId = LoadString(kKeyReadingPaperId, {});
        if (!savedId.empty())
        {
            PaperPresetInfo info;
            if (findById(savedId, info)) return MakePaperStyle(info);
            // The saved preset was deleted or the file was edited externally.
            return MakePaperStyle(PaperPreset::Original);
        }
        // Migrate 1.12.0 UWP first-step preferences read-only. The old
        // night-paper toggle becomes Dark; the old enum becomes the matching
        // built-in preset. New saves use ReadingPaperPresetId.
        const int saved = LoadInt(kKeyPdfDefaultPaper, -1);
        if (saved >= static_cast<int>(PaperPreset::Original) &&
            saved <= static_cast<int>(PaperPreset::Green))
        {
            return MakePaperStyle(static_cast<PaperPreset>(saved));
        }
        if (LoadBool(kKeyPdfDefaultNightPaper, false)) return MakePaperStyle(PaperPreset::Dark);
        return MakePaperStyle(PaperPreset::Original);
    }

    void AppPreferences::SaveDefaultReadingPaper(std::wstring const& id)
    {
        bool found = false;
        for (const auto& info : AllPaperPresets())
        {
            if (info.id == id) { found = true; break; }
        }
        SaveString(kKeyReadingPaperId, found ? id : std::wstring(L"original"));
    }

    std::vector<PaperPresetInfo> AppPreferences::CustomPaperPresets()
    {
        return LoadCustomPaperPresets();
    }

    std::vector<PaperPresetInfo> AppPreferences::AllPaperPresets()
    {
        auto presets = BuiltinPaperPresets();
        auto custom = LoadCustomPaperPresets();
        presets.insert(presets.end(), custom.begin(), custom.end());
        return presets;
    }

    std::pair<bool, std::wstring> AppPreferences::AddCustomPaperPreset(
        std::wstring const& rawName, uint32_t paperRgb, bool autoInk, uint32_t inkRgb)
    {
        PaperPresetInput input;
        std::wstring error;
        if (!PreparePaperPresetInput(rawName, paperRgb, autoInk, inkRgb, {}, input, error))
        {
            return { false, error };
        }
        auto presets = LoadCustomPaperPresets();
        if (presets.size() >= kPaperPresetLimit)
        {
            return { false, L"最多保存 32 个自定义预设，请先删除旧预设" };
        }
        const auto id = NewPaperPresetId(presets);
        if (id.empty()) return { false, L"无法生成唯一的预设 ID" };
        PaperPresetInfo info;
        info.id = id;
        info.name = input.name;
        info.paperRgb = input.paperRgb;
        info.inkRgb = input.inkRgb;
        info.custom = true;
        info.autoInk = input.autoInk;
        presets.push_back(std::move(info));
        SaveCustomPaperPresets(presets);
        return { true, id };
    }

    std::pair<bool, std::wstring> AppPreferences::UpdateCustomPaperPreset(
        std::wstring const& id, std::wstring const& rawName, uint32_t paperRgb, bool autoInk, uint32_t inkRgb)
    {
        if (id.rfind(L"custom:", 0) != 0) return { false, L"只能编辑自定义预设" };
        auto presets = LoadCustomPaperPresets();
        const auto it = std::find_if(presets.begin(), presets.end(),
            [&](PaperPresetInfo const& info) { return info.id == id; });
        if (it == presets.end()) return { false, L"找不到要编辑的预设" };
        PaperPresetInput input;
        std::wstring error;
        if (!PreparePaperPresetInput(rawName, paperRgb, autoInk, inkRgb, id, input, error))
        {
            return { false, error };
        }
        it->name = input.name;
        it->paperRgb = input.paperRgb;
        it->inkRgb = input.inkRgb;
        it->autoInk = input.autoInk;
        it->custom = true;
        SaveCustomPaperPresets(presets);
        return { true, id };
    }

    std::pair<bool, std::wstring> AppPreferences::CopyCustomPaperPreset(std::wstring const& id)
    {
        if (id == L"original") return { false, L"原始显示不能复制为纸面预设" };
        const auto all = AllPaperPresets();
        PaperPresetInfo source;
        bool found = false;
        for (const auto& info : all)
        {
            if (info.id == id) { source = info; found = true; break; }
        }
        if (!found) return { false, L"找不到要复制的预设" };
        for (int attempt = 0; attempt < 100; ++attempt)
        {
            const auto candidate = MakePaperCopyName(source.name, attempt);
            if (candidate.empty() || candidate.size() > 40) continue;
            bool duplicate = false;
            for (const auto& info : all)
            {
                if (SamePaperName(info.name, candidate)) { duplicate = true; break; }
            }
            if (duplicate) continue;
            return AddCustomPaperPreset(candidate, source.paperRgb, source.autoInk, source.inkRgb);
        }
        return { false, L"无法生成唯一的副本名称" };
    }

    bool AppPreferences::DeleteCustomPaperPreset(std::wstring const& id)
    {
        if (id.rfind(L"custom:", 0) != 0) return false;
        auto presets = LoadCustomPaperPresets();
        const auto it = std::find_if(presets.begin(), presets.end(),
            [&](PaperPresetInfo const& info) { return info.id == id; });
        if (it == presets.end()) return false;
        presets.erase(it);
        SaveCustomPaperPresets(presets);
        if (LoadString(kKeyReadingPaperId, {}) == id)
        {
            SaveString(kKeyReadingPaperId, L"original");
        }
        if (LoadString(kKeyImageBackgroundPaperId, {}) == id)
        {
            SaveInt(kKeyImageBackgroundChoice, static_cast<int>(ImageBackgroundChoice::Transparent));
            SaveString(kKeyImageBackgroundPaperId, L"");
        }
        return true;
    }

    PictureZoomMode AppPreferences::PdfDefaultZoomMode()
    {
        const int value = LoadInt(kKeyPdfDefaultZoomMode, static_cast<int>(PictureZoomMode::FitWindow));
        if (value < 0 || value > 2) return PictureZoomMode::FitWindow;
        return static_cast<PictureZoomMode>(value);
    }

    void AppPreferences::SavePdfDefaultZoomMode(PictureZoomMode mode)
    {
        int value = static_cast<int>(mode);
        if (value < 0 || value > 2) value = static_cast<int>(PictureZoomMode::FitWindow);
        SaveInt(kKeyPdfDefaultZoomMode, value);
    }

    int AppPreferences::PdfPageImageDpi()
    {
        const int value = LoadInt(kKeyPdfPageImageDpi, 200);
        return (value == 150 || value == 200 || value == 300) ? value : 200;
    }

    void AppPreferences::SavePdfPageImageDpi(int dpi)
    {
        if (dpi != 150 && dpi != 200 && dpi != 300) dpi = 200;
        SaveInt(kKeyPdfPageImageDpi, dpi);
    }

    int AppPreferences::PdfPageImageQuality()
    {
        const int value = LoadInt(kKeyPdfPageImageQuality, 90);
        return (value >= 1 && value <= 100) ? value : 90;
    }

    void AppPreferences::SavePdfPageImageQuality(int quality)
    {
        if (quality < 1 || quality > 100) quality = 90;
        SaveInt(kKeyPdfPageImageQuality, quality);
    }

    double AppPreferences::VerticalTabsWidth()
    {
        try
        {
            auto value = ApplicationData::Current().LocalSettings().Values().TryLookup(kKeyVerticalTabsWidth);
            if (value)
            {
                double width = unbox_value_or<double>(value, 220.0);
                if (!std::isfinite(width)) return 220.0;
                return std::clamp(width, 160.0, 400.0);
            }
        }
        catch (...) {}
        return 220.0;
    }

    void AppPreferences::SaveVerticalTabsWidth(double width)
    {
        try
        {
            const double clamped = std::clamp(width, 160.0, 400.0);
            ApplicationData::Current().LocalSettings().Values().Insert(kKeyVerticalTabsWidth, box_value(clamped));
        }
        catch (...) {}
    }

    PictureZoomMode AppPreferences::PictureDefaultZoomMode()
    {
        const int value = LoadInt(kKeyPictureDefaultZoomMode, static_cast<int>(PictureZoomMode::FitWindow));
        if (value < 0 || value > 2) return PictureZoomMode::FitWindow;
        return static_cast<PictureZoomMode>(value);
    }

    void AppPreferences::SavePictureDefaultZoomMode(PictureZoomMode mode)
    {
        const int value = std::clamp(static_cast<int>(mode), 0, 2);
        SaveInt(kKeyPictureDefaultZoomMode, value);
    }

    PictureZoomScope AppPreferences::PictureZoomScopeValue()
    {
        const int value = LoadInt(kKeyPictureZoomScope, static_cast<int>(PictureZoomScope::Global));
        return value == static_cast<int>(PictureZoomScope::PerImage) ? PictureZoomScope::PerImage : PictureZoomScope::Global;
    }

    void AppPreferences::SavePictureZoomScope(PictureZoomScope scope)
    {
        SaveInt(kKeyPictureZoomScope, scope == PictureZoomScope::PerImage ? 1 : 0);
    }

    int AppPreferences::RememberedPictureZoom(std::wstring const& path, bool touch)
    {
        if (path.empty()) return -1;
        auto entries = LoadPictureZoomMemory();
        for (size_t i = 0; i < entries.size(); ++i)
        {
            if (entries[i].path != path) continue;
            const bool hasMode = entries[i].hasMode;
            const int mode = entries[i].mode;
            if (touch && i > 0)
            {
                auto entry = std::move(entries[i]);
                entries.erase(entries.begin() + static_cast<std::ptrdiff_t>(i));
                entries.insert(entries.begin(), std::move(entry));
                SavePictureZoomMemory(entries);
            }
            // A record that only carries manual ratios follows the default mode.
            return hasMode ? mode : -1;
        }
        return -1;
    }

    void AppPreferences::RememberPictureZoom(std::wstring const& path, PictureZoomMode mode)
    {
        if (path.empty()) return;
        const int value = std::clamp(static_cast<int>(mode), 0, 2);
        auto entries = LoadPictureZoomMemory();
        for (size_t i = 0; i < entries.size(); ++i)
        {
            if (entries[i].path != path) continue;
            // Keep the manual ratios of this file; only the fit mode changes.
            auto entry = std::move(entries[i]);
            entry.hasMode = true;
            entry.mode = value;
            entries.erase(entries.begin() + static_cast<std::ptrdiff_t>(i));
            entries.insert(entries.begin(), std::move(entry));
            SavePictureZoomMemory(entries);
            return;
        }
        PictureZoomMemoryEntry entry;
        entry.path = path;
        entry.hasMode = true;
        entry.mode = value;
        entries.insert(entries.begin(), std::move(entry));
        if (entries.size() > kPictureZoomMemoryLimit) entries.resize(kPictureZoomMemoryLimit);
        SavePictureZoomMemory(entries);
    }

    void AppPreferences::RenamePictureZoomMemory(std::wstring const& oldPath, std::wstring const& newPath)
    {
        if (oldPath.empty() || newPath.empty() || oldPath == newPath) return;
        auto entries = LoadPictureZoomMemory();
        std::optional<PictureZoomMemoryEntry> moved;
        for (size_t i = 0; i < entries.size(); ++i)
        {
            if (entries[i].path != oldPath) continue;
            moved = std::move(entries[i]);
            entries.erase(entries.begin() + static_cast<std::ptrdiff_t>(i));
            break;
        }
        if (!moved) return;
        // The renamed record replaces anything already stored for the new path.
        entries.erase(std::remove_if(entries.begin(), entries.end(), [&](PictureZoomMemoryEntry const& entry)
        {
            return entry.path == newPath;
        }), entries.end());
        moved->path = newPath;
        entries.insert(entries.begin(), std::move(*moved));
        if (entries.size() > kPictureZoomMemoryLimit) entries.resize(kPictureZoomMemoryLimit);
        SavePictureZoomMemory(entries);
    }

    bool AppPreferences::RememberFileZoom()
    {
        return LoadBool(kKeyRememberFileZoom, true);
    }

    void AppPreferences::SaveRememberFileZoom(bool value)
    {
        SaveBool(kKeyRememberFileZoom, value);
    }

    std::optional<double> AppPreferences::RememberedFileZoom(std::wstring const& path, ZoomSlot slot, bool touch)
    {
        if (path.empty()) return std::nullopt;
        const int index = std::clamp(static_cast<int>(slot), 0, kZoomSlotCount - 1);
        auto entries = LoadPictureZoomMemory();
        for (size_t i = 0; i < entries.size(); ++i)
        {
            if (entries[i].path != path) continue;
            const bool has = entries[i].hasManual[index];
            const uint32_t ticks = entries[i].manualTicks[index];
            if (touch && i > 0)
            {
                auto entry = std::move(entries[i]);
                entries.erase(entries.begin() + static_cast<std::ptrdiff_t>(i));
                entries.insert(entries.begin(), std::move(entry));
                SavePictureZoomMemory(entries);
            }
            if (!has || !ValidZoomTicks(static_cast<ZoomSlot>(index), ticks)) return std::nullopt;
            return static_cast<double>(ticks) / 10000.0;
        }
        return std::nullopt;
    }

    void AppPreferences::RememberFileZoom(std::wstring const& path, ZoomSlot slot, double factor)
    {
        if (path.empty() || !std::isfinite(factor) || factor <= 0.0) return;
        const int index = std::clamp(static_cast<int>(slot), 0, kZoomSlotCount - 1);
        const double scaled = std::round(factor * 10000.0);
        if (scaled < 1.0 || scaled > 4294967295.0) return;
        const uint32_t ticks = static_cast<uint32_t>(scaled);
        if (!ValidZoomTicks(static_cast<ZoomSlot>(index), ticks)) return;

        auto entries = LoadPictureZoomMemory();
        for (size_t i = 0; i < entries.size(); ++i)
        {
            if (entries[i].path != path) continue;
            auto entry = std::move(entries[i]);
            entry.manualTicks[index] = ticks;
            entry.hasManual[index] = true;
            entries.erase(entries.begin() + static_cast<std::ptrdiff_t>(i));
            entries.insert(entries.begin(), std::move(entry));
            SavePictureZoomMemory(entries);
            return;
        }
        PictureZoomMemoryEntry entry;
        entry.path = path;
        entry.manualTicks[index] = ticks;
        entry.hasManual[index] = true;
        entries.insert(entries.begin(), std::move(entry));
        if (entries.size() > kPictureZoomMemoryLimit) entries.resize(kPictureZoomMemoryLimit);
        SavePictureZoomMemory(entries);
    }

    bool AppPreferences::ForgetFileZoom(std::wstring const& path, ZoomSlot slot)
    {
        if (path.empty()) return false;
        const int index = std::clamp(static_cast<int>(slot), 0, kZoomSlotCount - 1);
        auto entries = LoadPictureZoomMemory();
        for (size_t i = 0; i < entries.size(); ++i)
        {
            if (entries[i].path != path) continue;
            if (!entries[i].hasManual[index]) return false;
            entries[i].hasManual[index] = false;
            entries[i].manualTicks[index] = 0;
            if (!entries[i].Keepable()) entries.erase(entries.begin() + static_cast<std::ptrdiff_t>(i));
            SavePictureZoomMemory(entries);
            return true;
        }
        return false;
    }

    DoubleClickReturn AppPreferences::PictureDoubleClickReturn()
    {
        const int value = LoadInt(kKeyPictureDoubleClickReturn, static_cast<int>(DoubleClickReturn::FitWindow));
        if (value < 0 || value > 2) return DoubleClickReturn::FitWindow;
        return static_cast<DoubleClickReturn>(value);
    }

    void AppPreferences::SavePictureDoubleClickReturn(DoubleClickReturn value)
    {
        SaveInt(kKeyPictureDoubleClickReturn, std::clamp(static_cast<int>(value), 0, 2));
    }

    bool AppPreferences::PictureBoundaryHint()
    {
        return LoadBool(kKeyPictureBoundaryHint, true);
    }

    void AppPreferences::SavePictureBoundaryHint(bool value)
    {
        SaveBool(kKeyPictureBoundaryHint, value);
    }

    EscapeAction AppPreferences::ReaderEscapeAction()
    {
        const int value = LoadInt(kKeyEscapeAction, static_cast<int>(EscapeAction::CloseTabOrWindow));
        if (value < 0 || value > 1) return EscapeAction::CloseTabOrWindow;
        return static_cast<EscapeAction>(value);
    }

    void AppPreferences::SaveReaderEscapeAction(EscapeAction value)
    {
        SaveInt(kKeyEscapeAction, std::clamp(static_cast<int>(value), 0, 1));
    }

    bool AppPreferences::ImmersiveBottomBarHover()
    {
        return LoadBool(kKeyImmersiveBottomBarHover, true);
    }

    void AppPreferences::SaveImmersiveBottomBarHover(bool value)
    {
        SaveBool(kKeyImmersiveBottomBarHover, value);
    }

    bool AppPreferences::ShowHudOnPageChange()
    {
        return LoadBool(kKeyShowHudOnPageChange, false);
    }

    void AppPreferences::SaveShowHudOnPageChange(bool value)
    {
        SaveBool(kKeyShowHudOnPageChange, value);
    }

    bool AppPreferences::PdfHudPinned()
    {
        return LoadBool(kKeyPdfHudPinned, false);
    }

    void AppPreferences::SavePdfHudPinned(bool value)
    {
        SaveBool(kKeyPdfHudPinned, value);
    }

    bool AppPreferences::EbookHudPinned()
    {
        return LoadBool(kKeyEbookHudPinned, false);
    }

    void AppPreferences::SaveEbookHudPinned(bool value)
    {
        SaveBool(kKeyEbookHudPinned, value);
    }

    bool AppPreferences::ShowToolbarPageCounter()
    {
        return LoadBool(kKeyShowToolbarPageCounter, true);
    }

    void AppPreferences::SaveShowToolbarPageCounter(bool value)
    {
        SaveBool(kKeyShowToolbarPageCounter, value);
    }

    bool AppPreferences::ShowToolbarCollapseButton()
    {
        return LoadBool(kKeyShowToolbarCollapseButton, true);
    }

    void AppPreferences::SaveShowToolbarCollapseButton(bool value)
    {
        SaveBool(kKeyShowToolbarCollapseButton, value);
    }

    bool AppPreferences::ShowBottomBarCollapseButton()
    {
        return LoadBool(kKeyShowBottomBarCollapseButton, true);
    }

    void AppPreferences::SaveShowBottomBarCollapseButton(bool value)
    {
        SaveBool(kKeyShowBottomBarCollapseButton, value);
    }

    bool AppPreferences::MarkdownFormatFolded()
    {
        return LoadBool(kKeyMarkdownFormatFolded, false);
    }

    void AppPreferences::SaveMarkdownFormatFolded(bool value)
    {
        SaveBool(kKeyMarkdownFormatFolded, value);
    }

    bool AppPreferences::DocumentToolbarFolded()
    {
        return LoadBool(kKeyDocumentToolbarFolded, false);
    }

    void AppPreferences::SaveDocumentToolbarFolded(bool value)
    {
        SaveBool(kKeyDocumentToolbarFolded, value);
    }

    bool AppPreferences::PdfHudFolded()
    {
        return LoadBool(kKeyPdfHudFolded, false);
    }

    void AppPreferences::SavePdfHudFolded(bool value)
    {
        SaveBool(kKeyPdfHudFolded, value);
    }

    bool AppPreferences::EbookHudFolded()
    {
        return LoadBool(kKeyEbookHudFolded, false);
    }

    void AppPreferences::SaveEbookHudFolded(bool value)
    {
        SaveBool(kKeyEbookHudFolded, value);
    }

    bool AppPreferences::ImageFilmstripOpen()
    {
        return LoadBool(kKeyImageFilmstripOpen, false);
    }

    void AppPreferences::SaveImageFilmstripOpen(bool value)
    {
        SaveBool(kKeyImageFilmstripOpen, value);
    }

    double AppPreferences::FileTreeWidth()
    {
        return std::clamp(LoadDouble(kKeyFileTreeWidth, kFileTreeWidthDefault),
            kFileTreeWidthMin, kFileTreeWidthMax);
    }

    void AppPreferences::SaveFileTreeWidth(double width)
    {
        SaveDouble(kKeyFileTreeWidth, std::clamp(width, kFileTreeWidthMin, kFileTreeWidthMax));
    }

    bool AppPreferences::RememberWindowSize()
    {
        return LoadBool(kKeyRememberWindowSize, false);
    }

    void AppPreferences::SaveRememberWindowSize(bool value)
    {
        SaveBool(kKeyRememberWindowSize, value);
    }

    std::pair<double, double> AppPreferences::SavedWindowSize()
    {
        const double width = LoadDouble(kKeySavedWindowWidth, 0.0);
        const double height = LoadDouble(kKeySavedWindowHeight, 0.0);
        if (!std::isfinite(width) || !std::isfinite(height) || width < 320.0 || height < 240.0)
            return { 0.0, 0.0 };
        return { std::clamp(width, 320.0, 12000.0), std::clamp(height, 240.0, 12000.0) };
    }

    void AppPreferences::SaveWindowSize(double width, double height)
    {
        if (!std::isfinite(width) || !std::isfinite(height)) return;
        if (width < 320.0 || height < 240.0) return;
        SaveDouble(kKeySavedWindowWidth, std::clamp(width, 320.0, 12000.0));
        SaveDouble(kKeySavedWindowHeight, std::clamp(height, 240.0, 12000.0));
    }

    bool AppPreferences::ImageHoverThumbnail()
    {
        return LoadBool(kKeyImageHoverThumbnail, true);
    }

    void AppPreferences::SaveImageHoverThumbnail(bool value)
    {
        SaveBool(kKeyImageHoverThumbnail, value);
    }

    ImageBackgroundPreference AppPreferences::LoadImageBackground()
    {
        const int rawChoice = LoadInt(kKeyImageBackgroundChoice,
            static_cast<int>(ImageBackgroundChoice::Transparent));
        const auto paperId = LoadString(kKeyImageBackgroundPaperId, {});
        bool found = false;
        if (!paperId.empty())
        {
            for (const auto& info : AllPaperPresets())
            {
                if (info.id == paperId) { found = true; break; }
            }
        }
        return NormalizeImageBackgroundPreference(rawChoice, paperId, found);
    }

    void AppPreferences::SaveImageBackground(ImageBackgroundPreference const& pref)
    {
        bool found = false;
        if (!pref.paperId.empty())
        {
            for (const auto& info : AllPaperPresets())
            {
                if (info.id == pref.paperId) { found = true; break; }
            }
        }
        const auto normalized = NormalizeImageBackgroundPreference(
            static_cast<int>(pref.choice), pref.paperId, found);
        SaveInt(kKeyImageBackgroundChoice, static_cast<int>(normalized.choice));
        SaveString(kKeyImageBackgroundPaperId, normalized.paperId);
    }

    void AppPreferences::ResetReaderDefaults()
    {
        SaveSourceWordWrap(false);
        SavePdfDefaultDoublePage(false);
        SaveString(kKeyReadingPaperId, L"original");
        try
        {
            auto values = ApplicationData::Current().LocalSettings().Values();
            values.Remove(kKeyPdfDefaultPaper);
            values.Remove(kKeyPdfDefaultNightPaper);
        }
        catch (...) {}
        SavePdfDefaultZoomMode(PictureZoomMode::FitWindow);
        SavePdfPageImageDpi(200);
        SavePdfPageImageQuality(90);
        SaveVerticalTabsWidth(220.0);
        SavePictureDefaultZoomMode(PictureZoomMode::FitWindow);
        SavePictureZoomScope(PictureZoomScope::Global);
        SaveRememberFileZoom(true);
        SavePictureDoubleClickReturn(DoubleClickReturn::FitWindow);
        SavePictureBoundaryHint(true);
        SaveReaderEscapeAction(EscapeAction::CloseTabOrWindow);
        SaveImmersiveBottomBarHover(true);
        SaveShowHudOnPageChange(false);
        SavePdfHudPinned(false);
        SaveEbookHudPinned(false);
        SaveShowToolbarPageCounter(true);
        SaveShowToolbarCollapseButton(true);
        SaveShowBottomBarCollapseButton(true);
        SaveMarkdownFormatFolded(false);
        SaveDocumentToolbarFolded(false);
        SavePdfHudFolded(false);
        SaveEbookHudFolded(false);
        SaveImageFilmstripOpen(false);
        SaveFileTreeWidth(kFileTreeWidthDefault);
        SaveRememberWindowSize(false);
        SaveImageHoverThumbnail(true);
        SaveImageBackground(ImageBackgroundPreference{});
    }
}
