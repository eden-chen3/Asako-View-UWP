//! Safe byte-in/byte-out "save as" support for `.docx` / `.xlsx` light editing.
//!
//! `asakoview-office::OfficeFile::save` refuses to overwrite a digitally signed
//! original, but can write an unsigned copy to a different path. The UWP host
//! only has the document bytes in memory, so we materialize the source inside a
//! private temporary directory and always save to a *distinct* target path with
//! the same extension. Signed sources therefore come back as unsigned copies,
//! while all upstream error messages are propagated untouched.

use anyhow::{Result, bail};
use std::fs;

/// Normalizes an extension (case-insensitive, optional leading dot) to the two
/// formats whose body text `asakoview-office` can safely edit and write back.
pub(crate) fn canonical_extension(ext: &str) -> Option<&'static str> {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "docx" => Some("docx"),
        "xlsx" => Some("xlsx"),
        _ => None,
    }
}

/// Loads an in-memory Office document, applies `text` as the new body/workbook
/// content, and returns the complete saved package bytes.
///
/// Upstream `OfficeFile::load` also performs the post-save read-back check, so a
/// successful return means the text round-tripped exactly and untouched ZIP
/// parts (styles, media, etc.) were copied through.
pub fn save_office_bytes(bytes: &[u8], ext: &str, text: &str) -> Result<Vec<u8>> {
    let Some(ext) = canonical_extension(ext) else {
        bail!("不支持的 Office 格式: {ext:?}，仅支持 .docx 或 .xlsx");
    };

    let dir = tempfile::tempdir()?;
    let source = dir.path().join(format!("source.{ext}"));
    let target = dir.path().join(format!("target.{ext}"));

    // The upstream loader selects Word vs. Workbook by file extension and takes
    // its own snapshot, so the source must exist with the normalized extension.
    fs::write(&source, bytes)?;
    let (office, _original_text) = asakoview_office::OfficeFile::load(&source)?;

    // Deliberately a different path: this is "save as" semantics. A signed
    // original would be rejected on in-place save; here it yields a copy with
    // the signature parts removed. Upstream errors (including Chinese text) are
    // intentionally not wrapped so callers receive them verbatim.
    office.save(&target, text)?;

    Ok(fs::read(&target)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AsakoBuffer, AsakoStatus, asako_office_save_bytes};
    use std::{
        io::{Cursor, Read, Write},
        ptr, slice,
    };
    use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Result<Vec<u8>> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            for (name, data) in entries {
                writer.start_file(*name, SimpleFileOptions::default())?;
                writer.write_all(data)?;
            }
            writer.finish()?;
        }
        Ok(cursor.into_inner())
    }

    fn zip_entry(bytes: &[u8], name: &str) -> Result<Option<Vec<u8>>> {
        let mut archive = ZipArchive::new(Cursor::new(bytes))?;
        if !archive
            .file_names()
            .any(|n| n.is_ok_and(|n| n.as_ref() == name))
        {
            return Ok(None);
        }
        let mut entry = archive.by_name(name)?;
        let mut out = Vec::new();
        entry.read_to_end(&mut out)?;
        Ok(Some(out))
    }

    fn load_text(bytes: &[u8], ext: &str) -> Result<(String, bool)> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(format!("check.{ext}"));
        fs::write(&path, bytes)?;
        let (office, text) = asakoview_office::OfficeFile::load(&path)?;
        Ok((text, office.is_signed()))
    }

    fn word_doc(paragraphs: &str) -> Vec<u8> {
        format!(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{paragraphs}</w:body></w:document>"#
        )
        .into_bytes()
    }

    fn simple_docx(text: &str) -> Result<Vec<u8>> {
        let document = word_doc(&format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>"));
        zip_bytes(&[("word/document.xml", &document)])
    }

    #[test]
    fn rejects_extensions_other_than_docx_and_xlsx() {
        for ext in [
            "",
            ".",
            "doc",
            "xls",
            "pptx",
            "docx.zip",
            "docx/evil",
            "rtf",
        ] {
            let err = save_office_bytes(b"not important", ext, "text").unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("不支持的 Office 格式"), "{ext:?}: {msg}");
            assert!(msg.contains(".docx 或 .xlsx"), "{ext:?}: {msg}");
        }
    }

    #[test]
    fn docx_roundtrip_keeps_styles_and_untouched_zip_parts() -> Result<()> {
        let document = word_doc(
            "<w:p><w:r><w:t>晨光</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>玉兰</w:t></w:r></w:p>",
        );
        let original = zip_bytes(&[
            ("word/document.xml", &document),
            ("word/styles.xml", b"<w:styles><!-- keep me --></w:styles>"),
            ("word/media/keep.bin", b"\x00\x01attachment\xff"),
        ])?;
        assert_eq!(load_text(&original, "docx")?.0, "晨光玉兰");

        let saved = save_office_bytes(&original, ".DOCX", "初夏玉兰")?;

        assert_eq!(load_text(&saved, "docx")?, ("初夏玉兰".to_owned(), false));
        assert_eq!(
            zip_entry(&saved, "word/styles.xml")?,
            Some(b"<w:styles><!-- keep me --></w:styles>".to_vec())
        );
        assert_eq!(
            zip_entry(&saved, "word/media/keep.bin")?,
            Some(b"\x00\x01attachment\xff".to_vec())
        );
        let saved_document = String::from_utf8(zip_entry(&saved, "word/document.xml")?.unwrap())?;
        assert!(
            saved_document.contains("<w:b/></w:rPr><w:t>玉兰</w:t>"),
            "bold run style was not preserved: {saved_document}"
        );
        // The input buffer is read-only; the caller's original stays intact.
        assert_eq!(load_text(&original, "docx")?.0, "晨光玉兰");
        Ok(())
    }

    #[test]
    fn signed_source_is_saved_as_unsigned_copy() -> Result<()> {
        let document = word_doc("<w:p><w:r><w:t>签名原文</w:t></w:r></w:p>");
        let original = zip_bytes(&[
            ("_xmlsignatures/sig1.xml", b"<Signature/>"),
            (
                "_rels/.rels",
                br#"<Relationships><Relationship Id="origin" Target="_xmlsignatures/origin.sigs"/></Relationships>"#,
            ),
            (
                "[Content_Types].xml",
                br#"<Types><Default Extension="sigs" ContentType="application/vnd.openxmlformats-package.digital-signature-origin"/><Override PartName="/_xmlsignatures/sig1.xml"/></Types>"#,
            ),
            ("word/document.xml", &document),
        ])?;
        assert!(load_text(&original, "docx")?.1, "fixture must be signed");

        // Saving to the source path would be rejected by upstream; saving to the
        // module's distinct target path must succeed and drop signature parts.
        let saved = save_office_bytes(&original, "docx", "签名修改")?;

        let (text, signed) = load_text(&saved, "docx")?;
        assert_eq!(text, "签名修改");
        assert!(!signed);
        assert_eq!(zip_entry(&saved, "_xmlsignatures/sig1.xml")?, None);
        assert_eq!(
            zip_entry(&saved, "_rels/.rels")?,
            Some(b"<Relationships></Relationships>".to_vec())
        );
        assert_eq!(
            zip_entry(&saved, "[Content_Types].xml")?,
            Some(b"<Types></Types>".to_vec())
        );
        Ok(())
    }

    #[test]
    fn xlsx_roundtrip_keeps_untouched_zip_parts() -> Result<()> {
        let original = zip_bytes(&[
            (
                "xl/workbook.xml",
                r#"<workbook><sheets><sheet id="a" name="甲"/></sheets></workbook>"#.as_bytes(),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                br#"<Relationships><Relationship Id="a" Type="x/worksheet" Target="a.xml"/></Relationships>"#,
            ),
            (
                "xl/a.xml",
                br#"<worksheet><sheetData><row><c r="A1"><v>12</v></c></row></sheetData></worksheet>"#,
            ),
            ("xl/styles.xml", b"<styleSheet><!-- keep --></styleSheet>"),
        ])?;
        let (before, signed) = load_text(&original, "xlsx")?;
        assert!(!signed);
        assert!(before.starts_with("12\t\t"), "{before:?}");
        let edited = before.replacen("12", "34", 1);

        let saved = save_office_bytes(&original, "XLSX", &edited)?;

        assert_eq!(load_text(&saved, "xlsx")?, (edited.clone(), false));
        assert_eq!(
            zip_entry(&saved, "xl/styles.xml")?,
            Some(b"<styleSheet><!-- keep --></styleSheet>".to_vec())
        );
        assert_eq!(load_text(&original, "xlsx")?.0, before);
        Ok(())
    }

    fn empty_buffer() -> AsakoBuffer {
        AsakoBuffer {
            ptr: ptr::null_mut(),
            len: 0,
            cap: 0,
        }
    }

    fn take_and_free(buffer: AsakoBuffer) -> Vec<u8> {
        let bytes = if buffer.len == 0 {
            Vec::new()
        } else {
            assert!(
                !buffer.ptr.is_null(),
                "non-empty buffer must have a pointer"
            );
            // SAFETY: the DLL returned this buffer and keeps it alive until freed.
            unsafe { slice::from_raw_parts(buffer.ptr, buffer.len) }.to_vec()
        };
        crate::asako_ffi_free_buffer(buffer);
        bytes
    }

    fn ffi_save(file: &[u8], ext: &[u8], text: &[u8]) -> (AsakoStatus, Vec<u8>) {
        let mut out = empty_buffer();
        let status = asako_office_save_bytes(
            file.as_ptr(),
            file.len(),
            ext.as_ptr(),
            ext.len(),
            text.as_ptr(),
            text.len(),
            &mut out,
        );
        (status, take_and_free(out))
    }

    #[test]
    fn ffi_validates_arguments_and_reports_status() -> Result<()> {
        // Null output pointer is rejected before anything is written.
        let file = simple_docx("旧")?;
        let ext = b"docx";
        let text = b"text";
        let status = asako_office_save_bytes(
            file.as_ptr(),
            file.len(),
            ext.as_ptr(),
            ext.len(),
            text.as_ptr(),
            text.len(),
            ptr::null_mut(),
        );
        assert!(matches!(status, AsakoStatus::InvalidArg));

        // Non-null output pointer with empty file pointer and non-zero length.
        let mut out = empty_buffer();
        let status = asako_office_save_bytes(
            ptr::null(),
            1,
            ext.as_ptr(),
            ext.len(),
            text.as_ptr(),
            text.len(),
            &mut out,
        );
        assert!(matches!(status, AsakoStatus::InvalidArg));
        assert!(out.ptr.is_null() && out.len == 0);
        crate::asako_ffi_free_buffer(out);

        // Unsupported extension: InvalidArg plus the UTF-8 error text.
        let (status, payload) = ffi_save(&file, b"pptx", text);
        assert!(matches!(status, AsakoStatus::InvalidArg));
        let message = String::from_utf8(payload)?;
        assert!(message.contains("不支持的 Office 格式"), "{message}");

        // Invalid UTF-8 body: InvalidArg plus a readable error.
        let (status, payload) = ffi_save(&file, b"docx", &[0xff, 0xfe]);
        assert!(matches!(status, AsakoStatus::InvalidArg));
        let message = String::from_utf8(payload)?;
        assert!(message.contains("UTF-8"), "{message}");

        // Upstream load failures keep their Chinese message and map to Io.
        let (status, payload) = ffi_save(b"not a zip archive", b"docx", text);
        assert!(matches!(status, AsakoStatus::Io));
        let message = String::from_utf8(payload)?;
        assert!(message.contains("无法读取 Office 文件"), "{message}");

        Ok(())
    }

    #[test]
    fn ffi_save_roundtrips_docx_bytes() -> Result<()> {
        let original = simple_docx("开始")?;
        let (status, saved) = ffi_save(&original, b".docx", "改好了".as_bytes());
        assert!(
            matches!(status, AsakoStatus::Ok),
            "status {:?}, payload {:?}",
            status as i32,
            String::from_utf8_lossy(&saved)
        );
        assert_eq!(load_text(&saved, "docx")?, ("改好了".to_owned(), false));
        assert!(!saved.is_empty());
        Ok(())
    }
}
