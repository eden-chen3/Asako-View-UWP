//! Image-only PDF writers.
//!
//! Each page is a single DCTDecode image XObject filling its MediaBox. The
//! scanner export in Asako View 1.11.0 is the reference for the page/object
//! layout. The single-image path is used by the image editor; the multi-page
//! path consumes a compact container of JPEG pages prepared by the UWP shell.

use anyhow::{Result, bail, ensure};
use asakoview_image::edit::{Encoding, Format, encode};
use image::RgbaImage;
use std::{
    fmt::Write as _,
    io::{Cursor, Write},
};

pub(crate) const IMAGE_PDF_DPI: f64 = 150.0;
pub(crate) const IMAGE_PDF_MAX_PAGES: usize = 200;
pub(crate) const IMAGE_PDF_MAX_PAGE_PT: f64 = 14_400.0;
pub(crate) const IMAGE_PDF_MAX_CONTAINER_BYTES: usize = 256 * 1024 * 1024;
const CONTAINER_MAGIC: &[u8; 8] = b"ASKOIMG1";

struct JpegPage<'a> {
    width_pt: f64,
    height_pt: f64,
    jpeg: &'a [u8],
}

struct JpegInfo {
    width: u32,
    height: u32,
    components: u8,
}

pub(crate) fn encode_single_image_pdf(pixels: RgbaImage, quality: u8) -> Result<Vec<u8>> {
    let (width, height) = pixels.dimensions();
    ensure!(width > 0 && height > 0, "图像尺寸为空");
    let quality = if quality == 0 { 90 } else { quality.min(100) };
    let mut jpeg = Cursor::new(Vec::new());
    encode(
        pixels,
        Encoding {
            format: Format::Jpeg,
            quality: Some(quality),
        },
        &mut jpeg,
    )?;
    let jpeg = jpeg.into_inner();
    let page_width = f64::from(width) * 72.0 / IMAGE_PDF_DPI;
    let page_height = f64::from(height) * 72.0 / IMAGE_PDF_DPI;
    encode_jpeg_pages_pdf(&[JpegPage {
        width_pt: page_width,
        height_pt: page_height,
        jpeg: &jpeg,
    }])
}

/// Builds a multi-page PDF from the UWP container format:
/// `ASKOIMG1`, u32 page count, then per page a little-endian f64 width in
/// points, f64 height in points, u32 JPEG byte length, and the JPEG bytes.
pub(crate) fn encode_image_pdf_container(container: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        !container.is_empty() && container.len() <= IMAGE_PDF_MAX_CONTAINER_BYTES,
        "页面图像数据为空或超过 256 MB 上限"
    );
    ensure!(container.len() >= 12, "页面图像容器不完整");
    ensure!(&container[..8] == CONTAINER_MAGIC, "页面图像容器标识无效");
    let count = u32::from_le_bytes(container[8..12].try_into().unwrap()) as usize;
    ensure!(count > 0, "页面图像容器不含页面");
    ensure!(count <= IMAGE_PDF_MAX_PAGES, "页面图像容器超过 200 页上限");

    let mut pages = Vec::with_capacity(count);
    let mut position = 12usize;
    for _ in 0..count {
        ensure!(position + 20 <= container.len(), "页面图像容器数据不完整");
        let width_pt = f64::from_le_bytes(container[position..position + 8].try_into().unwrap());
        let height_pt =
            f64::from_le_bytes(container[position + 8..position + 16].try_into().unwrap());
        let length = u32::from_le_bytes(container[position + 16..position + 20].try_into().unwrap())
            as usize;
        position += 20;
        ensure!(length > 0, "页面图像数据为空");
        ensure!(position + length <= container.len(), "页面图像数据长度越界");
        pages.push(JpegPage {
            width_pt,
            height_pt,
            jpeg: &container[position..position + length],
        });
        position += length;
    }
    ensure!(position == container.len(), "页面图像容器含有多余数据");
    encode_jpeg_pages_pdf(&pages)
}

fn encode_jpeg_pages_pdf(pages: &[JpegPage<'_>]) -> Result<Vec<u8>> {
    ensure!(!pages.is_empty(), "PDF 不含页面");
    ensure!(
        pages.len() <= IMAGE_PDF_MAX_PAGES,
        "PDF 页面超过 200 页上限"
    );

    let mut pdf = Vec::new();
    let mut offsets: Vec<u64> = vec![0];
    let mut kids = String::new();
    pdf.extend_from_slice(b"%PDF-1.7\n%\xD0\xD4\xC5\xD8\n");

    for (page_index, page) in pages.iter().enumerate() {
        ensure_page_geometry(page.width_pt, page.height_pt)?;
        let info = jpeg_info(page.jpeg)
            .map_err(|error| anyhow::anyhow!("第 {} 页 JPEG 无效：{error}", page_index + 1))?;
        let colorspace = match info.components {
            1 => "/DeviceGray",
            3 => "/DeviceRGB",
            other => bail!(
                "第 {} 页 JPEG 使用了不支持的 {other} 通道色彩空间",
                page_index + 1
            ),
        };

        let image_id = offsets.len() + 1;
        offsets.push(pdf.len() as u64);
        write!(
            pdf,
            "{image_id} 0 obj\n<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {colorspace} /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n",
            info.width,
            info.height,
            page.jpeg.len()
        )?;
        pdf.extend_from_slice(page.jpeg);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");

        let content_id = offsets.len() + 1;
        offsets.push(pdf.len() as u64);
        let content = format!(
            "q {:.6} 0 0 {:.6} 0 0 cm /Im{image_id} Do Q\n",
            page.width_pt, page.height_pt
        );
        write!(
            pdf,
            "{content_id} 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n",
            content.len()
        )?;

        let page_id = offsets.len() + 1;
        offsets.push(pdf.len() as u64);
        write!(
            pdf,
            "{page_id} 0 obj\n<< /Type /Page /Parent 1 0 R /MediaBox [0 0 {:.5} {:.5}] /Resources << /XObject << /Im{image_id} {image_id} 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n",
            page.width_pt, page.height_pt
        )?;
        if !kids.is_empty() {
            kids.push(' ');
        }
        write!(kids, "{page_id} 0 R")?;
    }

    offsets[0] = pdf.len() as u64;
    write!(
        pdf,
        "1 0 obj\n<< /Type /Pages /Count {} /Kids [{kids}] >>\nendobj\n",
        pages.len()
    )?;

    let catalog_id = offsets.len() + 1;
    offsets.push(pdf.len() as u64);
    write!(
        pdf,
        "{catalog_id} 0 obj\n<< /Type /Catalog /Pages 1 0 R >>\nendobj\n"
    )?;

    let xref_offset = pdf.len() as u64;
    ensure!(xref_offset < 10_000_000_000, "PDF 输出过大");
    ensure!(
        offsets.iter().all(|offset| *offset < 10_000_000_000),
        "PDF 对象偏移过大"
    );
    let size = offsets.len() + 1;
    write!(pdf, "xref\n0 {size}\n0000000000 65535 f \n")?;
    for offset in offsets {
        write!(pdf, "{offset:010} 00000 n \n")?;
    }
    write!(
        pdf,
        "trailer\n<< /Root {catalog_id} 0 R /Size {size} >>\nstartxref\n{xref_offset}\n%%EOF"
    )?;
    Ok(pdf)
}

fn ensure_page_geometry(width_pt: f64, height_pt: f64) -> Result<()> {
    ensure!(
        width_pt.is_finite()
            && height_pt.is_finite()
            && width_pt > 0.0
            && height_pt > 0.0
            && width_pt <= IMAGE_PDF_MAX_PAGE_PT
            && height_pt <= IMAGE_PDF_MAX_PAGE_PT,
        "PDF 页面尺寸无效或超过 200 英寸"
    );
    Ok(())
}

fn jpeg_info(jpeg: &[u8]) -> Result<JpegInfo> {
    ensure!(
        jpeg.len() >= 4 && jpeg[0] == 0xFF && jpeg[1] == 0xD8,
        "缺少 JPEG 文件头"
    );
    let mut position = 2usize;
    loop {
        while position < jpeg.len() && jpeg[position] != 0xFF {
            position += 1;
        }
        while position < jpeg.len() && jpeg[position] == 0xFF {
            position += 1;
        }
        ensure!(position < jpeg.len(), "JPEG 缺少帧头");
        let marker = jpeg[position];
        position += 1;
        match marker {
            0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7 => continue,
            0xDA => bail!("JPEG 在扫描数据前缺少帧头"),
            _ => {}
        }
        ensure!(position + 2 <= jpeg.len(), "JPEG 段长度缺失");
        let length = u16::from_be_bytes([jpeg[position], jpeg[position + 1]]) as usize;
        ensure!(
            length >= 2 && position + length <= jpeg.len(),
            "JPEG 段长度越界"
        );
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            ensure!(length >= 8, "JPEG 帧头不完整");
            let height = u32::from(u16::from_be_bytes([jpeg[position + 3], jpeg[position + 4]]));
            let width = u32::from(u16::from_be_bytes([jpeg[position + 5], jpeg[position + 6]]));
            let components = jpeg[position + 7];
            ensure!(width > 0 && height > 0, "JPEG 图像尺寸为空");
            return Ok(JpegInfo {
                width,
                height,
                components,
            });
        }
        position += length;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn jpeg_fixture(width: u32, height: u32, gray: bool) -> Vec<u8> {
        let pixels = RgbaImage::from_pixel(width, height, Rgba([20, 40, 80, 255]));
        if gray {
            let gray = image::GrayImage::from_pixel(width, height, image::Luma([80]));
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
                .encode_image(&gray)
                .unwrap();
            return jpeg;
        }
        let mut jpeg = Cursor::new(Vec::new());
        encode(
            pixels,
            Encoding {
                format: Format::Jpeg,
                quality: Some(90),
            },
            &mut jpeg,
        )
        .unwrap();
        jpeg.into_inner()
    }

    fn container(pages: &[(f64, f64, Vec<u8>)]) -> Vec<u8> {
        let mut blob = Vec::new();
        blob.extend_from_slice(CONTAINER_MAGIC);
        blob.extend_from_slice(&(pages.len() as u32).to_le_bytes());
        for (width_pt, height_pt, jpeg) in pages {
            blob.extend_from_slice(&width_pt.to_le_bytes());
            blob.extend_from_slice(&height_pt.to_le_bytes());
            blob.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
            blob.extend_from_slice(jpeg);
        }
        blob
    }

    fn assert_xref(pdf: &[u8]) {
        let text = String::from_utf8_lossy(pdf);
        let start = text.rfind("startxref\n").unwrap() + "startxref\n".len();
        let end = text[start..].find('\n').unwrap() + start;
        let xref = text[start..end].parse::<usize>().unwrap();
        assert!(pdf[xref..].starts_with(b"xref\n"));
    }

    #[test]
    fn writes_single_page_jpeg_pdf() {
        let pdf =
            encode_single_image_pdf(RgbaImage::from_pixel(120, 80, Rgba([20, 40, 80, 255])), 90)
                .unwrap();
        assert!(pdf.starts_with(b"%PDF-1.7\n"));
        assert!(pdf.ends_with(b"%%EOF"));
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Type /Catalog"));
        assert!(text.contains("/Type /Pages"));
        assert!(text.contains("/Count 1"));
        assert!(text.contains("/ColorSpace /DeviceRGB"));
        assert!(text.contains("/Filter /DCTDecode"));
        assert!(text.contains("/MediaBox [0 0 57.60000 38.40000]"));
        assert!(text.contains("xref\n0 6\n"));
        assert_xref(&pdf);
    }

    #[test]
    fn writes_multi_page_container_with_geometry_and_gray_jpeg() {
        let page_one = jpeg_fixture(120, 80, false);
        let page_two = jpeg_fixture(60, 40, true);
        let blob = container(&[
            (595.0, 842.0, page_one.clone()),
            (842.0, 595.0, page_two.clone()),
        ]);
        let pdf = encode_image_pdf_container(&blob).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(pdf.starts_with(b"%PDF-1.7\n"));
        assert!(pdf.ends_with(b"%%EOF"));
        assert!(text.contains("/Count 2"));
        assert!(text.contains("/MediaBox [0 0 595.00000 842.00000]"));
        assert!(text.contains("/MediaBox [0 0 842.00000 595.00000]"));
        assert!(text.contains("/ColorSpace /DeviceRGB"));
        assert!(text.contains("/ColorSpace /DeviceGray"));
        assert_eq!(text.matches("/Filter /DCTDecode").count(), 2);
        assert!(text.contains("/Kids [4 0 R 7 0 R]"));
        assert!(text.contains("q 595.000000 0 0 842.000000 0 0 cm /Im2 Do Q"));
        assert!(text.contains("q 842.000000 0 0 595.000000 0 0 cm /Im5 Do Q"));
        assert_eq!(text.matches("/Width 120 /Height 80").count(), 1);
        assert_eq!(text.matches("/Width 60 /Height 40").count(), 1);
        assert!(text.contains("xref\n0 9\n"));
        assert_xref(&pdf);
        assert!(pdf.windows(page_one.len()).any(|window| window == page_one));
        assert!(pdf.windows(page_two.len()).any(|window| window == page_two));
    }

    #[test]
    fn rejects_invalid_page_containers() {
        let mut valid = container(&[(595.0, 842.0, jpeg_fixture(24, 16, false))]);
        assert!(encode_image_pdf_container(&[]).is_err());
        assert!(encode_image_pdf_container(b"ASKOIMG2\0\0\0\0").is_err());
        assert!(encode_image_pdf_container(&valid[..valid.len() - 1]).is_err());

        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(encode_image_pdf_container(&trailing).is_err());

        let mut zero_pages = valid.clone();
        zero_pages[8..12].copy_from_slice(&0u32.to_le_bytes());
        zero_pages.truncate(12);
        assert!(encode_image_pdf_container(&zero_pages).is_err());

        let mut too_many = valid.clone();
        too_many[8..12].copy_from_slice(&((IMAGE_PDF_MAX_PAGES + 1) as u32).to_le_bytes());
        assert!(encode_image_pdf_container(&too_many).is_err());

        valid[12..20].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(encode_image_pdf_container(&valid).is_err());

        let not_jpeg = container(&[(100.0, 100.0, vec![1, 2, 3, 4, 5])]);
        assert!(encode_image_pdf_container(&not_jpeg).is_err());
    }

    #[test]
    fn rejects_page_geometry_and_missing_jpeg_headers() {
        for (width, height) in [
            (0.0, 100.0),
            (100.0, -1.0),
            (f64::INFINITY, 100.0),
            (14_401.0, 100.0),
        ] {
            assert!(ensure_page_geometry(width, height).is_err());
        }
        assert!(ensure_page_geometry(595.0, 842.0).is_ok());
        assert!(jpeg_info(&[0xFF, 0xD8, 0xFF, 0xD9]).is_err());
        let valid = jpeg_fixture(16, 8, false);
        let info = jpeg_info(&valid).unwrap();
        assert_eq!((info.width, info.height, info.components), (16, 8, 3));
        assert!(encode_jpeg_pages_pdf(&[]).is_err());
    }
}
