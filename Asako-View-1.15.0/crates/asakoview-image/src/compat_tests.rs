//! 通过文件入口测试，确保识别结果真正参与路由，而不是仅在信息面板可见。
use super::*;
use std::{fs, io::Write};

// FFmpeg 的 color=red:s=16x8 合成单帧；不含用户文件、路径或 EXIF。
const AVIF: &[u8] = include_bytes!("fixtures/red.avif");

#[test]
fn avif_surface_orientation_and_unconverted_source_profile() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rotate.avif");
    // 同时带 irot 和 EXIF Orientation=6，只按容器转一次；双转会变回横图。
    let exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let patch = heifer::MetadataPatch::new()
        .with_rotation(heifer::TransformAction::Set(3))
        .with_exif(heifer::MetadataAction::Replace(exif));
    let rotated = heifer::remux_metadata(AVIF, &patch)?;
    fs::write(&path, &rotated)?;
    let original = decode(&path)?;
    assert_eq!(original.dimensions(), (8, 16));
    assert_eq!(
        builtin_thumbnail(&path, 8, || true)?.unwrap().dimensions(),
        (4, 8)
    );
    // 用同长度的 colr 属性嵌入测试标记。原始 RGBA 不能因为 ICC 不可用而变色；
    // 应用层可凭传回的原始描述文件提示用户，不能先在解码器里转一次 sRGB。
    let mut marked = rotated;
    let pos = marked.windows(8).position(|s| s == b"colrnclx").unwrap() + 4;
    marked[pos..pos + 11].copy_from_slice(b"profICCtest");
    fs::write(&path, marked)?;
    let mut d = DisplaySource {
        read_profile: true,
        ..Default::default()
    };
    let pixels = decode_while(&path, &|| true, Some(&mut d))?;
    assert_eq!(d.probe.unwrap().decoder, DecoderSource::Heifer);
    assert_eq!(d.profile.as_deref(), Some(&b"ICCtest"[..]));
    assert_eq!(pixels, original);
    Ok(())
}

#[test]
fn avif_builtin_limits_truncation_and_disguised_heic() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fake.jpg");
    fs::write(&path, AVIF)?;
    let mut d = DisplaySource::default();
    let pixels = decode_while(&path, &|| true, Some(&mut d))?;
    assert_eq!(pixels.dimensions(), (16, 8));
    assert_eq!(d.probe.unwrap().decoder, DecoderSource::Heifer);
    assert!(pixels[(0, 0)][0] > 230);
    assert_eq!(
        builtin_thumbnail(&path, 8, || true)?.unwrap().dimensions(),
        (8, 4)
    );
    assert!(builtin_thumbnail(&path, 8, || false)?.is_none());
    let tiny = DisplayBudget {
        working_bytes: Some(1024),
        pyramid_bytes: 0,
    };
    let mut d = DisplaySource {
        budget: tiny,
        ..Default::default()
    };
    let e = decode_while(&path, &|| true, Some(&mut d)).unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    assert!(issue.over_limit() && issue.first_attempt.is_none());
    display_with_budget(
        &path,
        || true,
        DisplayOptions {
            prefetch_budget: Some(1),
            ..Default::default()
        },
        tiny,
        |_, _| panic!(),
        |_, _| panic!(),
    )?;
    // 截断 mdat 后，不能用系统容错路径返回残图。
    fs::write(&path, &AVIF[..AVIF.len() - 10])?;
    let e = decode(&path).unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    assert_eq!(issue.kind, DecodeKind::InvalidData);
    assert!(issue.first_attempt.is_none());
    fs::write(&path, b"\0\0\0\x14ftypheic\0\0\0\0mif1")?;
    assert_eq!(probe_file(&path)?.format, DetectedFormat::Heic);
    let stamp = edit::SourceStamp::read(&path)?;
    let jpeg = edit::Encoding {
        format: edit::Format::Jpeg,
        quality: Some(90),
    };
    assert!(edit::overwrite(&path, stamp, &[], jpeg).is_err());
    assert!(
        edit::export(&path, &path, false, Some(stamp), &[], jpeg)
            .unwrap_err()
            .is::<asakoview_core::FileIssue>()
    );
    assert_eq!(edit::SourceStamp::read(&path)?, stamp);
    Ok(())
}

#[cfg(windows)]
#[test]
fn unsupported_bmff_preserves_both_attempts() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("unknown.jpg");
    let mut bytes = AVIF.to_vec();
    let pos = bytes.windows(4).position(|s| s == b"av01").unwrap();
    bytes[pos..pos + 4].copy_from_slice(b"zzzz");
    fs::write(&path, bytes)?;
    let e = decode(&path).unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    let first = issue.first_attempt.as_ref().context(issue.diagnostic())?;
    assert_eq!(
        (first.kind, first.probe.decoder),
        (DecodeKind::Unsupported, DecoderSource::Heifer)
    );
    assert_eq!(issue.probe.decoder, DecoderSource::Wic);
    assert!(first.first_attempt.is_none() && issue.diagnostic().contains(" -> "));
    Ok(())
}

/// 现场文件仅在本机显式提供目录时读取，不向原目录写入任何数据。
#[test]
#[ignore = "设置 ASAKOVIEW_HEIC_DIR 指向两张原始照片的目录"]
fn original_heic_photos_without_wic() -> Result<()> {
    use image::metadata::Orientation::NoTransforms;
    use std::time::Instant;
    let dir = std::path::PathBuf::from(
        std::env::var_os("ASAKOVIEW_HEIC_DIR").context("ASAKOVIEW_HEIC_DIR")?,
    );
    for n in [62, 63] {
        let path = dir.join(format!("20261117-180610({n}).jpg"));
        let stamp = edit::SourceStamp::read(&path)?;
        assert!(edit::overwrite_format(&path, stamp).is_err());
        let mut d = DisplaySource {
            read_profile: true,
            ..Default::default()
        };
        let start = Instant::now();
        let pixels = decode_while(&path, &|| true, Some(&mut d))?;
        let full = start.elapsed();
        let probe = d.probe.unwrap();
        assert_eq!(
            (probe.format, probe.decoder),
            (DetectedFormat::Heic, DecoderSource::Heifer)
        );
        assert_eq!(probe.extension.as_deref(), Some("jpg"));
        assert!(d.profile.is_none() && d.pyramid.is_none());
        assert_eq!(pixels.dimensions(), (3024, 4032));
        assert_eq!(pixels.len(), 48_771_072);
        assert!(pixels.pixels().all(|p| p[3] == 255));
        // 四边各有图像细节，不能露出 3072×4096 网格的纯色填充。
        for y in [0, 4031] {
            assert!((1..3024).any(|x| pixels[(x, y)] != pixels[(0, y)]));
        }
        for x in [0, 3023] {
            assert!((1..4032).any(|y| pixels[(x, y)] != pixels[(x, 0)]));
        }
        let start = Instant::now();
        let thumb = builtin_thumbnail(&path, 320, || true)?.unwrap();
        let preview = start.elapsed();
        assert_eq!(thumb.dimensions(), (240, 320));
        let area = (500, 490, 1140, 1065);
        let mut input = BufReader::new(File::open(&path)?);
        let start = Instant::now();
        let region = heifer::decode_reader_region_rgba8_with_control(
            &mut input,
            heifer::Region::new(area.0, area.1, area.2, area.3),
            &heifer::Options::new()
                .with_max_threads(1)
                .with_max_pixels(2 << 20)
                .with_max_memory_bytes(16 << 20),
            &heifer::DecodeControl::new(),
        )?;
        let crop = start.elapsed();
        let expected =
            image::imageops::crop_imm(&pixels, area.0, area.1, area.2, area.3).to_image();
        assert!(region.data == *expected.as_raw());
        // 额外压低双页预算，强制真实条带路径，再从落盘的金字塔取回同一块。
        let start = Instant::now();
        let mut d = DisplaySource {
            budget: DisplayBudget {
                working_bytes: Some(40 << 20),
                pyramid_bytes: 0,
            },
            ..Default::default()
        };
        let _ = decode_while(&path, &|| true, Some(&mut d))?;
        assert_eq!(d.probe.unwrap().decoder, DecoderSource::Heifer);
        assert_eq!(d.plan, DisplayPlan::SoftTiled);
        let pyramid = d.pyramid.unwrap();
        assert!(pyramid.read_region(1, area, NoTransforms)? == expected);
        let edge = pyramid.read_region(1, (2976, 3968, 48, 64), NoTransforms)?;
        assert!(edge == image::imageops::crop_imm(&pixels, 2976, 3968, 48, 64).to_image());
        assert_eq!(edit::SourceStamp::read(&path)?, stamp);
        eprintln!(
            "({n}) Heifer 3024x4032 {full:?}, 240x320 {preview:?}, ROI {crop:?}, pyramid+read {:?}",
            start.elapsed()
        );
        drop(pixels);
        drop(pyramid);
        // 覆盖和另存的写入测试只对临时目录中的副本操作，绝不向现场路径传写请求。
        let temp = tempfile::tempdir()?;
        let working = temp.path().join("input.jpg");
        fs::copy(&path, &working)?;
        let expected = edit::SourceStamp::read(&working)?;
        let jpeg = edit::Encoding {
            format: edit::Format::Jpeg,
            quality: Some(90),
        };
        assert!(edit::overwrite(&working, expected, &[], jpeg).is_err());
        assert!(edit::export(&working, &working, false, Some(expected), &[], jpeg).is_err());
        let saved = edit::export(
            &working,
            &temp.path().join("copy.jpg"),
            false,
            Some(expected),
            &[],
            jpeg,
        )?;
        assert_eq!(probe_file(&saved)?.format, DetectedFormat::Jpeg);
        assert_eq!(probe_file(&working)?.format, DetectedFormat::Heic);
        assert_eq!(edit::SourceStamp::read(&working)?, expected);
    }
    Ok(())
}

#[test]
fn mislabeled_webp_png_and_animation_signatures() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("私有文件.jpg");
    let img = RgbaImage::from_pixel(5, 2, image::Rgba([4, 33, 192, 123]));
    for (format, actual) in [
        (ImageFormat::Png, DetectedFormat::Png),
        (ImageFormat::WebP, DetectedFormat::WebP),
    ] {
        img.save_with_format(&path, format)?;
        let p = probe_file(&path)?;
        assert_eq!(
            (p.format, p.confidence, p.dimensions),
            (actual, Confidence::Signature, Some((5, 2)))
        );
        assert_eq!(p.extension.as_deref(), Some("jpg"));
        assert!(!p.may_animate);
        assert_eq!(decode(&path)?, img);
    }
    let mut gif = image::codecs::gif::GifEncoder::new(File::create(&path)?);
    for _ in 0..2 {
        gif.encode_frame(image::Frame::new(img.clone()))?
    }
    drop(gif);
    let p = probe_file(&path)?;
    assert_eq!(p.format, DetectedFormat::Gif);
    assert!(p.may_animate);
    assert_eq!(timeline(&path, || true)?.unwrap().count(), 2);
    assert_eq!(animation_frames(&path)?.unwrap().count(), 2);
    // 只检查 chunk 结构与真实标志位，不能靠压缩数据里偶然出现的 acTL/ANIM。
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x04tEXtacTL\0\0\0\0".to_vec();
    png.extend(b"\0\0\0\x08acTL\0\0\0\x02\0\0\0\0\0\0\0\0");
    fs::write(&path, &png)?;
    assert!(probe_file(&path)?.may_animate);
    png[28..32].copy_from_slice(b"IDAT");
    fs::write(&path, png)?;
    assert!(!probe_file(&path)?.may_animate);
    fs::write(
        &path,
        b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0\x04\0\0\x01\0\0",
    )?;
    let p = probe_file(&path)?;
    assert!(p.may_animate && p.format == DetectedFormat::WebP);
    assert_eq!(p.dimensions, Some((5, 2)));
    Ok(())
}

#[test]
fn bmff_checks_major_compatible_size_and_minor_version() -> Result<()> {
    use DetectedFormat::*;
    let dir = tempfile::tempdir()?;
    for name in ["伪装.jpg", "无后缀"] {
        let path = dir.path().join(name);
        for (brand, expected) in [
            (b"avif", Avif),
            (b"avis", Avif),
            (b"heic", Heic),
            (b"heix", Heic),
            (b"hevx", Heic),
            (b"hevc", Heic),
            (b"mif1", Heif),
            (b"msf1", Heif),
            (b"heif", Heif),
        ] {
            for major in [true, false] {
                let mut buf = b"\0\0\0\x14ftypisom\0\0\0\0isom".to_vec();
                let at = if major { 8 } else { 16 };
                buf[at..at + 4].copy_from_slice(brand);
                fs::write(&path, &buf)?;
                assert!(is_picture_header(&buf));
                let p = probe_file(&path)?;
                assert_eq!((p.format, p.decoder), (expected, DecoderSource::Heifer));
                assert_eq!(
                    p.may_animate,
                    matches!(brand, b"avis" | b"hevc" | b"hevx" | b"msf1")
                );
            }
        }
        fs::write(&path, b"\0\0\0\x01ftyp\0\0\0\0\0\0\0\x1cmif1\0\0\0\0avif")?;
        assert_eq!(probe_file(&path)?.format, Avif);
    }
    for bad in [
        &b"\0\0\0\x14ftypisomavifmp42heic"[..], // minor_version 和盒外的数据
        b"\0\0\0\x18ftypavif\0\0\0\0",
        b"\0\0\0\x0cftypavif",
        b"\0\0\0\x11ftypheic\0\0\0\0x",
        b"\0\0\0\x01ftyp\xff\xff\xff\xff\xff\xff\xff\xffheic\0\0\0\0",
        b"\0\0\0\0ftypheic\0\0\0\0",
    ] {
        assert!(!is_picture_header(bad), "{bad:?}")
    }
    Ok(())
}

#[test]
fn jp2_j2k_jxl_and_exr_roundtrip() -> Result<()> {
    use DetectedFormat::*;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("非原后缀.jpg");
    for (head, expected) in [
        (&b"\0\0\0\x0cjP  \r\n\x87\n"[..], Jp2),
        (b"\xff\x4f\xff\x51", J2k),
        (b"\xff\x0a", Jxl),
        (b"\0\0\0\x0cJXL \r\n\x87\n", Jxl),
    ] {
        fs::write(&path, head)?;
        assert!(is_picture_header(head));
        let p = probe_file(&path)?;
        let source = if expected == Jxl {
            DecoderSource::JxlOxide
        } else {
            DecoderSource::Wic
        };
        assert_eq!((p.format, p.decoder), (expected, source));
    }
    fs::write(&path, include_bytes!("fixtures/red.jxl"))?;
    let mut d = DisplaySource {
        read_profile: true,
        ..Default::default()
    };
    let jxl = decode_while(&path, &|| true, Some(&mut d))?;
    assert_eq!(d.probe.unwrap().decoder, DecoderSource::JxlOxide);
    assert_eq!(jxl.dimensions(), (16, 8));
    assert_eq!(
        builtin_thumbnail(&path, 8, || true)?.unwrap().dimensions(),
        (8, 4)
    );
    assert!(d.profile.is_some() && jxl.pixels().all(|p| p[0] > 230 && p[3] == 255));
    let pixels = image::Rgba32FImage::from_pixel(2, 3, image::Rgba([1., 0., 0.5, 1.]));
    pixels.save_with_format(&path, ImageFormat::OpenExr)?;
    assert_eq!(probe_file(&path)?.format, Exr);
    let rgba = decode(&path)?;
    assert_eq!(rgba.dimensions(), (2, 3));
    assert_eq!(rgba[(1, 1)].0, [255, 0, 128, 255]);
    Ok(())
}

#[test]
fn svgz_requires_root_and_reuses_safe_parser() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("网页.jpg");
    let gzip = |xml: &[u8]| -> Result<Vec<u8>> {
        let mut z = flate2::write::GzEncoder::new(vec![], Default::default());
        z.write_all(xml)?;
        Ok(z.finish()?)
    };
    let data=gzip(br#"<?xml version="1.0"?><!--test--><svg xmlns="http://www.w3.org/2000/svg" width="7" height="8"/>"#)?;
    assert!(is_picture_header(&data));
    fs::write(&path, data)?;
    assert_eq!(probe_file(&path)?.format, DetectedFormat::Svgz);
    assert_eq!(decode(&path)?.dimensions(), (7, 8));
    for entry in [
        &b"<html><svg/></html>"[..],
        b"<svgplot/>",
        b"<!-- <svg/> --><root/>",
    ] {
        assert!(!is_picture_header(&gzip(entry)?));
    }
    fs::write(
        &path,
        gzip(br#"<svg xmlns="http://www.w3.org/2000/svg" onload="never()"/>"#)?,
    )?;
    let e = decode(&path).unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    assert_eq!(issue.kind, DecodeKind::UnsafeSvg);
    assert!(issue.first_attempt.is_none());
    Ok(())
}

#[test]
fn errors_keep_stage_and_old_header_contract_without_leaking_paths() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("机密原图.png");
    let e = decode(&path).unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    assert_eq!(issue.stage, DecodeStage::Open);
    assert!(issue.os_code.is_some());
    assert!(!issue.diagnostic().contains("机密原图"));
    for (data, kind) in [
        (&b""[..], DecodeKind::Empty),
        (
            b"\xef\xbb\xbf  <!DOCTYPE HTML><html>login secret",
            DecodeKind::Html,
        ),
        (b"<!-- sign-in --><HTML><svg/></HTML>", DecodeKind::Html),
    ] {
        fs::write(&path, data)?;
        let e = decode(&path).unwrap_err();
        let issue = e.downcast_ref::<DecodeIssue>().unwrap();
        assert_eq!((issue.kind, issue.stage), (kind, DecodeStage::Probe));
        assert!(!issue.diagnostic().contains("secret"));
        assert!(!e.is::<asakoview_core::FileIssue>());
    }
    fs::write(&path, b"broken")?;
    let e = decode(&path).unwrap_err();
    assert!(matches!(
        e.downcast_ref::<asakoview_core::FileIssue>(),
        Some(asakoview_core::FileIssue::ImageHeader)
    ));
    assert_eq!(
        e.downcast_ref::<DecodeIssue>().unwrap().stage,
        DecodeStage::Header
    );
    fs::write(&path, b"P6\n100001 100001\n255\n")?;
    let e = decode(&path).unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    assert!(issue.over_limit() && issue.first_attempt.is_none());
    assert!(!e.is::<asakoview_core::FileIssue>());
    let mut psd = b"8BPS\0\x01".to_vec();
    psd.extend([0; 6]);
    psd.extend([0, 3, 0, 0, 0, 1, 0, 0, 0, 1, 0, 8, 0, 3]);
    psd.extend([0; 12]);
    fs::write(&path, psd)?;
    let e = decode(&path).unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    assert_eq!(issue.kind, DecodeKind::MissingComposite);
    assert!(issue.first_attempt.is_none());
    RgbaImage::new(3, 2).save(&path)?;
    let e = load_for_display(
        &path,
        || true,
        false,
        |_, _| anyhow::bail!("private ICC"),
        |_, _| panic!(),
    )
    .unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    assert_eq!(
        (issue.stage, issue.probe.dimensions),
        (DecodeStage::Convert, Some((3, 2)))
    );
    assert!(!issue.diagnostic().contains("private"));
    Ok(())
}

#[cfg(windows)]
#[test]
fn palette_tiff_uses_wic_once_and_dual_failure_keeps_both_reasons() -> Result<()> {
    // TIFF 1×1，8 位调色板索引 1 为红色。Rust TIFF 不展开调色板，
    // WIC 必须从同一流重新定位至起始字节，而不是从 IFD 末尾开始读。
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("palette.jpg");
    let mut buf = b"II\x2a\0\x08\0\0\0\x0a\0".to_vec();
    let palette = 8 + 2 + 10 * 12 + 4;
    for (tag, kind, count, value) in [
        (256u16, 4u16, 1u32, 1u32),
        (257, 4, 1, 1),
        (258, 3, 1, 8),
        (259, 3, 1, 1),
        (262, 3, 1, 3),
        (273, 4, 1, palette + 1536),
        (277, 3, 1, 1),
        (278, 4, 1, 1),
        (279, 4, 1, 1),
        (320, 3, 768, palette),
    ] {
        buf.extend(tag.to_le_bytes());
        buf.extend(kind.to_le_bytes());
        buf.extend(count.to_le_bytes());
        buf.extend(value.to_le_bytes());
    }
    buf.extend([0; 4]);
    buf.resize(palette as usize + 1536, 0);
    buf[palette as usize + 2..palette as usize + 4].fill(255);
    buf.push(1);
    fs::write(&path, &buf)?;
    let mut display = DisplaySource::default();
    let out = decode_while(&path, &|| true, Some(&mut display))?;
    assert_eq!(out[(0, 0)].0, [255, 0, 0, 255]);
    assert_eq!(display.probe.unwrap().decoder, DecoderSource::Wic);
    // 空 IFD 缺失必要标签，两套解码器都应拒绝。仅破坏压缩方式并不可靠，
    // 一些 Windows 版本会容错并返回黑色像素，而不是报告失败。
    fs::write(&path, b"II\x2a\0\x08\0\0\0\0\0\0\0\0\0")?;
    let e = decode(&path).unwrap_err();
    let issue = e.downcast_ref::<DecodeIssue>().unwrap();
    assert!(issue.hresult.is_some());
    assert_eq!(
        issue.first_attempt.as_ref().unwrap().probe.decoder,
        DecoderSource::Builtin
    );
    assert_eq!(issue.probe.decoder, DecoderSource::Wic);
    assert!(issue.diagnostic().contains(" -> "));
    Ok(())
}
