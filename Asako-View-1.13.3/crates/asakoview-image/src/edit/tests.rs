use super::*;

fn sample(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| Rgba([x as u8, y as u8, (x + y) as u8, 255]))
}

#[test]
fn batch_coordinates_follow_previous_step() -> Result<()> {
    let ops = [
        Op::Clockwise,
        Op::Crop([(0.75, 1.), (0.25, 0.5)]),
        Op::FlipHorizontal,
        Op::FlipVertical,
    ];
    for k in [1, 3] {
        let input = sample(12 * k, 8 * k);
        let size = ops
            .iter()
            .fold(input.dimensions(), |size, op| op.output_size(size));
        assert_eq!(size, (4 * k, 6 * k));
        let output = render(input.clone(), &ops)?;
        assert_eq!(output.dimensions(), size);
        assert_eq!(output[(0, 0)], input[(12 * k - 1, 2 * k)]);
        let round = render(input.clone(), &[Op::CounterClockwise, Op::Clockwise])?;
        assert_eq!(round, input);
    }
    Ok(())
}

#[test]
fn shapes_scale_after_crop_and_leave_the_interior_untouched() -> Result<()> {
    let ops = [
        Op::Crop([(0.25, 0.), (0.75, 1.)]),
        Op::Rectangle([(0.9, 0.9), (0.1, 0.1)], 0x2468ac, 0.04),
        Op::Ellipse([(0.25, 0.75), (0.75, 0.25)], 0xabc123, 0.04),
        Op::Stroke(vec![(0.2, 0.6), (0.2, 0.4)], 0x152535, 0.04),
    ];
    for k in [1, 3] {
        let out = render(RgbaImage::new(400 * k, 100 * k), &ops)?;
        assert_eq!(out.dimensions(), (200 * k, 100 * k));
        assert_eq!(out[(20 * k, 50 * k)].0, [0x24, 0x68, 0xac, 255]);
        assert_eq!(out[(40 * k, 50 * k)].0, [0x15, 0x25, 0x35, 255]);
        assert_eq!(out[(50 * k, 50 * k)].0, [0xab, 0xc1, 0x23, 255]);
        assert_eq!(out[(100 * k, 25 * k)].0, [0xab, 0xc1, 0x23, 255]);
        assert_eq!(out[(50 * k, 25 * k)][3], 0);
        assert_eq!(out[(100 * k, 50 * k)][3], 0);
    }
    Ok(())
}

#[test]
fn tall_outline_spans_mask_bands_without_gaps() -> Result<()> {
    let out = render(
        RgbaImage::new(2100, 2100),
        &[Op::Rectangle([(0.01, 0.01), (0.99, 0.99)], 0x987654, 0.002)],
    )?;
    for y in 21..2079 {
        assert_eq!(out[(21, y)].0, [0x98, 0x76, 0x54, 255]);
    }
    Ok(())
}

#[test]
fn filters_cover_only_requested_area() -> Result<()> {
    let mut input = sample(100, 100);
    input[(50, 50)] = Rgba([255, 255, 255, 255]);
    let region = [(0.25, 0.25), (0.75, 0.75)];
    let output = render(input.clone(), &[Op::Mosaic(region, 0.1)])?;
    assert_eq!(output[(51, 51)], output[(45, 45)]);
    assert_ne!(output[(51, 51)], output[(55, 55)]);
    for radius in [0.04, 0.1] {
        let output = render(input.clone(), &[Op::Gaussian(region, radius)])?;
        assert_ne!(output[(50, 50)], input[(50, 50)]);
        assert_eq!(output[(24, 50)], input[(24, 50)]);
        assert_eq!(output[(50, 75)], input[(50, 75)]);
    }
    Ok(())
}

#[test]
fn tiny_crop_remains_valid() -> Result<()> {
    let output = render(
        sample(12, 12),
        &[
            Op::Crop([(1., 1.), (0.999, 0.999)]),
            Op::Mosaic([(0., 0.), (1., 1.)], 0.05),
            Op::Gaussian([(0., 0.), (1., 1.)], 0.05),
        ],
    )?;
    assert_eq!(output.dimensions(), (1, 1));
    Ok(())
}

#[test]
fn marks_are_opaque_inside_and_antialiased_at_edges() -> Result<()> {
    let output = render(
        RgbaImage::new(200, 100),
        &[
            Op::Stroke(vec![(0.1, 0.2), (0.5, 0.3)], 0xff0000, 0.05),
            Op::Stroke(vec![(0.5, 0.5)], 0x0000ff, 0.05),
            Op::Arrow([(0.1, 0.8), (0.9, 0.8)], 0x00ff00, 0.05),
            Op::Border(0x102030, 0.02),
        ],
    )?;
    assert_eq!(output[(60, 25)].0, [255, 0, 0, 255]);
    assert_eq!(output[(100, 50)].0, [0, 0, 255, 255]);
    assert_eq!(output[(100, 80)].0, [0, 255, 0, 255]);
    assert_eq!(output[(199, 50)].0, [16, 32, 48, 255]);
    assert_eq!(output[(197, 50)].0, [0, 0, 0, 0]);
    assert!(output.pixels().any(|p| (1..255).contains(&p[3])));
    Ok(())
}

#[cfg(windows)]
#[test]
fn system_text_renders_chinese_and_latin() -> Result<()> {
    let output = render(
        RgbaImage::new(200, 100),
        &[Op::Text((0.1, 0.2), "朝子 Asako".into(), 0xffffff, 0.25)],
    )?;
    assert!(output.pixels().filter(|p| p[3] > 0).count() > 100);
    Ok(())
}

#[test]
fn output_codecs_round_trip_and_never_replace_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let source = tmp.path().join("图.png");
    let mut original = sample(64, 64);
    original[(0, 0)] = Rgba([128, 169, 237, 0]);
    original.save(&source)?;
    let stamp = SourceStamp::read(&source)?;
    let version = Some(stamp);
    for (format, quality) in [
        (Format::Png, None),
        (Format::Tiff, None),
        (Format::Bmp, None),
        (Format::Jpeg, Some(90)),
        (Format::WebP, Some(75)),
        (Format::WebP, None),
    ] {
        let encoding = Encoding { format, quality };
        let output = export(&source, tmp.path(), true, version, &[], encoding)?;
        let decoded = image::open(&output)?.into_rgba8();
        let (level, bytes) = proof(&source, stamp, &[], encoding)?;
        assert_eq!(level.pixels, decoded);
        assert_eq!(bytes, std::fs::metadata(&output)?.len());
        assert_eq!(decoded.dimensions(), original.dimensions());
        if quality.is_none() {
            assert_eq!(decoded, original);
        }
        assert!(export(&source, &output, false, version, &[Op::Clockwise], encoding).is_err());
        assert_eq!(image::open(&output)?.into_rgba8(), decoded);
    }
    assert!(tmp.path().join("图-副本 (2).webp").is_file());
    assert_eq!(crate::decode(&source)?, original);
    sample(3, 4).save(&source)?;
    assert!(
        export(
            &source,
            tmp.path(),
            true,
            version,
            &[],
            Encoding {
                format: Format::Png,
                quality: None
            }
        )
        .is_err()
    );
    assert_eq!(tmp.path().read_dir()?.count(), 7);
    Ok(())
}

#[test]
fn explicit_overwrite_uses_original_format_and_snapshot_only() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("图.png");
    sample(64, 40).save(&path)?;
    let stamp = SourceStamp::read(&path)?;
    let png = Encoding {
        format: Format::Png,
        quality: None,
    };
    let jpeg = Encoding {
        format: Format::Jpeg,
        quality: Some(85),
    };
    let ops = [Op::Crop([(0.25, 0.), (0.75, 0.5)])];
    assert!(overwrite(&path, stamp, &ops, jpeg).is_err());
    assert_eq!(crate::decode(&path)?, sample(64, 40));
    assert_eq!(overwrite(&path, stamp, &ops, png)?, path);
    assert_eq!(crate::decode(&path)?.dimensions(), (32, 20));
    assert!(overwrite(&path, stamp, &ops, png).is_err());
    assert_eq!(tmp.path().read_dir()?.count(), 1);
    let disguised = tmp.path().join("错后缀.jpg");
    std::fs::rename(path, &disguised)?;
    assert!(overwrite_format(&disguised, SourceStamp::read(&disguised)?).is_err());
    Ok(())
}

/// 只读外部样本，副本始终放临时目录。用真实大图验证预览尺寸、全分辨率重放、
/// 批量命名与 WebP 回读之间的一致性，而不是只检查编码器有没有返回成功。
#[cfg(windows)]
#[test]
#[ignore = "需用 ASAKOVIEW_IMAGE_EDIT_SAMPLES 指定分号分隔的本机图片"]
fn real_batch_webp() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let paths = std::env::var_os("ASAKOVIEW_IMAGE_EDIT_SAMPLES")
        .expect("请设置 ASAKOVIEW_IMAGE_EDIT_SAMPLES");
    let ops = [
        Op::Crop([(0.25, 0.25), (0.75, 0.75)]),
        Op::Clockwise,
        Op::FlipVertical,
        Op::Mosaic([(0., 0.), (0.2, 0.2)], 0.025),
        Op::Gaussian([(0.2, 0.1), (0.55, 0.55)], 0.01),
        Op::Arrow([(0.3, 0.3), (0.62, 0.52)], 0xdd5533, 0.007),
        Op::Stroke(vec![(0.65, 0.6), (0.75, 0.75)], 0x336699, 0.007),
        Op::Border(0xffaa55, 0.007),
        Op::Text((0.1, 0.85), "示例 · AsakoView".into(), 0xffffff, 0.065),
    ];
    let mut count = 0;
    for path in std::env::split_paths(&paths) {
        let version = SourceStamp::read(&path)?;
        let mut first = None;
        crate::load(&path, |layer| {
            first = Some(layer);
            false
        })?;
        let first = first.unwrap();
        let size = (first.width, first.height);
        let expected = ops.iter().fold(size, |s, op| op.output_size(s));
        let start = std::time::Instant::now();
        let preview = render(first.pixels, &ops)?;
        let preview_time = start.elapsed();
        let start = std::time::Instant::now();
        let output = export(
            &path,
            tmp.path(),
            true,
            Some(version),
            &ops,
            Encoding {
                format: Format::WebP,
                quality: Some(85),
            },
        )?;
        let elapsed = start.elapsed();
        let pixels = crate::decode(&output)?;
        assert_eq!(pixels.dimensions(), expected);
        assert_eq!(SourceStamp::read(&path)?, version);
        println!(
            "原图 {size:?} · 预览 {:?} {preview_time:.1?} · 导出 {expected:?} {elapsed:.1?}（{} B）",
            preview.dimensions(),
            output.metadata()?.len()
        );
        count += 1;
    }
    assert!(count > 0);
    assert_eq!(tmp.path().read_dir()?.count(), count);
    Ok(())
}
