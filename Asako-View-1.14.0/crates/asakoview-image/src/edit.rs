//! 非破坏式编辑：只记录相对于「上一步结果」的操作。
//! 因而同一串命令能在小预览、原尺寸像素和不同大小的批量输入间复用，
//! 也不需要为每次撤销保留几百 MB 的原图副本。
pub mod batch_recipe;
pub mod color;
pub mod compose;
pub mod doc;
pub mod geometry;
pub mod raster;
pub mod selection;
pub use raster::{MaskOp, SelectionBrush};
pub use selection::PixelSelection;
pub mod typography;
pub use compose::{
    GridTile, LayerSet, SampleRegion, TileGrid, has_upper_dependency, render_document,
    render_layers_tile, render_region, render_tile, sample_pixel, sample_region, try_render_tile,
};
pub use geometry::Rect as Area;
pub use raster::{EraseTarget, LiveEffectStroke, LiveErase};
pub mod draw;
mod export;
pub use draw::{text_size, text_stamp};
pub use export::{
    Encoding, Format, SourceStamp, encode, export, export_document, overwrite, overwrite_format,
    proof, proof_document_full, suggested_name, suggested_name_with_suffix,
};

use anyhow::{Result, ensure};
use image::{Rgba, RgbaImage, imageops};

/// 0..1 的归一化坐标，左上角为 (0, 0)，右下边界为 (1, 1)。
pub type Pos = (f32, f32);
pub type Region = [Pos; 2];
pub type Dimensions = (u32, u32);

/// 颜色为 0xRRGGBB，粗细、马赛克块大小、模糊标准差和字号均相对短边。
#[derive(Clone, Debug)]
pub enum Op {
    Crop(Region),
    Clockwise,
    CounterClockwise,
    FlipHorizontal,
    FlipVertical,
    Mosaic(Region, f32),
    Gaussian(Region, f32),
    Stroke(Vec<Pos>, u32, f32),
    Arrow(Region, u32, f32),
    Rectangle(Region, u32, f32),
    Ellipse(Region, u32, f32),
    Border(u32, f32),
    Text(Pos, String, u32, f32),
}

#[derive(Clone, Copy)]
struct LegacyArea {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// 使用半开区间。先归一方向，再按最近像素对齐，窄选区至少落到一个像素。
fn area((w, h): Dimensions, [(x0, y0), (x1, y1)]: Region) -> LegacyArea {
    let span = |a: f32, b: f32, side: u32| {
        let start = ((a.min(b) * side as f32).round() as u32).min(side - 1);
        let end = ((a.max(b) * side as f32).round() as u32).clamp(start + 1, side);
        (start, end - start)
    };
    let (x, width) = span(x0, x1, w);
    let (y, height) = span(y0, y1, h);
    LegacyArea {
        x,
        y,
        width,
        height,
    }
}

impl Op {
    /// 原位编辑文字需要回溯后续裁剪，使用与渲染一致的整数原点，避免连续裁剪后偏移。
    pub fn crop_offset(&self, size: Dimensions) -> (u32, u32) {
        if let Self::Crop(r) = self
            && size.0 > 0
            && size.1 > 0
        {
            let a = area(size, *r);
            (a.x, a.y)
        } else {
            (0, 0)
        }
    }

    /// 界面显示原件导出的实际尺寸，不能从低清预览反推，连续裁剪会积累误差。
    pub fn output_size(&self, size: Dimensions) -> Dimensions {
        match self {
            Self::Crop(region) if size.0 > 0 && size.1 > 0 => {
                let a = area(size, *region);
                (a.width, a.height)
            }
            Self::Clockwise | Self::CounterClockwise => (size.1, size.0),
            _ => size,
        }
    }
}

/// 所有权随步骤移交，翻转、打码、标记可直接原地改，不额外复制整图。
pub fn render(mut pixels: RgbaImage, ops: &[Op]) -> Result<RgbaImage> {
    ensure!(pixels.width() != 0 && pixels.height() != 0, "图像尺寸为空");
    for op in ops {
        let (w, h) = pixels.dimensions();
        let short = w.min(h) as f32;
        let scaled = |s: f32| (s.clamp(0., 1.) * short).max(1.);
        match op {
            Op::Crop(region) => {
                let a = area((w, h), *region);
                pixels = imageops::crop_imm(&pixels, a.x, a.y, a.width, a.height).to_image();
            }
            Op::Clockwise => pixels = crate::rotate(pixels, 1),
            Op::CounterClockwise => pixels = crate::rotate(pixels, 3),
            Op::FlipHorizontal => imageops::flip_horizontal_in_place(&mut pixels),
            Op::FlipVertical => imageops::flip_vertical_in_place(&mut pixels),
            Op::Mosaic(r, s) => mosaic(
                &mut pixels,
                area((w, h), *r),
                scaled(*s).round().max(2.) as u32,
            ),
            Op::Gaussian(r, s) => gaussian(&mut pixels, area((w, h), *r), scaled(*s)),
            Op::Stroke(points, rgb, s) => draw::line(&mut pixels, points, *rgb, scaled(*s), false)?,
            Op::Arrow(points, rgb, s) => draw::line(&mut pixels, points, *rgb, scaled(*s), true)?,
            Op::Rectangle(r, rgb, s) | Op::Ellipse(r, rgb, s) => draw::outline(
                &mut pixels,
                *r,
                *rgb,
                scaled(*s),
                matches!(op, Op::Ellipse(..)),
            )?,
            Op::Border(rgb, s) => draw::border(&mut pixels, *rgb, scaled(*s).round() as u32),
            Op::Text(p, text, rgb, s) => draw::text(&mut pixels, *p, text, *rgb, scaled(*s))?,
        }
    }
    Ok(pixels)
}

/// 取块内 alpha 加权均值，而非抽样一个像素；透明区域隐藏的颜色不会污染边缘。
fn mosaic(image: &mut RgbaImage, a: LegacyArea, side: u32) {
    let right = a.x + a.width;
    let bottom = a.y + a.height;
    for y in (a.y..bottom).step_by(side as usize) {
        for x in (a.x..right).step_by(side as usize) {
            let x1 = (x + side).min(right);
            let y1 = (y + side).min(bottom);
            let mut sum = [0u64; 4];
            for j in y..y1 {
                for i in x..x1 {
                    let p = image[(i, j)];
                    let alpha = u64::from(p[3]);
                    for c in 0..3 {
                        sum[c] += u64::from(p[c]) * alpha;
                    }
                    sum[3] += alpha;
                }
            }
            let mut color = Rgba([0; 4]);
            for c in 0..3 {
                color[c] = (sum[c] / sum[3].max(1)) as u8;
            }
            color[3] = (sum[3] / (u64::from(x1 - x) * u64::from(y1 - y))) as u8;
            for j in y..y1 {
                for i in x..x1 {
                    image[(i, j)] = color;
                }
            }
        }
    }
}

/// 只处理框内像素，使用预乘透明度防止产生黑边。大半径用三次盒式滤波近似
/// 高斯（Kovesi）；按横带分块，保留上次写回前的边缘，保证带之间没有接缝。
fn gaussian(pixels: &mut RgbaImage, a: LegacyArea, sigma: f32) {
    let sigma = sigma.min(256.);
    let halo = (4. * sigma).ceil() as u32 + 4;
    let step = (4_000_000 / a.width).max(halo);
    let end = a.y + a.height;
    let mut previous: Option<RgbaImage> = None;
    for y in (a.y..end).step_by(step as usize) {
        let top = y.saturating_sub(halo).max(a.y);
        let bottom = (y + step).min(end);
        let mut src = imageops::crop_imm(pixels, a.x, top, a.width, (bottom + halo).min(end) - top)
            .to_image();
        if let Some(prev) = previous.take() {
            imageops::replace(&mut src, &prev, 0, 0);
        }
        if bottom < end {
            previous =
                Some(imageops::crop_imm(&src, 0, bottom - top - halo, a.width, halo).to_image());
        }
        for p in src.pixels_mut() {
            for c in 0..3 {
                p[c] = ((p[c] as u16 * p[3] as u16 + 127) / 255) as u8;
            }
        }
        let mut result = if sigma <= 8. {
            imageops::blur(&src, sigma)
        } else {
            imageops::fast_blur(&src, sigma)
        };
        for p in result.pixels_mut() {
            if p[3] > 0 && p[3] < 255 {
                let alpha = p[3] as u16;
                for c in 0..3 {
                    p[c] = ((p[c] as u16 * 255 + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
        let strip = imageops::crop_imm(&result, 0, y - top, a.width, bottom - y);
        imageops::replace(pixels, &*strip, a.x.into(), y.into());
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod kernel_tests;
