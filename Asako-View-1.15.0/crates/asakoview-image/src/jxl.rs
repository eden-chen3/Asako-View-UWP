//! JPEG XL 的解码平面和 RGBA 输出分开计费。流式读渲染结果，避免整图浮点副本。
use super::*;
use image::metadata::Orientation::NoTransforms;
use jxl_oxide::{AllocTracker, InitializeResult, JxlImage};

const LIMIT: Failure = Failure(DecodeKind::Limit, "图片尺寸或解码内存超限");
const UNSUPPORTED: Failure = Failure(DecodeKind::Unsupported, "暂不支持此编码变体");

fn error(e: Box<dyn std::error::Error + Send + Sync>) -> anyhow::Error {
    let e = anyhow::Error::from_boxed(e);
    if e.chain().any(|cause| cause.is::<jxl_grid::OutOfMemory>()) {
        return e.context(LIMIT);
    }
    if e.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<jxl_render::Error>(),
            Some(jxl_render::Error::NotSupported(_))
        )
    }) {
        return e.context(UNSUPPORTED);
    }
    e
}

/// 增量解析时保留跨块的容器头；只有成功初始化后才继续读首帧。
/// 不把 JXL 动画后续帧和文件尾的附件全部留在内存。
fn feed(
    input: &mut impl Read,
    buffer: &mut [u8],
    pending: &mut usize,
    parse: impl FnOnce(&[u8]) -> jxl_oxide::Result<usize>,
) -> Result<()> {
    let read = input.read(&mut buffer[*pending..])?;
    ensure!(read > 0, io::Error::from(io::ErrorKind::UnexpectedEof));
    *pending += read;
    let consumed = parse(&buffer[..*pending]).map_err(error)?;
    buffer.copy_within(consumed..*pending, 0);
    *pending -= consumed;
    Ok(())
}

pub(super) fn decode(
    input: &mut BufReader<Source<'_>>,
    mut display: Option<&mut DisplaySource>,
    encoded: u64,
    probe: &mut ImageProbe,
    thumbnail: bool,
) -> Result<RgbaImage> {
    let active = input.get_ref().active;
    let budget = if thumbnail {
        128 << 20
    } else {
        display
            .as_ref()
            .and_then(|d| d.budget.working_bytes)
            .map_or(MAX_BYTES, |n| (n as u64).min(MAX_BYTES))
    };
    // 为压缩帧预留空间，解码平面与 RGBA 输出共享剩余额度。
    if encoded >= budget / 2
        && let Some(d) = &display
    {
        d.require_tiles()?;
    }
    ensure!(encoded < budget / 2, LIMIT);
    let tracker = AllocTracker::with_limit((budget - encoded) as usize);
    let mut init = JxlImage::builder()
        .alloc_tracker(tracker.clone())
        .build_uninit();
    let mut buffer = vec![0u8; probe::PREFIX];
    let mut pending = 0;
    let mut image = loop {
        feed(input, &mut buffer, &mut pending, |b| init.feed_bytes(b))?;
        match init.try_init().map_err(error)? {
            InitializeResult::Initialized(image) => break image,
            InitializeResult::NeedMoreData(next) => init = next,
        }
    };
    let (w, h) = (image.width(), image.height());
    probe.dimensions = Some((w, h));
    probe.may_animate = image.image_header().metadata.animation.is_some();
    probe.color_type = Some(format!("{:?}", image.pixel_format()));
    let rgba = u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4);
    let mut tiled = false;
    if let Some(d) = display.as_deref_mut() {
        d.probe = Some(probe.clone());
        // 渲染时颜色平面可展开为三路浮点，预读判定不能只看最终 RGBA 字节数。
        tiled = d.use_tiles((w, h), encoded, Some(rgba.saturating_mul(3)), NoTransforms)?;
    }
    check_size(w, h)?;
    ensure!(!thumbnail || rgba <= 32 << 20, LIMIT);
    ensure!(!image.pixel_format().has_black(), UNSUPPORTED);
    // 分块时预留概览与条带，整图则精确预留输出大小。先预留再解码，失败不走 WIC。
    let reserve = if tiled { (budget / 2).min(rgba) } else { rgba };
    let _output = tracker.alloc::<u8>(reserve as usize).context(LIMIT)?;
    if let Some(d) = &mut display
        && d.read_profile
    {
        d.profile = Some(image.rendered_icc());
    }
    ensure!(active(), "已切换图片");
    while image.num_loaded_keyframes() == 0 {
        feed(input, &mut buffer, &mut pending, |b| image.feed_bytes(b))
            .context(DecodeStage::Pixels)?;
    }
    let render = image
        .render_frame(0)
        .map_err(error)
        .context(DecodeStage::Pixels)?;
    let mut stream = render.stream();
    let channels = stream.channels() as usize;
    ensure!(
        (stream.width(), stream.height()) == (w, h) && (1..=4).contains(&channels),
        "JPEG XL 像素尺寸不符"
    );
    // stream 已应用容器转向；每次只取一行灰度/彩色样本，透明度保持直通。
    let mut row = vec![0u8; channels * w as usize];
    let mut read = |_: u32, strip: &mut RgbaImage| {
        for dst in strip.as_mut().chunks_exact_mut(w as usize * 4) {
            ensure!(active(), "已切换图片");
            ensure!(
                stream.write_to_buffer(&mut row) == row.len(),
                "JPEG XL 像素提前结束"
            );
            for (src, out) in row.chunks_exact(channels).zip(dst.chunks_exact_mut(4)) {
                let pixel = match *src {
                    [g] => [g, g, g, 255],
                    [g, a] => [g, g, g, a],
                    [r, g, b] => [r, g, b, 255],
                    [r, g, b, a] => [r, g, b, a],
                    _ => unreachable!(),
                };
                out.copy_from_slice(&pixel);
            }
        }
        Ok(())
    };
    if tiled && let Some(d) = display {
        return Pyramid::build(d, (w, h), NoTransforms, active, read);
    }
    let mut pixels = RgbaImage::new(w, h);
    read(0, &mut pixels)?;
    Ok(pixels)
}
