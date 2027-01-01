//! 拖进度条时先借用制图软件已写好的 EXIF 缩略图。只接受 JPEG 内的 JPEG，
//! 不把任意格式的文件交给元数据探测器，也不在这里退回原图解码。
use super::{Level, orient};
use exif::{In, Reader, Tag};
use image::{
    ImageDecoder, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegDecoder,
    metadata::Orientation,
};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

/// 仅描述拖动占位图的来源，不与正式图层的 scale 或 ICC 状态混用。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PreviewQuality {
    /// EXIF 内嵌图或 WIC 1/8（渐进 JPEG 只需首层）。
    Micro,
    /// WIC 中清档（大图也可用 1/8），含渐进细节，未经过正式显示色彩变换。
    Mid,
}

/// 专用返回类型，故意不携带编辑版本戳或原图倍率。width/height 是摆正并应用
/// 用户方向后的原图尺寸，实际可用像素以 pixels.dimensions() 为准，不能用于导出。
pub struct FastPreview {
    pub width: u32,
    pub height: u32,
    pub pixels: image::RgbaImage,
    pub quality: PreviewQuality,
}

/// 拖动时单独调度的可取消 JPEG 快路。请求长边不超过 320 时优先取 EXIF；
/// 升清请求直接尝试满足长边与像素双上限的最大原生档，不被已有微图截走。
/// view 是 EXIF 之后的用户变换。取消或无可用档返回 None，绝不回退到整幅解码。
pub fn decode_fast_preview(
    path: &Path,
    target_max_side: u32,
    max_pixels: u32,
    view: Orientation,
    active: impl Fn() -> bool,
) -> Option<FastPreview> {
    preview_at_least(
        path,
        target_max_side,
        max_pixels,
        view,
        active,
        PreviewQuality::Micro,
    )
}

/// 主画布扫页专用。普通图片用 WIC 1/4、1/2，大图先原生降档再面积缩放。
/// 不读 EXIF 缩略图，不回退到全尺寸解码。
pub fn decode_mid_preview(
    path: &Path,
    target_max_side: u32,
    max_pixels: u32,
    view: Orientation,
    active: impl Fn() -> bool,
) -> Option<FastPreview> {
    preview_at_least(
        path,
        target_max_side,
        max_pixels,
        view,
        active,
        PreviewQuality::Mid,
    )
}

fn preview_at_least(
    path: &Path,
    target_max_side: u32,
    max_pixels: u32,
    view: Orientation,
    active: impl Fn() -> bool,
    minimum: PreviewQuality,
) -> Option<FastPreview> {
    if target_max_side == 0 || max_pixels == 0 || !active() {
        return None;
    }
    let micro = || {
        active().then_some(())?;
        let mut l = embedded_preview(path)?;
        let (w, h) = l.pixels.dimensions();
        if w.max(h) > target_max_side || w * h > max_pixels || !active() {
            return None;
        }
        if view.to_exif() >= 5 {
            std::mem::swap(&mut l.width, &mut l.height);
        }
        let pixels = orient::apply(image::DynamicImage::ImageRgba8(l.pixels), view);
        active().then_some(FastPreview {
            width: l.width,
            height: l.height,
            pixels,
            quality: PreviewQuality::Micro,
        })
    };
    let prefer_micro = minimum == PreviewQuality::Micro && target_max_side <= 320;
    if prefer_micro && let Some(preview) = micro() {
        return Some(preview);
    }
    #[cfg(windows)]
    if let Some(level) = super::extra::jpeg_scaled(
        path,
        Some((target_max_side, max_pixels, view)),
        minimum,
        &active,
        super::extra::preview_scan,
    ) {
        return Some(FastPreview {
            width: level.width,
            height: level.height,
            pixels: level.pixels,
            quality: if level.scale == 8 && minimum == PreviewQuality::Micro {
                PreviewQuality::Micro
            } else {
                PreviewQuality::Mid
            },
        });
    }
    if prefer_micro || minimum == PreviewQuality::Mid {
        None
    } else {
        micro()
    }
}

/// 只用于拖动时的临时画面，不能当作编辑、复制、导出或最终显示的来源。
/// 不存在缩略图、文件头过长、格式不支持或读取失败都返回 None，留给普通加载通道。
pub fn embedded_preview(path: &Path) -> Option<Level> {
    // JPEG 解码器的构造器会把整个输入读入内存，必须先限流。一次读取足够覆盖
    // 常见 APP1 和后面的原图尺寸段；极长的 ICC/XMP 等元数据不值得一路追读。
    let mut head = vec![0; 64 << 10];
    let n = File::open(path).ok()?.read(&mut head).ok()?;
    preview(&head[..n])
}

/// 无内嵌预览时另行调度；需由调用方限流，因为渐进 JPEG 还需要解码系数缓冲。
/// 只用于拖动中的临时画面，不接管原图解码或修改图片。
pub fn scaled_jpeg_preview(path: &Path) -> Option<Level> {
    #[cfg(windows)]
    {
        super::extra::jpeg_thumbnail(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

fn preview(head: &[u8]) -> Option<Level> {
    if !head.starts_with(&[0xff, 0xd8, 0xff]) {
        return None;
    }
    let mut jpeg = JpegDecoder::new(Cursor::new(head)).ok()?;
    // 原图只读尺寸和 EXIF；不采信元数据中可能已过期的 PixelXDimension。
    let (mut width, mut height) = jpeg.dimensions();
    let raw = jpeg.exif_metadata().ok()??;
    let orientation = jpeg.orientation().ok()?;
    if orientation.to_exif() >= 5 {
        std::mem::swap(&mut width, &mut height);
    }
    let exif = Reader::new().read_raw(raw).ok()?;
    let field = |tag| exif.get_field(tag, In::THUMBNAIL)?.value.get_uint(0);
    // IFD1 的偏移相对 TIFF 头，绝不越过当前 APP1，也不在原图里盲搜 JPEG 魔数。
    let offset = field(Tag::JPEGInterchangeFormat)? as usize;
    let length = field(Tag::JPEGInterchangeFormatLength)? as usize;
    let bytes = exif.buf().get(offset..offset.checked_add(length)?)?;
    if !bytes.starts_with(&[0xff, 0xd8, 0xff]) || !bytes.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    // 个别相机会单独将小图摆正并填写 IFD1.Orientation。没有独立方向时，
    // 和原图一样在解码后只变换一次。
    let direction = field(Tag::Orientation)
        .and_then(|v| Orientation::from_exif(u8::try_from(v).ok()?))
        .unwrap_or(orientation);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(320);
    limits.max_image_height = Some(320);
    limits.max_alloc = Some(1 << 20);
    reader.limits(limits);
    let pixels = orient::apply(reader.decode().ok()?, direction);
    let (w, h) = pixels.dimensions();
    if w == 0 || h == 0 || width < w || height < h {
        return None;
    }
    Some(Level {
        width,
        height,
        pixels,
        scale: (width / w).min(height / h),
        pyramid: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, Rgb, RgbImage, codecs::jpeg::JpegEncoder};

    // 只用合成图，主图全白，缩略图左黑右白。能据此区分“提取缩略图”和“缩小主图”。
    fn fixture(width: u32, offset: u32) -> Vec<u8> {
        let mut thumb = vec![];
        let image = RgbImage::from_fn(width, 8, |x, _| Rgb([if x < 8 { 0 } else { 255 }; 3]));
        JpegEncoder::new(&mut thumb).encode_image(&image).unwrap();
        let mut exif = vec![
            73, 73, 42, 0, 8, 0, 0, 0, // TIFF 小端，IFD0
            1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, // 主图顺时针 90°
            26, 0, 0, 0, // IFD1
            2, 0, 1, 2, 4, 0, 1, 0, 0, 0, // JPEGInterchangeFormat
        ];
        exif.extend(offset.to_le_bytes());
        exif.extend([2, 2, 4, 0, 1, 0, 0, 0]);
        exif.extend((thumb.len() as u32).to_le_bytes());
        exif.extend([0; 4]);
        exif.extend(thumb);
        let mut main = vec![];
        let mut encoder = JpegEncoder::new(&mut main);
        encoder.set_exif_metadata(exif).unwrap();
        encoder
            .encode_image(&RgbImage::from_pixel(640, 32, Rgb([255; 3])))
            .unwrap();
        main
    }

    #[test]
    fn mid_only_never_returns_a_thumbnail() -> anyhow::Result<()> {
        use Orientation::NoTransforms;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("内嵌.jpg");
        std::fs::write(&path, fixture(16, 56))?;
        // 预算只装得下内嵌图及 1/8，分别覆盖优先微图和兜底微图两条路径。
        for edge in [160, 640] {
            assert_eq!(
                decode_fast_preview(&path, edge, 400, NoTransforms, || true)
                    .unwrap()
                    .quality,
                PreviewQuality::Micro
            );
            assert!(decode_mid_preview(&path, edge, 400, NoTransforms, || true).is_none());
        }
        #[cfg(windows)]
        assert_eq!(
            decode_mid_preview(&path, 320, 6000, NoTransforms, || true)
                .unwrap()
                .quality,
            PreviewQuality::Mid
        );
        Ok(())
    }

    #[test]
    fn thumbnail_uses_original_dimensions_and_orientation() {
        let l = preview(&fixture(16, 56)).unwrap();
        assert_eq!((l.width, l.height), (32, 640));
        assert_eq!(l.pixels.dimensions(), (8, 16));
        assert!(l.pixels[(4, 0)][0] < 5);
        assert!(l.pixels[(4, 15)][0] > 250);
    }

    #[test]
    fn invalid_thumbnail_never_decodes_the_main_image() {
        assert!(preview(&fixture(321, 56)).is_none());
        assert!(preview(&fixture(16, u32::MAX)).is_none());
        assert!(preview(&fixture(16, 56)[..128]).is_none());
        assert!(preview(b"\x89PNG\r\n\x1a\n").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn large_jpeg_native_eighth_then_area() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("大图.jpg");
        let mut gray = image::GrayImage::new(9408, 5353);
        gray.as_mut()[9408 * 2680..].fill(255);
        JpegEncoder::new(File::create(&path)?).encode_image(&gray)?;
        drop(gray);
        let start = std::time::Instant::now();
        let p =
            decode_mid_preview(&path, 640, 500_000, Orientation::NoTransforms, || true).unwrap();
        eprintln!(
            "9408×5353 → {:?}: {:?}",
            p.pixels.dimensions(),
            start.elapsed()
        );
        assert_eq!(p.quality, PreviewQuality::Mid);
        assert_eq!((p.width, p.height), (9408, 5353));
        assert_eq!(p.pixels.dimensions(), (640, 364));
        assert!(p.pixels[(320, 10)][0] < 5 && p.pixels[(320, 350)][0] > 250);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn native_mid_respects_both_limits_view_and_cancellation() -> anyhow::Result<()> {
        use Orientation::*;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("中清.jpg");
        let gray = image::GrayImage::from_fn(1809, 2558, |x, _| {
            image::Luma([if x < 900 { 0 } else { 255 }])
        });
        JpegEncoder::new(File::create(&path)?).encode_image(&gray)?;
        for (edge, budget, expected) in [
            (640, 500_000, (453, 640)),
            (1280, 500_000, (453, 640)),
            (1280, 1_500_000, (905, 1279)),
        ] {
            let p = decode_fast_preview(&path, edge, budget, Rotate90, || true).unwrap();
            assert_eq!(p.quality, PreviewQuality::Mid);
            assert_eq!((p.width, p.height), (2558, 1809));
            assert_eq!(p.pixels.dimensions(), (expected.1, expected.0));
            assert!(p.pixels[(0, 10)][0] < 5 && p.pixels[(0, expected.0 - 10)][0] > 250);
        }
        let p = decode_fast_preview(&path, 640, 100_000, NoTransforms, || true).unwrap();
        assert_eq!(p.quality, PreviewQuality::Micro);
        assert_eq!(p.pixels.dimensions(), (227, 320));
        assert!(decode_mid_preview(&path, 640, 100_000, NoTransforms, || true).is_none());
        let mid = decode_mid_preview(&path, 640, 500_000, NoTransforms, || true).unwrap();
        assert_eq!(mid.pixels.dimensions(), (453, 640));
        assert!(decode_fast_preview(&path, 640, 1, NoTransforms, || true).is_none());
        assert!(decode_fast_preview(&path, 640, 500_000, NoTransforms, || false).is_none());
        let calls = std::cell::Cell::new(0);
        assert!(
            decode_fast_preview(&path, 640, 500_000, NoTransforms, || {
                calls.set(calls.get() + 1);
                calls.get() < 7
            })
            .is_none()
        );
        assert!(calls.get() >= 7);
        // 带 EXIF 缩略图也不能挡住中清。主图 EXIF 90° 与用户 270° 恰好抵消。
        std::fs::write(&path, fixture(16, 56))?;
        let small = decode_fast_preview(&path, 320, 500_000, Rotate270, || true).unwrap();
        assert_eq!(small.quality, PreviewQuality::Micro);
        assert_eq!(small.pixels.dimensions(), (16, 8));
        let mid = decode_fast_preview(&path, 640, 500_000, Rotate270, || true).unwrap();
        assert_eq!(mid.quality, PreviewQuality::Mid);
        assert_eq!((mid.width, mid.height), (640, 32));
        assert_eq!(mid.pixels.dimensions(), (320, 16));
        assert!(mid.pixels[(4, 4)][0] > 250);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "指定 ASAKOVIEW_PROGRESSIVE_SAMPLE，仅比较同尺寸渐进 JPEG 的扫描层"]
    fn progressive_levels() {
        let path =
            std::path::PathBuf::from(std::env::var_os("ASAKOVIEW_PROGRESSIVE_SAMPLE").unwrap());
        for edge in [640, 1280] {
            let run = |index: Option<u32>| {
                let start = std::time::Instant::now();
                let l = crate::extra::jpeg_scaled(
                    &path,
                    Some((edge, 1_500_000, Orientation::NoTransforms)),
                    PreviewQuality::Micro,
                    &|| true,
                    |_| index,
                )
                .unwrap();
                (l.pixels, start.elapsed())
            };
            let (reference, _) = run(None);
            for scan in [Some(0), Some(3), None] {
                let (im, elapsed) = run(scan);
                let error = im
                    .iter()
                    .zip(reference.iter())
                    .map(|(a, b)| u64::from(a.abs_diff(*b)))
                    .sum::<u64>();
                eprintln!(
                    "{:?} scan {scan:?} {elapsed:?}, RGB MAE {:.3}",
                    im.dimensions(),
                    error as f64 * 4. / (3. * im.len() as f64)
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_scale_keeps_color_orientation_and_odd_dimensions() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("降档.jpg");
        let mut encoder = JpegEncoder::new(File::create(&path)?);
        encoder.set_exif_metadata(vec![
            73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ])?;
        encoder.encode_image(&RgbImage::from_fn(257, 97, |x, _| {
            if x < 128 {
                Rgb([255, 0, 0])
            } else {
                Rgb([0, 0, 255])
            }
        }))?;
        drop(encoder);
        assert!(embedded_preview(&path).is_none());
        let level = scaled_jpeg_preview(&path).unwrap();
        assert_eq!((level.width, level.height), (97, 257));
        assert_eq!(level.pixels.dimensions(), (13, 33));
        assert!(level.pixels[(4, 3)][0] > 240);
        assert!(level.pixels[(4, 25)][2] > 240);
        let gray = image::GrayImage::from_pixel(88, 80, image::Luma([127]));
        JpegEncoder::new(File::create(&path)?).encode_image(&gray)?;
        let gray = scaled_jpeg_preview(&path).unwrap();
        assert_eq!(gray.pixels.dimensions(), (11, 10));
        let [r, g, b, a] = gray.pixels[(4, 3)].0;
        assert_eq!((g, b, a), (r, r, 255));
        File::options()
            .write(true)
            .open(&path)?
            .set_len((12 << 20) + 1)?;
        assert!(scaled_jpeg_preview(&path).is_none());
        Ok(())
    }

    /// 统计拖动快路的可用率和每张开销，便于区分「相册没内嵌预览」与「预览读取慢」。
    #[cfg(windows)]
    #[test]
    #[ignore = "需用 ASAKOVIEW_JPEG_FOLDER 指定本机 JPEG 相册，只读"]
    fn mid_samples() -> anyhow::Result<()> {
        let folder = std::env::var_os("ASAKOVIEW_JPEG_FOLDER").unwrap();
        for (edge, budget) in [(640, 500_000), (1280, 1_500_000)] {
            let mut samples = Vec::new();
            let mut sizes = std::collections::BTreeMap::new();
            for entry in std::fs::read_dir(&folder)? {
                let path = entry?.path();
                if ImageFormat::from_path(&path).ok() != Some(ImageFormat::Jpeg) {
                    continue;
                }
                let start = std::time::Instant::now();
                let p =
                    decode_fast_preview(&path, edge, budget, Orientation::NoTransforms, || true);
                samples.push(start.elapsed());
                let key = p.map(|p| {
                    let (w, h) = p.pixels.dimensions();
                    assert!(w.max(h) <= edge && w * h <= budget);
                    (p.quality, w, h)
                });
                *sizes.entry(key).or_insert(0usize) += 1;
            }
            assert!(!samples.is_empty());
            samples.sort_unstable();
            let n = samples.len();
            eprintln!(
                "长边 {edge}，分布 {sizes:?}，P50 {:?} · P95 {:?}",
                samples[n / 2],
                samples[n * 95 / 100]
            );
        }
        Ok(())
    }

    /// 内嵌微图单独计时，避免把中清解码代价计入首响。
    #[test]
    #[ignore = "需用 ASAKOVIEW_JPEG_FOLDER 指定本机 JPEG 相册，只读"]
    fn embedded_samples() -> anyhow::Result<()> {
        let mut samples = vec![];
        let mut hits = 0;
        for entry in std::fs::read_dir(std::env::var_os("ASAKOVIEW_JPEG_FOLDER").unwrap())? {
            let file = entry?.path();
            if ImageFormat::from_path(&file).ok() != Some(ImageFormat::Jpeg) {
                continue;
            }
            let start = std::time::Instant::now();
            let embedded = embedded_preview(&file).is_some();
            samples.push(start.elapsed());
            if embedded {
                hits += 1;
            } else {
                let start = std::time::Instant::now();
                let decoded = scaled_jpeg_preview(&file);
                eprintln!(
                    "原生降档 {:?}，{:?}",
                    decoded.map(|l| l.pixels.dimensions()),
                    start.elapsed()
                );
            }
        }
        assert!(!samples.is_empty());
        samples.sort_unstable();
        let n = samples.len();
        eprintln!(
            "内嵌 JPEG {hits}/{n}，P50 {:?} · P95 {:?}",
            samples[n / 2],
            samples[n * 95 / 100]
        );
        Ok(())
    }
}
