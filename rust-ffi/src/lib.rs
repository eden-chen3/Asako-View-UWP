//! AsakoView UWP C ABI Bridge (`asakoview_ffi.dll`).
//!
//! Exposes zero-GPUI engines from `../Asako-View/crates/*` to the C++/WinRT
//! UWP shell via `LoadPackagedLibrary(L"asakoview_ffi.dll", 0)`.
//! Every `extern "C"` entrypoint wraps work in `catch_unwind` so Rust panics
//! never unwind across the ABI boundary.

mod annotations;
mod diagnostics;
mod ebook;
mod highlight;
mod image_edit;
mod image_pdf;
mod office;
mod pdfium_component;
mod pdf_docx;
mod plugin_net;
mod plugins;
mod psd_layers;

use std::{
    io::{Read, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice,
};

#[repr(C)]
pub struct AsakoBuffer {
    pub ptr: *mut u8,
    pub len: usize,
    pub cap: usize,
}

impl AsakoBuffer {
    fn empty() -> Self {
        Self {
            ptr: ptr::null_mut(),
            len: 0,
            cap: 0,
        }
    }

    fn from_vec(mut v: Vec<u8>) -> Self {
        let len = v.len();
        let cap = v.capacity();
        let ptr = v.as_mut_ptr();
        std::mem::forget(v);
        Self { ptr, len, cap }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub enum AsakoStatus {
    Ok = 0,
    InvalidArg = 1,
    Unsupported = 2,
    Io = 3,
    SandboxDenied = 4,
    Internal = 5,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AsakoUwpHostCallbacks {
    pub user_data: *mut core::ffi::c_void,
    pub reveal_dir_utf8:
        Option<unsafe extern "C" fn(*mut core::ffi::c_void, *const u8, usize) -> i32>,
    pub pick_folder_utf8: Option<
        unsafe extern "C" fn(*mut core::ffi::c_void, *const u8, usize, *mut AsakoBuffer) -> i32,
    >,
    pub protect_bytes: Option<
        unsafe extern "C" fn(*mut core::ffi::c_void, *const u8, usize, *mut AsakoBuffer) -> i32,
    >,
    pub unprotect_bytes: Option<
        unsafe extern "C" fn(*mut core::ffi::c_void, *const u8, usize, *mut AsakoBuffer) -> i32,
    >,
}

fn write_out_buf(out: *mut AsakoBuffer, data: Vec<u8>) {
    if !out.is_null() {
        // SAFETY: caller provides a valid writable pointer to AsakoBuffer.
        unsafe {
            *out = AsakoBuffer::from_vec(data);
        }
    }
}

fn safe_bytes<'a>(ptr: *const u8, len: usize) -> Option<&'a [u8]> {
    if len == 0 {
        return Some(&[]);
    }
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller guarantees ptr is valid for `len` bytes for the call duration.
    Some(unsafe { slice::from_raw_parts(ptr, len) })
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_ffi_abi_version() -> u32 {
    13
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_ffi_alloc_buffer(len: usize) -> AsakoBuffer {
    if len == 0 {
        return AsakoBuffer::empty();
    }
    let v = vec![0u8; len];
    AsakoBuffer::from_vec(v)
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_ffi_free_buffer(buffer: AsakoBuffer) {
    if !buffer.ptr.is_null() && buffer.cap > 0 {
        let _ = catch_unwind(|| {
            // SAFETY: buffer originated from AsakoBuffer::from_vec in this DLL.
            unsafe {
                drop(Vec::from_raw_parts(buffer.ptr, buffer.len, buffer.cap));
            }
        });
    }
}

/// Installs one-time Rust panic and Windows top-level SEH handlers that append
/// fixed redacted summaries (panic category/source location, or exception code
/// plus module basename/RVA) to the crash log at `path_utf8`.
#[unsafe(no_mangle)]
pub extern "C" fn asako_diagnostics_install_crash_log(
    path_ptr: *const u8,
    path_len: usize,
) -> AsakoStatus {
    let Some(path_bytes) = safe_bytes(path_ptr, path_len) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(path) = std::str::from_utf8(path_bytes) else {
        return AsakoStatus::InvalidArg;
    };
    if path.is_empty() {
        return AsakoStatus::InvalidArg;
    }
    match catch_unwind(AssertUnwindSafe(|| {
        diagnostics::install_crash_log(std::path::PathBuf::from(path));
    })) {
        Ok(()) => AsakoStatus::Ok,
        Err(_) => AsakoStatus::Internal,
    }
}

/// Builds an image-only PDF from a container of JPEG pages prepared by the UWP
/// shell. On failure the output buffer holds a UTF-8 error message.
#[unsafe(no_mangle)]
pub extern "C" fn asako_pdf_build_image_pdf(
    container_ptr: *const u8,
    container_len: usize,
    out_bytes: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_bytes.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_bytes = AsakoBuffer::empty() };
    let Some(container) = safe_bytes(container_ptr, container_len) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        image_pdf::encode_image_pdf_container(container)
    })) {
        Ok(Ok(pdf)) => {
            write_out_buf(out_bytes, pdf);
            AsakoStatus::Ok
        }
        Ok(Err(error)) => {
            write_out_buf(out_bytes, error.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Builds a minimal DOCX from the ASKODOC1 text-block container prepared by
/// the UWP shell. On failure the output buffer holds a UTF-8 error message.
#[unsafe(no_mangle)]
pub extern "C" fn asako_pdf_build_docx(
    container_ptr: *const u8,
    container_len: usize,
    out_bytes: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_bytes.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_bytes = AsakoBuffer::empty() };
    let Some(container) = safe_bytes(container_ptr, container_len) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| pdf_docx::encode_pdf_docx(container))) {
        Ok(Ok(docx)) => {
            write_out_buf(out_bytes, docx);
            AsakoStatus::Ok
        }
        Ok(Err(error)) => {
            write_out_buf(out_bytes, error.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_text_detect_encoding(
    bytes_ptr: *const u8,
    len: usize,
    out_label_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_label_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_label_utf8 = AsakoBuffer::empty() };
    let Some(bytes) = safe_bytes(bytes_ptr, len) else {
        return AsakoStatus::InvalidArg;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let decoded = asakoview_text::encoding::decode(bytes)?;
        let label = decoded.format.encoding.label().as_bytes().to_vec();
        Ok::<_, anyhow::Error>(label)
    }));
    match result {
        Ok(Ok(label)) => {
            write_out_buf(out_label_utf8, label);
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::Io,
        Err(_) => AsakoStatus::Internal,
    }
}

/// Whole-block syntax highlighting for Markdown fenced code and source preview.
/// Emits `{"spans":[{"text":"...","kind":"Keyword"},...]}` using UTF-8 text.
#[unsafe(no_mangle)]
pub extern "C" fn asako_text_highlight_code_json(
    lang_ptr: *const u8,
    lang_len: usize,
    code_ptr: *const u8,
    code_len: usize,
    out_json_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_json_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_json_utf8 = AsakoBuffer::empty() };
    let (Some(lang_b), Some(code_b)) = (
        safe_bytes(lang_ptr, lang_len),
        safe_bytes(code_ptr, code_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(lang) = std::str::from_utf8(lang_b) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(code) = std::str::from_utf8(code_b) else {
        write_out_buf(
            out_json_utf8,
            "代码内容不是有效的 UTF-8 文本".as_bytes().to_vec(),
        );
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| highlight::highlight_code(lang, code))) {
        Ok(bytes) => {
            write_out_buf(out_json_utf8, bytes);
            AsakoStatus::Ok
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Loads one book's local marks from an annotation sidecar as JSON
/// (`Vec<LocalMark>` matching `asakoview-core::annotation` serde layout).
#[unsafe(no_mangle)]
pub extern "C" fn asako_annotation_load_json(
    path_ptr: *const u8,
    path_len: usize,
    key_ptr: *const u8,
    key_len: usize,
    out_json_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_json_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_json_utf8 = AsakoBuffer::empty() };
    let (Some(path_b), Some(key_b)) =
        (safe_bytes(path_ptr, path_len), safe_bytes(key_ptr, key_len))
    else {
        return AsakoStatus::InvalidArg;
    };
    let (Ok(path), Ok(key)) = (std::str::from_utf8(path_b), std::str::from_utf8(key_b)) else {
        return AsakoStatus::InvalidArg;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        annotations::load_book_json(std::path::Path::new(path), key)
    }));
    match result {
        Ok(Ok(json)) => {
            write_out_buf(out_json_utf8, json);
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(out_json_utf8, e.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Replaces one book's local marks in the TOML sidecar after validating the
/// JSON against the upstream annotation model. The notebook remains compatible
/// with the desktop AsakoView reader; the PDF itself is never rewritten.
#[unsafe(no_mangle)]
pub extern "C" fn asako_annotation_save_json(
    path_ptr: *const u8,
    path_len: usize,
    key_ptr: *const u8,
    key_len: usize,
    marks_ptr: *const u8,
    marks_len: usize,
    out_err_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_err_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_err_utf8 = AsakoBuffer::empty() };
    let (Some(path_b), Some(key_b), Some(marks_b)) = (
        safe_bytes(path_ptr, path_len),
        safe_bytes(key_ptr, key_len),
        safe_bytes(marks_ptr, marks_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let (Ok(path), Ok(key), Ok(marks)) = (
        std::str::from_utf8(path_b),
        std::str::from_utf8(key_b),
        std::str::from_utf8(marks_b),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        annotations::save_book_json(std::path::Path::new(path), key, marks)
    }));
    match result {
        Ok(Ok(())) => AsakoStatus::Ok,
        Ok(Err(e)) => {
            write_out_buf(out_err_utf8, e.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_markdown_render_svg_math(
    tex_ptr: *const u8,
    len: usize,
    display_mode: u8,
    ink_rgb: u32,
    out_svg_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_svg_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_svg_utf8 = AsakoBuffer::empty() };
    let Some(bytes) = safe_bytes(tex_ptr, len) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(tex) = std::str::from_utf8(bytes) else {
        return AsakoStatus::InvalidArg;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        asakoview_text::render_svg::render_math(tex, display_mode != 0, ink_rgb & 0xFFFFFF, 22.0)
    }));
    match result {
        Ok(Ok(math)) => {
            write_out_buf(out_svg_utf8, math.svg.into_bytes());
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::InvalidArg,
        Err(_) => AsakoStatus::Internal,
    }
}

/// Renders LaTeX formula directly to straight BGRA8 pixels via RaTeX + resvg
/// for crisp native XAML `WriteableBitmap` display without spawning WebView2.
#[unsafe(no_mangle)]
pub extern "C" fn asako_markdown_render_math_bgra(
    tex_ptr: *const u8,
    len: usize,
    display_mode: u8,
    ink_rgb: u32,
    font_size_px: f32,
    out_bgra: *mut AsakoBuffer,
    out_w: *mut u32,
    out_h: *mut u32,
) -> AsakoStatus {
    if out_bgra.is_null() || out_w.is_null() || out_h.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe {
        *out_bgra = AsakoBuffer::empty();
        *out_w = 0;
        *out_h = 0;
    }
    let Some(bytes) = safe_bytes(tex_ptr, len) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(tex) = std::str::from_utf8(bytes) else {
        return AsakoStatus::InvalidArg;
    };
    let fsize = font_size_px.clamp(10.0, 96.0);
    let result = catch_unwind(AssertUnwindSafe(
        || -> anyhow::Result<(Vec<u8>, u32, u32)> {
            let math = asakoview_text::render_svg::render_math(
                tex,
                display_mode != 0,
                ink_rgb & 0xFFFFFF,
                fsize,
            )?;
            let doc = asakoview_image::SvgDocument::read(&math.svg)?;
            let (sw, sh) = doc.size();
            let w = (sw.ceil().max(1.0) as u32).min(4096);
            let h = (sh.ceil().max(1.0) as u32).min(4096);
            let scale_x = w as f32 / sw.max(1.0) as f32;
            let scale_y = h as f32 / sh.max(1.0) as f32;
            let img = doc.region([scale_x, 0.0, 0.0, scale_y, 0.0, 0.0], w, h, 0)?;
            let mut bgra = img.into_raw();
            for p in bgra.chunks_exact_mut(4) {
                // Premultiply alpha for XAML WriteableBitmap (BGRA8 premultiplied)
                let a = u16::from(p[3]);
                let r = (u16::from(p[0]) * a + 127) / 255;
                let g = (u16::from(p[1]) * a + 127) / 255;
                let b = (u16::from(p[2]) * a + 127) / 255;
                p[0] = b as u8;
                p[1] = g as u8;
                p[2] = r as u8;
            }
            Ok((bgra, w, h))
        },
    ));
    match result {
        Ok(Ok((bgra, w, h))) => {
            write_out_buf(out_bgra, bgra);
            unsafe {
                *out_w = w;
                *out_h = h;
            }
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::InvalidArg,
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_office_pptx_to_pdf_bytes(
    pptx_ptr: *const u8,
    len: usize,
    out_pdf_bytes: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_pdf_bytes.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_pdf_bytes = AsakoBuffer::empty() };
    let Some(bytes) = safe_bytes(pptx_ptr, len) else {
        return AsakoStatus::InvalidArg;
    };
    if bytes.is_empty() {
        return AsakoStatus::InvalidArg;
    }

    let result = catch_unwind(AssertUnwindSafe(|| -> anyhow::Result<Vec<u8>> {
        let mut tmp = tempfile::NamedTempFile::new()?;
        tmp.write_all(bytes)?;
        tmp.flush()?;
        let (_info, pdf_bytes) = asakoview_office::presentation::paginate(tmp.path())?;
        Ok(pdf_bytes)
    }));

    match result {
        Ok(Ok(pdf_bytes)) => {
            write_out_buf(out_pdf_bytes, pdf_bytes);
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::Io,
        Err(_) => AsakoStatus::Internal,
    }
}

/// Parses `.docx` or `.xlsx` via `asakoview-office::OfficeFile::load` into structured JSON.
#[unsafe(no_mangle)]
pub extern "C" fn asako_office_open_json(
    file_ptr: *const u8,
    len: usize,
    ext_ptr: *const u8,
    ext_len: usize,
    out_json_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_json_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_json_utf8 = AsakoBuffer::empty() };
    let (Some(bytes), Some(ext_b)) = (safe_bytes(file_ptr, len), safe_bytes(ext_ptr, ext_len))
    else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(ext_raw) = std::str::from_utf8(ext_b) else {
        return AsakoStatus::InvalidArg;
    };
    let ext = ext_raw.trim_start_matches('.').to_ascii_lowercase();

    let result = catch_unwind(AssertUnwindSafe(|| -> anyhow::Result<Vec<u8>> {
        let mut tmp = tempfile::Builder::new()
            .suffix(&format!(".{ext}"))
            .tempfile()?;
        tmp.write_all(bytes)?;
        tmp.flush()?;
        let (office, text) = asakoview_office::OfficeFile::load(tmp.path())?;
        let signed = office.is_signed();
        let json = match office.layout {
            asakoview_office::Layout::Word(paras) => {
                let lines: Vec<&str> = text.split('\n').collect();
                let items: Vec<serde_json::Value> = paras
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        serde_json::json!({
                            "level": p.level,
                            "text": lines.get(i).copied().unwrap_or(""),
                        })
                    })
                    .collect();
                serde_json::json!({
                    "kind": "word",
                    "signed": signed,
                    "paragraphs": items,
                    "text": text,
                })
            }
            asakoview_office::Layout::Workbook(sheets) => {
                let lines: Vec<&str> = text.split('\n').collect();
                let mut out_sheets = Vec::with_capacity(sheets.len());
                for s in &sheets {
                    let mut rows = Vec::with_capacity(s.rows.len());
                    for r in 0..s.rows.len() {
                        let line = lines.get(s.start + r).copied().unwrap_or("");
                        let cells: Vec<&str> = line.split('\t').collect();
                        rows.push(cells);
                    }
                    let cols: Vec<String> = s
                        .cols
                        .iter()
                        .map(|&c| asakoview_office::column(c))
                        .collect();
                    out_sheets.push(serde_json::json!({
                        "name": s.name,
                        "cols": cols,
                        "rowNumbers": s.rows,
                        "rows": rows,
                    }));
                }
                serde_json::json!({
                    "kind": "workbook",
                    "signed": signed,
                    "sheets": out_sheets,
                    "text": text,
                })
            }
        };
        Ok(serde_json::to_vec(&json)?)
    }));

    match result {
        Ok(Ok(json_bytes)) => {
            write_out_buf(out_json_utf8, json_bytes);
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(
                out_json_utf8,
                serde_json::json!({ "error": e.to_string() })
                    .to_string()
                    .into_bytes(),
            );
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Saves edited `.docx` / `.xlsx` text back into a complete Office package using
/// "save as" semantics (signed sources yield an unsigned copy).
///
/// On success `out_bytes` receives the saved package bytes. On failure it
/// receives raw UTF-8 error text with upstream messages preserved verbatim:
/// `InvalidArg` for unsupported extensions or non-UTF-8 text, `Io` for upstream
/// load/save/IO failures.
#[unsafe(no_mangle)]
pub extern "C" fn asako_office_save_bytes(
    file_ptr: *const u8,
    len: usize,
    ext_ptr: *const u8,
    ext_len: usize,
    text_ptr: *const u8,
    text_len: usize,
    out_bytes: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_bytes.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_bytes = AsakoBuffer::empty() };
    let (Some(bytes), Some(ext_b), Some(text_b)) = (
        safe_bytes(file_ptr, len),
        safe_bytes(ext_ptr, ext_len),
        safe_bytes(text_ptr, text_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(ext_raw) = std::str::from_utf8(ext_b) else {
        write_out_buf(out_bytes, "扩展名不是有效的 UTF-8 文本".as_bytes().to_vec());
        return AsakoStatus::InvalidArg;
    };
    let ext_norm = ext_raw.trim_start_matches('.').to_ascii_lowercase();
    let Some(ext) = office::canonical_extension(&ext_norm) else {
        write_out_buf(
            out_bytes,
            format!("不支持的 Office 格式: {ext_raw:?}，仅支持 .docx 或 .xlsx").into_bytes(),
        );
        return AsakoStatus::InvalidArg;
    };
    let Ok(text) = std::str::from_utf8(text_b) else {
        write_out_buf(
            out_bytes,
            "正文不是有效的 UTF-8 文本，无法保存".as_bytes().to_vec(),
        );
        return AsakoStatus::InvalidArg;
    };

    let result = catch_unwind(AssertUnwindSafe(|| {
        office::save_office_bytes(bytes, ext, text)
    }));
    match result {
        Ok(Ok(saved)) => {
            write_out_buf(out_bytes, saved);
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(out_bytes, e.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Native pure-Rust EPUB/KEPUB/FB2 reader (no Calibre needed).
#[unsafe(no_mangle)]
pub extern "C" fn asako_ebook_open_json(
    file_ptr: *const u8,
    len: usize,
    ext_ptr: *const u8,
    ext_len: usize,
    out_json_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_json_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_json_utf8 = AsakoBuffer::empty() };
    let (Some(bytes), Some(ext_b)) = (safe_bytes(file_ptr, len), safe_bytes(ext_ptr, ext_len))
    else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(ext) = std::str::from_utf8(ext_b) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| ebook::open_ebook_json(bytes, ext))) {
        Ok(Ok(json_bytes)) => {
            write_out_buf(out_json_utf8, json_bytes);
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(
                out_json_utf8,
                serde_json::json!({ "error": e.to_string() })
                    .to_string()
                    .into_bytes(),
            );
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Extracts an embedded cover/illustration asset from an EPUB ZIP into memory.
#[unsafe(no_mangle)]
pub extern "C" fn asako_ebook_extract_asset(
    epub_ptr: *const u8,
    epub_len: usize,
    path_ptr: *const u8,
    path_len: usize,
    out_bytes: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_bytes.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_bytes = AsakoBuffer::empty() };
    let (Some(epub), Some(path_b)) = (
        safe_bytes(epub_ptr, epub_len),
        safe_bytes(path_ptr, path_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(asset_path) = std::str::from_utf8(path_b) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        ebook::extract_asset_bytes(epub, asset_path)
    })) {
        Ok(Ok(data)) => {
            write_out_buf(out_bytes, data);
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::Io,
        Err(_) => AsakoStatus::Internal,
    }
}

fn decode_preview_bgra_impl(bytes: &[u8], max_edge: u32) -> anyhow::Result<(Vec<u8>, u32, u32)> {
    let cap_edge = max_edge.clamp(64, 4096);

    // Handle plain SVG or gzip-compressed SVGZ via resvg vector rasterization
    let is_gzip = bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B;
    let trimmed_start = bytes
        .iter()
        .take(256)
        .position(|b| !b.is_ascii_whitespace())
        .map_or(&[][..], |i| &bytes[i..]);
    let looks_svg = trimmed_start.starts_with(b"<svg")
        || trimmed_start.starts_with(b"<?xml")
        || trimmed_start.starts_with(b"<!--");

    if is_gzip || looks_svg {
        let xml = if is_gzip {
            let dec = flate2::read::GzDecoder::new(bytes);
            let mut s = String::new();
            dec.take((32 << 20) + 1).read_to_string(&mut s)?;
            s
        } else {
            String::from_utf8(bytes.to_vec())?
        };
        let doc = asakoview_image::SvgDocument::read(&xml)?;
        let (sw, sh) = doc.size();
        let max_src = sw.max(sh).max(1.0);
        let scale = (f64::from(cap_edge) / max_src).min(4.0).max(0.01);
        let w = (sw * scale).round().clamp(1.0, f64::from(cap_edge)) as u32;
        let h = (sh * scale).round().clamp(1.0, f64::from(cap_edge)) as u32;
        let sx = w as f32 / sw.max(1.0) as f32;
        let sy = h as f32 / sh.max(1.0) as f32;
        let rgba = doc.region([sx, 0.0, 0.0, sy, 0.0, 0.0], w, h, 0)?;
        let mut bgra = rgba.into_raw();
        for p in bgra.chunks_exact_mut(4) {
            let a = u16::from(p[3]);
            let r = (u16::from(p[0]) * a + 127) / 255;
            let g = (u16::from(p[1]) * a + 127) / 255;
            let b = (u16::from(p[2]) * a + 127) / 255;
            p[0] = b as u8;
            p[1] = g as u8;
            p[2] = r as u8;
        }
        return Ok((bgra, w, h));
    }

    // Write raster image (PSD/PSB/TGA/QOI/PNM/DDS/HDR/etc.) to AppContainer temp file
    let mut tmp = tempfile::NamedTempFile::new()?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    let Some((level, _stamp)) =
        asakoview_image::load_preview_for_display(tmp.path(), || true, false, |_, _| Ok(()))?
    else {
        anyhow::bail!("decode cancelled");
    };

    let mut rgba = level.pixels;
    let (sw, sh) = (rgba.width(), rgba.height());
    if sw.max(sh) > cap_edge {
        let scale = f64::from(cap_edge) / f64::from(sw.max(sh));
        let dw = (f64::from(sw) * scale).round().max(1.0) as u32;
        let dh = (f64::from(sh) * scale).round().max(1.0) as u32;
        if let Some(shrunk) =
            asakoview_image::shrink_area(rgba.as_raw(), (sw, sh), (dw, dh), || true)
        {
            rgba = shrunk;
        }
    }
    let (w, h) = (rgba.width(), rgba.height());
    let mut bgra = rgba.into_raw();
    for p in bgra.chunks_exact_mut(4) {
        let a = u16::from(p[3]);
        let r = (u16::from(p[0]) * a + 127) / 255;
        let g = (u16::from(p[1]) * a + 127) / 255;
        let b = (u16::from(p[2]) * a + 127) / 255;
        p[0] = b as u8;
        p[1] = g as u8;
        p[2] = r as u8;
    }
    Ok((bgra, w, h))
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_image_decode_rgba_preview(
    file_ptr: *const u8,
    len: usize,
    max_edge: u32,
    out_rgba: *mut AsakoBuffer,
    out_w: *mut u32,
    out_h: *mut u32,
) -> AsakoStatus {
    if out_rgba.is_null() || out_w.is_null() || out_h.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe {
        *out_rgba = AsakoBuffer::empty();
        *out_w = 0;
        *out_h = 0;
    }
    let Some(bytes) = safe_bytes(file_ptr, len) else {
        return AsakoStatus::InvalidArg;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        decode_preview_bgra_impl(bytes, max_edge)
    }));
    match result {
        Ok(Ok((mut bgra, w, h))) => {
            // Convert BGRA back to RGBA for legacy rgba contract callers
            for p in bgra.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            write_out_buf(out_rgba, bgra);
            unsafe {
                *out_w = w;
                *out_h = h;
            }
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::Io,
        Err(_) => AsakoStatus::Internal,
    }
}

/// Premultiplied BGRA8 preview ready directly for XAML `WriteableBitmap`.
#[unsafe(no_mangle)]
pub extern "C" fn asako_image_decode_bgra_preview(
    file_ptr: *const u8,
    len: usize,
    max_edge: u32,
    out_bgra: *mut AsakoBuffer,
    out_w: *mut u32,
    out_h: *mut u32,
) -> AsakoStatus {
    if out_bgra.is_null() || out_w.is_null() || out_h.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe {
        *out_bgra = AsakoBuffer::empty();
        *out_w = 0;
        *out_h = 0;
    }
    let Some(bytes) = safe_bytes(file_ptr, len) else {
        return AsakoStatus::InvalidArg;
    };
    let result = catch_unwind(AssertUnwindSafe(|| {
        decode_preview_bgra_impl(bytes, max_edge)
    }));
    match result {
        Ok(Ok((bgra, w, h))) => {
            write_out_buf(out_bgra, bgra);
            unsafe {
                *out_w = w;
                *out_h = h;
            }
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::Io,
        Err(_) => AsakoStatus::Internal,
    }
}

/// Probes a local PSD/PSB file for its layer tree.
///
/// On success `out_json` contains either `{"available":false}` (single-layer
/// or PSD without an editable tree) or the layer metadata JSON. Errors are
/// returned as UTF-8 text in `out_json` with status `Io`.
#[unsafe(no_mangle)]
pub extern "C" fn asako_image_psd_layers_json(
    path_ptr: *const u8,
    path_len: usize,
    out_json: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_json.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_json = AsakoBuffer::empty() };
    let Some(path_bytes) = safe_bytes(path_ptr, path_len) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(path_text) = std::str::from_utf8(path_bytes) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        psd_layers::probe_json(std::path::Path::new(path_text))
    })) {
        Ok(Ok(Some(json))) => {
            write_out_buf(out_json, json);
            AsakoStatus::Ok
        }
        Ok(Ok(None)) => {
            write_out_buf(out_json, br#"{"available":false}"#.to_vec());
            AsakoStatus::Ok
        }
        Ok(Err(error)) => {
            write_out_buf(out_json, error.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Composes a bounded PSD/PSB layer preview into premultiplied BGRA8.
///
/// `visibility_json` is an object map of layer id to bool; omitted ids keep the
/// source file's eye state. `out_approximate` receives 1 when a visible
/// adjustment/clipping effect could not be replayed exactly.
#[unsafe(no_mangle)]
pub extern "C" fn asako_image_psd_render_bgra(
    path_ptr: *const u8,
    path_len: usize,
    visibility_ptr: *const u8,
    visibility_len: usize,
    max_edge: u32,
    out_bgra: *mut AsakoBuffer,
    out_w: *mut u32,
    out_h: *mut u32,
    out_approximate: *mut u32,
) -> AsakoStatus {
    if out_bgra.is_null() || out_w.is_null() || out_h.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe {
        *out_bgra = AsakoBuffer::empty();
        *out_w = 0;
        *out_h = 0;
        if !out_approximate.is_null() {
            *out_approximate = 0;
        }
    }
    let (Some(path_bytes), Some(visibility_bytes)) = (
        safe_bytes(path_ptr, path_len),
        safe_bytes(visibility_ptr, visibility_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let (Ok(path_text), Ok(visibility_text)) = (
        std::str::from_utf8(path_bytes),
        std::str::from_utf8(visibility_bytes),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        psd_layers::render_preview(std::path::Path::new(path_text), visibility_text, max_edge)
    })) {
        Ok(Ok((bgra, width, height, approximate))) => {
            write_out_buf(out_bgra, bgra);
            unsafe {
                *out_w = width;
                *out_h = height;
                if !out_approximate.is_null() {
                    *out_approximate = u32::from(approximate);
                }
            }
            AsakoStatus::Ok
        }
        Ok(Err(error)) => {
            write_out_buf(out_bgra, error.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Materializes a browser-safe PNG preview for the UWP WebView2 image editor.
/// On failure the output buffer holds a UTF-8 error message.
#[unsafe(no_mangle)]
pub extern "C" fn asako_image_edit_preview_png(
    file_ptr: *const u8,
    len: usize,
    ext_ptr: *const u8,
    ext_len: usize,
    out_png: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_png.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_png = AsakoBuffer::empty() };
    let (Some(bytes), Some(ext_b)) = (safe_bytes(file_ptr, len), safe_bytes(ext_ptr, ext_len))
    else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(ext) = std::str::from_utf8(ext_b) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| image_edit::preview_png(bytes, ext))) {
        Ok(Ok(png)) => {
            write_out_buf(out_png, png);
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(out_png, e.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Applies normalized image-editor operations to the original image bytes and
/// returns an encoded copy. On failure the output buffer holds a UTF-8 error.
#[unsafe(no_mangle)]
pub extern "C" fn asako_image_edit_export(
    file_ptr: *const u8,
    len: usize,
    ext_ptr: *const u8,
    ext_len: usize,
    ops_ptr: *const u8,
    ops_len: usize,
    format_ptr: *const u8,
    format_len: usize,
    quality: u32,
    out_bytes: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_bytes.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_bytes = AsakoBuffer::empty() };
    let (Some(bytes), Some(ext_b), Some(ops_b), Some(format_b)) = (
        safe_bytes(file_ptr, len),
        safe_bytes(ext_ptr, ext_len),
        safe_bytes(ops_ptr, ops_len),
        safe_bytes(format_ptr, format_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let (Ok(ext), Ok(ops_json), Ok(format_name)) = (
        std::str::from_utf8(ext_b),
        std::str::from_utf8(ops_b),
        std::str::from_utf8(format_b),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        image_edit::export_copy(bytes, ext, ops_json, format_name, quality)
    })) {
        Ok(Ok(encoded)) => {
            write_out_buf(out_bytes, encoded);
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(out_bytes, e.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

/// Encodes tightly packed BGRA pixels to PNG/JPEG/WebP/TIFF/BMP. `quality`
/// 0 selects the JPEG default (85) or lossless WebP; 1..=100 is used as the
/// lossy quality. On failure the output buffer holds a UTF-8 error message.
#[unsafe(no_mangle)]
pub extern "C" fn asako_image_encode_bgra(
    pixels_ptr: *const u8,
    pixels_len: usize,
    width: u32,
    height: u32,
    format_ptr: *const u8,
    format_len: usize,
    quality: u32,
    out_bytes: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_bytes.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_bytes = AsakoBuffer::empty() };
    let (Some(pixels), Some(format_b)) = (
        safe_bytes(pixels_ptr, pixels_len),
        safe_bytes(format_ptr, format_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(format_name) = std::str::from_utf8(format_b) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        image_edit::encode_bgra(width, height, pixels, format_name, quality)
    })) {
        Ok(Ok(encoded)) => {
            write_out_buf(out_bytes, encoded);
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(out_bytes, e.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_init_host(
    local_plugins_dir_utf8: *const u8,
    callbacks: *const AsakoUwpHostCallbacks,
) -> AsakoStatus {
    if local_plugins_dir_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    let result = catch_unwind(AssertUnwindSafe(|| -> anyhow::Result<()> {
        let cstr = unsafe { core::ffi::CStr::from_ptr(local_plugins_dir_utf8.cast()) };
        let dir = cstr.to_str()?;
        let cb = if callbacks.is_null() {
            None
        } else {
            Some(unsafe {
                AsakoUwpHostCallbacks {
                    user_data: (*callbacks).user_data,
                    reveal_dir_utf8: (*callbacks).reveal_dir_utf8,
                    pick_folder_utf8: (*callbacks).pick_folder_utf8,
                    protect_bytes: (*callbacks).protect_bytes,
                    unprotect_bytes: (*callbacks).unprotect_bytes,
                }
            })
        };
        plugins::init_host(dir, cb)
    }));
    match result {
        Ok(Ok(())) => AsakoStatus::Ok,
        Ok(Err(_)) => AsakoStatus::Io,
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_shutdown_host() {
    let _ = catch_unwind(plugins::shutdown_host);
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_scan_json(out_json_utf8: *mut AsakoBuffer) -> AsakoStatus {
    if out_json_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_json_utf8 = AsakoBuffer::empty() };
    match catch_unwind(AssertUnwindSafe(plugins::scan_json)) {
        Ok(Ok(bytes)) => {
            write_out_buf(out_json_utf8, bytes);
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::Io,
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_run_command(
    plugin_id_ptr: *const u8,
    plugin_id_len: usize,
    cmd_id_ptr: *const u8,
    cmd_id_len: usize,
    ctx_json_ptr: *const u8,
    ctx_json_len: usize,
    out_json_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_json_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_json_utf8 = AsakoBuffer::empty() };
    let (Some(pid), Some(cid), Some(ctx)) = (
        safe_bytes(plugin_id_ptr, plugin_id_len),
        safe_bytes(cmd_id_ptr, cmd_id_len),
        safe_bytes(ctx_json_ptr, ctx_json_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let (Ok(pid_s), Ok(cid_s), Ok(ctx_s)) = (
        std::str::from_utf8(pid),
        std::str::from_utf8(cid),
        std::str::from_utf8(ctx),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        plugins::run_command(pid_s, cid_s, ctx_s)
    })) {
        Ok(Ok(bytes)) => {
            write_out_buf(out_json_utf8, bytes);
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(
                out_json_utf8,
                serde_json::json!({ "action": "error", "message": e.to_string() })
                    .to_string()
                    .into_bytes(),
            );
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_gallery_fetch(
    url_ptr: *const u8,
    url_len: usize,
    headers_json_ptr: *const u8,
    headers_json_len: usize,
    proxy_ptr: *const u8,
    proxy_len: usize,
    out_bytes: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_bytes.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_bytes = AsakoBuffer::empty() };
    let (Some(url), Some(headers), Some(proxy)) = (
        safe_bytes(url_ptr, url_len),
        safe_bytes(headers_json_ptr, headers_json_len),
        safe_bytes(proxy_ptr, proxy_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let (Ok(url), Ok(headers), Ok(proxy)) = (
        std::str::from_utf8(url),
        std::str::from_utf8(headers),
        std::str::from_utf8(proxy),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let proxy = if proxy.is_empty() { None } else { Some(proxy) };
    match catch_unwind(AssertUnwindSafe(|| {
        plugin_net::gallery_fetch(url, headers, proxy)
    })) {
        Ok(Ok(bytes)) => {
            write_out_buf(out_bytes, bytes);
            AsakoStatus::Ok
        }
        Ok(Err(error)) => {
            // Unlike run_command, this channel returns the final image bytes;
            // a failure carries a plain-text message instead.
            write_out_buf(out_bytes, error.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_market_discover_json(
    out_json_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_json_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_json_utf8 = AsakoBuffer::empty() };
    match catch_unwind(AssertUnwindSafe(plugins::market_discover_json)) {
        Ok(Ok(bytes)) => {
            write_out_buf(out_json_utf8, bytes);
            AsakoStatus::Ok
        }
        Ok(Err(_)) => AsakoStatus::Io,
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_market_install(
    repo_ptr: *const u8,
    repo_len: usize,
    branch_ptr: *const u8,
    branch_len: usize,
    out_msg_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    asako_plugin_market_install_ex(repo_ptr, repo_len, branch_ptr, branch_len, 0, out_msg_utf8)
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_market_install_ex(
    repo_ptr: *const u8,
    repo_len: usize,
    branch_ptr: *const u8,
    branch_len: usize,
    mirror_mode: u32,
    out_msg_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_msg_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_msg_utf8 = AsakoBuffer::empty() };
    let (Some(repo_b), Some(br_b)) = (
        safe_bytes(repo_ptr, repo_len),
        safe_bytes(branch_ptr, branch_len),
    ) else {
        return AsakoStatus::InvalidArg;
    };
    let (Ok(repo_s), Ok(br_s)) = (std::str::from_utf8(repo_b), std::str::from_utf8(br_b)) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| {
        plugins::market_install_ex(repo_s, br_s, mirror_mode)
    })) {
        Ok(Ok(msg)) => {
            write_out_buf(out_msg_utf8, msg.into_bytes());
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(out_msg_utf8, e.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => AsakoStatus::Internal,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn asako_plugin_uninstall(
    plugin_id_ptr: *const u8,
    plugin_id_len: usize,
    out_msg_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    if out_msg_utf8.is_null() {
        return AsakoStatus::InvalidArg;
    }
    unsafe { *out_msg_utf8 = AsakoBuffer::empty() };
    let Some(pid_b) = safe_bytes(plugin_id_ptr, plugin_id_len) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(pid_s) = std::str::from_utf8(pid_b) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| plugins::uninstall(pid_s))) {
        Ok(Ok(msg)) => {
            write_out_buf(out_msg_utf8, msg.into_bytes());
            AsakoStatus::Ok
        }
        Ok(Err(e)) => {
            write_out_buf(out_msg_utf8, e.to_string().into_bytes());
            AsakoStatus::Io
        }
    Err(_) => AsakoStatus::Internal,
    }
}

/// Downloads, verifies and installs the optional PDFium component into the
/// app-local components directory supplied by the UWP host.
#[unsafe(no_mangle)]
pub extern "C" fn asako_pdfium_install_component(
    root_ptr: *const u8,
    root_len: usize,
    out_msg_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    let Some(root_bytes) = safe_bytes(root_ptr, root_len) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(root) = std::str::from_utf8(root_bytes) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| pdfium_component::install(root))) {
        Ok(Ok(message)) => {
            write_out_buf(out_msg_utf8, message.into_bytes());
            AsakoStatus::Ok
        }
        Ok(Err(error)) => {
            write_out_buf(out_msg_utf8, error.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => {
            write_out_buf(
                out_msg_utf8,
                b"PDFium component install panicked".to_vec(),
            );
            AsakoStatus::Internal
        }
    }
}

/// Removes the installed PDFium component from the app-local components
/// directory. The caller must unload the DLL first.
#[unsafe(no_mangle)]
pub extern "C" fn asako_pdfium_uninstall_component(
    root_ptr: *const u8,
    root_len: usize,
    out_msg_utf8: *mut AsakoBuffer,
) -> AsakoStatus {
    let Some(root_bytes) = safe_bytes(root_ptr, root_len) else {
        return AsakoStatus::InvalidArg;
    };
    let Ok(root) = std::str::from_utf8(root_bytes) else {
        return AsakoStatus::InvalidArg;
    };
    match catch_unwind(AssertUnwindSafe(|| pdfium_component::uninstall(root))) {
        Ok(Ok(message)) => {
            write_out_buf(out_msg_utf8, message.into_bytes());
            AsakoStatus::Ok
        }
        Ok(Err(error)) => {
            write_out_buf(out_msg_utf8, error.to_string().into_bytes());
            AsakoStatus::Io
        }
        Err(_) => {
            write_out_buf(
                out_msg_utf8,
                b"PDFium component uninstall panicked".to_vec(),
            );
            AsakoStatus::Internal
        }
    }
}

#[cfg(test)]
mod builtin_decode_tests {
    use super::decode_preview_bgra_impl;
    use std::io::Write;

    const RED_AVIF: &[u8] =
        include_bytes!("../../Asako-View-1.15.0/crates/asakoview-image/src/fixtures/red.avif");
    const RED_JXL: &[u8] =
        include_bytes!("../../Asako-View-1.15.0/crates/asakoview-image/src/fixtures/red.jxl");

    fn assert_red_16x8(bytes: &[u8]) {
        let (bgra, width, height) = decode_preview_bgra_impl(bytes, 64).unwrap();
        assert_eq!((width, height), (16, 8));
        assert_eq!(bgra.len(), 16 * 8 * 4);
        for pixel in bgra.chunks_exact(4) {
            assert!(pixel[2] > 230, "red channel {}", pixel[2]);
            assert_eq!(pixel[3], 255);
        }
    }

    #[test]
    fn builtin_avif_and_jxl_preview_do_not_need_system_codecs() {
        // No file extension exists on the temporary file used by the FFI
        // preview path, so both fixtures exercise content sniffing too.
        assert_red_16x8(RED_AVIF);
        assert_red_16x8(RED_JXL);
    }

    #[test]
    fn fixture_probe_selects_builtin_decoders() {
        for (bytes, format, decoder) in [
            (
                RED_AVIF,
                asakoview_image::DetectedFormat::Avif,
                asakoview_image::DecoderSource::Heifer,
            ),
            (
                RED_JXL,
                asakoview_image::DetectedFormat::Jxl,
                asakoview_image::DecoderSource::JxlOxide,
            ),
        ] {
            let mut file = tempfile::NamedTempFile::new().unwrap();
            file.write_all(bytes).unwrap();
            file.flush().unwrap();
            let probe = asakoview_image::probe_file(file.path()).unwrap();
            assert_eq!(probe.format, format);
            assert_eq!(probe.decoder, decoder);
            assert_eq!(probe.confidence, asakoview_image::Confidence::Signature);
        }
    }
}
