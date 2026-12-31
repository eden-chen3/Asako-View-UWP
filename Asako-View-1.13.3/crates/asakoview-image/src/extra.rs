//! 低频格式和拖动时的 JPEG 降档走独立入口，普通 JPEG、PNG 不初始化 COM、不扫描字体。
use super::*;

pub(super) fn vector(
    input: impl BufRead,
    display: Option<&mut DisplaySource>,
    active: &dyn Fn() -> bool,
) -> Result<RgbaImage> {
    use resvg::tiny_skia;
    let tree = svg::parse(input, None, 0)?;
    let size = tree.size().to_int_size();
    let (w, h) = (size.width(), size.height());
    let render = |top: u32, out: &mut RgbaImage| -> Result<()> {
        ensure!(active(), "已切换图片");
        let h = out.height();
        let data = out.as_mut();
        // 位图解码会覆盖整带；SVG 只绘制有内容的区域。复用条带时先清除
        // 前一带，避免空白处残影及半透明像素重复混合。
        if top != 0 {
            data.fill(0);
        }
        let mut canvas =
            tiny_skia::PixmapMut::from_bytes(data, w, h).context("无法分配 SVG 画布")?;
        resvg::render(
            &tree,
            tiny_skia::Transform::from_translate(0., -(top as f32)),
            &mut canvas,
        );
        // tiny-skia 返回预乘像素，交给图片引擎前还原半透明边缘。
        for block in data.chunks_mut(256 << 10) {
            ensure!(active(), "已切换图片");
            for p in block.as_chunks_mut::<4>().0 {
                let a = p[3] as u16;
                if a != 0 && a != 255 {
                    for c in &mut p[..3] {
                        *c = ((*c as u16 * 255 + a / 2) / a) as u8;
                    }
                }
            }
        }
        Ok(())
    };
    let orientation = image::metadata::Orientation::NoTransforms;
    if let Some(info) = display
        && info.use_tiles((w, h), 0, None, orientation)?
    {
        return Pyramid::build(info, (w, h), orientation, active, render);
    }
    check_size(w, h)?;
    let mut image = RgbaImage::new(w, h);
    render(0, &mut image)?;
    Ok(image)
}

#[cfg(windows)]
unsafe fn wic_orientation(
    frame: &windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode,
) -> image::metadata::Orientation {
    use windows::{Win32::System::Com::StructuredStorage::PROPVARIANT, core::w};
    let Ok(reader) = (unsafe { frame.GetMetadataQueryReader() }) else {
        return image::metadata::Orientation::NoTransforms;
    };
    for query in [
        w!("System.Photo.Orientation"),
        w!("/app1/ifd/{ushort=274}"),
        w!("/ifd/{ushort=274}"),
    ] {
        let mut prop = PROPVARIANT::default();
        if unsafe { reader.GetMetadataByName(query, &mut prop) }.is_ok() {
            let value = u16::try_from(&prop).ok().or_else(|| {
                u32::try_from(&prop)
                    .ok()
                    .and_then(|v| u16::try_from(v).ok())
            });
            if let Some(code) = value
                && (1..=8).contains(&code)
                && let Some(o) = image::metadata::Orientation::from_exif(code as u8)
            {
                return o;
            }
        }
    }
    image::metadata::Orientation::NoTransforms
}

#[cfg(windows)]
unsafe fn wic_icc_profile(
    factory: &windows::Win32::Graphics::Imaging::IWICImagingFactory,
    frame: &windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode,
) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Imaging::WICColorContextProfile;
    let mut count = 0u32;
    if unsafe { frame.GetColorContexts(&mut [], &mut count) }.is_err() || count == 0 {
        return None;
    }
    let count = (count as usize).min(16);
    let mut contexts = Vec::with_capacity(count);
    for _ in 0..count {
        let Ok(ctx) = (unsafe { factory.CreateColorContext() }) else {
            return None;
        };
        contexts.push(Some(ctx));
    }
    let mut actual = 0u32;
    if unsafe { frame.GetColorContexts(&mut contexts, &mut actual) }.is_err() {
        return None;
    }
    for ctx in contexts.into_iter().take(actual as usize).flatten() {
        if unsafe { ctx.GetType() }.ok() != Some(WICColorContextProfile) {
            continue;
        }
        let mut len = 0u32;
        if unsafe { ctx.GetProfileBytes(&mut [], &mut len) }.is_err() || len == 0 || len > (8 << 20)
        {
            continue;
        }
        let mut buf = vec![0u8; len as usize];
        let mut read = 0u32;
        if unsafe { ctx.GetProfileBytes(&mut buf, &mut read) }.is_ok() && read > 0 {
            buf.truncate(read as usize);
            return Some(buf);
        }
    }
    None
}

#[cfg(windows)]
struct Apartment(bool);

#[cfg(windows)]
impl Apartment {
    /// COM 初始化按线程计数。已有 STA 时沿用；新初始化或 S_FALSE 都需对称释放。
    /// 必须先于 WIC 对象创建，保证对象释放时当前线程仍处于初始化状态。
    fn enter() -> windows::core::Result<Self> {
        use windows::Win32::{Foundation::RPC_E_CHANGED_MODE, System::Com::*};
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result != RPC_E_CHANGED_MODE {
            result.ok()?;
        }
        Ok(Self(result.is_ok()))
    }
}

#[cfg(windows)]
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { windows::Win32::System::Com::CoUninitialize() }
        }
    }
}

#[cfg(windows)]
pub(super) fn jpeg_thumbnail(path: &Path) -> Option<Level> {
    jpeg_scaled(
        path,
        None,
        crate::PreviewQuality::Micro,
        &|| true,
        preview_scan,
    )
}

#[cfg(windows)]
pub(super) fn preview_scan(scale: u32) -> Option<u32> {
    // 渐进 JPEG 的首扫可能只有每个 8×8 块的均色。快拖 1/4 取到第 4 扫：
    // 对亮度低频排在两次色度扫描之后的文件，也能看到线条。扫描顺序并非固定，
    // 1/2 不截断，交给 WIC 默认完整解码。常规快路避免先枚举整份压缩流的层数。
    match scale {
        8 => Some(0),
        4 => Some(3),
        _ => None,
    }
}

#[cfg(windows)]
pub(super) fn jpeg_scaled(
    path: &Path,
    request: Option<(u32, u32, image::metadata::Orientation)>,
    minimum: crate::PreviewQuality,
    active: &dyn Fn() -> bool,
    scan: impl FnOnce(u32) -> Option<u32>,
) -> Option<Level> {
    use windows::{
        Win32::{Graphics::Imaging::*, System::Com::*},
        core::Interface,
    };
    active().then_some(())?;
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    let mid = minimum == crate::PreviewQuality::Mid;
    let file_limit = if mid { MAX_BYTES } else { 12 << 20 };
    if !metadata.is_file() || metadata.len() > file_limit {
        return None;
    }
    let _com = Apartment::enter().ok()?;
    // 只用 Windows 内置 JPEG 解码器的原生降档，不让通用缩放器回退到整图解码。
    unsafe {
        let stream = stream::read_only(file).ok()?;
        let decoder: IWICBitmapDecoder =
            CoCreateInstance(&CLSID_WICJpegDecoder, None, CLSCTX_INPROC_SERVER).ok()?;
        decoder
            .Initialize(&stream, WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height).ok()?;
        if width.min(height) < 8 {
            return None;
        }
        active().then_some(())?;
        let (edge, budget, view) = request.unwrap_or((
            u32::MAX,
            131_072,
            image::metadata::Orientation::NoTransforms,
        ));
        let orientation = orient::compose(wic_orientation(&frame), view);
        let transform = frame.cast::<IWICBitmapSourceTransform>().ok()?;
        // 奇数边用向下取整请求档位，解码器实际保留边缘，必须按向上取整验收。
        // 先筛预算再协商，拒绝 WIC 提升到原图或其它比例，最后才分配缓冲。
        // 原生 1/4 仍比画布大时选能覆盖目标的最小档。中间图最多 4M 像素，
        // 9408×5353 只需解出 1176×670，而非先申请约 192 MiB 的全尺寸 RGBA。
        let long = width.max(height);
        let resize = mid && long.div_ceil(4) > edge;
        let scales = if resize && long.div_ceil(8) >= edge {
            [8, 4, 2]
        } else if resize {
            [4, 8, 2]
        } else {
            [2, 4, 8]
        };
        let (scale, w, h) = scales.into_iter().find_map(|scale| {
            if request.is_none() && scale != 8 || mid && !resize && scale == 8 {
                return None;
            }
            let expected = (width.div_ceil(scale), height.div_ceil(scale));
            let pixels = u64::from(expected.0) * u64::from(expected.1);
            if pixels > 4_194_304
                || !resize && (expected.0.max(expected.1) > edge || pixels > budget.into())
            {
                return None;
            }
            let (mut w, mut h) = (width / scale, height / scale);
            transform.GetClosestSize(&mut w, &mut h).ok()?;
            ((w, h) == expected).then_some((scale, w, h))
        })?;
        // 大图 1/8 也用于主画布，渐进流取到与 1/4 相同的细节层。
        if let Some(level) = scan(if mid { scale.min(4) } else { scale })
            && let Ok(levels) = frame.cast::<IWICProgressiveLevelControl>()
            && levels.SetCurrentLevel(level).is_err()
        {
            // 扫描层较少时取实际末层，不能因为请求档位过高而退回模糊首层。
            let last = levels.GetLevelCount().ok()?.checked_sub(1)?;
            levels.SetCurrentLevel(last).ok()?;
        }
        let mut format = GUID_WICPixelFormat24bppBGR;
        transform.GetClosestPixelFormat(&mut format).ok()?;
        let channels = if format == GUID_WICPixelFormat24bppBGR {
            3
        } else if format == GUID_WICPixelFormat8bppGray {
            1
        } else {
            return None;
        };
        active().then_some(())?;
        let stride = w * channels;
        let mut buf = vec![0; (stride * h) as usize];
        transform
            .CopyPixels(
                std::ptr::null(),
                w,
                h,
                &format,
                WICBitmapTransformRotate0,
                stride,
                &mut buf,
            )
            .ok()?;
        // 单次 COM 调用不能中断。返回后先查取消，再分段直写 RGBA，
        // 避免 BGR 先交换一遍、随后再遍历整幅补 alpha。
        active().then_some(())?;
        let mut pixels = RgbaImage::new(w, h);
        for (src, dst) in buf
            .chunks(channels as usize * 65536)
            .zip(pixels.as_mut().chunks_mut(4 * 65536))
        {
            active().then_some(())?;
            let out = dst.as_chunks_mut::<4>().0;
            if channels == 3 {
                for (&[b, g, r], p) in src.as_chunks::<3>().0.iter().zip(out) {
                    *p = [r, g, b, 255];
                }
            } else {
                for (&g, p) in src.iter().zip(out) {
                    *p = [g, g, g, 255];
                }
            }
        }
        drop(buf);
        if resize {
            active().then_some(())?;
            let factor = (f64::from(edge) / f64::from(w.max(h)))
                .min((f64::from(budget) / f64::from(w * h)).sqrt());
            if factor < 1. {
                let side = |n| (f64::from(n) * factor).floor().max(1.) as u32;
                let target = (side(w), side(h));
                if target.0 * target.1 > budget {
                    return None;
                }
                pixels = shrink_area(&pixels, (w, h), target, || true)?;
            }
        }
        if orientation.to_exif() >= 5 {
            std::mem::swap(&mut width, &mut height);
        }
        active().then_some(())?;
        let pixels = orient::apply(DynamicImage::ImageRgba8(pixels), orientation);
        active().then_some(Level {
            width,
            height,
            scale,
            pyramid: None,
            pixels,
        })
    }
}

#[cfg(windows)]
pub(super) fn system(
    file: File,
    active: &dyn Fn() -> bool,
    mut display: Option<&mut DisplaySource>,
    encoded: u64,
    known_orientation: Option<image::metadata::Orientation>,
    probe: &mut ImageProbe,
) -> Result<RgbaImage> {
    use windows::Win32::{Graphics::Imaging::*, System::Com::*};
    probe.decoder = DecoderSource::Wic;
    ensure!(active(), "已切换图片");
    let _com = Apartment::enter()?;
    let stream = stream::read_only(file).context(DecodeStage::Open)?;
    // 流从逻辑偏移 0 开始，与 Rust 头部预读后的文件指针无关。
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        probe.dimensions = Some((w, h));
        if let Ok(guid) = frame.GetPixelFormat() {
            probe.color_type = Some(format!("{guid:?}"));
        }
        ensure!(active(), "已切换图片");
        let orientation = known_orientation.unwrap_or_else(|| wic_orientation(&frame));
        if let Some(info) = display.as_deref_mut() {
            // 不能因 WIC 输出变成 RGBA8 而把硬分块误降为整图。
            info.probe = Some(probe.clone());
            info.use_tiles((w, h), encoded, None, orientation)?;
            if info.read_profile && info.profile.is_none() {
                info.profile = wic_icc_profile(&factory, &frame);
            }
        }
        let formats = [
            GUID_WICPixelFormat32bppRGBA,
            GUID_WICPixelFormat32bppBGRA,
            GUID_WICPixelFormat32bppPBGRA,
        ];
        let mut index = 0;
        let mut source: Option<IWICBitmapSource> = None;
        // 有的编解码器到首个 CopyPixels 才协商输出格式。只在不支持转换时
        // 换格式，永不重建解码器；后续条带复用已成功的转换器。
        let mut read = |y: u32, strip: &mut RgbaImage| -> Result<()> {
            let rect = WICRect {
                X: 0,
                Y: y as i32,
                Width: w as i32,
                Height: strip.height() as i32,
            };
            loop {
                ensure!(active(), "已切换图片");
                let (result, stage) = match source.as_ref() {
                    None => match WICConvertBitmapSource(&formats[index], &frame) {
                        Ok(converted) => {
                            source = Some(converted);
                            continue;
                        }
                        Err(e) => (Err(e), DecodeStage::Convert),
                    },
                    Some(src) => (
                        src.CopyPixels(&rect, w * 4, strip.as_mut()),
                        DecodeStage::Pixels,
                    ),
                };
                match result {
                    Ok(()) => break,
                    Err(e)
                        if index + 1 < formats.len()
                            // CopyPixels 已经进入源解码；缺组件或后端未实现时，
                            // 换通道顺序只会覆盖首个有效的 HRESULT。
                            && (matches!(e.code().0 as u32, 0x88982f80 | 0x88982f81)
                                || stage == DecodeStage::Convert
                                    && matches!(e.code().0 as u32, 0x88982f50 | 0x80004001)) =>
                    {
                        index += 1;
                        source = None;
                    }
                    Err(e) => return Err(anyhow::Error::new(e).context(stage)),
                }
            }
            if index != 0 {
                for chunk in strip.as_mut().chunks_mut(256 << 10) {
                    ensure!(active(), "已切换图片");
                    bgra_to_rgba(chunk, index == 2);
                }
            }
            Ok(())
        };
        if let Some(info) = display
            && info.plan != DisplayPlan::Full
        {
            return Pyramid::build(info, (w, h), orientation, active, read);
        }
        check_size(w, h)?;
        ensure!(active(), "已切换图片");
        let mut image = RgbaImage::new(w, h);
        read(0, &mut image)?;
        ensure!(active(), "已切换图片");
        Ok(orient::apply(DynamicImage::ImageRgba8(image), orientation))
    }
}

/// PBGRA 的零 alpha 没有可恢复的色值。半透明通道四舍五入并饱和，
/// 避免有损编解码器出现颜色值略大于 alpha 时溢出变暗。
#[cfg(any(windows, test))]
fn bgra_to_rgba(bytes: &mut [u8], premultiplied: bool) {
    for p in bytes.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        if premultiplied {
            let a = u16::from(p[3]);
            for c in &mut p[..3] {
                *c = (u16::from(*c) * 255 + a / 2)
                    .checked_div(a)
                    .unwrap_or(0)
                    .min(255) as u8;
            }
        }
    }
}

#[test]
fn restore_bgra_channel_order_and_safe_alpha() {
    let mut p = [30, 20, 10, 128, 9, 9, 9, 0, 255, 1, 0, 128];
    bgra_to_rgba(&mut p, true);
    assert_eq!(p, [20, 40, 60, 128, 0, 0, 0, 0, 0, 2, 255, 128]);
    bgra_to_rgba(&mut p[..4], false);
    assert_eq!(p[..4], [60, 40, 20, 128]);
}

#[test]
fn transparent_svg_does_not_inherit_previous_band() -> Result<()> {
    // 超过常规单边上限的窄图，无需大内存即可经历多次缓冲复用。
    let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="100001"><rect width="2" height="4" fill="red"/></svg>"#;
    let mut info = DisplaySource::default();
    let overview = vector(&svg[..], Some(&mut info), &|| true)?;
    let source = info.pyramid.unwrap();
    let area = source.read_region(
        1,
        (0, 0, 2, 512),
        image::metadata::Orientation::NoTransforms,
    )?;
    assert_eq!(area[(0, 0)].0, [255, 0, 0, 255]);
    assert_eq!(area[(0, 256)].0, [0; 4]);
    assert_eq!(overview[(0, 256 / source.overview_scale())].0, [0; 4]);
    Ok(())
}

#[test]
fn svg_and_compressed_svg_match() -> Result<()> {
    use std::io::Write;
    let svg=br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="8" height="8" fill="red" opacity=".5"/></svg>"#;
    let mut z = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    z.write_all(svg)?;
    let plain = vector(&svg[..], None, &|| true)?;
    assert_eq!(plain.dimensions(), (16, 8));
    assert_eq!(plain[(0, 0)].0, [255, 0, 0, 128]);
    assert_eq!(plain, vector(&z.finish()?[..], None, &|| true)?);
    Ok(())
}
#[cfg(windows)]
#[test]
fn system_decoder_returns_rgba_on_worker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("中文 样本.png");
    let original = RgbaImage::from_pixel(3, 8, image::Rgba([1, 2, 3, 123]));
    original.save(&file)?;
    let mut probe = probe_file(&file)?;
    assert_eq!(
        original,
        system(File::open(&file)?, &|| true, None, 0, None, &mut probe)?
    );
    let mut info = DisplaySource::default();
    let o = image::metadata::Orientation::NoTransforms;
    system(
        File::open(&file)?,
        &|| true,
        Some(&mut info),
        MAX_BYTES + 1,
        Some(o),
        &mut probe,
    )?;
    assert_eq!(info.plan, DisplayPlan::HardTiled);
    assert_eq!(
        original,
        info.pyramid.unwrap().read_region(1, (0, 0, 3, 8), o)?
    );
    Ok(())
}
