//! 导出副本与覆盖原件是两个入口。副本永不覆盖；原位替换只能指向经过检查的源文件。
use super::*;
use anyhow::Context;
use image::{DynamicImage, ImageFormat, codecs::jpeg::JpegEncoder};
use std::{
    fs::{self, File},
    io::{BufWriter, ErrorKind, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Format {
    #[default]
    Png,
    Jpeg,
    WebP,
    Tiff,
    Bmp,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::WebP => "webp",
            Self::Tiff => "tif",
            Self::Bmp => "bmp",
        }
    }

    fn accepts(self, path: &Path) -> bool {
        let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
            return false;
        };
        ext.eq_ignore_ascii_case(self.extension())
            || self == Self::Jpeg && ext.eq_ignore_ascii_case("jpeg")
            || self == Self::Tiff && ext.eq_ignore_ascii_case("tiff")
    }
}

/// quality=None 对 WebP 表示无损；JPEG 必须有质量值。
#[derive(Clone, Copy, Debug)]
pub struct Encoding {
    pub format: Format,
    pub quality: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceStamp(u64, SystemTime);

impl SourceStamp {
    pub fn version(self) -> (u64, SystemTime) {
        (self.0, self.1)
    }
    pub fn read(path: &Path) -> Result<Self> {
        let m = fs::metadata(path)?;
        Ok(Self(m.len(), m.modified()?))
    }
}

pub fn suggested_name(source: &Path, format: Format) -> String {
    suggested_name_with_suffix(source, format, "-副本")
}

/// 允许应用层按当前界面语言传入本地化的副本后缀（如 `-副本` / `-copy` / `-コピー`）。
pub fn suggested_name_with_suffix(source: &Path, format: Format, suffix: &str) -> String {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    format!("{stem}{suffix}.{}", format.extension())
}

/// 批量调用传入目标目录，自动避开重名；单张调用传入用户选择的完整路径。
pub fn export(
    source: &Path,
    destination: &Path,
    batch: bool,
    expected: Option<SourceStamp>,
    ops: &[Op],
    encoding: Encoding,
) -> Result<PathBuf> {
    let format = encoding.format;
    let mut path = if batch {
        destination.join(suggested_name(source, format))
    } else {
        destination.to_owned()
    };
    if path.extension().is_none() {
        path.set_extension(format.extension());
    }
    ensure!(
        format.accepts(&path),
        "扩展名与格式不符，请使用 .{}",
        format.extension()
    );
    ensure!(
        batch || !path.try_exists()?,
        asakoview_core::FileIssue::ImageExists(path.clone())
    );
    let dir = path.parent().context("无效的输出目录")?;
    let mut staged = stage(source, dir, expected, ops, encoding)?;

    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut target = path.clone();
    for n in 2.. {
        match staged.persist_noclobber(&target) {
            Ok(_) => return Ok(target),
            Err(e) if batch && e.error.kind() == ErrorKind::AlreadyExists => {
                staged = e.file;
                target = dir.join(format!("{stem} ({n}).{}", format.extension()));
            }
            // 对话框返回到正式提交之间，目标也可能被别的程序抢先创建。
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => {
                return Err(e.error).context(asakoview_core::FileIssue::ImageExists(target));
            }
            Err(e) => return Err(e.error).context("未写入副本，请检查路径和文件名"),
        }
    }
    unreachable!()
}

/// 不能仅凭扩展名把改过名的 PSD、动图或多页 TIFF 压平成一张图。
/// 不替换符号链接；复用同一个文件句柄完成元数据、格式头与动图时间轴核验，减少批量检查 I/O。
pub fn overwrite_format(path: &Path, expected: SourceStamp) -> Result<Format> {
    let link_meta = fs::symlink_metadata(path)?;
    ensure!(link_meta.is_file(), "不能覆盖链接或目录");
    ensure!(
        SourceStamp(link_meta.len(), link_meta.modified()?) == expected,
        "原件已变化或含动画，请改用副本"
    );
    let file = File::open(path)?;
    let mut reader = std::io::BufReader::with_capacity(64 << 10, file);
    let head = std::io::BufRead::fill_buf(&mut reader)?;
    let actual = image::guess_format(head).ok();
    let format = match actual {
        Some(ImageFormat::Png) => Format::Png,
        Some(ImageFormat::Jpeg) => Format::Jpeg,
        Some(ImageFormat::WebP) => Format::WebP,
        Some(ImageFormat::Bmp) => Format::Bmp,
        _ => anyhow::bail!("仅可覆盖静态 PNG、JPEG、WebP、BMP，请改用副本"),
    };
    ensure!(format.accepts(path), "原图格式与扩展名不符，请改用副本");
    if matches!(actual, Some(ImageFormat::Png | ImageFormat::WebP)) {
        drop(reader);
        ensure!(
            crate::timeline(path, || true)?.is_none(),
            "原件已变化或含动画，请改用副本"
        );
    }
    ensure!(
        SourceStamp::read(path)? == expected,
        "原件已变化或含动画，请改用副本"
    );
    Ok(format)
}

/// 覆盖必须传入预览时的版本，没有可由外部指定的目标路径。编码、同步、再次核对
/// 原件都成功后才做同目录替换；任何前置步骤失败都由临时文件负责清理。
pub fn overwrite(
    source: &Path,
    expected: SourceStamp,
    ops: &[Op],
    encoding: Encoding,
) -> Result<PathBuf> {
    ensure!(
        overwrite_format(source, expected)? == encoding.format,
        "不能改变原图格式"
    );
    let dir = source.parent().context("无效的输出目录")?;
    let staged = stage(source, dir, Some(expected), ops, encoding)?;
    ensure!(
        SourceStamp::read(source)? == expected,
        "编码期间原件有变，已取消覆盖"
    );
    staged
        .persist(source)
        .map_err(|e| e.error)
        .context("原图未替换，请检查权限或占用")?;
    Ok(source.to_owned())
}

/// 只有用户要求核对成片时才走全分辨率编码。直接在内存完成编码与回读，
/// 无需写入 `%TEMP%` 或执行 `sync_all()`；返回单层快览和实际字节数，临时成片不占用目标名。
pub fn proof(
    source: &Path,
    expected: SourceStamp,
    ops: &[Op],
    encoding: Encoding,
) -> Result<(crate::Level, u64)> {
    let initial = SourceStamp::read(source)?;
    ensure!(initial == expected, "原件在编辑过程中发生变化，请重新打开");
    let pixels = crate::decode(source)?;
    ensure!(
        initial == SourceStamp::read(source)?,
        "读取期间原件有变，请重新打开"
    );
    let mut encoded = Vec::new();
    encode(
        render(pixels, ops)?,
        encoding,
        std::io::Cursor::new(&mut encoded),
    )?;
    let bytes = encoded.len() as u64;
    let decoded = image::load_from_memory(&encoded)
        .context("无法读取成片")?
        .into_rgba8();
    let level = crate::mip::into_preview(decoded, || true).context("无法读取成片")?;
    Ok((level, bytes))
}

fn stage(
    source: &Path,
    dir: &Path,
    expected: Option<SourceStamp>,
    ops: &[Op],
    encoding: Encoding,
) -> Result<tempfile::NamedTempFile> {
    let initial = SourceStamp::read(source)?;
    ensure!(
        expected.is_none_or(|old| old == initial),
        "原件在编辑过程中发生变化，请重新打开"
    );
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    let pixels = crate::decode(source)?;
    ensure!(
        initial == SourceStamp::read(source)?,
        "读取期间原件有变，请重新打开"
    );
    encode(render(pixels, ops)?, encoding, staged.as_file_mut())?;
    staged.as_file_mut().sync_all()?;
    Ok(staged)
}

pub fn encode(
    src: RgbaImage,
    encoding: Encoding,
    writer: impl Write + std::io::Seek,
) -> Result<()> {
    let (w, h) = src.dimensions();
    let mut out = BufWriter::new(writer);
    let quality = encoding.quality.map(|v| v.clamp(1, 100));
    match encoding.format {
        Format::WebP => {
            ensure!(
                w <= 16383 && h <= 16383,
                "WebP 单边最多 16383 像素，请裁剪或改用 PNG"
            );
            let mut config =
                webp::WebPConfig::new().map_err(|_| anyhow::anyhow!("WebP 编码器初始化失败"))?;
            config.lossless = i32::from(quality.is_none());
            config.quality = quality.unwrap_or(75).into();
            config.exact = 1; // 无损模式也保留全透明像素原有的 RGB。
            config.thread_level = 1;
            let bytes = webp::Encoder::from_rgba(&src, w, h)
                .encode_advanced(&config)
                .map_err(|e| anyhow::anyhow!("WebP 编码失败：{e:?}"))?;
            out.write_all(&bytes)?;
        }
        Format::Jpeg => {
            ensure!(
                w <= 65535 && h <= 65535,
                "JPEG 单边最多 65535 像素，请裁剪或改用 PNG"
            );
            // JPEG 没有透明通道，先与白底合成；原地收拢为 RGB，避免又分配一幅大图。
            let mut rgb = src.into_raw();
            for i in 0..rgb.len() / 4 {
                let alpha = u16::from(rgb[4 * i + 3]);
                for c in 0..3 {
                    rgb[3 * i + c] =
                        (255 - ((255 - u16::from(rgb[4 * i + c])) * alpha + 127) / 255) as u8;
                }
            }
            rgb.truncate(rgb.len() / 4 * 3);
            JpegEncoder::new_with_quality(&mut out, quality.context("请选择 JPEG 质量")?).encode(
                &rgb,
                w,
                h,
                image::ExtendedColorType::Rgb8,
            )?;
        }
        other => {
            let format = match other {
                Format::Png => ImageFormat::Png,
                Format::Tiff => ImageFormat::Tiff,
                Format::Bmp => ImageFormat::Bmp,
                _ => unreachable!(),
            };
            DynamicImage::ImageRgba8(src).write_to(&mut out, format)?;
        }
    }
    out.flush()?;
    Ok(())
}

/// 文档已持有只读原图/金字塔，不再次打开源路径。分配输出前先检查编码器自身的边长上限。
fn render_for_codec(
    doc: &doc::EditDocument,
    source: &doc::EditSource,
    enc: Encoding,
) -> Result<RgbaImage> {
    let (w, h) = doc.composition.transform(doc.dimensions())?.output_size;
    match enc.format {
        Format::WebP => ensure!(
            w.max(h) <= 16383,
            "WebP 单边最多 16383 像素，请裁剪或改用 PNG"
        ),
        Format::Jpeg => {
            ensure!(
                w.max(h) <= 65535,
                "JPEG 单边最多 65535 像素，请裁剪或改用 PNG"
            );
            ensure!(enc.quality.is_some(), "请选择 JPEG 质量");
        }
        _ => {}
    }
    compose::render_document(doc, source)
}

/// 输出新副本，复用旧编码器与同目录原子提交语义。原件覆盖仍需走有版本校验的入口。
pub fn export_document(
    doc: &doc::EditDocument,
    source: &doc::EditSource,
    destination: &Path,
    encoding: Encoding,
) -> Result<PathBuf> {
    let mut target = destination.to_owned();
    if target.extension().is_none() {
        target.set_extension(encoding.format.extension());
    }
    ensure!(
        encoding.format.accepts(&target),
        "扩展名与格式不符，请使用 .{}",
        encoding.format.extension()
    );
    ensure!(
        !target.try_exists()?,
        asakoview_core::FileIssue::ImageExists(target)
    );
    let pixels = render_for_codec(doc, source, encoding)?;
    let mut staged = tempfile::NamedTempFile::new_in(target.parent().context("输出目录无效")?)?;
    encode(pixels, encoding, staged.as_file_mut())?;
    staged.as_file_mut().sync_all()?;
    staged
        .persist_noclobber(&target)
        .map_err(|e| e.error)
        .context("副本未提交，请检查重名或目录权限")?;
    Ok(target)
}

/// 内存编码后原尺寸回读，保留所有像素供 1:1 检查；不创建临时文件或缩略图。
pub fn proof_document_full(
    doc: &doc::EditDocument,
    source: &doc::EditSource,
    encoding: Encoding,
) -> Result<(RgbaImage, u64)> {
    let mut bytes = Vec::new();
    encode(
        render_for_codec(doc, source, encoding)?,
        encoding,
        std::io::Cursor::new(&mut bytes),
    )?;
    Ok((
        image::load_from_memory(&bytes)?.into_rgba8(),
        bytes.len() as u64,
    ))
}

/// 图层版原位覆盖。和旧版一样没有独立的目标路径参数；由调用方在确认后传入
/// 该行的冻结版本。即便使用已解码像素，编码前后也要复核文件及格式。
pub fn overwrite_document(
    path: &Path,
    expected: SourceStamp,
    doc: &doc::EditDocument,
    source: &doc::EditSource,
    encoding: Encoding,
) -> Result<PathBuf> {
    ensure!(
        overwrite_format(path, expected)? == encoding.format,
        "不能改变原图格式"
    );
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().context("无效的输出目录")?)?;
    encode(
        render_for_codec(doc, source, encoding)?,
        encoding,
        staged.as_file_mut(),
    )?;
    staged.as_file_mut().sync_all()?;
    ensure!(
        overwrite_format(path, expected)? == encoding.format,
        "编码期间原件有变，已取消覆盖"
    );
    staged
        .persist(path)
        .map_err(|e| e.error)
        .context("原图未替换，请检查权限或占用")?;
    Ok(path.to_owned())
}
