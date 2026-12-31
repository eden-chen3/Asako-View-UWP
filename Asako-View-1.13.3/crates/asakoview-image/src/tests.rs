//! 完整文件入口的回归：编解码器、EXIF、动图时间线、PSD 分支与资源限制。
use super::*;
use image::{
    Delay, Frame, ImageEncoder, Rgb, RgbImage, Rgba, codecs::gif::GifEncoder,
    codecs::jpeg::JpegEncoder,
};
use std::{fs, io::Cursor};

#[test]
fn file_signature_wins_and_static_png_does_not_animate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("错后缀.jpg");
    let image = RgbaImage::from_fn(7, 5, |x, y| Rgba([x as u8, 5, 3, y as u8]));
    image.save_with_format(&path, ImageFormat::Png)?;
    assert_eq!(decode(&path)?, image);
    play(&path, |_, _| panic!("静态 PNG 不应重复解码"))?;
    assert!(timeline(&path, || true)?.is_none());
    let mut version = None;
    load_stamped_while(
        &path,
        || true,
        |level, stamp| {
            assert_eq!(level.pixels, image);
            version = stamp;
            false
        },
    )?;
    let stamp = version.unwrap();
    assert!(unchanged_still(&path, stamp)?);
    fs::write(&path, b"new")?;
    assert!(!unchanged_still(&path, stamp)?);
    Ok(())
}

#[test]
fn photograph_is_oriented_before_exposing_any_pixels() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("旋转.jpg");
    // IFD0 的 0x0112=6：顺时针转 90°，左半黑、右半白应变成上黑下白。
    let exif = vec![
        73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
    ];
    let source = RgbImage::from_fn(32, 16, |x, _| Rgb([if x < 16 { 0 } else { 255 }; 3]));
    let mut encoder = JpegEncoder::new(File::create(&path)?);
    encoder.set_exif_metadata(exif)?;
    encoder.encode_image(&source)?;
    drop(encoder);
    let image = decode(&path)?;
    assert_eq!(image.dimensions(), (16, 32));
    assert!(image[(8, 0)][0] < 5);
    assert!(image[(8, 31)][0] > 250);
    load(&path, |level| {
        assert_eq!((level.width, level.height), (16, 32));
        assert_eq!(level.pixels, image);
        true
    })?;
    Ok(())
}

#[test]
fn gif_plays_one_round_and_cancels_between_frames() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("帧.gif");
    let mut gif = GifEncoder::new(File::create(&path)?);
    for (color, ms) in [(0u8, 50), (255, 90)] {
        gif.encode_frame(Frame::from_parts(
            RgbaImage::from_pixel(2, 3, Rgba([color, 0, 0, 255])),
            0,
            0,
            Delay::from_numer_denom_ms(ms, 1),
        ))?;
    }
    drop(gif);
    assert!(edit::overwrite_format(&path, edit::SourceStamp::read(&path)?).is_err());
    assert!(!unchanged_still(&path, edit::SourceStamp::read(&path)?)?);
    let mut frames = vec![];
    play(&path, |image, delay| {
        frames.push((image[(0, 0)][0], delay.as_millis()));
        true
    })?;
    assert_eq!(frames, [(0, 50), (255, 90)]);
    let timeline = timeline(&path, || true)?.unwrap();
    assert_eq!(timeline.count(), 2);
    assert_eq!(timeline.total(), Duration::from_millis(140));
    assert_eq!(timeline.start(1), Duration::from_millis(50));
    assert_eq!(timeline.delay(1), Duration::from_millis(90));
    for (ms, index) in [(0, 0), (49, 0), (50, 1), (100, 1), (140, 1)] {
        assert_eq!(timeline.frame_at(Duration::from_millis(ms)), index);
    }
    let mut count = 0;
    play(&path, |_, _| {
        count += 1;
        false
    })?;
    assert_eq!(count, 1);
    Ok(())
}

#[test]
fn gif_dispose_before_area_filter() -> Result<()> {
    // 2×1 画布，调色板为白、透明绿、红、蓝。每帧仅写一个像素：
    // Keep 白，Previous 红，Background 蓝，最后写透明点。
    let mut gif = b"GIF89a\x02\0\x01\0\x81\0\0".to_vec();
    gif.extend([255, 255, 255, 0, 255, 0, 255, 0, 0, 0, 0, 255]);
    for (dispose, x, index) in [(1, 0, 0), (3, 0, 2), (2, 1, 3), (1, 1, 1)] {
        gif.extend([
            0x21,
            0xf9,
            4,
            dispose * 4 + 1,
            5,
            0,
            1,
            0,
            0x2c,
            x,
            0,
            0,
            0,
            1,
            0,
            1,
            0,
            0,
        ]);
        // 3 位 LZW 码：Clear(4)、颜色索引、End(5)。
        gif.extend([2, 2, 4 | (index << 3) | 64, 1, 0]);
    }
    gif.push(0x3b);
    let timeline = timeline_from_reader(Cursor::new(&gif))?.unwrap();
    let frames = AnimationFrames::from_reader(Cursor::new(gif), Some((1, 1)))?.unwrap();
    let mut samples = vec![];
    for (index, frame) in frames.enumerate() {
        let (tiny, delay) = frame?;
        assert_eq!(tiny.dimensions(), (1, 1));
        assert_eq!(delay, timeline.delay(index));
        samples.push(tiny[(0, 0)].0);
    }
    assert_eq!(
        samples,
        [
            [255, 255, 255, 128],
            [255, 0, 0, 128],
            [128, 128, 255, 255],
            [255, 255, 255, 128]
        ]
    );
    Ok(())
}

fn psd_header(channels: u16, w: u32, h: u32) -> Vec<u8> {
    let mut bytes = b"8BPS\x00\x01".to_vec();
    bytes.extend([0; 6]);
    bytes.extend(channels.to_be_bytes());
    bytes.extend(h.to_be_bytes());
    bytes.extend(w.to_be_bytes());
    bytes.extend([0, 8, 0, 3]);
    bytes.extend([0; 8]);
    bytes
}

#[test]
fn psd_skips_layers_and_decodes_planes_and_negative_alpha_flag() -> Result<()> {
    let mut raw = psd_header(4, 1, 1);
    raw.extend([0; 6]); // 无图层，未压缩。额外通道不应被看作 alpha。
    raw.extend([1, 2, 3, 0]);
    assert_eq!(
        psd::composite(Cursor::new(raw), None, &|| true)?[(0, 0)].0,
        [1, 2, 3, 255]
    );

    let mut data = psd_header(4, 2, 1);
    data.extend([0, 0, 0, 8, 0, 0, 0, 4, 255, 255, 0, 0]); // 层数 -1
    data.extend([0, 1]); // PackBits
    data.extend([0, 2, 0, 3, 0, 2, 0, 3]); // 各通道压缩字节数
    data.extend([255, 255, 1, 127, 8, 255, 127, 1, 128, 255]);
    let image = psd::composite(Cursor::new(&data), None, &|| true)?;
    assert_eq!(image[(0, 0)].0, [255, 0, 0, 128]);
    assert_eq!(image[(1, 0)].0, [255, 8, 127, 255]);
    let mut truncated = data.clone();
    truncated.pop();
    assert!(psd::composite(Cursor::new(truncated), None, &|| true).is_err());
    // 首行声明两个像素，实际要求写三个，必须在本行失败。
    let first_row = data.len() - 10;
    data[first_row] = 254;
    assert!(psd::composite(Cursor::new(data), None, &|| true).is_err());
    Ok(())
}

fn psb_header(channels: u16, w: u32, h: u32) -> Vec<u8> {
    let mut bytes = psd_header(channels, w, h);
    bytes[5] = 2;
    bytes
}

#[test]
fn psb_uses_long_layer_lengths_and_32bit_rle_counts() -> Result<()> {
    let mut data = psb_header(5, 2, 1);
    data.extend(10u64.to_be_bytes());
    data.extend(2u64.to_be_bytes());
    data.extend((-1i16).to_be_bytes());
    data.extend(1u16.to_be_bytes());
    for len in [2u32, 3, 2, 3, 2] {
        data.extend(len.to_be_bytes());
    }
    data.extend([255, 255, 1, 127, 8, 255, 127, 1, 128, 255, 255, 0]);
    let image = psd::composite(Cursor::new(&data), None, &|| true)?;
    assert_eq!(image[(0, 0)].0, [255, 0, 0, 128]);
    assert_eq!(image[(1, 0)].0, [255, 8, 127, 255]);
    data[54..58].fill(255);
    assert!(psd::composite(Cursor::new(&data), None, &|| true).is_err());
    data[34..42].fill(255);
    assert!(psd::composite(Cursor::new(&data), None, &|| true).is_err());
    Ok(())
}

#[test]
fn psb_wide_rows_and_big_endian_gray_are_not_truncated() -> Result<()> {
    let mut data = psb_header(1, 65536, 1);
    data[25] = 1;
    data.extend([0; 8]);
    data.extend(1u16.to_be_bytes());
    data.extend((512u32 * 129).to_be_bytes());
    for _ in 0..512 {
        data.push(127);
        data.extend(0u8..128);
    }
    let im = psd::composite(Cursor::new(&data), None, &|| true)?;
    assert_eq!(im[(65535, 0)].0, [127, 127, 127, 255]);
    let mut raw = psb_header(1, 1, 2);
    raw[25] = 1;
    raw[23] = 16;
    raw.extend([0; 10]);
    raw.extend([0x20, 0x80, 0xff, 0xff]);
    let im = psd::composite(Cursor::new(&raw), None, &|| true)?;
    assert_eq!(im[(0, 0)].0, [32, 32, 32, 255]);
    assert_eq!(im[(0, 1)].0, [255; 4]);
    raw.pop();
    assert!(psd::composite(Cursor::new(raw), None, &|| true).is_err());
    Ok(())
}

#[test]
fn psb_embedded_profile_and_truncated_large_canvas() -> Result<()> {
    let mut raw = psb_header(3, 1, 1);
    raw[30..34].copy_from_slice(&16u32.to_be_bytes());
    raw.extend(b"8BIM");
    raw.extend(1039u16.to_be_bytes());
    raw.extend([0, 0, 0, 0, 0, 3, 1, 2, 3, 0]);
    raw.extend([0; 10]);
    raw.extend([11, 22, 33]);
    let mut info = DisplaySource {
        read_profile: true,
        ..Default::default()
    };
    let im = psd::composite(Cursor::new(raw), Some(&mut info), &|| true)?;
    assert_eq!(info.profile, Some(vec![1, 2, 3]));
    assert_eq!(im[(0, 0)].0, [11, 22, 33, 255]);
    let mut huge = psb_header(1, 20000, 20000);
    huge[25] = 1;
    huge.extend([0; 10]);
    // 即使数据截断，完整解码入口与浏览入口也必须分别报告超限和截断。
    assert!(
        psd::composite(Cursor::new(&huge), None, &|| true)
            .unwrap_err()
            .to_string()
            .contains("512")
    );
    assert!(psd::composite(Cursor::new(&huge), Some(&mut info), &|| true).is_err());
    assert!(info.pyramid.is_none());
    Ok(())
}

#[test]
fn invalid_dimensions_and_broken_input_fail_without_publishing() -> Result<()> {
    assert!(check_size(0, 1).is_err());
    assert!(check_size(1, u32::MAX).is_err());
    assert!(check_size(20000, 20000).is_err());
    assert!(check_size(11555, 6500).is_ok());
    assert!(can_animate((4000, 4000)));
    assert!(!can_animate((4001, 4000)));
    assert!(!can_animate((1, 16385)));
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("截断.png");
    fs::write(&path, b"\x89PNG\r\n\x1a\n")?;
    assert!(load(&path, |_| panic!("不得交付损坏文件")).is_err());
    fs::write(&path, psd_header(3, u32::MAX, u32::MAX))?;
    assert!(decode(&path).is_err());
    Ok(())
}

#[test]
fn cancelled_read_does_not_report_an_error_or_publish_pixels() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("切换.bmp");
    RgbaImage::new(512, 512).save(&path)?;
    let calls = std::cell::Cell::new(0);
    // 第一次检查与第一次读允许通过，随后模拟关闭接收端。
    load_while(
        &path,
        || {
            calls.set(calls.get() + 1);
            calls.get() <= 2
        },
        |_| panic!("过期图片不能发给新画布"),
    )?;
    assert!(calls.get() > 2);
    Ok(())
}

/// 只超出常规单边限制的长条图足以驱动真实分块入口，日常测试不需分配 1 GiB。
/// PNG 走系统条带，PPM 走内置连续解码；伪装扩展名不应改变二者的路由。
#[test]
fn wide_image_keeps_native_pixels_but_is_not_an_editable_preview() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = RgbImage::from_fn(100003, 3, |x, y| Rgb([x as u8, (x / 3) as u8, y as u8]));
    let path = dir.path().join("宽图.bin");
    for format in [ImageFormat::Png, ImageFormat::Pnm] {
        source.save_with_format(&path, format)?;
        for preview_only in [false, true] {
            display(
                &path,
                || true,
                DisplayOptions {
                    read_profile: true,
                    prefetch_budget: Some(usize::MAX),
                    preview_only,
                },
                |_, _| panic!("邻图不应进入概览转换"),
                |_, _| panic!("邻图不应建完金字塔再丢弃"),
            )?;
        }
        let mut pyramid = None;
        load_stamped_while(
            &path,
            || true,
            |l, stamp| {
                assert!(stamp.is_none());
                assert_eq!((l.width, l.height), source.dimensions());
                assert_eq!(l.pixels.width(), l.width.div_ceil(l.scale));
                pyramid = l.pyramid;
                true
            },
        )?;
        let original = edit::SourceStamp::read(&path)?;
        load_for_display(
            &path,
            || true,
            false,
            |_, _| Ok(()),
            |level, stamp| {
                assert!(level.pyramid.is_some());
                assert_eq!(level.display_plan(), DisplayPlan::HardTiled);
                assert_eq!(stamp, Some(original), "浏览切换需要核对分块源版本");
                false
            },
        )?;
        let p = pyramid.context("应交付分块源")?;
        let region = p.read_region(
            1,
            (99690, 1, 313, 2),
            image::metadata::Orientation::NoTransforms,
        )?;
        for (x, y, pixel) in region.enumerate_pixels() {
            let [r, g, b] = source[(x + 99690, y + 1)].0;
            assert_eq!(pixel.0, [r, g, b, 255]);
        }
    }
    Ok(())
}

#[test]
fn planning_distinguishes_peak_from_hard_limits_before_allocating() -> Result<()> {
    use DisplayPlan::*;
    use image::metadata::Orientation::*;
    let choose = |dims, native, encoded, orientation, budget| -> Result<DisplayPlan> {
        let mut info = DisplaySource::default();
        info.budget.working_bytes = budget;
        info.use_tiles(dims, encoded, native, orientation)?;
        Ok(info.plan)
    };
    let single = Some(256 << 20);
    let double = Some(128 << 20);
    let wallpaper = (7680, 4320);
    assert_eq!(
        mip::chain_bytes(7680, 4320),
        (7680 * 4320 + 3840 * 2160 + 1920 * 1080) * 4
    );
    assert_eq!(choose(wallpaper, None, 0, NoTransforms, single)?, Full);
    assert_eq!(choose(wallpaper, None, 0, NoTransforms, double)?, SoftTiled);
    assert_eq!(
        choose((10000, 10000), None, 0, NoTransforms, single)?,
        SoftTiled
    );
    assert_eq!(choose((10000, 10000), None, 0, NoTransforms, None)?, Full);
    assert_eq!(
        choose((12000, 12000), None, 0, NoTransforms, None)?,
        HardTiled
    );
    assert_eq!(
        choose(wallpaper, Some(MAX_BYTES + 1), 0, NoTransforms, single)?,
        HardTiled
    );
    assert_eq!(
        choose(wallpaper, None, MAX_BYTES + 1, NoTransforms, single)?,
        HardTiled
    );
    assert_eq!(
        choose(wallpaper, None, 0, Rotate90, Some(200 << 20))?,
        SoftTiled
    );
    assert_eq!(
        choose(
            wallpaper,
            Some(7680 * 4320 * 3),
            0,
            NoTransforms,
            Some(200 << 20)
        )?,
        SoftTiled
    );
    Ok(())
}

#[test]
fn soft_tiles_keep_native_pixels_stamp_and_edit_path() -> Result<()> {
    use image::metadata::Orientation::NoTransforms;
    let dir = tempfile::tempdir()?;
    let source = RgbImage::from_fn(537, 521, |x, y| Rgb([x as u8, y as u8, (x + y) as u8]));
    let path = dir.path().join("预算.bin");
    // Windows 顺序条带、内置连续映射和 PSD 平面合成分别验证。最后一条带不足整行组。
    for format in [
        Some(ImageFormat::Png),
        Some(ImageFormat::Pnm),
        Some(ImageFormat::Farbfeld),
        None,
    ] {
        match format {
            None => {
                let mut bytes = psd_header(3, source.width(), source.height());
                bytes.extend([0; 6]);
                for channel in 0..3 {
                    bytes.extend(source.pixels().map(|p| p[channel]));
                }
                fs::write(&path, bytes)?;
            }
            Some(format @ ImageFormat::Farbfeld) => {
                image::ImageBuffer::from_fn(537, 521, |x, y| {
                    Rgba([x as u16, y as u16, 128u16, 129u16])
                })
                .save_with_format(&path, format)?;
            }
            Some(format) => source.save_with_format(&path, format)?,
        }
        let stamp = edit::SourceStamp::read(&path)?;
        let mut result = None;
        let budget = DisplayBudget {
            working_bytes: Some(1 << 20),
            pyramid_bytes: 0,
        };
        display_with_budget(
            &path,
            || true,
            DisplayOptions::default(),
            budget,
            |_, _| Ok(()),
            |l, version| {
                assert_eq!(l.display_plan(), DisplayPlan::SoftTiled);
                assert_eq!(version, Some(stamp));
                assert_eq!(l.pixels.dimensions(), (269, 261));
                result = l.pyramid;
                false
            },
        )?;
        let p = result.context("应交付软分块")?;
        assert_eq!(p.resident_bytes(), 0);
        let calls = std::cell::Cell::new(0);
        let area = (0, 0, 537, 521);
        let cancelled = p.read_region_while(1, area, NoTransforms, || {
            calls.set(calls.get() + 1);
            calls.get() < 6
        })?;
        assert!(cancelled.is_none() && calls.get() == 6);
        let whole = decode(&path)?;
        assert!(p.read_region(1, area, NoTransforms)? == whole, "{format:?}");
        // 原有的常规浏览入口仍然可以整图交付。
        load_for_display(
            &path,
            || true,
            false,
            |_, _| Ok(()),
            |l, _| {
                assert_eq!(l.display_plan(), DisplayPlan::Full);
                assert!(l.pixels == whole);
                false
            },
        )?;
    }
    Ok(())
}

#[test]
fn soft_prefetch_defers_before_missing_pixels_are_read() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("截断.ppm");
    fs::write(&path, b"P6\n10000 10000\n255\n")?;
    display_with_budget(
        &path,
        || true,
        DisplayOptions {
            prefetch_budget: Some(64 << 20),
            ..Default::default()
        },
        DisplayBudget {
            working_bytes: Some(256 << 20),
            pyramid_bytes: 32 << 20,
        },
        |_, _| panic!("不应转换"),
        |_, _| panic!("不应发布"),
    )?;
    Ok(())
}

/// 用本机原件测试浏览入口，仅读取，不将大型样本或其内容写入仓库。
#[test]
#[ignore = "ASAKOVIEW_SOFT_SAMPLES 指定可整图编辑的 8K PNG / PSD 文件列表"]
fn budgeted_wallpapers() -> Result<()> {
    use image::metadata::Orientation::NoTransforms;
    let budget = DisplayBudget {
        working_bytes: Some(128 << 20),
        pyramid_bytes: 32 << 20,
    };
    for path in std::env::split_paths(&std::env::var_os("ASAKOVIEW_SOFT_SAMPLES").unwrap()) {
        let mut stored = None;
        display_with_budget(
            &path,
            || true,
            DisplayOptions::default(),
            budget,
            |_, _| Ok(()),
            |level, stamp| {
                assert_eq!(level.display_plan(), DisplayPlan::SoftTiled);
                assert!(stamp.is_some());
                stored = level.pyramid;
                false
            },
        )?;
        let p = stored.context("未交付分块源")?;
        assert!(p.resident_bytes() <= budget.pyramid_bytes);
        let (w, h) = p.dimensions();
        eprintln!(
            "{:?} {w}×{h}，驻留压缩块 {} B",
            path.extension(),
            p.resident_bytes()
        );
        // 只保留几个跨块与末端区域，然后释放浏览源，再模拟进入整图编辑。
        let mut areas = Vec::new();
        for (x, y) in [(0, 0), (w / 2 - 129, h / 2 - 129), (w - 513, h - 513)] {
            areas.push((x, y, p.read_region(1, (x, y, 513, 513), NoTransforms)?));
        }
        drop(p);
        let full = decode(&path)?;
        assert_eq!(full.dimensions(), (w, h));
        for (x, y, area) in areas {
            assert!(image::imageops::crop_imm(&full, x, y, 513, 513).to_image() == area);
        }
    }
    Ok(())
}

/// 超过整图硬限制的原件，验证连续取不同区域时无需再次解码整张图。
#[test]
#[ignore = "需在 ASAKOVIEW_LARGE_SAMPLES 中指定大画布文件列表"]
fn large_samples() -> Result<()> {
    use std::time::Instant;
    for path in std::env::split_paths(&std::env::var_os("ASAKOVIEW_LARGE_SAMPLES").unwrap()) {
        let start = Instant::now();
        let mut stored = None;
        load_for_display(
            &path,
            || true,
            true,
            |_, _| Ok(()),
            |l, _| {
                stored = l.pyramid;
                false
            },
        )?;
        let p = stored.context("未进入原图分块路径")?;
        let (w, h) = p.dimensions();
        eprintln!("{:?} {w}x{h} {:?}", path.extension(), start.elapsed());
        let begin = Instant::now();
        for j in 0..24 {
            let x = (w - 772) * j / 23;
            let y = (h - 772) * j / 23;
            let tile = p.read_region(
                1,
                (x, y, 772, 772),
                image::metadata::Orientation::NoTransforms,
            )?;
            assert_eq!(tile.dimensions(), (772, 772));
        }
        eprintln!("24 tiles: {:?}", begin.elapsed());
    }
    Ok(())
}

#[test]
fn neighbor_stops_before_pixels_but_small_photos_keep_both_prefetch_modes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("邻图.ppm");
    // 只有文件头，读像素就会失败；证明不是建完再丢。
    fs::write(&file, b"P6\n100003 3\n255\n")?;
    display(
        &file,
        || true,
        DisplayOptions {
            prefetch_budget: Some(usize::MAX),
            ..Default::default()
        },
        |_, _| unreachable!(),
        |_, _| unreachable!(),
    )?;
    for (preview_only, budget) in [(false, usize::MAX), (true, usize::MAX), (false, 1024)] {
        RgbImage::new(2401, 3).save(&file)?;
        let mut scales = vec![];
        display(
            &file,
            || true,
            DisplayOptions {
                read_profile: true,
                prefetch_budget: Some(budget),
                preview_only,
            },
            |im, _| {
                im.fill(255);
                Ok(())
            },
            |l, _| {
                assert_eq!(l.pixels[(0, 0)].0, [255; 4]);
                scales.push(l.scale);
                true
            },
        )?;
        assert_eq!(
            scales,
            if preview_only || budget == 1024 {
                vec![2]
            } else {
                vec![2, 1]
            }
        );
    }
    Ok(())
}
