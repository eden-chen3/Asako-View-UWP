#pragma once

// ============================================================================
// AsakoView UWP <-> Rust Core FFI Contract (ABI v13)
// ----------------------------------------------------------------------------
// Loaded dynamically at runtime via LoadPackagedLibrary(L"asakoview_ffi.dll", 0)
// so the UWP shell works seamlessly on x64 and gracefully falls back if the DLL
// is absent on an unbuilt architecture (e.g. ARM64 during early dev).
//
// ABI v13 adds:
//   - asako_pdfium_install_component / asako_pdfium_uninstall_component
//     (1.14 on-demand PDFium component download, archive/DLL SHA-256 check,
//     and app-local installation under LocalFolder\components\pdfium)
// ABI v12 adds:
//   - asako_pdf_build_docx (text-block container -> minimal DOCX; used by
//     the PDF "导出文本" Word target)
//   - asako_diagnostics_install_crash_log additionally registers a Windows
//     top-level SEH filter writing redacted exception code + module basename/RVA
//     (same export signature; panic hook behavior is unchanged)
// ABI v11 adds:
//   - asako_pdf_build_image_pdf (JPEG page container -> image-only PDF;
//     used by the PDF "导出图片 PDF" action)
// ABI v10 adds:
//   - asako_diagnostics_install_crash_log (one-time redacted Rust panic hook
//     appending time, thread, source location and a fixed category to crash.log)
// ABI v9 adds:
//   - asako_image_encode_bgra (raw BGRA raster -> PNG/JPEG/WebP/TIFF/BMP;
//     JPEG/WebP quality for PDF page image exports)
// ABI v8 adds:
//   - asako_image_psd_layers_json (PSD/PSB layer tree probe)
//   - asako_image_psd_render_bgra (bounded PSD/PSB layer preview composition)
// ABI v7 adds:
//   - asako_plugin_gallery_fetch (HTTPS image fetch for plugin open_gallery)
// ABI v6 adds:
//   - asako_image_edit_preview_png (1.9.0 image edit preview)
//   - asako_image_edit_export (full-resolution image-editor copy export)
// ABI v5 added:
//   - asako_text_highlight_code_json (asakoview-text::highlight spans)
//   - asako_annotation_load_json / asako_annotation_save_json
//     (asakoview-core::annotation Notebook TOML sidecar bridge)
//   - asako_office_save_bytes (DOCX/XLSX validated round-trip save)
// Core/RustFfi.cpp resolves these exports optionally by name.
// ============================================================================

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct AsakoBuffer
{
    uint8_t* ptr;
    size_t len;
    size_t cap;
} AsakoBuffer;

typedef enum AsakoStatus
{
    ASAKO_OK = 0,
    ASAKO_ERR_INVALID_ARG = 1,
    ASAKO_ERR_UNSUPPORTED = 2,
    ASAKO_ERR_IO = 3,
    ASAKO_ERR_SANDBOX_DENIED = 4,
    ASAKO_ERR_INTERNAL = 5
} AsakoStatus;

typedef struct AsakoUwpHostCallbacks
{
    void* user_data;
    int32_t (*reveal_dir_utf8)(void* user_data, const char* path_utf8, size_t len);
    int32_t (*pick_folder_utf8)(void* user_data, const char* prompt_utf8, size_t prompt_len, AsakoBuffer* out_path);
    int32_t (*protect_bytes)(void* user_data, const uint8_t* data, size_t len, AsakoBuffer* out_protected);
    int32_t (*unprotect_bytes)(void* user_data, const uint8_t* data, size_t len, AsakoBuffer* out_plain);
} AsakoUwpHostCallbacks;

#if defined(__cplusplus)
// The UWP shell loads these optional exports by name from asakoview_ffi.dll.
// They are declared here for documentation and offline tooling.
AsakoStatus asako_pdfium_install_component(const uint8_t* components_root_utf8, size_t len, AsakoBuffer* out_message);
AsakoStatus asako_pdfium_uninstall_component(const uint8_t* components_root_utf8, size_t len, AsakoBuffer* out_message);
#endif

#ifdef __cplusplus
}
#endif
