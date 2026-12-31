//! HEIC / HEIF / AVIF 共享一套有界的随机读取路径，不依赖系统是否安装 HEVC/AV1。
//! 主图和条带一律取原色 RGBA8；容器的裁剪、旋转、镜像已生效，不能再套 EXIF。
use super::*;
use heifer::{DecodeControl, ImageInfo, Options, PreviewOptions, ReadError, Region};
use image::metadata::Orientation::NoTransforms;
use std::sync::mpsc;

// heifer 1.12 的 reader 会聚合 iloc 指向的数据（允许重叠，最多两倍文件大小），
// 再拼到容器头后。为两份聚合区和头部留空间，不能按一个 64 KiB 读缓冲估算。
const INPUT_FACTOR: u64 = 5;
const LIMIT: Failure = Failure(DecodeKind::Limit, "图片尺寸或解码内存超限");

fn error(e: ReadError) -> anyhow::Error {
    use heifer::Error::*;
    match e {
        ReadError::Io(io) => io.into(),
        ReadError::Heif(Unsupported(_) | Hevc(heifer_hevc_dec::Error::Unimplemented(_))) => {
            anyhow::Error::new(e).context(Failure(DecodeKind::Unsupported, "暂不支持此编码变体"))
        }
        ReadError::Heif(LimitExceeded(_)) => anyhow::Error::new(e).context(LIMIT),
        // 取消由 display / load_while 的 active 检查吞掉；不标成 Unsupported。
        _ => e.into(),
    }
}

/// active 可能借用了非 Send 的 UI/队列状态，不能把它交给解码器的 'static 回调。
/// 仅像素阶段借一个作用域线程；原线程休眠等完成信号，切页时设置共享取消位。
/// 所有条带共用一个任务，退出前一定回收线程，绝不遗留后台解码或文件句柄。
fn controlled(
    file: &File,
    active: &dyn Fn() -> bool,
    run: impl FnOnce(&mut BufReader<Source<'_>>, &DecodeControl) -> Result<RgbaImage> + Send,
) -> Result<RgbaImage> {
    ensure!(active(), "已切换图片");
    let control = DecodeControl::new();
    // 同一打开实例的两个游标共享位置。此后不再使用旧 BufReader 的预读区；
    // 如需走 WIC，它的 IStream 有独立的逻辑偏移，从 0 开始。
    let file = file.try_clone()?;
    std::thread::scope(|scope| {
        let (done, wait) = mpsc::channel::<()>();
        let token = &control;
        let worker = std::thread::Builder::new().spawn_scoped(scope, move || {
            let _done = done;
            let live = || !token.is_cancelled();
            let mut input = BufReader::with_capacity(
                probe::PREFIX,
                Source {
                    file,
                    active: &live,
                },
            );
            input.rewind()?;
            run(&mut input, token)
        })?;
        while let Err(mpsc::RecvTimeoutError::Timeout) =
            wait.recv_timeout(Duration::from_millis(12))
        {
            if !active() {
                control.cancel();
                break;
            }
        }
        let result = worker
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e));
        ensure!(active() && !control.is_cancelled(), "已切换图片");
        result
    })
}

fn rgba(image: heifer::Image<u8>, size: (u32, u32)) -> Result<RgbaImage> {
    let (w, h) = size;
    ensure!(
        size == (image.width, image.height)
            && w != 0
            && h != 0
            && u64::from(w) * u64::from(h) <= MAX_BYTES / 4
            && image.data.len() as u64 == u64::from(w) * u64::from(h) * 4,
        "解码输出与图片尺寸不符"
    );
    // 直接接管 Vec；12 MP 照片不再多分配和复制一张 46.5 MiB 的画布。
    RgbaImage::from_raw(w, h, image.data).context("解码像素长度不符")
}

fn region(
    input: &mut BufReader<Source<'_>>,
    area: Region,
    options: &Options,
    control: &DecodeControl,
) -> Result<RgbaImage> {
    let pixels = heifer::decode_reader_region_rgba8_with_control(input, area, options, control)
        .map_err(error)?;
    rgba(pixels, (area.width, area.height))
}

fn full(
    input: &mut BufReader<Source<'_>>,
    header: ImageInfo,
    options: &Options,
    control: &DecodeControl,
) -> Result<RgbaImage> {
    let size = (header.width, header.height);
    check_size(size.0, size.1)?;
    if !header.has_primary_image && header.has_sequence {
        // 没有静态主图的序列只显示首帧，不把序列冒充可覆盖的静态 JPEG。
        let frame = heifer::decode_sequence_reader_frame_with_control(input, 0, options, control)
            .map_err(error)?;
        ensure!(size == (frame.width, frame.height), "序列尺寸不符");
        return RgbaImage::from_raw(size.0, size.1, frame.to_rgba8()).context("序列像素长度不符");
    }
    let image = heifer::decode_reader_rgba8_with_control(input, options, control).map_err(error)?;
    rgba(image, size)
}

pub(super) fn decode(
    input: &mut BufReader<Source<'_>>,
    active: &dyn Fn() -> bool,
    mut display: Option<&mut DisplaySource>,
    encoded: u64,
    probe: &mut ImageProbe,
) -> Result<RgbaImage> {
    let budget = display
        .as_ref()
        .and_then(|d| d.budget.working_bytes)
        .map_or(MAX_BYTES, |b| (b as u64).min(MAX_BYTES));
    let reserved = encoded.saturating_mul(INPUT_FACTOR);
    if reserved >= budget
        && let Some(d) = &display
    {
        d.require_tiles()?;
    }
    ensure!(reserved < budget, LIMIT);
    let header = heifer::read_info_reader(&mut *input).map_err(error)?;
    let size @ (w, h) = (header.width, header.height);
    let area = u64::from(w) * u64::from(h);
    let grid = &header.item_type.0 == b"grid";
    probe.dimensions = Some(size);
    probe.may_animate |= header.has_sequence;
    probe.color_type = Some(format!(
        "{}{}",
        if header.has_alpha { "RGBA" } else { "RGB" },
        header.bit_depth
    ));
    let mut threads = 4;
    let mut tiled = false;
    if let Some(d) = display.as_deref_mut() {
        // 双页的额度已经在调度层均分，预读到达分块门槛时在读取 ICC 或建缓存前推迟。
        tiled = d.use_tiles(size, reserved, None, NoTransforms)?;
        if d.prefetch || tiled || budget < 128 << 20 {
            threads = 1;
        }
        d.probe = Some(probe.clone());
        if d.read_profile {
            // 不要求解码器转到 sRGB，源 ICC 只由 picture/color.rs 应用一次。
            // 与其它解码器一致：坏/超大 ICC 用空描述文件触发原色提示。
            d.profile = match heifer::read_metadata_reader(&mut *input) {
                Ok(meta) => meta
                    .icc_profile
                    .map(|icc| if icc.len() <= 8 << 20 { icc } else { vec![] }),
                Err(ReadError::Io(e)) => return Err(e.into()),
                Err(_) => Some(vec![]),
            };
        }
    }
    let available = budget - reserved;
    let options = Options::new()
        .with_max_threads(threads)
        .with_max_memory_bytes(available)
        .with_max_pixels(available / 4);
    ensure!(available >= 4, LIMIT);
    controlled(&input.get_ref().file, active, move |input, control| {
        let live = || !control.is_cancelled();
        if tiled && let Some(d) = display {
            if grid && !header.has_alpha && area > 1 {
                // 非标准网格可能被库降级成整图再裁。把单次解码限在整图以下，
                // 这样超大图不会在每条带里都偷偷做一次全解。
                return Pyramid::build(d, size, NoTransforms, &live, |top, strip| {
                    let options = if strip.height() == h {
                        options
                    } else {
                        options.with_max_pixels(options.max_pixels.min(area - 1))
                    };
                    let area = Region::new(0, top, w, strip.height());
                    *strip = region(input, area, &options, control).context(DecodeStage::Pixels)?;
                    Ok(())
                });
            }
            // 非网格或带独立 alpha 的图可能需要全画布。只在额度容得下时解一次，
            // 随后喂给金字塔；绝不在条带循环里调用全解。
            ensure!(area <= available / 4, LIMIT);
            let pixels = full(input, header, &options, control).context(DecodeStage::Pixels)?;
            return large::rgba_strips(d, &pixels, &live);
        }
        full(input, header, &options, control).context(DecodeStage::Pixels)
    })
}

/// 导航栏独立的小图入口。只对已确认的 BMFF / JXL 签名执行；取消正常返回 None，
/// 只有明确不支持的变体才允许调用方尝试系统缩略图。网格直接缩到目标画布。
pub fn builtin_thumbnail(
    path: &Path,
    side: u32,
    active: impl Fn() -> bool,
) -> Result<Option<RgbaImage>> {
    if !active() {
        return Ok(None);
    }
    let file = open(path)?;
    let mut input = BufReader::with_capacity(
        probe::PREFIX,
        Source {
            file,
            active: &active,
        },
    );
    let mut probe = ImageProbe::new(path);
    let result = (|| -> Result<RgbaImage> {
        probe.inspect(input.fill_buf()?);
        ensure!(probe.confidence == Confidence::Signature, "图片签名已改变");
        let encoded = input.get_ref().file.metadata()?.len();
        ensure!((1..=1024).contains(&side) && encoded <= 32 << 20, LIMIT);
        if probe.decoder == DecoderSource::JxlOxide {
            let pixels = jxl::decode(&mut input, None, encoded, &mut probe, true)?;
            if pixels.width().max(pixels.height()) <= side {
                return Ok(pixels);
            }
            let edge = pixels.width().max(pixels.height());
            return Ok(image::imageops::thumbnail(
                &pixels,
                (pixels.width() * side / edge).max(1),
                (pixels.height() * side / edge).max(1),
            ));
        }
        ensure!(probe.decoder == DecoderSource::Heifer, "图片签名已改变");
        let header = heifer::read_info_reader(&mut input).map_err(error)?;
        ensure!(header.width.max(header.height) <= 300_000, LIMIT);
        // 非网格最多解一张常见的 16 MP 照片；网格上限另算，不为 12 MP
        // 的手机照片分配全分辨率缓冲。缩略图与“原始颜色”主图语义一致。
        let options = Options::new()
            .with_max_threads(1)
            .with_max_pixels(16 << 20)
            .with_max_memory_bytes((80 << 20).min((192 << 20) - encoded * INPUT_FACTOR));
        let preview = PreviewOptions::new(side, side)
            .with_decode_options(options)
            .with_max_canvas_pixels(1 << 28)
            .with_to_srgb(false);
        controlled(&input.get_ref().file, &active, |input, control| {
            let img = heifer::decode_reader_preview_rgba8_with_control(input, &preview, control)
                .map_err(error)?;
            let size = (img.width, img.height);
            ensure!(size.0.max(size.1) <= side, LIMIT);
            rgba(img, size)
        })
        .context(DecodeStage::Pixels)
    })();
    if !active() {
        return Ok(None);
    }
    result
        .map(Some)
        .map_err(|e| diagnosis::annotate(e, &probe, DecodeStage::Header))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_reaches_worker_without_sending_the_callers_closure() -> Result<()> {
        // Cell 只能留在调用线程。第一次轮询后切页，工作线程必须看到取消位并被回收。
        let first = std::cell::Cell::new(true);
        let file = tempfile::tempfile()?;
        let result = controlled(&file, &|| first.replace(false), |_, token| {
            let start = std::time::Instant::now();
            while !token.is_cancelled() && start.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(token.is_cancelled());
            Err(error(ReadError::Heif(heifer::Error::Cancelled)))
        });
        assert!(result.is_err());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn only_explicit_unsupported_can_reach_wic() {
        let mut probe = ImageProbe::new(Path::new("fake.jpg"));
        probe.inspect(b"\0\0\0\x14ftypheic\0\0\0\0mif1");
        let unsupported = error(ReadError::Heif(heifer::Error::Unsupported(
            "variant".into(),
        )));
        assert!(diagnosis::can_retry(
            &unsupported,
            &probe,
            DecodeStage::Header
        ));
        assert!(!diagnosis::can_retry(
            &unsupported,
            &probe,
            DecodeStage::Cache
        ));
        for e in [
            ReadError::Io(io::ErrorKind::PermissionDenied.into()),
            ReadError::Io(io::ErrorKind::UnexpectedEof.into()),
            ReadError::Heif(heifer::Error::Cancelled),
            ReadError::Heif(heifer::Error::LimitExceeded("pixels")),
            ReadError::Heif(heifer::Error::Invalid("broken")),
            ReadError::Heif(heifer::Error::Hevc(heifer_hevc_dec::Error::UnexpectedEof)),
        ] {
            assert!(!diagnosis::can_retry(
                &error(e),
                &probe,
                DecodeStage::Pixels
            ));
        }
        assert!(!diagnosis::can_retry(
            &anyhow::anyhow!(Deferred),
            &probe,
            DecodeStage::Header
        ));
        probe.confidence = Confidence::Extension;
        assert!(!diagnosis::can_retry(
            &unsupported,
            &probe,
            DecodeStage::Header
        ));
    }
}
