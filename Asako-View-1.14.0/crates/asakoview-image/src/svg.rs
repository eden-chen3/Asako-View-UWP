//! 看图与 Markdown 共用静态 SVG/SVGZ 解析器。外部子图只能来自调用方提供的字节。
use anyhow::{Context, Result, ensure};
use resvg::{tiny_skia, usvg};
use roxmltree::{Document, ParsingOptions};
use std::{
    io::{BufRead, Read},
    sync::{Arc, OnceLock},
};

/// 每行恰好 width × 4 字节，透明像素为零；不要再预乘或交换红蓝。
#[derive(Debug)]
pub struct RenderedImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// 可从本地或网络缓存提供 PNG/JPEG/GIF/WebP/SVG(Z)；返回 None 只跳过该子图。
pub type SvgResolver<'a> = dyn Fn(&str) -> Option<Arc<Vec<u8>>> + Send + Sync + 'a;

const LIMIT: u64 = 32 << 20;

/// 全局缓存 SVG 系统字体库：首次遇到 `<text>` 时扫描一次，避免每张 SVG 重复耗时数百毫秒全盘扫字体。
fn svg_fonts() -> &'static Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
}

fn sub_image(bytes: Arc<Vec<u8>>, depth: u8) -> Option<usvg::ImageKind> {
    use usvg::ImageKind;
    Some(match image::guess_format(&bytes).ok() {
        Some(image::ImageFormat::Png) => ImageKind::PNG(bytes),
        Some(image::ImageFormat::Jpeg) => ImageKind::JPEG(bytes),
        Some(image::ImageFormat::Gif) => ImageKind::GIF(bytes),
        Some(image::ImageFormat::WebP) => ImageKind::WEBP(bytes),
        // 子 SVG 也要经过同一 XML 和解压限制。它没有父文档的外部路径权限。
        None if depth < 8 => ImageKind::SVG(parse(bytes.as_slice(), None, depth + 1).ok()?),
        _ => return None,
    })
}

pub(super) fn parse(
    mut input: impl BufRead,
    resolve: Option<&SvgResolver<'_>>,
    depth: u8,
) -> Result<usvg::Tree> {
    let mut xml = String::new();
    if input.fill_buf()?.starts_with(&[0x1f, 0x8b]) {
        flate2::read::GzDecoder::new(input)
            .take(LIMIT + 1)
            .read_to_string(&mut xml)?;
    } else {
        input.take(LIMIT + 1).read_to_string(&mut xml)?;
    }
    ensure!(
        xml.len() <= LIMIT as usize,
        super::Failure(super::DecodeKind::Limit, "SVG 解压后超过 32 MiB")
    );
    let doc = Document::parse_with_options(
        &xml,
        ParsingOptions {
            nodes_limit: 262144,
            allow_dtd: false,
            ..Default::default()
        },
    )?;
    ensure!(doc.root_element().has_tag_name("svg"), "需要 SVG 根元素");
    let mut text = false;
    for node in doc.descendants().filter(|n| n.is_element()) {
        let tag = node.tag_name().name();
        // 内部 use、pattern、滤镜的循环引用由 usvg 在展开时切断。
        ensure!(
            !tag.eq_ignore_ascii_case("script")
                && !node.attributes().any(|a| a
                    .name()
                    .get(..2)
                    .is_some_and(|p| p.eq_ignore_ascii_case("on"))),
            super::Failure(super::DecodeKind::UnsafeSvg, "SVG 不支持脚本或事件")
        );
        text |= tag == "text";
    }
    let mut opts = usvg::Options::default();
    opts.image_href_resolver.resolve_string =
        Box::new(move |href, _| sub_image(resolve?(href)?, depth));
    opts.image_href_resolver.resolve_data = Box::new(move |_, bytes, _| sub_image(bytes, depth));
    if text {
        opts.fontdb = svg_fonts().clone();
        opts.font_family = "Microsoft YaHei".into();
        // 紧凑 SVG 的默认拉丁字体缺少汉字。优先用同一套中西文字体，
        // 避免默认回退器为每个汉字重新打开并探测整套系统字体。
        use usvg::fontdb::{Family, Query};
        let preferred = opts.fontdb.query(&Query {
            families: &[
                Family::Name("Microsoft YaHei"),
                Family::Name("Noto Sans CJK SC"),
                Family::Name("Noto Sans SC"),
                Family::Name("PingFang SC"),
            ],
            ..Default::default()
        });
        if let Some(id) = preferred {
            opts.font_resolver.select_font = Box::new(move |_, _| Some(id));
        }
    }
    // 使用已验证的同一棵 XML 树，不让另一个解析器重新解释 DTD/实体。
    usvg::Tree::from_xmltree(&doc, &opts).context("静态 SVG 解析失败")
}

/// 文本 SVG 一次解析，多次按物理像素窗口绘制。不给 usvg 任何目录或网络解析器，
/// 也不对压缩流走文本入口；返回的是和看图、编辑器完全相同的直通 RGBA。
pub struct SvgDocument(usvg::Tree);
impl SvgDocument {
    pub fn read(xml: &str) -> Result<Self> {
        parse(xml.as_bytes(), None, 0).map(Self)
    }
    pub fn size(&self) -> (f64, f64) {
        let s = self.0.size();
        (s.width().into(), s.height().into())
    }
    /// 矩阵从 SVG 本征坐标直接投影到局部画布。旋转和翻转也在矢量阶段完成，
    /// 不分配放大后的整图。外围的滤镜保护边只参与采样，不进入最后的纹理。
    pub fn region(
        &self,
        [a, b, c, d, x, y]: [f32; 6],
        width: u32,
        height: u32,
        guard: u32,
    ) -> Result<image::RgbaImage> {
        let w = width.saturating_add(guard.saturating_mul(2));
        let h = height.saturating_add(guard.saturating_mul(2));
        ensure!(
            width > 0 && height > 0 && u64::from(w) * u64::from(h) <= super::MAX_BYTES / 4,
            "SVG 输出尺寸超限"
        );
        let mut pix = tiny_skia::Pixmap::new(w, h).context("SVG 画布分配失败")?;
        let transform =
            tiny_skia::Transform::from_row(a, b, c, d, x + guard as f32, y + guard as f32);
        resvg::render(&self.0, transform, &mut pix.as_mut());
        // tiny-skia 内部是预乘色，GPUI Windows 图集与图片库使用直通色。只解一次预乘。
        Ok(image::RgbaImage::from_fn(width, height, |i, j| {
            let p = pix.pixels()[((j + guard) * w + i + guard) as usize].demultiply();
            image::Rgba([p.red(), p.green(), p.blue(), p.alpha()])
        }))
    }
}

#[test]
fn vector_window_is_not_a_scaled_bitmap() -> Result<()> {
    let tree = SvgDocument::read(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10000" height="10000"><rect x="9000.5" y="20" width=".25" height="1" fill="red" opacity=".5"/></svg>"#,
    )?;
    let p = tree.region([16., 0., 0., 16., -144000., -320.], 16, 16, 24)?;
    for x in 0..16 {
        assert_eq!(
            p[(x, 8)].0,
            if (8..12).contains(&x) {
                [255, 0, 0, 128]
            } else {
                [0; 4]
            }
        );
    }
    for bad in [
        r#"<!DOCTYPE svg [<!ENTITY a "bad">]><svg>&a;</svg>"#,
        "<svg><script/></svg>",
        "<svg onload='x'/>",
    ] {
        assert!(SvgDocument::read(bad).is_err());
    }
    Ok(())
}

/// 默认只加载内嵌数据和内部引用，不自动访问文件系统或网络。
pub fn render_svg_bytes(
    svg: &[u8],
    target_w: u32,
    target_h: u32,
    max_pixels: u64,
) -> Result<RenderedImage> {
    render_svg_bytes_with_resolver(svg, target_w, target_h, max_pixels, &|_| None)
}

pub fn render_svg_bytes_with_resolver(
    svg: &[u8],
    target_w: u32,
    target_h: u32,
    max_pixels: u64,
    resolve: &SvgResolver<'_>,
) -> Result<RenderedImage> {
    let pixels = u64::from(target_w) * u64::from(target_h);
    ensure!(
        pixels > 0
            && pixels <= max_pixels.min(super::MAX_BYTES / 4)
            && target_w.max(target_h) <= 16384,
        "SVG 输出尺寸超限"
    );
    let tree = parse(svg, Some(resolve), 0)?;
    let size = tree.size();
    let mut pixmap = tiny_skia::Pixmap::new(target_w, target_h).context("SVG 画布分配失败")?;
    let scale = tiny_skia::Transform::from_scale(
        target_w as f32 / size.width(),
        target_h as f32 / size.height(),
    );
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    let mut bgra = pixmap.take();
    for p in bgra.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    Ok(RenderedImage {
        width: target_w,
        height: target_h,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_references_and_limits() {
        let xml = br##"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="1">
          <style>.dot {fill:red}</style>
          <defs><rect id="r" class="dot" width="1" height="1"/></defs>
          <a href="https://example.org"><use href="#r"/></a>
          <image x="1" width="1" height="1" href="cache:blue"/>
          <image x="2" width="1" height="1" href="data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'%20width='1'%20height='1'%3E%3Crect%20width='1'%20height='1'%20fill='lime'/%3E%3C/svg%3E"/>
        </svg>"##;
        let out = render_svg_bytes_with_resolver(xml, 3, 1, 3, &|url| {
            assert_eq!(url, "cache:blue");
            Some(Arc::new(br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1" fill="blue"/></svg>"#.to_vec()))
        }).unwrap();
        assert_eq!(out.bgra, [0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 255]);
        assert_eq!(&render_svg_bytes(xml, 3, 1, 3).unwrap().bgra[4..8], &[0; 4]);
        for body in ["<script/>", r#"<svg onload="x"/>"#] {
            let xml = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
            assert!(render_svg_bytes(xml.as_bytes(), 20, 20, 400).is_err());
        }
        let red=br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1" fill="red" opacity=".5"/></svg>"#;
        for (w, h, limit) in [
            (0, 1, 100),
            (1, 2, 1),
            (2049, 2048, 4_194_304),
            (u32::MAX, u32::MAX, u64::MAX),
        ] {
            assert!(render_svg_bytes(red, w, h, limit).is_err());
        }
        assert_eq!(
            render_svg_bytes(red, 1, 1, 1).unwrap().bgra,
            [0, 0, 128, 128]
        );
    }
    #[test]
    fn chinese_text() {
        let xml = r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="50"><text x="2" y="36" font-size="32">速度</text></svg>"#;
        let image = render_svg_bytes(xml.as_bytes(), 180, 100, 18000).unwrap();
        assert!(
            image
                .bgra
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[3] > 0)
                .count()
                > 300
        );
    }
}
