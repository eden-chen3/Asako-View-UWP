//! UWP image-editor bridge over the 1.11.0 non-destructive edit engine.
//!
//! The WebView2 canvas edits only a vector operation list; the actual pixels are
//! produced here at full resolution by `asakoview_image::edit::export`. The
//! preview is a normal PNG downscaled by the same upstream loader, so the
//! normalized (0..1) coordinates and stroke/text proportions match the output.

use anyhow::{Context, Result, bail, ensure};
use asakoview_image::edit::{
    Encoding, Format, Op, PixelSelection, Pos, Region, encode, export, geometry::Point, render,
};
use image::{
    ExtendedColorType, Rgba, RgbaImage,
    codecs::{
        gif::GifEncoder,
        ico::{IcoEncoder, IcoFrame},
    },
    imageops::{self, FilterType},
};
use serde::Deserialize;
use std::{fs, io::Cursor, path::PathBuf};

const MAX_OPS: usize = 4096;
const MAX_POINTS: usize = 200_000;
const MAX_TEXT_CHARS: usize = 4096;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum OpInput {
    Crop {
        region: [[f32; 2]; 2],
    },
    Clockwise,
    CounterClockwise,
    FlipHorizontal,
    FlipVertical,
    RotateFree {
        angle: f32,
    },
    MoveSelection {
        region: [[f32; 2]; 2],
        shape: String,
        offset: [f32; 2],
        #[serde(default)]
        points: Vec<[f32; 2]>,
    },
    ClearSelection {
        region: [[f32; 2]; 2],
        shape: String,
        #[serde(default)]
        points: Vec<[f32; 2]>,
    },
    FillSelection {
        region: [[f32; 2]; 2],
        shape: String,
        color: u32,
        #[serde(default)]
        points: Vec<[f32; 2]>,
    },
    ExtractSelection {
        region: [[f32; 2]; 2],
        shape: String,
        #[serde(default)]
        points: Vec<[f32; 2]>,
    },
    Mosaic {
        region: [[f32; 2]; 2],
        size: f32,
    },
    Gaussian {
        region: [[f32; 2]; 2],
        sigma: f32,
    },
    Stroke {
        points: Vec<[f32; 2]>,
        color: u32,
        width: f32,
    },
    Arrow {
        region: [[f32; 2]; 2],
        color: u32,
        width: f32,
    },
    Rectangle {
        region: [[f32; 2]; 2],
        color: u32,
        width: f32,
    },
    Ellipse {
        region: [[f32; 2]; 2],
        color: u32,
        width: f32,
    },
    Border {
        color: u32,
        width: f32,
    },
    Text {
        position: [f32; 2],
        text: String,
        color: u32,
        size: f32,
    },
    Adjust {
        brightness: f32,
        contrast: f32,
        saturation: f32,
        temperature: f32,
        #[serde(default)]
        hue: f32,
    },
    PixelErase {
        points: Vec<[f32; 2]>,
        width: f32,
    },
    MosaicBrush {
        points: Vec<[f32; 2]>,
        width: f32,
        size: f32,
    },
    GaussianBrush {
        points: Vec<[f32; 2]>,
        width: f32,
        sigma: f32,
    },
}

#[derive(Debug)]
enum BridgeOp {
    Legacy(Op),
    Adjust {
        brightness: f32,
        contrast: f32,
        saturation: f32,
        temperature: f32,
        hue: f32,
    },
    PixelErase {
        points: Vec<Pos>,
        width: f32,
    },
    MosaicBrush {
        points: Vec<Pos>,
        width: f32,
        size: f32,
    },
    GaussianBrush {
        points: Vec<Pos>,
        width: f32,
        sigma: f32,
    },
    RotateFree {
        angle: f32,
    },
    MoveSelection {
        region: Region,
        shape: SelectionShape,
        offset: (f32, f32),
        points: Vec<Pos>,
    },
    ClearSelection {
        region: Region,
        shape: SelectionShape,
        points: Vec<Pos>,
    },
    FillSelection {
        region: Region,
        shape: SelectionShape,
        color: u32,
        points: Vec<Pos>,
    },
    ExtractSelection {
        region: Region,
        shape: SelectionShape,
        points: Vec<Pos>,
    },
}

#[derive(Debug, Clone, Copy)]
enum SelectionShape {
    Rectangle,
    Ellipse,
    Polygon,
}

fn source_extension(ext: &str) -> String {
    let clean: String = ext
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .chars()
        .take(12)
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if clean.is_empty() {
        "bin".to_string()
    } else {
        clean
    }
}

fn temp_source(bytes: &[u8], ext: &str) -> Result<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join(format!("source.{}", source_extension(ext)));
    fs::write(&source, bytes)?;
    Ok((dir, source))
}

fn format_from_name(name: &str) -> Result<Format> {
    match name
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Ok(Format::Png),
        "jpg" | "jpeg" => Ok(Format::Jpeg),
        "webp" => Ok(Format::WebP),
        "tif" | "tiff" => Ok(Format::Tiff),
        "bmp" => Ok(Format::Bmp),
        other => bail!("不支持的导出格式：{other}"),
    }
}

/// Encodes tightly packed BGRA pixels through the upstream image encoder.
/// `quality == 0` means the JPEG default (85) and lossless WebP; 1..=100 is
/// passed through for JPEG/WebP. PNG/BMP/TIFF ignore the quality value.
pub fn encode_bgra(
    width: u32,
    height: u32,
    bgra: &[u8],
    format_name: &str,
    quality: u32,
) -> Result<Vec<u8>> {
    ensure!(width > 0 && height > 0, "图像尺寸为空");
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|value| value.checked_mul(4))
        .context("图像尺寸过大")?;
    ensure!(bgra.len() == expected, "像素缓冲区大小与尺寸不符");
    let format = format_from_name(format_name)?;
    let mut rgba = Vec::with_capacity(bgra.len());
    for pixel in bgra.chunks_exact(4) {
        rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    let image = RgbaImage::from_raw(width, height, rgba).context("创建 RGBA 图像失败")?;
    let mut quality = if quality == 0 {
        None
    } else {
        Some(u8::try_from(quality.min(100)).unwrap_or(100))
    };
    if format == Format::Jpeg && quality.is_none() {
        quality = Some(85);
    }
    let mut output = Cursor::new(Vec::new());
    encode(image, Encoding { format, quality }, &mut output)?;
    Ok(output.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OutputFormat {
    Engine(Format),
    Gif,
    Ico,
    Pdf,
}

fn output_format_from_name(name: &str) -> Result<OutputFormat> {
    let normalized = name.trim().trim_start_matches('.').to_ascii_lowercase();
    match normalized.as_str() {
        "gif" => Ok(OutputFormat::Gif),
        "ico" => Ok(OutputFormat::Ico),
        "pdf" => Ok(OutputFormat::Pdf),
        _ => format_from_name(&normalized).map(OutputFormat::Engine),
    }
}

fn point(value: [f32; 2], what: &str) -> Result<Pos> {
    ensure!(
        value[0].is_finite() && value[1].is_finite(),
        "{what} 坐标无效"
    );
    Ok((value[0].clamp(0.0, 1.0), value[1].clamp(0.0, 1.0)))
}

fn region(value: [[f32; 2]; 2], what: &str) -> Result<Region> {
    Ok([point(value[0], what)?, point(value[1], what)?])
}

fn weight(value: f32, what: &str) -> Result<f32> {
    ensure!(value.is_finite(), "{what} 无效");
    Ok(value.clamp(0.0, 1.0))
}

fn signed_weight(value: f32, what: &str) -> Result<f32> {
    ensure!(value.is_finite(), "{what} 无效");
    Ok(value.clamp(-1.0, 1.0))
}

fn hue_degrees(value: f32, what: &str) -> Result<f32> {
    ensure!(value.is_finite(), "{what} 无效");
    Ok(value.clamp(-180.0, 180.0))
}

fn normalize_angle(value: f32, what: &str) -> Result<f32> {
    ensure!(value.is_finite(), "{what} 角度无效");
    let mut angle = value.rem_euclid(360.0);
    if angle > 180.0 {
        angle -= 360.0;
    }
    Ok(if angle == 0.0 { 0.0 } else { angle })
}

fn parse_ops(json: &str) -> Result<Vec<BridgeOp>> {
    let inputs: Vec<OpInput> = serde_json::from_str(json).context("图片编辑操作不是有效的 JSON")?;
    ensure!(inputs.len() <= MAX_OPS, "图片编辑操作超过 {MAX_OPS} 个限制");
    let mut points_used = 0usize;
    let mut ops = Vec::with_capacity(inputs.len());
    for input in inputs {
        let op = match input {
            OpInput::Crop { region: r } => BridgeOp::Legacy(Op::Crop(region(r, "裁剪")?)),
            OpInput::Clockwise => BridgeOp::Legacy(Op::Clockwise),
            OpInput::CounterClockwise => BridgeOp::Legacy(Op::CounterClockwise),
            OpInput::FlipHorizontal => BridgeOp::Legacy(Op::FlipHorizontal),
            OpInput::FlipVertical => BridgeOp::Legacy(Op::FlipVertical),
            OpInput::RotateFree { angle } => BridgeOp::RotateFree {
                angle: normalize_angle(angle, "自由旋转")?,
            },
            OpInput::MoveSelection {
                region: selection_region,
                shape,
                offset,
                points,
            } => {
                let shape = match shape.trim().to_ascii_lowercase().as_str() {
                    "rectangle" => SelectionShape::Rectangle,
                    "ellipse" => SelectionShape::Ellipse,
                    "polygon" => SelectionShape::Polygon,
                    _ => bail!("不支持的选区形状：{shape}"),
                };
                let mut polygon = Vec::new();
                if matches!(shape, SelectionShape::Polygon) {
                    ensure!(points.len() >= 3, "多边形选区至少需要三个点");
                    points_used = points_used.saturating_add(points.len());
                    ensure!(points_used <= MAX_POINTS, "多边形选区点数超过限制");
                    for p in points {
                        polygon.push(point(p, "多边形选区")?);
                    }
                }
                BridgeOp::MoveSelection {
                    region: region(selection_region, "选区移动")?,
                    shape,
                    offset: (
                        signed_weight(offset[0], "选区移动 X")?,
                        signed_weight(offset[1], "选区移动 Y")?,
                    ),
                    points: polygon,
                }
            }
            OpInput::ClearSelection {
                region: selection_region,
                shape,
                points,
            } => {
                let shape = match shape.trim().to_ascii_lowercase().as_str() {
                    "rectangle" => SelectionShape::Rectangle,
                    "ellipse" => SelectionShape::Ellipse,
                    "polygon" => SelectionShape::Polygon,
                    _ => bail!("不支持的选区形状：{shape}"),
                };
                let mut polygon = Vec::new();
                if matches!(shape, SelectionShape::Polygon) {
                    ensure!(points.len() >= 3, "多边形选区至少需要三个点");
                    points_used = points_used.saturating_add(points.len());
                    ensure!(points_used <= MAX_POINTS, "多边形选区点数超过限制");
                    for p in points {
                        polygon.push(point(p, "多边形选区")?);
                    }
                }
                BridgeOp::ClearSelection {
                    region: region(selection_region, "清除选区")?,
                    shape,
                    points: polygon,
                }
            }
            OpInput::FillSelection {
                region: selection_region,
                shape,
                color,
                points,
            } => {
                ensure!(color <= 0x00FF_FFFF, "填充颜色无效");
                let shape = match shape.trim().to_ascii_lowercase().as_str() {
                    "rectangle" => SelectionShape::Rectangle,
                    "ellipse" => SelectionShape::Ellipse,
                    "polygon" => SelectionShape::Polygon,
                    _ => bail!("不支持的选区形状：{shape}"),
                };
                let mut polygon = Vec::new();
                if matches!(shape, SelectionShape::Polygon) {
                    ensure!(points.len() >= 3, "多边形选区至少需要三个点");
                    points_used = points_used.saturating_add(points.len());
                    ensure!(points_used <= MAX_POINTS, "多边形选区点数超过限制");
                    for p in points {
                        polygon.push(point(p, "多边形选区")?);
                    }
                }
                BridgeOp::FillSelection {
                    region: region(selection_region, "填充选区")?,
                    shape,
                    color,
                    points: polygon,
                }
            }
            OpInput::ExtractSelection {
                region: selection_region,
                shape,
                points,
            } => {
                let shape = match shape.trim().to_ascii_lowercase().as_str() {
                    "rectangle" => SelectionShape::Rectangle,
                    "ellipse" => SelectionShape::Ellipse,
                    "polygon" => SelectionShape::Polygon,
                    _ => bail!("不支持的选区形状：{shape}"),
                };
                let mut polygon = Vec::new();
                if matches!(shape, SelectionShape::Polygon) {
                    ensure!(points.len() >= 3, "多边形选区至少需要三个点");
                    points_used = points_used.saturating_add(points.len());
                    ensure!(points_used <= MAX_POINTS, "多边形选区点数超过限制");
                    for p in points {
                        polygon.push(point(p, "多边形选区")?);
                    }
                }
                BridgeOp::ExtractSelection {
                    region: region(selection_region, "复制选区")?,
                    shape,
                    points: polygon,
                }
            }
            OpInput::Mosaic { region: r, size } => BridgeOp::Legacy(Op::Mosaic(
                region(r, "马赛克")?,
                weight(size, "马赛克强度")?,
            )),
            OpInput::Gaussian { region: r, sigma } => BridgeOp::Legacy(Op::Gaussian(
                region(r, "高斯模糊")?,
                weight(sigma, "模糊强度")?,
            )),
            OpInput::Stroke {
                points,
                color,
                width,
            } => {
                points_used = points_used.saturating_add(points.len());
                ensure!(points_used <= MAX_POINTS, "笔画点数超过限制");
                let mut converted = Vec::with_capacity(points.len());
                for p in points {
                    converted.push(point(p, "笔画")?);
                }
                BridgeOp::Legacy(Op::Stroke(
                    converted,
                    color & 0x00FF_FFFF,
                    weight(width, "笔宽")?,
                ))
            }
            OpInput::Arrow {
                region: r,
                color,
                width,
            } => BridgeOp::Legacy(Op::Arrow(
                region(r, "箭头")?,
                color & 0x00FF_FFFF,
                weight(width, "笔宽")?,
            )),
            OpInput::Rectangle {
                region: r,
                color,
                width,
            } => BridgeOp::Legacy(Op::Rectangle(
                region(r, "矩形")?,
                color & 0x00FF_FFFF,
                weight(width, "笔宽")?,
            )),
            OpInput::Ellipse {
                region: r,
                color,
                width,
            } => BridgeOp::Legacy(Op::Ellipse(
                region(r, "椭圆")?,
                color & 0x00FF_FFFF,
                weight(width, "笔宽")?,
            )),
            OpInput::Border { color, width } => {
                BridgeOp::Legacy(Op::Border(color & 0x00FF_FFFF, weight(width, "边框宽度")?))
            }
            OpInput::Text {
                position,
                text,
                color,
                size,
            } => {
                ensure!(
                    text.chars().count() <= MAX_TEXT_CHARS,
                    "图片文字超过 {MAX_TEXT_CHARS} 字符限制"
                );
                BridgeOp::Legacy(Op::Text(
                    point(position, "文字")?,
                    text,
                    color & 0x00FF_FFFF,
                    weight(size, "字号")?,
                ))
            }
            OpInput::MosaicBrush {
                points,
                width,
                size,
            } => {
                points_used = points_used.saturating_add(points.len());
                ensure!(points_used <= MAX_POINTS, "马赛克笔点数超过限制");
                ensure!(!points.is_empty(), "马赛克笔至少需要一个点");
                let mut converted = Vec::with_capacity(points.len());
                for p in points {
                    converted.push(point(p, "马赛克笔")?);
                }
                BridgeOp::MosaicBrush {
                    points: converted,
                    width: weight(width, "马赛克笔宽度")?,
                    size: weight(size, "马赛克笔块大小")?,
                }
            }
            OpInput::GaussianBrush {
                points,
                width,
                sigma,
            } => {
                points_used = points_used.saturating_add(points.len());
                ensure!(points_used <= MAX_POINTS, "高斯画笔点数超过限制");
                ensure!(!points.is_empty(), "高斯画笔至少需要一个点");
                let mut converted = Vec::with_capacity(points.len());
                for p in points {
                    converted.push(point(p, "高斯画笔")?);
                }
                BridgeOp::GaussianBrush {
                    points: converted,
                    width: weight(width, "高斯画笔宽度")?,
                    sigma: weight(sigma, "高斯画笔强度")?,
                }
            }
            OpInput::Adjust {
                brightness,
                contrast,
                saturation,
                temperature,
                hue,
            } => BridgeOp::Adjust {
                brightness: signed_weight(brightness, "亮度")?,
                contrast: signed_weight(contrast, "对比度")?,
                saturation: signed_weight(saturation, "饱和度")?,
                temperature: signed_weight(temperature, "色温")?,
                hue: hue_degrees(hue, "色相")?,
            },
            OpInput::PixelErase { points, width } => {
                points_used = points_used.saturating_add(points.len());
                ensure!(points_used <= MAX_POINTS, "像素擦除点数超过限制");
                ensure!(!points.is_empty(), "像素擦除至少需要一个点");
                let mut converted = Vec::with_capacity(points.len());
                for p in points {
                    converted.push(point(p, "像素擦除")?);
                }
                BridgeOp::PixelErase {
                    points: converted,
                    width: weight(width, "橡皮宽度")?,
                }
            }
        };
        ops.push(op);
    }
    Ok(ops)
}

fn rotate_hue(rgb: [f32; 3], delta: f32) -> [f32; 3] {
    let [r, g, b] = rgb;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let chroma = max - min;
    if chroma <= 1e-5 {
        return rgb;
    }
    let sector = if max == r {
        (g - b) / chroma
    } else if max == g {
        2.0 + (b - r) / chroma
    } else {
        4.0 + (r - g) / chroma
    };
    let q = (sector + delta).rem_euclid(6.0);
    let mid = min + chroma * (1.0 - ((q % 2.0) - 1.0).abs());
    match q as u8 % 6 {
        0 => [max, mid, min],
        1 => [mid, max, min],
        2 => [min, max, mid],
        3 => [min, mid, max],
        4 => [mid, min, max],
        _ => [max, min, mid],
    }
}

fn apply_adjust(
    pixels: &mut RgbaImage,
    brightness: f32,
    contrast: f32,
    saturation: f32,
    temperature: f32,
    hue_deg: f32,
) {
    let contrast_factor = 1.0 + contrast;
    let saturation_factor = 1.0 + saturation;
    let warmth = temperature * 50.0;
    let hue = hue_deg.clamp(-180.0, 180.0) / 60.0;
    for pixel in pixels.pixels_mut() {
        let mut r = f32::from(pixel[0]);
        let mut g = f32::from(pixel[1]);
        let mut b = f32::from(pixel[2]);
        let offset = brightness * 255.0 * 0.6;
        r = (r + offset - 128.0) * contrast_factor + 128.0;
        g = (g + offset - 128.0) * contrast_factor + 128.0;
        b = (b + offset - 128.0) * contrast_factor + 128.0;
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r = luma + (r - luma) * saturation_factor + warmth;
        g = luma + (g - luma) * saturation_factor;
        b = luma + (b - luma) * saturation_factor - warmth;
        if hue != 0.0 {
            [r, g, b] = rotate_hue([r, g, b], hue);
        }
        pixel[0] = r.round().clamp(0.0, 255.0) as u8;
        pixel[1] = g.round().clamp(0.0, 255.0) as u8;
        pixel[2] = b.round().clamp(0.0, 255.0) as u8;
    }
}

fn distance_to_segment(px: f32, py: f32, a: Pos, b: Pos) -> f32 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len2 = dx * dx + dy * dy;
    let t = if len2 > 0.0 {
        ((px - a.0) * dx + (py - a.1) * dy) / len2
    } else {
        0.0
    }
    .clamp(0.0, 1.0);
    ((px - (a.0 + dx * t)).powi(2) + (py - (a.1 + dy * t)).powi(2)).sqrt()
}

fn erase_segment(pixels: &mut RgbaImage, a: Pos, b: Pos, radius: f32) {
    let (width, height) = pixels.dimensions();
    if width == 0 || height == 0 {
        return;
    }
    let min_x = ((a.0.min(b.0) - radius - 1.0).floor().max(0.0) as u32).min(width - 1);
    let max_x = ((a.0.max(b.0) + radius + 1.0)
        .ceil()
        .min((width - 1) as f32)
        .max(0.0) as u32)
        .min(width - 1);
    let min_y = ((a.1.min(b.1) - radius - 1.0).floor().max(0.0) as u32).min(height - 1);
    let max_y = ((a.1.max(b.1) + radius + 1.0)
        .ceil()
        .min((height - 1) as f32)
        .max(0.0) as u32)
        .min(height - 1);
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let distance = distance_to_segment(x as f32 + 0.5, y as f32 + 0.5, a, b);
            let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let alpha = f32::from(pixels.get_pixel(x, y)[3]);
            pixels.get_pixel_mut(x, y)[3] = (alpha * (1.0 - coverage)).round() as u8;
        }
    }
}

fn apply_pixel_erase(pixels: &mut RgbaImage, points: &[Pos], width: f32) {
    let (pixel_w, pixel_h) = pixels.dimensions();
    if pixel_w == 0 || pixel_h == 0 || points.is_empty() {
        return;
    }
    let radius = (width.clamp(0.0, 1.0) * pixel_w.min(pixel_h) as f32).max(1.0);
    let coords: Vec<Pos> = points
        .iter()
        .map(|(x, y)| (x * pixel_w as f32, y * pixel_h as f32))
        .collect();
    if coords.len() == 1 {
        erase_segment(pixels, coords[0], coords[0], radius);
        return;
    }
    for pair in coords.windows(2) {
        erase_segment(pixels, pair[0], pair[1], radius);
    }
}

fn blend_brush_effect(pixels: &mut RgbaImage, points: &[Pos], radius: f32, effect: &RgbaImage) {
    let (pixel_w, pixel_h) = pixels.dimensions();
    if pixel_w == 0 || pixel_h == 0 || points.is_empty() {
        return;
    }
    if effect.dimensions() != pixels.dimensions() {
        return;
    }
    let coords: Vec<Pos> = points
        .iter()
        .map(|(x, y)| (x * pixel_w as f32, y * pixel_h as f32))
        .collect();
    let min_x = coords
        .iter()
        .map(|p| p.0)
        .fold(f32::INFINITY, f32::min)
        .max(0.0);
    let max_x = coords
        .iter()
        .map(|p| p.0)
        .fold(f32::NEG_INFINITY, f32::max)
        .min((pixel_w - 1) as f32);
    let min_y = coords
        .iter()
        .map(|p| p.1)
        .fold(f32::INFINITY, f32::min)
        .max(0.0);
    let max_y = coords
        .iter()
        .map(|p| p.1)
        .fold(f32::NEG_INFINITY, f32::max)
        .min((pixel_h - 1) as f32);
    let box_min_x = (min_x - radius - 1.0)
        .floor()
        .clamp(0.0, (pixel_w - 1) as f32) as u32;
    let box_max_x = (max_x + radius + 1.0)
        .ceil()
        .clamp(0.0, (pixel_w - 1) as f32) as u32;
    let box_min_y = (min_y - radius - 1.0)
        .floor()
        .clamp(0.0, (pixel_h - 1) as f32) as u32;
    let box_max_y = (max_y + radius + 1.0)
        .ceil()
        .clamp(0.0, (pixel_h - 1) as f32) as u32;
    let mask_w = (box_max_x - box_min_x + 1) as usize;
    let mask_h = (box_max_y - box_min_y + 1) as usize;
    let mut mask = vec![0u8; mask_w * mask_h];

    {
        let mut paint_segment = |a: Pos, b: Pos| {
            let (w, h) = (pixel_w, pixel_h);
            let min_x = ((a.0.min(b.0) - radius - 1.0).floor().max(0.0) as u32).min(w - 1);
            let max_x = ((a.0.max(b.0) + radius + 1.0)
                .ceil()
                .min((w - 1) as f32)
                .max(0.0) as u32)
                .min(w - 1);
            let min_y = ((a.1.min(b.1) - radius - 1.0).floor().max(0.0) as u32).min(h - 1);
            let max_y = ((a.1.max(b.1) + radius + 1.0)
                .ceil()
                .min((h - 1) as f32)
                .max(0.0) as u32)
                .min(h - 1);
            for y in min_y..=max_y {
                for x in min_x..=max_x {
                    let distance = distance_to_segment(x as f32 + 0.5, y as f32 + 0.5, a, b);
                    let coverage = (radius + 0.5 - distance).clamp(0.0, 1.0);
                    if coverage <= 0.0 {
                        continue;
                    }
                    let value = (coverage * 255.0).round() as u8;
                    let index = ((y - box_min_y) * (mask_w as u32) + (x - box_min_x)) as usize;
                    if value > mask[index] {
                        mask[index] = value;
                    }
                }
            }
        };
        if coords.len() == 1 {
            paint_segment(coords[0], coords[0]);
        } else {
            for pair in coords.windows(2) {
                paint_segment(pair[0], pair[1]);
            }
        }
    }

    for y in box_min_y..=box_max_y {
        for x in box_min_x..=box_max_x {
            let index = ((y - box_min_y) * (mask_w as u32) + (x - box_min_x)) as usize;
            let coverage = f32::from(mask[index]) / 255.0;
            if coverage <= 0.0 {
                continue;
            }
            let source = *effect.get_pixel(x, y);
            let target = pixels.get_pixel_mut(x, y);
            for channel in 0..4 {
                let mixed = f32::from(target[channel]) * (1.0 - coverage)
                    + f32::from(source[channel]) * coverage;
                target[channel] = mixed.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn apply_brush_effect(
    pixels: &mut RgbaImage,
    points: &[Pos],
    width: f32,
    effect_op: Op,
) -> Result<()> {
    if pixels.width() == 0 || pixels.height() == 0 || points.is_empty() {
        return Ok(());
    }
    let effect = render(pixels.clone(), &[effect_op])?;
    let short_side = pixels.width().min(pixels.height()) as f32;
    let radius = (width.clamp(0.0, 1.0) * short_side).max(1.0);
    blend_brush_effect(pixels, points, radius, &effect);
    Ok(())
}

fn exact_rotation_quarter(angle: f32) -> Option<i32> {
    let quarter = (angle / 90.0).round();
    if (angle - quarter * 90.0).abs() <= 1e-3 {
        Some(quarter as i32)
    } else {
        None
    }
}

fn free_rotation_dimensions(width: u32, height: u32, angle: f32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (width, height);
    }
    if let Some(quarter) = exact_rotation_quarter(angle) {
        return if quarter.rem_euclid(2) == 1 {
            (height, width)
        } else {
            (width, height)
        };
    }
    let radians = f64::from(angle).to_radians();
    let cos = radians.cos().abs();
    let sin = radians.sin().abs();
    let width_f = f64::from(width);
    let height_f = f64::from(height);
    let new_width = (width_f * cos + height_f * sin - 1e-4).ceil().max(1.0) as u32;
    let new_height = (width_f * sin + height_f * cos - 1e-4).ceil().max(1.0) as u32;
    (new_width, new_height)
}

/// UWP bridge extension for arbitrary-angle rotation. Exact quarter turns use
/// lossless pixel remapping; other angles use premultiplied bilinear sampling
/// and expand the canvas to the rotated bounding box.
fn rotate_free_image(pixels: RgbaImage, angle: f32) -> RgbaImage {
    let (width, height) = pixels.dimensions();
    if width == 0 || height == 0 {
        return pixels;
    }
    if let Some(quarter) = exact_rotation_quarter(angle) {
        return match quarter.rem_euclid(4) {
            0 => pixels,
            1 => image::imageops::rotate90(&pixels),
            2 => image::imageops::rotate180(&pixels),
            _ => image::imageops::rotate270(&pixels),
        };
    }

    let (new_width, new_height) = free_rotation_dimensions(width, height, angle);
    let mut output = RgbaImage::new(new_width, new_height);
    let source_cx = width as f32 / 2.0;
    let source_cy = height as f32 / 2.0;
    let destination_cx = new_width as f32 / 2.0;
    let destination_cy = new_height as f32 / 2.0;
    let (sin, cos) = angle.to_radians().sin_cos();

    for y in 0..new_height {
        let v = y as f32 + 0.5 - destination_cy;
        for x in 0..new_width {
            let u = x as f32 + 0.5 - destination_cx;
            let sx = source_cx + cos * u + sin * v;
            let sy = source_cy - sin * u + cos * v;
            let fx = sx - 0.5;
            let fy = sy - 0.5;
            if fx <= -1.0 || fy <= -1.0 || fx >= width as f32 || fy >= height as f32 {
                continue;
            }
            let x0 = fx.floor() as i32;
            let y0 = fy.floor() as i32;
            let tx = fx - x0 as f32;
            let ty = fy - y0 as f32;
            let mut sum = [0.0f32; 4];
            for (ix, wx) in [(x0, 1.0 - tx), (x0 + 1, tx)] {
                if ix < 0 || ix >= width as i32 {
                    continue;
                }
                for (iy, wy) in [(y0, 1.0 - ty), (y0 + 1, ty)] {
                    if iy < 0 || iy >= height as i32 {
                        continue;
                    }
                    let weight = wx * wy;
                    if weight <= 0.0 {
                        continue;
                    }
                    let pixel = pixels.get_pixel(ix as u32, iy as u32);
                    let alpha = f32::from(pixel[3]) / 255.0;
                    if alpha <= 0.0 {
                        continue;
                    }
                    for channel in 0..3 {
                        sum[channel] += f32::from(pixel[channel]) * alpha * weight;
                    }
                    sum[3] += alpha * weight;
                }
            }
            let alpha = (sum[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            if alpha == 0 {
                continue;
            }
            let inverse_alpha = 1.0 / sum[3];
            output.put_pixel(
                x,
                y,
                Rgba([
                    (sum[0] * inverse_alpha).round().clamp(0.0, 255.0) as u8,
                    (sum[1] * inverse_alpha).round().clamp(0.0, 255.0) as u8,
                    (sum[2] * inverse_alpha).round().clamp(0.0, 255.0) as u8,
                    alpha,
                ]),
            );
        }
    }
    output
}

fn selection_area((width, height): (u32, u32), region: Region) -> (u32, u32, u32, u32) {
    if width == 0 || height == 0 {
        return (0, 0, 0, 0);
    }
    let span = |a: f32, b: f32, side: u32| {
        let start = ((a.min(b) * side as f32).round() as u32).min(side - 1);
        let end = ((a.max(b) * side as f32).round() as u32).clamp(start + 1, side);
        (start, end - start)
    };
    let (x, w) = span(region[0].0, region[1].0, width);
    let (y, h) = span(region[0].1, region[1].1, height);
    (x, y, w, h)
}

fn selection_coverage(shape: SelectionShape, area: (u32, u32, u32, u32), x: u32, y: u32) -> f32 {
    match shape {
        SelectionShape::Rectangle => 1.0,
        SelectionShape::Ellipse => {
            let (area_x, area_y, width, height) = area;
            let rx = width as f32 / 2.0;
            let ry = height as f32 / 2.0;
            if rx <= 0.0 || ry <= 0.0 {
                return 0.0;
            }
            let cx = area_x as f32 + rx;
            let cy = area_y as f32 + ry;
            const STEPS: u32 = 4;
            let mut inside = 0u32;
            for sy in 0..STEPS {
                for sx in 0..STEPS {
                    let px = x as f32 + (sx as f32 + 0.5) / STEPS as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / STEPS as f32;
                    let dx = (px - cx) / rx;
                    let dy = (py - cy) / ry;
                    if dx * dx + dy * dy <= 1.0 {
                        inside += 1;
                    }
                }
            }
            inside as f32 / (STEPS * STEPS) as f32
        }
        // Polygons use the upstream sparse mask instead of this geometric
        // coverage helper, so there is no rectangular/elliptical fallback.
        SelectionShape::Polygon => 0.0,
    }
}

fn blend_source_over(dst: Rgba<u8>, src: Rgba<u8>) -> Rgba<u8> {
    let source_alpha = f32::from(src[3]) / 255.0;
    if source_alpha <= 0.0 {
        return dst;
    }
    let dest_alpha = f32::from(dst[3]) / 255.0;
    let out_alpha = source_alpha + dest_alpha * (1.0 - source_alpha);
    if out_alpha <= 0.0 {
        return Rgba([0, 0, 0, 0]);
    }
    let inverse = 1.0 / out_alpha;
    Rgba([
        ((f32::from(src[0]) * source_alpha + f32::from(dst[0]) * dest_alpha * (1.0 - source_alpha))
            * inverse)
            .round()
            .clamp(0.0, 255.0) as u8,
        ((f32::from(src[1]) * source_alpha + f32::from(dst[1]) * dest_alpha * (1.0 - source_alpha))
            * inverse)
            .round()
            .clamp(0.0, 255.0) as u8,
        ((f32::from(src[2]) * source_alpha + f32::from(dst[2]) * dest_alpha * (1.0 - source_alpha))
            * inverse)
            .round()
            .clamp(0.0, 255.0) as u8,
        (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8,
    ])
}

/// Cut the selected pixels out of the flattened image and paste them at the
/// rounded offset. UWP does not maintain a layer stack, so this edits the
/// current composite just like the JavaScript preview.
fn apply_move_selection(
    pixels: &mut RgbaImage,
    region: Region,
    shape: SelectionShape,
    offset: (f32, f32),
    points: &[Pos],
) -> Result<()> {
    let (width, height) = pixels.dimensions();
    if width == 0 || height == 0 {
        return Ok(());
    }
    // Validate/build the polygon before the zero-offset fast path so malformed
    // or degenerate polygons cannot silently become a no-op.
    let polygon = if matches!(shape, SelectionShape::Polygon) {
        let pixel_points: Vec<Point> = points
            .iter()
            .map(|&(x, y)| {
                (
                    f64::from(x) * f64::from(width),
                    f64::from(y) * f64::from(height),
                )
            })
            .collect();
        Some(PixelSelection::polygon((width, height), &pixel_points)?)
    } else {
        None
    };
    let (area_x, area_y, area_width, area_height) = if let Some(selection) = &polygon {
        let Some(bounds) = selection.bounds() else {
            return Ok(());
        };
        let left = bounds.x.floor().max(0.0);
        let top = bounds.y.floor().max(0.0);
        let right = bounds.right().ceil().min(f64::from(width));
        let bottom = bounds.bottom().ceil().min(f64::from(height));
        if right <= left || bottom <= top {
            return Ok(());
        }
        (
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        )
    } else {
        selection_area((width, height), region)
    };
    if area_width == 0 || area_height == 0 {
        return Ok(());
    }
    let offset_x = (offset.0 * width as f32).round() as i32;
    let offset_y = (offset.1 * height as f32).round() as i32;
    if offset_x == 0 && offset_y == 0 {
        return Ok(());
    }

    let source = pixels.clone();
    let mut lifted = Vec::new();
    for y in area_y..area_y + area_height {
        for x in area_x..area_x + area_width {
            let coverage = if let Some(selection) = &polygon {
                f32::from(selection.coverage(x, y)) / 255.0
            } else {
                selection_coverage(shape, (area_x, area_y, area_width, area_height), x, y)
            };
            if coverage <= 0.0 {
                continue;
            }
            let pixel = *source.get_pixel(x, y);
            let lifted_alpha = (f32::from(pixel[3]) * coverage).round().clamp(0.0, 255.0) as u8;
            if lifted_alpha > 0 {
                lifted.push((x, y, Rgba([pixel[0], pixel[1], pixel[2], lifted_alpha])));
            }
            let remaining = (f32::from(pixel[3]) * (1.0 - coverage))
                .round()
                .clamp(0.0, 255.0) as u8;
            pixels.get_pixel_mut(x, y)[3] = remaining;
        }
    }

    for (x, y, source_pixel) in lifted {
        let destination_x = i64::from(x) + i64::from(offset_x);
        let destination_y = i64::from(y) + i64::from(offset_y);
        if destination_x < 0
            || destination_y < 0
            || destination_x >= i64::from(width)
            || destination_y >= i64::from(height)
        {
            continue;
        }
        let dx = destination_x as u32;
        let dy = destination_y as u32;
        let destination = *pixels.get_pixel(dx, dy);
        *pixels.get_pixel_mut(dx, dy) = blend_source_over(destination, source_pixel);
    }
    Ok(())
}

fn apply_clear_selection(
    pixels: &mut RgbaImage,
    region: Region,
    shape: SelectionShape,
    points: &[Pos],
) -> Result<()> {
    let (width, height) = pixels.dimensions();
    if width == 0 || height == 0 {
        return Ok(());
    }
    let polygon = if matches!(shape, SelectionShape::Polygon) {
        let pixel_points: Vec<Point> = points
            .iter()
            .map(|&(x, y)| {
                (
                    f64::from(x) * f64::from(width),
                    f64::from(y) * f64::from(height),
                )
            })
            .collect();
        Some(PixelSelection::polygon((width, height), &pixel_points)?)
    } else {
        None
    };
    let (area_x, area_y, area_width, area_height) = if let Some(selection) = &polygon {
        let Some(bounds) = selection.bounds() else {
            return Ok(());
        };
        let left = bounds.x.floor().max(0.0);
        let top = bounds.y.floor().max(0.0);
        let right = bounds.right().ceil().min(f64::from(width));
        let bottom = bounds.bottom().ceil().min(f64::from(height));
        if right <= left || bottom <= top {
            return Ok(());
        }
        (
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        )
    } else {
        selection_area((width, height), region)
    };
    if area_width == 0 || area_height == 0 {
        return Ok(());
    }
    let area = (area_x, area_y, area_width, area_height);
    for y in area_y..area_y + area_height {
        for x in area_x..area_x + area_width {
            let coverage = if let Some(selection) = &polygon {
                f32::from(selection.coverage(x, y)) / 255.0
            } else {
                selection_coverage(shape, area, x, y)
            };
            if coverage <= 0.0 {
                continue;
            }
            let pixel = pixels.get_pixel_mut(x, y);
            pixel[3] = (f32::from(pixel[3]) * (1.0 - coverage))
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
    Ok(())
}

/// Fill the flattened image inside the selection with the opaque RGB color.
/// Partial edge coverage and transparent destination pixels follow the same
/// source-over blending as the JavaScript canvas preview.
fn apply_fill_selection(
    pixels: &mut RgbaImage,
    region: Region,
    shape: SelectionShape,
    points: &[Pos],
    color: u32,
) -> Result<()> {
    let (width, height) = pixels.dimensions();
    if width == 0 || height == 0 {
        return Ok(());
    }
    let polygon = if matches!(shape, SelectionShape::Polygon) {
        let pixel_points: Vec<Point> = points
            .iter()
            .map(|&(x, y)| {
                (
                    f64::from(x) * f64::from(width),
                    f64::from(y) * f64::from(height),
                )
            })
            .collect();
        Some(PixelSelection::polygon((width, height), &pixel_points)?)
    } else {
        None
    };
    let (area_x, area_y, area_width, area_height) = if let Some(selection) = &polygon {
        let Some(bounds) = selection.bounds() else {
            return Ok(());
        };
        let left = bounds.x.floor().max(0.0);
        let top = bounds.y.floor().max(0.0);
        let right = bounds.right().ceil().min(f64::from(width));
        let bottom = bounds.bottom().ceil().min(f64::from(height));
        if right <= left || bottom <= top {
            return Ok(());
        }
        (
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        )
    } else {
        selection_area((width, height), region)
    };
    if area_width == 0 || area_height == 0 {
        return Ok(());
    }
    let area = (area_x, area_y, area_width, area_height);
    let red = ((color >> 16) & 0xFF) as u8;
    let green = ((color >> 8) & 0xFF) as u8;
    let blue = (color & 0xFF) as u8;
    for y in area_y..area_y + area_height {
        for x in area_x..area_x + area_width {
            let coverage = if let Some(selection) = &polygon {
                f32::from(selection.coverage(x, y)) / 255.0
            } else {
                selection_coverage(shape, area, x, y)
            };
            if coverage <= 0.0 {
                continue;
            }
            let source_alpha = (coverage * 255.0).round().clamp(0.0, 255.0) as u8;
            let destination = *pixels.get_pixel(x, y);
            let source = Rgba([red, green, blue, source_alpha]);
            *pixels.get_pixel_mut(x, y) = blend_source_over(destination, source);
        }
    }
    Ok(())
}

/// Returns the selection's outer rectangle with alpha multiplied by selection
/// coverage. Pixels outside the mask become transparent, matching the alpha
/// semantics of the upstream `PixelSelection::copy` clipboard payload.
fn apply_extract_selection(
    source: &RgbaImage,
    region: Region,
    shape: SelectionShape,
    points: &[Pos],
) -> Result<RgbaImage> {
    let (width, height) = source.dimensions();
    if width == 0 || height == 0 {
        bail!("选区为空");
    }
    let polygon = if matches!(shape, SelectionShape::Polygon) {
        let pixel_points: Vec<Point> = points
            .iter()
            .map(|&(x, y)| {
                (
                    f64::from(x) * f64::from(width),
                    f64::from(y) * f64::from(height),
                )
            })
            .collect();
        Some(PixelSelection::polygon((width, height), &pixel_points)?)
    } else {
        None
    };
    let (area_x, area_y, area_width, area_height) = if let Some(selection) = &polygon {
        let Some(bounds) = selection.bounds() else {
            bail!("选区为空");
        };
        let left = bounds.x.floor().max(0.0);
        let top = bounds.y.floor().max(0.0);
        let right = bounds.right().ceil().min(f64::from(width));
        let bottom = bounds.bottom().ceil().min(f64::from(height));
        if right <= left || bottom <= top {
            bail!("选区为空");
        }
        (
            left as u32,
            top as u32,
            (right - left) as u32,
            (bottom - top) as u32,
        )
    } else {
        selection_area((width, height), region)
    };
    if area_width == 0 || area_height == 0 {
        bail!("选区为空");
    }
    let area = (area_x, area_y, area_width, area_height);
    let mut output = RgbaImage::new(area_width, area_height);
    for y in area_y..area_y + area_height {
        for x in area_x..area_x + area_width {
            let coverage = if let Some(selection) = &polygon {
                f32::from(selection.coverage(x, y)) / 255.0
            } else {
                selection_coverage(shape, area, x, y)
            };
            let source_pixel = *source.get_pixel(x, y);
            let alpha = (f32::from(source_pixel[3]) * coverage)
                .round()
                .clamp(0.0, 255.0) as u8;
            output.put_pixel(
                x - area_x,
                y - area_y,
                Rgba([source_pixel[0], source_pixel[1], source_pixel[2], alpha]),
            );
        }
    }
    Ok(output)
}

fn export_with_raster_ops(
    dir: &std::path::Path,
    source: &std::path::Path,
    destination: &std::path::Path,
    ops: Vec<BridgeOp>,
    encoding: Encoding,
) -> Result<()> {
    let mut current = source.to_path_buf();
    let mut legacy: Vec<Op> = Vec::new();
    let mut sequence = 0u32;
    for op in ops {
        match op {
            BridgeOp::Legacy(op) => legacy.push(op),
            custom => {
                let stage = dir.join(format!("uwp-stage-{sequence:03}.png"));
                sequence += 1;
                export(
                    &current,
                    &stage,
                    false,
                    None,
                    &legacy,
                    Encoding {
                        format: Format::Png,
                        quality: None,
                    },
                )?;
                current = stage;
                legacy.clear();
                let mut image = image::open(&current)?.to_rgba8();
                match custom {
                    BridgeOp::Adjust {
                        brightness,
                        contrast,
                        saturation,
                        temperature,
                        hue,
                    } => apply_adjust(
                        &mut image,
                        brightness,
                        contrast,
                        saturation,
                        temperature,
                        hue,
                    ),
                    BridgeOp::PixelErase { points, width } => {
                        apply_pixel_erase(&mut image, &points, width)
                    }
                    BridgeOp::MosaicBrush {
                        points,
                        width,
                        size,
                    } => apply_brush_effect(
                        &mut image,
                        &points,
                        width,
                        Op::Mosaic([(0.0, 0.0), (1.0, 1.0)], size),
                    )?,
                    BridgeOp::GaussianBrush {
                        points,
                        width,
                        sigma,
                    } => apply_brush_effect(
                        &mut image,
                        &points,
                        width,
                        Op::Gaussian([(0.0, 0.0), (1.0, 1.0)], sigma),
                    )?,
                    BridgeOp::RotateFree { angle } => image = rotate_free_image(image, angle),
                    BridgeOp::MoveSelection {
                        region,
                        shape,
                        offset,
                        points,
                    } => apply_move_selection(&mut image, region, shape, offset, &points)?,
                    BridgeOp::ClearSelection {
                        region,
                        shape,
                        points,
                    } => apply_clear_selection(&mut image, region, shape, &points)?,
                    BridgeOp::FillSelection {
                        region,
                        shape,
                        color,
                        points,
                    } => apply_fill_selection(&mut image, region, shape, &points, color)?,
                    BridgeOp::ExtractSelection {
                        region,
                        shape,
                        points,
                    } => {
                        image = apply_extract_selection(&image, region, shape, &points)?;
                    }
                    BridgeOp::Legacy(_) => unreachable!(),
                }
                let next = dir.join(format!("uwp-raster-{sequence:03}.png"));
                sequence += 1;
                image.save_with_format(&next, image::ImageFormat::Png)?;
                current = next;
            }
        }
    }
    export(&current, destination, false, None, &legacy, encoding)?;
    Ok(())
}

/// Returns a full-resolution PNG preview produced by the upstream image loader.
pub fn preview_png(source_bytes: &[u8], ext: &str) -> Result<Vec<u8>> {
    ensure!(!source_bytes.is_empty(), "图片内容为空");
    let (_dir, source) = temp_source(source_bytes, ext)?;
    let level =
        asakoview_image::load_preview_while(&source, || true)?.context("没有可用的图片预览画面")?;
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(level.pixels).write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// Applies the WebView2 editor's normalized operation list to the original image
/// bytes and returns an encoded copy (never the input file).
pub fn export_copy(
    source_bytes: &[u8],
    ext: &str,
    ops_json: &str,
    format_name: &str,
    quality: u32,
) -> Result<Vec<u8>> {
    ensure!(!source_bytes.is_empty(), "图片内容为空");
    let output_format = output_format_from_name(format_name)?;
    let ops = parse_ops(ops_json)?;
    if matches!(
        output_format,
        OutputFormat::Gif | OutputFormat::Ico | OutputFormat::Pdf
    ) {
        let png = render_export(
            source_bytes,
            ext,
            ops,
            Encoding {
                format: Format::Png,
                quality: None,
            },
        )?;
        let rgba = image::load_from_memory(&png)
            .context("解析导出中间图失败")?
            .to_rgba8();
        return match output_format {
            OutputFormat::Gif => encode_gif_rgba(&rgba),
            OutputFormat::Ico => encode_ico_rgba(&rgba),
            OutputFormat::Pdf => {
                let quality = if quality == 0 {
                    90
                } else {
                    u8::try_from(quality.min(100)).unwrap_or(100)
                };
                crate::image_pdf::encode_single_image_pdf(rgba, quality)
            }
            OutputFormat::Engine(_) => unreachable!(),
        };
    }
    let OutputFormat::Engine(format) = output_format else {
        unreachable!();
    };
    let mut quality = if quality == 0 {
        None
    } else {
        Some(u8::try_from(quality.min(100)).unwrap_or(100))
    };
    if format == Format::Jpeg && quality.is_none() {
        quality = Some(85);
    }
    let encoding = Encoding { format, quality };
    render_export(source_bytes, ext, ops, encoding)
}

fn render_export(
    source_bytes: &[u8],
    ext: &str,
    ops: Vec<BridgeOp>,
    encoding: Encoding,
) -> Result<Vec<u8>> {
    let (dir, source) = temp_source(source_bytes, ext)?;
    let destination = dir
        .path()
        .join(format!("edited.{}", encoding.format.extension()));
    let has_custom = ops.iter().any(|op| !matches!(op, BridgeOp::Legacy(_)));
    if has_custom {
        export_with_raster_ops(dir.path(), &source, &destination, ops, encoding)?;
    } else {
        let legacy: Vec<Op> = ops
            .into_iter()
            .filter_map(|op| match op {
                BridgeOp::Legacy(op) => Some(op),
                _ => None,
            })
            .collect();
        export(&source, &destination, false, None, &legacy, encoding)?;
    }
    fs::read(&destination).context("读取导出图片失败")
}

fn encode_gif_rgba(rgba: &RgbaImage) -> Result<Vec<u8>> {
    let (width, height) = rgba.dimensions();
    ensure!(width > 0 && height > 0, "GIF 导出尺寸无效");
    let mut output = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut output);
        encoder.encode(rgba.as_raw(), width, height, ExtendedColorType::Rgba8)?;
    }
    Ok(output)
}

fn encode_ico_rgba(rgba: &RgbaImage) -> Result<Vec<u8>> {
    let (width, height) = rgba.dimensions();
    ensure!(width > 0 && height > 0, "ICO 导出尺寸无效");
    // ICO 帧是方形画布；先把当前合成图等比适配进 256×256 透明画布，再生成常用尺寸。
    let scale = 256.0 / f64::from(width.max(height));
    let fit_width = ((f64::from(width) * scale).round() as u32).clamp(1, 256);
    let fit_height = ((f64::from(height) * scale).round() as u32).clamp(1, 256);
    let fitted = imageops::resize(rgba, fit_width, fit_height, FilterType::Lanczos3);
    let mut square = RgbaImage::from_pixel(256, 256, Rgba([0, 0, 0, 0]));
    imageops::overlay(
        &mut square,
        &fitted,
        i64::from((256 - fit_width) / 2),
        i64::from((256 - fit_height) / 2),
    );
    let mut frames = Vec::new();
    for size in [16u32, 32, 48, 64, 128, 256] {
        let frame = if size == 256 {
            square.clone()
        } else {
            imageops::resize(&square, size, size, FilterType::Lanczos3)
        };
        frames.push(IcoFrame::as_png(
            frame.as_raw(),
            size,
            size,
            ExtendedColorType::Rgba8,
        )?);
    }
    let mut output = Vec::new();
    IcoEncoder::new(&mut output).encode_images(&frames)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};

    fn source_png() -> Vec<u8> {
        let img = RgbaImage::from_pixel(120, 80, Rgba([20, 40, 80, 255]));
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn patterned_png() -> Vec<u8> {
        let img = RgbaImage::from_fn(120, 80, |x, y| {
            Rgba([
                ((x * 13 + y * 3) % 256) as u8,
                ((x * 5 + y * 11) % 256) as u8,
                (((x / 3 + y / 2) % 2) * 255) as u8,
                255,
            ])
        });
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn quadrant_png() -> Vec<u8> {
        let img = RgbaImage::from_fn(120, 80, |x, y| {
            Rgba(match (x < 60, y < 40) {
                (true, true) => [220, 30, 30, 255],
                (false, true) => [30, 200, 40, 255],
                (true, false) => [30, 60, 220, 255],
                (false, false) => [220, 200, 30, 255],
            })
        });
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn preview_returns_decodable_png() {
        let bytes = source_png();
        let png = preview_png(&bytes, "png").unwrap();
        let decoded = image::load_from_memory(&png).unwrap();
        assert!(decoded.width() > 0 && decoded.height() > 0);
        assert_eq!(decoded.width() * 2, decoded.height() * 3);
    }

    #[test]
    fn export_applies_shapes_at_original_resolution() {
        let bytes = source_png();
        let ops = r#"[
            {"type":"stroke","points":[[0.5,0.2],[0.5,0.8]],"color":16777215,"width":0.1},
            {"type":"rectangle","region":[[0.1,0.1],[0.9,0.9]],"color":16711680,"width":0.02}
        ]"#;
        let png = export_copy(&bytes, "png", ops, "png", 0).unwrap();
        let result = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(result.dimensions(), (120, 80));
        let center = result.get_pixel(60, 40);
        assert!(center[0] > 240 && center[1] > 240 && center[2] > 240);
        let original = source_png();
        let decoded = image::load_from_memory(&original).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(10, 40), &Rgba([20, 40, 80, 255]));
        assert_ne!(result.get_pixel(12, 8), &Rgba([20, 40, 80, 255]));
    }

    #[test]
    fn export_applies_spatial_and_region_operations_in_order() {
        let bytes = source_png();
        let ops = r#"[
            {"type":"mosaic","region":[[0.0,0.0],[0.5,0.5]],"size":0.2},
            {"type":"gaussian","region":[[0.5,0.0],[1.0,0.5]],"sigma":0.05},
            {"type":"border","color":16711680,"width":0.05},
            {"type":"clockwise"},
            {"type":"flip_horizontal"},
            {"type":"crop","region":[[0.0,0.0],[0.5,1.0]]}
        ]"#;
        let png = export_copy(&bytes, "png", ops, "png", 0).unwrap();
        let decoded = image::load_from_memory(&png).unwrap();
        // 120x80 clockwise -> 80x120, half-width crop -> 40x120.
        assert_eq!((decoded.width(), decoded.height()), (40, 120));
    }

    #[test]
    fn export_applies_adjust_and_pixel_erase() {
        let bytes = source_png();
        let adjusted = export_copy(
            &bytes,
            "png",
            r#"[{"type":"adjust","brightness":0.5,"contrast":0.0,"saturation":0.0,"temperature":0.0}]"#,
            "png",
            0,
        )
        .unwrap();
        let image = image::load_from_memory(&adjusted).unwrap().to_rgba8();
        let pixel = image.get_pixel(60, 40);
        assert!(pixel[0] > 90 && pixel[1] > 110 && pixel[2] > 150);
        assert_eq!(pixel[3], 255);

        let erased = export_copy(
            &bytes,
            "png",
            r#"[{"type":"pixel_erase","points":[[0.5,0.5]],"width":0.4}]"#,
            "png",
            0,
        )
        .unwrap();
        let image = image::load_from_memory(&erased).unwrap().to_rgba8();
        assert_eq!(image.get_pixel(60, 40)[3], 0);
        assert_eq!(image.get_pixel(0, 0)[3], 255);
    }

    #[test]
    fn export_adjust_rotates_hue_with_legacy_default() {
        let bytes = source_png();
        let positive = export_copy(
            &bytes,
            "png",
            r#"[{"type":"adjust","brightness":0.0,"contrast":0.0,"saturation":0.0,"temperature":0.0,"hue":120.0}]"#,
            "png",
            0,
        )
        .unwrap();
        let positive = image::load_from_memory(&positive).unwrap().to_rgba8();
        let pixel = positive.get_pixel(60, 40);
        assert!(pixel[0] > 70 && pixel[1] < 45 && pixel[2] < 50, "{pixel:?}");
        assert_eq!(pixel[3], 255);

        let negative = export_copy(
            &bytes,
            "png",
            r#"[{"type":"adjust","brightness":0.0,"contrast":0.0,"saturation":0.0,"temperature":0.0,"hue":-120.0}]"#,
            "png",
            0,
        )
        .unwrap();
        let negative = image::load_from_memory(&negative).unwrap().to_rgba8();
        let pixel = negative.get_pixel(60, 40);
        assert!(pixel[1] > 70 && pixel[0] < 50 && pixel[2] < 50, "{pixel:?}");

        let legacy = export_copy(
            &bytes,
            "png",
            r#"[{"type":"adjust","brightness":0.0,"contrast":0.0,"saturation":0.0,"temperature":0.0}]"#,
            "png",
            0,
        )
        .unwrap();
        let legacy = image::load_from_memory(&legacy).unwrap().to_rgba8();
        assert_eq!(legacy.get_pixel(60, 40), &Rgba([20, 40, 80, 255]));
    }

    #[test]
    fn export_applies_brush_mosaic_and_gaussian() {
        let bytes = patterned_png();
        let source = image::load_from_memory(&bytes).unwrap().to_rgba8();
        let cases = [
            r#"[{"type":"mosaic_brush","points":[[0.3,0.5],[0.7,0.5]],"width":0.16,"size":0.12}]"#,
            r#"[{"type":"gaussian_brush","points":[[0.3,0.5],[0.7,0.5]],"width":0.16,"sigma":0.08}]"#,
        ];
        for ops in cases {
            let png = export_copy(&bytes, "png", ops, "png", 0).unwrap();
            let result = image::load_from_memory(&png).unwrap().to_rgba8();
            assert_eq!(result.dimensions(), (120, 80));
            assert_ne!(result.get_pixel(60, 40), source.get_pixel(60, 40));
            assert_eq!(result.get_pixel(60, 40)[3], 255);
            assert_eq!(result.get_pixel(2, 2), source.get_pixel(2, 2));
            assert_eq!(result.get_pixel(118, 78), source.get_pixel(118, 78));
        }
    }

    #[test]
    fn export_applies_free_rotation() {
        let bytes = quadrant_png();

        let clockwise = export_copy(
            &bytes,
            "png",
            r#"[{"type":"rotate_free","angle":90}]"#,
            "png",
            0,
        )
        .unwrap();
        let clockwise = image::load_from_memory(&clockwise).unwrap().to_rgba8();
        assert_eq!(clockwise.dimensions(), (80, 120));
        assert_eq!(clockwise.get_pixel(2, 2), &Rgba([30, 60, 220, 255]));
        assert_eq!(clockwise.get_pixel(77, 2), &Rgba([220, 30, 30, 255]));

        let arbitrary = export_copy(
            &bytes,
            "png",
            r#"[{"type":"rotate_free","angle":30}]"#,
            "png",
            0,
        )
        .unwrap();
        let arbitrary = image::load_from_memory(&arbitrary).unwrap().to_rgba8();
        let dims = free_rotation_dimensions(120, 80, 30.0);
        assert_eq!(arbitrary.dimensions(), dims);
        assert_eq!(arbitrary.get_pixel(0, 0)[3], 0);
        let radians = 30f32.to_radians();
        let (sin, cos) = radians.sin_cos();
        let dx = 30.5 - 60.0;
        let dy = 20.5 - 40.0;
        let ox = (dims.0 as f32 / 2.0 + cos * dx - sin * dy).floor() as u32;
        let oy = (dims.1 as f32 / 2.0 + sin * dx + cos * dy).floor() as u32;
        let red = arbitrary.get_pixel(ox, oy);
        assert!(red[0] > 150 && red[1] < 100 && red[2] < 100, "{red:?}");
        assert_eq!(arbitrary.get_pixel(dims.0 / 2, dims.1 / 2)[3], 255);

        let identity = export_copy(
            &bytes,
            "png",
            r#"[{"type":"rotate_free","angle":0}]"#,
            "png",
            0,
        )
        .unwrap();
        let identity = image::load_from_memory(&identity).unwrap().to_rgba8();
        assert_eq!(identity.dimensions(), (120, 80));
        assert_eq!(identity.get_pixel(30, 20), &Rgba([220, 30, 30, 255]));
        let parsed = parse_ops(r#"[{"type":"rotate_free","angle":450}]"#).unwrap();
        assert!(matches!(
            parsed.as_slice(),
            [BridgeOp::RotateFree { angle }] if (*angle - 90.0).abs() < 1e-4
        ));

        let mixed = export_copy(
            &bytes,
            "png",
            r#"[
                {"type":"stroke","points":[[0.5,0.1],[0.5,0.9]],"color":16777215,"width":0.2},
                {"type":"rotate_free","angle":90},
                {"type":"rotate_free","angle":-90},
                {"type":"crop","region":[[0.0,0.0],[0.5,1.0]]}
            ]"#,
            "png",
            0,
        )
        .unwrap();
        let mixed = image::load_from_memory(&mixed).unwrap().to_rgba8();
        assert_eq!(mixed.dimensions(), (60, 80));
        assert_eq!(mixed.get_pixel(2, 2), &Rgba([220, 30, 30, 255]));
    }

    #[test]
    fn export_applies_selection_moves() {
        let bytes = quadrant_png();

        let rectangle = export_copy(
            &bytes,
            "png",
            r#"[{"type":"move_selection","shape":"rectangle","region":[[0.1,0.1],[0.3,0.5]],"offset":[0.35,0.0]}]"#,
            "png",
            0,
        )
        .unwrap();
        let rectangle = image::load_from_memory(&rectangle).unwrap().to_rgba8();
        assert_eq!(rectangle.dimensions(), (120, 80));
        assert_eq!(rectangle.get_pixel(20, 20)[3], 0);
        assert_eq!(rectangle.get_pixel(62, 20), &Rgba([220, 30, 30, 255]));
        assert_eq!(rectangle.get_pixel(50, 20), &Rgba([220, 30, 30, 255]));
        assert_eq!(rectangle.get_pixel(80, 20), &Rgba([30, 200, 40, 255]));

        let ellipse = export_copy(
            &bytes,
            "png",
            r#"[{"type":"move_selection","shape":"ellipse","region":[[0.55,0.1],[0.85,0.5]],"offset":[0.0,0.4]}]"#,
            "png",
            0,
        )
        .unwrap();
        let ellipse = image::load_from_memory(&ellipse).unwrap().to_rgba8();
        assert_eq!(ellipse.dimensions(), (120, 80));
        assert_eq!(ellipse.get_pixel(84, 24)[3], 0);
        assert_eq!(ellipse.get_pixel(84, 56), &Rgba([30, 200, 40, 255]));
        assert_eq!(ellipse.get_pixel(66, 8), &Rgba([30, 200, 40, 255]));
        assert_eq!(ellipse.get_pixel(66, 40), &Rgba([220, 200, 30, 255]));

        let identity = export_copy(
            &bytes,
            "png",
            r#"[{"type":"move_selection","shape":"rectangle","region":[[0.1,0.1],[0.3,0.5]],"offset":[0.0,0.0]}]"#,
            "png",
            0,
        )
        .unwrap();
        let identity = image::load_from_memory(&identity).unwrap().to_rgba8();
        assert_eq!(identity.get_pixel(20, 20), &Rgba([220, 30, 30, 255]));
        assert_eq!(identity.dimensions(), (120, 80));
    }

    #[test]
    fn export_applies_polygon_selection_moves() {
        let bytes = quadrant_png();
        let triangle = r#"[[0.55,0.1],[0.85,0.1],[0.85,0.5]]"#;

        let moved = export_copy(
            &bytes,
            "png",
            &format!(
                r#"[{{"type":"move_selection","shape":"polygon","region":[[0.55,0.1],[0.85,0.5]],"offset":[0.0,0.4],"points":{triangle}}}]"#
            ),
            "png",
            0,
        )
        .unwrap();
        let moved = image::load_from_memory(&moved).unwrap().to_rgba8();
        assert_eq!(moved.dimensions(), (120, 80));
        // The triangle's interior was lifted and moved down by 32 pixels.
        assert_eq!(moved.get_pixel(96, 24)[3], 0);
        assert_eq!(moved.get_pixel(96, 56), &Rgba([30, 200, 40, 255]));
        // Pixels inside the old rectangular bounds but outside the polygon stay.
        assert_eq!(moved.get_pixel(67, 36), &Rgba([30, 200, 40, 255]));

        let identity = export_copy(
            &bytes,
            "png",
            &format!(
                r#"[{{"type":"move_selection","shape":"polygon","region":[[0.55,0.1],[0.85,0.5]],"offset":[0.0,0.0],"points":{triangle}}}]"#
            ),
            "png",
            0,
        )
        .unwrap();
        let identity = image::load_from_memory(&identity).unwrap().to_rgba8();
        assert_eq!(identity.get_pixel(96, 24), &Rgba([30, 200, 40, 255]));
    }

    #[test]
    fn export_clears_selected_pixels() {
        let bytes = quadrant_png();

        let rectangle = export_copy(
            &bytes,
            "png",
            r#"[{"type":"clear_selection","shape":"rectangle","region":[[0.55,0.1],[0.85,0.3]]}]"#,
            "png",
            0,
        )
        .unwrap();
        let rectangle = image::load_from_memory(&rectangle).unwrap().to_rgba8();
        assert_eq!(rectangle.dimensions(), (120, 80));
        assert_eq!(rectangle.get_pixel(72, 16)[3], 0);
        assert_eq!(rectangle.get_pixel(108, 16), &Rgba([30, 200, 40, 255]));

        let ellipse = export_copy(
            &bytes,
            "png",
            r#"[{"type":"clear_selection","shape":"ellipse","region":[[0.55,0.1],[0.85,0.5]]}]"#,
            "png",
            0,
        )
        .unwrap();
        let ellipse = image::load_from_memory(&ellipse).unwrap().to_rgba8();
        assert_eq!(ellipse.get_pixel(84, 24)[3], 0);
        assert_eq!(ellipse.get_pixel(66, 8), &Rgba([30, 200, 40, 255]));

        let triangle = r#"[[0.55,0.1],[0.85,0.1],[0.85,0.5]]"#;
        let polygon = export_copy(
            &bytes,
            "png",
            &format!(
                r#"[{{"type":"clear_selection","shape":"polygon","region":[[0.55,0.1],[0.85,0.5]],"points":{triangle}}}]"#
            ),
            "png",
            0,
        )
        .unwrap();
        let polygon = image::load_from_memory(&polygon).unwrap().to_rgba8();
        assert_eq!(polygon.get_pixel(96, 24)[3], 0);
        assert_eq!(polygon.get_pixel(67, 36), &Rgba([30, 200, 40, 255]));
    }

    #[test]
    fn export_fills_selected_pixels() {
        let bytes = quadrant_png();
        // 0xD946EF: magenta, shifted into RGB channels by the fill op.
        const FILL_COLOR: u32 = 14_239_471;
        let expected = Rgba([0xD9, 0x46, 0xEF, 255]);

        let rectangle = export_copy(
            &bytes,
            "png",
            r#"[{"type":"fill_selection","shape":"rectangle","region":[[0.55,0.1],[0.85,0.3]],"color":14239471}]"#,
            "png",
            0,
        )
        .unwrap();
        let rectangle = image::load_from_memory(&rectangle).unwrap().to_rgba8();
        assert_eq!(rectangle.dimensions(), (120, 80));
        assert_eq!(rectangle.get_pixel(72, 16), &expected);
        assert_eq!(rectangle.get_pixel(108, 16), &Rgba([30, 200, 40, 255]));

        let ellipse = export_copy(
            &bytes,
            "png",
            r#"[{"type":"fill_selection","shape":"ellipse","region":[[0.55,0.1],[0.85,0.5]],"color":14239471}]"#,
            "png",
            0,
        )
        .unwrap();
        let ellipse = image::load_from_memory(&ellipse).unwrap().to_rgba8();
        assert_eq!(ellipse.get_pixel(84, 24), &expected);
        assert_eq!(ellipse.get_pixel(66, 8), &Rgba([30, 200, 40, 255]));

        let triangle = r#"[[0.55,0.1],[0.85,0.1],[0.85,0.5]]"#;
        let polygon = export_copy(
            &bytes,
            "png",
            &format!(
                r#"[{{"type":"fill_selection","shape":"polygon","region":[[0.55,0.1],[0.85,0.5]],"points":{triangle},"color":{FILL_COLOR}}}]"#
            ),
            "png",
            0,
        )
        .unwrap();
        let polygon = image::load_from_memory(&polygon).unwrap().to_rgba8();
        assert_eq!(polygon.get_pixel(96, 24), &expected);
        assert_eq!(polygon.get_pixel(67, 36), &Rgba([30, 200, 40, 255]));

        let transparent = RgbaImage::from_pixel(20, 20, Rgba([0, 0, 0, 0]));
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(transparent)
            .write_to(&mut encoded, ImageFormat::Png)
            .unwrap();
        let filled_transparent = export_copy(
            encoded.get_ref(),
            "png",
            r#"[{"type":"fill_selection","shape":"rectangle","region":[[0.25,0.25],[0.75,0.75]],"color":14239471}]"#,
            "png",
            0,
        )
        .unwrap();
        let filled_transparent = image::load_from_memory(&filled_transparent)
            .unwrap()
            .to_rgba8();
        assert_eq!(filled_transparent.get_pixel(10, 10), &expected);
        assert_eq!(filled_transparent.get_pixel(0, 0), &Rgba([0, 0, 0, 0]));

        assert!(
            parse_ops(
                r#"[{"type":"fill_selection","shape":"rectangle","region":[[0.1,0.1],[0.9,0.9]],"color":16777216}]"#
            )
            .is_err()
        );
        assert!(
            parse_ops(
                r#"[{"type":"fill_selection","shape":"polygon","region":[[0.1,0.1],[0.9,0.9]],"points":[[0.1,0.1],[0.9,0.1]],"color":0}]"#
            )
            .is_err()
        );
    }

    #[test]
    fn export_extracts_selected_pixels() {
        let bytes = quadrant_png();

        let rectangle = export_copy(
            &bytes,
            "png",
            r#"[{"type":"extract_selection","shape":"rectangle","region":[[0.55,0.1],[0.85,0.3]]}]"#,
            "png",
            0,
        )
        .unwrap();
        let rectangle = image::load_from_memory(&rectangle).unwrap().to_rgba8();
        assert_eq!(rectangle.dimensions(), (36, 16));
        assert_eq!(rectangle.get_pixel(0, 0), &Rgba([30, 200, 40, 255]));
        assert_eq!(rectangle.get_pixel(35, 15), &Rgba([30, 200, 40, 255]));

        let ellipse = export_copy(
            &bytes,
            "png",
            r#"[{"type":"extract_selection","shape":"ellipse","region":[[0.55,0.1],[0.85,0.5]]}]"#,
            "png",
            0,
        )
        .unwrap();
        let ellipse = image::load_from_memory(&ellipse).unwrap().to_rgba8();
        assert_eq!(ellipse.dimensions(), (36, 32));
        assert_eq!(ellipse.get_pixel(18, 16), &Rgba([30, 200, 40, 255]));
        assert_eq!(ellipse.get_pixel(0, 0)[3], 0);

        let triangle = r#"[[0.55,0.1],[0.85,0.1],[0.85,0.5]]"#;
        let polygon = export_copy(
            &bytes,
            "png",
            &format!(
                r#"[{{"type":"extract_selection","shape":"polygon","region":[[0.55,0.1],[0.85,0.5]],"points":{triangle}}}]"#
            ),
            "png",
            0,
        )
        .unwrap();
        let polygon = image::load_from_memory(&polygon).unwrap().to_rgba8();
        assert_eq!(polygon.dimensions(), (36, 32));
        assert_eq!(polygon.get_pixel(30, 16), &Rgba([30, 200, 40, 255]));
        assert_eq!(polygon.get_pixel(1, 28)[3], 0);

        assert!(
            parse_ops(
                r#"[{"type":"extract_selection","shape":"polygon","region":[[0.1,0.1],[0.9,0.9]],"points":[[0.1,0.1],[0.9,0.1]]}]"#
            )
            .is_err()
        );
    }

    #[test]
    fn export_supports_gif_and_multi_size_ico() {
        let bytes = source_png();
        let gif = export_copy(&bytes, "png", "[]", "gif", 0).unwrap();
        assert!(gif.starts_with(b"GIF8"));
        let gif_image = image::load_from_memory(&gif).unwrap().to_rgba8();
        assert_eq!(gif_image.dimensions(), (120, 80));
        assert_eq!(gif_image.get_pixel(60, 40), &Rgba([20, 40, 80, 255]));

        // Extra output formats must run the same full-resolution raster pipeline.
        let adjusted = export_copy(
            &bytes,
            "png",
            r#"[{"type":"adjust","brightness":-0.25,"contrast":0.0,"saturation":0.0,"temperature":0.0}]"#,
            "gif",
            0,
        )
        .unwrap();
        let adjusted = image::load_from_memory(&adjusted).unwrap().to_rgba8();
        assert_ne!(adjusted.get_pixel(60, 40), &Rgba([20, 40, 80, 255]));

        let ico = export_copy(&bytes, "png", "[]", "ico", 0).unwrap();
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]), 6);
        for (index, width) in [16u8, 32, 48, 64, 128, 0].into_iter().enumerate() {
            let entry = 6 + index * 16;
            assert_eq!(ico[entry], width);
            assert_eq!(ico[entry + 1], width);
        }
        let icon = image::load_from_memory(&ico).unwrap().to_rgba8();
        assert_eq!(icon.dimensions(), (256, 256));
        assert_eq!(icon.get_pixel(128, 128), &Rgba([20, 40, 80, 255]));
        assert_eq!(icon.get_pixel(0, 0)[3], 0);
    }

    #[test]
    fn export_can_write_single_image_pdf() {
        let bytes = quadrant_png();
        let pdf = export_copy(&bytes, "png", "[]", "pdf", 90).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.7\n"));
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/Type /Catalog"));
        assert!(text.contains("/Count 1"));
        assert!(text.contains("/Filter /DCTDecode"));
        assert!(text.contains("/MediaBox [0 0 57.60000 38.40000]"));

        let cropped = export_copy(
            &bytes,
            "png",
            r#"[{"type":"crop","region":[[0.25,0.25],[0.75,0.75]]}]"#,
            "pdf",
            0,
        )
        .unwrap();
        let cropped_text = String::from_utf8_lossy(&cropped);
        assert!(cropped_text.contains("/MediaBox [0 0 28.80000 19.20000]"));
        assert!(cropped_text.contains("/Count 1"));
        assert!(!cropped_text.contains("/Count 2"));
    }

    #[test]
    fn rejects_bad_operations_and_formats() {
        let bytes = source_png();
        assert!(export_copy(&bytes, "png", r#"[{"type":"stroke","points":[[0.1,0.2]],"color":0,"width":0.1},{"type":"mosaic","region":[[0,0],[1,1]]}]"#, "png", 0).is_err());
        assert!(
            parse_ops("[{\"type\":\"stroke\",\"points\":[[\"x\",0]],\"color\":0,\"width\":0.1}]")
                .is_err()
        );
        assert!(parse_ops("[{\"type\":\"crop\",\"region\":[[\"x\",0],[1,1]]}]").is_err());
        assert!(parse_ops("[{\"type\":\"mosaic\",\"region\":[[0,0],[1,1]]}]").is_err());
        assert!(parse_ops("[{\"type\":\"pixel_erase\",\"points\":[],\"width\":0.1}]").is_err());
        assert!(
            parse_ops("[{\"type\":\"mosaic_brush\",\"points\":[],\"width\":0.1,\"size\":0.1}]")
                .is_err()
        );
        assert!(
            parse_ops("[{\"type\":\"gaussian_brush\",\"points\":[],\"width\":0.1,\"sigma\":0.1}]")
                .is_err()
        );
        assert!(
            parse_ops("[{\"type\":\"mosaic_brush\",\"points\":[[0.5,0.5]],\"width\":0.1}]")
                .is_err()
        );
        assert!(
            parse_ops("[{\"type\":\"gaussian_brush\",\"points\":[[0.5,0.5]],\"width\":0.1}]")
                .is_err()
        );
        assert!(
            parse_ops(
                "[{\"type\":\"adjust\",\"brightness\":0.1,\"contrast\":0.0,\"saturation\":0.0}]"
            )
            .is_err()
        );
        assert!(
            parse_ops(
                "[{\"type\":\"adjust\",\"brightness\":0.0,\"contrast\":0.0,\"saturation\":0.0,\"temperature\":0.0,\"hue\":\"x\"}]"
            )
            .is_err()
        );
        assert!(parse_ops("[{\"type\":\"rotate_free\"}]").is_err());
        assert!(parse_ops("[{\"type\":\"rotate_free\",\"angle\":\"x\"}]").is_err());
        assert!(
            parse_ops(
                "[{\"type\":\"move_selection\",\"shape\":\"star\",\"region\":[[0,0],[1,1]],\"offset\":[0.1,0]}]"
            )
            .is_err()
        );
        assert!(
            parse_ops(
                "[{\"type\":\"move_selection\",\"shape\":\"rectangle\",\"region\":[[0,0],[1,1]]}]"
            )
            .is_err()
        );
        assert!(
            parse_ops(
                "[{\"type\":\"move_selection\",\"shape\":\"polygon\",\"region\":[[0.1,0.1],[0.9,0.9]],\"offset\":[0.1,0],\"points\":[[0.1,0.1],[0.9,0.1]]}]"
            )
            .is_err()
        );
        assert!(
            export_copy(
                &bytes,
                "png",
                "[{\"type\":\"move_selection\",\"shape\":\"polygon\",\"region\":[[0.1,0.1],[0.9,0.9]],\"offset\":[0.1,0],\"points\":[[0.1,0.1],[0.5,0.5],[0.9,0.9]]}]",
                "png",
                0,
            )
            .is_err()
        );
        assert!(
            parse_ops(
                "[{\"type\":\"clear_selection\",\"shape\":\"polygon\",\"region\":[[0.1,0.1],[0.9,0.9]],\"points\":[[0.1,0.1],[0.9,0.1]]}]"
            )
            .is_err()
        );
        assert!(
            export_copy(
                &bytes,
                "png",
                "[{\"type\":\"clear_selection\",\"shape\":\"polygon\",\"region\":[[0.1,0.1],[0.9,0.9]],\"points\":[[0.1,0.1],[0.5,0.5],[0.9,0.9]]}]",
                "png",
                0,
            )
            .is_err()
        );
        assert!(format_from_name("exe").is_err());
        assert!(export_copy(&bytes, "png", "[]", "png", 0).is_ok());
    }

    fn bgra_quadrants() -> Vec<u8> {
        let (width, height) = (120u32, 80u32);
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let (r, g, b) = match (x < width / 2, y < height / 2) {
                    (true, true) => (220u8, 30u8, 30u8),
                    (true, false) => (220, 200, 30),
                    (false, true) => (30, 200, 40),
                    (false, false) => (30, 60, 220),
                };
                let i = ((y * width + x) * 4) as usize;
                pixels[i] = b;
                pixels[i + 1] = g;
                pixels[i + 2] = r;
                pixels[i + 3] = 255;
            }
        }
        pixels
    }

    fn close(pixel: &Rgba<u8>, expected: [u8; 3], tolerance: i16) {
        for (channel, expected) in pixel.0[..3].iter().zip(expected) {
            assert!(
                (*channel as i16 - expected as i16).abs() <= tolerance,
                "pixel {:?} differs from {:?} by more than {tolerance}",
                pixel.0,
                expected
            );
        }
        assert_eq!(pixel[3], 255);
    }

    #[test]
    fn encodes_bgra_to_webp_and_jpeg_with_quality() {
        let pixels = bgra_quadrants();
        let lossless = encode_bgra(120, 80, &pixels, "webp", 0).unwrap();
        assert_eq!(&lossless[..4], b"RIFF");
        assert_eq!(&lossless[8..12], b"WEBP");
        let decoded = image::load_from_memory(&lossless).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (120, 80));
        assert_eq!(decoded.get_pixel(30, 20), &Rgba([220, 30, 30, 255]));
        assert_eq!(decoded.get_pixel(30, 60), &Rgba([220, 200, 30, 255]));
        assert_eq!(decoded.get_pixel(90, 20), &Rgba([30, 200, 40, 255]));
        assert_eq!(decoded.get_pixel(90, 60), &Rgba([30, 60, 220, 255]));

        let lossy = encode_bgra(120, 80, &pixels, "webp", 85).unwrap();
        assert_ne!(lossy, lossless);
        let decoded = image::load_from_memory(&lossy).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (120, 80));
        close(decoded.get_pixel(30, 20), [220, 30, 30], 15);
        close(decoded.get_pixel(90, 20), [30, 200, 40], 15);
        close(decoded.get_pixel(90, 60), [30, 60, 220], 15);

        let jpeg_low = encode_bgra(120, 80, &pixels, "jpg", 20).unwrap();
        let jpeg_high = encode_bgra(120, 80, &pixels, "jpeg", 95).unwrap();
        assert_eq!(&jpeg_low[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpeg_high[..2], &[0xFF, 0xD8]);
        assert!(
            jpeg_high.len() > jpeg_low.len(),
            "JPEG quality should affect size"
        );
        let decoded = image::load_from_memory(&jpeg_high).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (120, 80));
        close(decoded.get_pixel(30, 20), [220, 30, 30], 15);
        close(decoded.get_pixel(90, 20), [30, 200, 40], 15);
        let jpeg_default = encode_bgra(120, 80, &pixels, "jpg", 0).unwrap();
        assert_eq!(&jpeg_default[..2], &[0xFF, 0xD8]);

        let png = encode_bgra(120, 80, &pixels, "png", 0).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (120, 80));
        assert_eq!(decoded.get_pixel(90, 60), &Rgba([30, 60, 220, 255]));

        assert!(encode_bgra(120, 80, &pixels, "exe", 90).is_err());
        assert!(encode_bgra(0, 80, &pixels, "png", 90).is_err());
        assert!(encode_bgra(120, 80, &pixels[..pixels.len() - 4], "png", 90).is_err());
    }
}
