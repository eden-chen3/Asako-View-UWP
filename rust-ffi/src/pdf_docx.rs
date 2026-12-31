//! Minimal WordprocessingML writer for the PDF "导出 Word" action.
//!
//! The UWP shell extracts text-layer blocks (headings, paragraphs and aligned
//! tables) and serializes them into the ASKODOC1 container. This module writes
//! the same minimal OPC package layout as Asako View 1.11.0's PDF DOCX export:
//! Normal/Heading1-3 styles, paragraphs, tables, and a page break between PDF
//! pages. Images and annotations are outside this UWP text-layer export.

use anyhow::{Result, bail, ensure};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

pub(crate) const PDF_DOCX_MAX_PAGES: usize = 10_000;
pub(crate) const PDF_DOCX_MAX_BLOCKS: usize = 1_000_000;
pub(crate) const PDF_DOCX_MAX_CONTAINER_BYTES: usize = 128 * 1024 * 1024;
const PDF_DOCX_MAX_ROWS_PER_TABLE: usize = 100_000;
const PDF_DOCX_MAX_COLUMNS: usize = 1_000;
const CONTAINER_MAGIC: &[u8; 8] = b"ASKODOC1";

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

const CONTENT_TYPES: &str = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#;
const ROOT_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
const DOCUMENT_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="styles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;
const DOCUMENT_HEAD: &str = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>"#;
const PAGE_BREAK: &str = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        ensure!(length <= self.remaining(), "DOCX 数据块不完整");
        let start = self.position;
        self.position += length;
        Ok(&self.bytes[start..self.position])
    }

    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16> {
        let raw = self.take(2)?;
        Ok(u16::from_le_bytes([raw[0], raw[1]]))
    }

    fn read_u32(&mut self) -> Result<u32> {
        let raw = self.take(4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn read_text(&mut self) -> Result<String> {
        let units = self.read_u32()? as usize;
        let length = units
            .checked_mul(2)
            .ok_or_else(|| anyhow::anyhow!("DOCX 文本长度溢出"))?;
        let raw = self.take(length)?;
        let mut utf16 = Vec::with_capacity(units);
        for pair in raw.chunks_exact(2) {
            utf16.push(u16::from_le_bytes([pair[0], pair[1]]));
        }
        Ok(String::from_utf16(&utf16)?)
    }
}

fn escape_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() || ch == '\u{FFFE}' || ch == '\u{FFFF}' {
            escaped.push(' ');
        } else {
            match ch {
                '&' => escaped.push_str("&amp;"),
                '<' => escaped.push_str("&lt;"),
                '>' => escaped.push_str("&gt;"),
                _ => escaped.push(ch),
            }
        }
    }
    escaped
}

fn write_paragraph<W: Write + ?Sized>(out: &mut W, text: &str, heading: u8) -> Result<()> {
    out.write_all(b"<w:p>")?;
    if heading > 0 {
        write!(
            out,
            r#"<w:pPr><w:pStyle w:val="Heading{heading}"/></w:pPr>"#
        )?;
    }
    for line in text.lines() {
        let escaped = escape_text(line);
        out.write_all(br#"<w:r><w:t xml:space="preserve">"#)?;
        out.write_all(escaped.as_bytes())?;
        out.write_all(b"</w:t></w:r>")?;
    }
    out.write_all(b"</w:p>")?;
    Ok(())
}

fn write_styles<W: Write + ?Sized>(out: &mut W) -> Result<()> {
    write!(
        out,
        r#"<w:styles xmlns:w="{W_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#
    )?;
    for (index, half_points) in [36u32, 30, 26].into_iter().enumerate() {
        let level = index + 1;
        write!(
            out,
            r#"<w:style w:type="paragraph" w:styleId="Heading{level}"><w:name w:val="heading {level}"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:outlineLvl w:val="{index}"/></w:pPr><w:rPr><w:b/><w:sz w:val="{half_points}"/></w:rPr></w:style>"#
        )?;
    }
    out.write_all(b"</w:styles>")?;
    Ok(())
}

fn write_table_cell<W: Write + ?Sized>(out: &mut W, text: &str) -> Result<()> {
    out.write_all(b"<w:tc>")?;
    write_paragraph(out, text, 0)?;
    out.write_all(b"</w:tc>")?;
    Ok(())
}

pub(crate) fn encode_pdf_docx(container: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        !container.is_empty() && container.len() <= PDF_DOCX_MAX_CONTAINER_BYTES,
        "DOCX 文本数据为空或超过 128 MB 上限"
    );
    let mut reader = Reader::new(container);
    ensure!(
        reader.take(CONTAINER_MAGIC.len())? == CONTAINER_MAGIC,
        "DOCX 文本容器标识无效"
    );
    let page_count = reader.read_u32()? as usize;
    ensure!(
        (1..=PDF_DOCX_MAX_PAGES).contains(&page_count),
        "DOCX 页面数量无效或超过上限"
    );

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("[Content_Types].xml", options)?;
    zip.write_all(CONTENT_TYPES.as_bytes())?;
    zip.start_file("_rels/.rels", options)?;
    zip.write_all(ROOT_RELS.as_bytes())?;
    zip.start_file("word/styles.xml", options)?;
    write_styles(&mut zip)?;
    zip.start_file("word/document.xml", options)?;
    zip.write_all(DOCUMENT_HEAD.as_bytes())?;

    let mut total_blocks = 0usize;
    for page_index in 0..page_count {
        if page_index > 0 {
            zip.write_all(PAGE_BREAK.as_bytes())?;
        }
        let block_count = reader.read_u32()? as usize;
        ensure!(
            block_count <= PDF_DOCX_MAX_BLOCKS && total_blocks + block_count <= PDF_DOCX_MAX_BLOCKS,
            "DOCX 文本块超过上限"
        );
        total_blocks += block_count;
        for _ in 0..block_count {
            let block_kind = reader.read_u8()?;
            let heading = reader.read_u8()?;
            ensure!(reader.read_u16()? == 0, "DOCX 文本块保留字段无效");
            match block_kind {
                0 => {
                    ensure!(heading == 0, "DOCX 段落标题级别无效");
                    let text = reader.read_text()?;
                    write_paragraph(&mut zip, &text, 0)?;
                }
                1 => {
                    ensure!((1..=3).contains(&heading), "DOCX 标题级别无效");
                    let text = reader.read_text()?;
                    write_paragraph(&mut zip, &text, heading)?;
                }
                2 => {
                    ensure!(heading == 0, "DOCX 表格标题级别无效");
                    let row_count = reader.read_u32()? as usize;
                    let column_count = reader.read_u32()? as usize;
                    ensure!(
                        (1..=PDF_DOCX_MAX_ROWS_PER_TABLE).contains(&row_count)
                            && (1..=PDF_DOCX_MAX_COLUMNS).contains(&column_count),
                        "DOCX 表格行列数无效"
                    );
                    zip.write_all(b"<w:tbl><w:tblGrid>")?;
                    for _ in 0..column_count {
                        zip.write_all(b"<w:gridCol/>")?;
                    }
                    zip.write_all(b"</w:tblGrid>")?;
                    for _ in 0..row_count {
                        let cell_count = reader.read_u32()? as usize;
                        ensure!(
                            (1..=column_count).contains(&cell_count),
                            "DOCX 表格单元格数量无效"
                        );
                        zip.write_all(b"<w:tr>")?;
                        for _ in 0..cell_count {
                            let text = reader.read_text()?;
                            write_table_cell(&mut zip, &text)?;
                        }
                        for _ in cell_count..column_count {
                            write_table_cell(&mut zip, "")?;
                        }
                        zip.write_all(b"</w:tr>")?;
                    }
                    zip.write_all(b"</w:tbl><w:p/>")?;
                }
                _ => bail!("DOCX 文本块类型无效"),
            }
        }
    }
    ensure!(reader.remaining() == 0, "DOCX 文本容器含有多余数据");

    zip.write_all(b"<w:sectPr/></w:body></w:document>")?;
    zip.start_file("word/_rels/document.xml.rels", options)?;
    zip.write_all(DOCUMENT_RELS.as_bytes())?;
    let cursor = zip.finish()?;
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn text_le(out: &mut Vec<u8>, text: &str) {
        let units: Vec<u16> = text.encode_utf16().collect();
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }

    fn paragraph_block(out: &mut Vec<u8>, heading: u8, text: &str) {
        out.push(if heading == 0 { 0 } else { 1 });
        out.push(heading);
        out.extend_from_slice(&0u16.to_le_bytes());
        text_le(out, text);
    }

    fn table_block(out: &mut Vec<u8>, columns: usize, rows: &[&[&str]]) {
        out.push(2);
        out.push(0);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        out.extend_from_slice(&(columns as u32).to_le_bytes());
        for row in rows {
            out.extend_from_slice(&(row.len() as u32).to_le_bytes());
            for cell in *row {
                text_le(out, cell);
            }
        }
    }

    fn fixture() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(CONTAINER_MAGIC);
        bytes.extend_from_slice(&2u32.to_le_bytes());

        bytes.extend_from_slice(&3u32.to_le_bytes());
        paragraph_block(&mut bytes, 1, "标题 A&B <x>");
        paragraph_block(&mut bytes, 0, "正文 with \u{0001}control & <tag>");
        table_block(&mut bytes, 3, &[&["Name", "Count", "Note"], &["A", "1"]]);

        bytes.extend_from_slice(&1u32.to_le_bytes());
        paragraph_block(&mut bytes, 2, "Second page");
        bytes
    }

    fn unzip_text(docx: &[u8], name: &str) -> String {
        let mut archive = zip::ZipArchive::new(Cursor::new(docx)).unwrap();
        let mut file = archive.by_name(name).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    }

    #[test]
    fn writes_minimal_docx_with_styles_tables_and_page_break() {
        let docx = encode_pdf_docx(&fixture()).unwrap();
        assert!(docx.starts_with(b"PK"));
        let mut archive = zip::ZipArchive::new(Cursor::new(&docx)).unwrap();
        for name in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/styles.xml",
            "word/document.xml",
            "word/_rels/document.xml.rels",
        ] {
            assert!(archive.by_name(name).is_ok(), "{name}");
        }
        assert!(archive.by_name("word/media/image1.png").is_err());

        let document = unzip_text(&docx, "word/document.xml");
        assert!(document.contains(
            r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t xml:space="preserve">标题 A&amp;B &lt;x&gt;</w:t></w:r></w:p>"#
        ));
        assert!(document.contains("正文 with  control &amp; &lt;tag&gt;"));
        assert!(document.contains(r#"<w:br w:type="page"/>"#));
        assert!(document.contains(r#"<w:pStyle w:val="Heading2"/>"#));
        assert!(document.contains(
            r#"<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/><w:gridCol/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t xml:space="preserve">Name</w:t></w:r></w:p></w:tc>"#
        ));
        assert!(document.contains(
            r#"<w:tc><w:p><w:r><w:t xml:space="preserve">1</w:t></w:r></w:p></w:tc><w:tc><w:p></w:p></w:tc></w:tr>"#
        ));
        assert!(document.ends_with(r#"<w:sectPr/></w:body></w:document>"#));

        let styles = unzip_text(&docx, "word/styles.xml");
        assert!(styles.contains(r#"w:styleId="Normal""#));
        assert!(styles.contains(r#"w:styleId="Heading1""#));
        assert!(styles.contains(r#"<w:sz w:val="36"/>"#));
        assert!(styles.contains(r#"w:styleId="Heading3""#));
        assert!(styles.contains(r#"<w:sz w:val="26"/>"#));
        assert!(styles.contains(&format!(r#"xmlns:w="{W_NS}""#)));
    }

    #[test]
    fn rejects_invalid_docx_containers() {
        let valid = fixture();
        assert!(encode_pdf_docx(&[]).is_err());
        assert!(encode_pdf_docx(b"ASKODOC2\0\0\0\0").is_err());

        let mut zero_pages = valid.clone();
        zero_pages[8..12].copy_from_slice(&0u32.to_le_bytes());
        zero_pages.truncate(12);
        assert!(encode_pdf_docx(&zero_pages).is_err());

        let mut too_many_pages = valid.clone();
        too_many_pages[8..12].copy_from_slice(&((PDF_DOCX_MAX_PAGES + 1) as u32).to_le_bytes());
        assert!(encode_pdf_docx(&too_many_pages).is_err());

        assert!(encode_pdf_docx(&valid[..valid.len() - 1]).is_err());
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(encode_pdf_docx(&trailing).is_err());

        let mut bad_kind = valid.clone();
        bad_kind[16] = 9; // first block kind, after magic, page count and block count
        assert!(encode_pdf_docx(&bad_kind).is_err());

        let mut bad_heading = Vec::new();
        bad_heading.extend_from_slice(CONTAINER_MAGIC);
        bad_heading.extend_from_slice(&1u32.to_le_bytes());
        bad_heading.extend_from_slice(&1u32.to_le_bytes());
        paragraph_block(&mut bad_heading, 4, "bad");
        assert!(encode_pdf_docx(&bad_heading).is_err());
    }
}
