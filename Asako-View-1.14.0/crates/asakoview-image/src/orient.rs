//! 手机竖拍照片、画布旋转和导出复用同一套直角旋转。整张图片按列逐像素
//! 写入会跨行跳跃，分成窄条可在 CPU 缓存中复用相邻像素，并行写入互不重叠的行。
use image::{DynamicImage, GenericImageView, RgbaImage, metadata::Orientation};
use rayon::prelude::*;

/// 将 Orientation 编码为二面体群 D4 标准形式：(顺时针 90° 次数, 是否先水平翻转)。
fn to_d4(o: Orientation) -> (u8, bool) {
    use Orientation::*;
    match o {
        NoTransforms => (0, false),
        Rotate90 => (1, false),
        Rotate180 => (2, false),
        Rotate270 => (3, false),
        FlipHorizontal => (0, true),
        Rotate270FlipH => (1, true),
        FlipVertical => (2, true),
        Rotate90FlipH => (3, true),
    }
}

fn from_d4(rot: u8, flip: bool) -> Orientation {
    use Orientation::*;
    match (rot % 4, flip) {
        (0, false) => NoTransforms,
        (1, false) => Rotate90,
        (2, false) => Rotate180,
        (3, false) => Rotate270,
        (0, true) => FlipHorizontal,
        (1, true) => Rotate270FlipH,
        (2, true) => FlipVertical,
        (3, true) => Rotate90FlipH,
        _ => unreachable!(),
    }
}

/// 合成两次方向变换：等价于先执行 `first` 再执行 `second`，避免分块读取时做两次整块转置与分配。
pub(super) fn compose(first: Orientation, second: Orientation) -> Orientation {
    let (r1, f1) = to_d4(first);
    let (r2, f2) = to_d4(second);
    if f2 {
        from_d4((r2 + 4 - r1) % 4, !f1)
    } else {
        from_d4((r2 + r1) % 4, f1)
    }
}

pub(super) fn apply(mut image: DynamicImage, orientation: Orientation) -> RgbaImage {
    match orientation {
        Orientation::NoTransforms => image.into_rgba8(),
        Orientation::Rotate90 => rotate(image.into_rgba8(), 1),
        Orientation::Rotate180 => rotate(image.into_rgba8(), 2),
        Orientation::Rotate270 => rotate(image.into_rgba8(), 3),
        Orientation::Rotate90FlipH => {
            let mut img = image.into_rgba8();
            image::imageops::flip_horizontal_in_place(&mut img);
            rotate(img, 3)
        }
        Orientation::Rotate270FlipH => {
            let mut img = image.into_rgba8();
            image::imageops::flip_horizontal_in_place(&mut img);
            rotate(img, 1)
        }
        _ => {
            image.apply_orientation(orientation);
            image.into_rgba8()
        }
    }
}

/// 从原像素顺时针转 turns 个直角。没有插值，0° 和 180° 不申请新画布。
pub fn rotate(mut image: RgbaImage, turns: u8) -> RgbaImage {
    let (w, h) = image.dimensions();
    let clockwise = match turns % 4 {
        0 => return image,
        2 => {
            image.as_mut().as_chunks_mut::<4>().0[..w as usize * h as usize].reverse();
            return image;
        }
        n => n == 1,
    };
    let mut dst = image.buffer_with_dimensions(h, w);
    if w == 0 || h == 0 {
        return dst;
    }
    let (w, h) = (w as usize, h as usize);
    let src = &image.as_raw().as_chunks::<4>().0[..w * h];
    // 连续 16 个 RGBA 像素恰好一条 64 字节缓存行。每个任务读取原图的
    // 一束列，写成目标图的 16 行；尾束不足 16 行时按实际行数处理。
    const BAND: usize = 16;
    let transpose = |(band, out): (usize, &mut [[u8; 4]])| {
        let rows = out.len() / h;
        let x = if clockwise {
            band * BAND
        } else {
            w - band * BAND - rows
        };
        for (y, row) in src.chunks_exact(w).enumerate() {
            let column = if clockwise { h - 1 - y } else { y };
            for (i, &value) in row[x..x + rows].iter().enumerate() {
                let r = if clockwise { i } else { rows - 1 - i };
                out[r * h + column] = value;
            }
        }
    };
    let pixels = dst.as_mut().as_chunks_mut::<4>().0;
    if pixels.len() < 256 * 256 {
        pixels.chunks_mut(h * BAND).enumerate().for_each(transpose);
    } else {
        pixels
            .par_chunks_mut(h * BAND)
            .enumerate()
            .for_each(transpose);
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, imageops};

    #[test]
    fn rotations_agree_with_reference_including_partial_bands() {
        for (w, h) in [(1, 1), (1, 23), (31, 1), (32, 12), (257, 269)] {
            let image = RgbaImage::from_fn(w, h, |x, y| Rgba([x as u8, y as u8, 6, (x + y) as u8]));
            assert_eq!(rotate(image.clone(), 1), imageops::rotate90(&image));
            assert_eq!(rotate(image.clone(), 2), imageops::rotate180(&image));
            assert_eq!(rotate(image.clone(), 3), imageops::rotate270(&image));
            assert_eq!(rotate(image.clone(), 4), image);
        }
    }

    #[test]
    fn compose_matches_sequential_apply_for_all_d4_pairs() {
        use Orientation::*;
        let all = [
            NoTransforms,
            Rotate90,
            Rotate180,
            Rotate270,
            FlipHorizontal,
            FlipVertical,
            Rotate90FlipH,
            Rotate270FlipH,
        ];
        let image = RgbaImage::from_fn(3, 5, |x, y| {
            Rgba([(x * 50 + 1) as u8, (y * 40 + 2) as u8, 7, 255])
        });
        for a in all {
            for b in all {
                let seq = apply(
                    DynamicImage::ImageRgba8(apply(DynamicImage::ImageRgba8(image.clone()), a)),
                    b,
                );
                let direct = apply(DynamicImage::ImageRgba8(image.clone()), compose(a, b));
                assert_eq!(seq, direct, "mismatch for {a:?} then {b:?}");
            }
        }
    }
}
