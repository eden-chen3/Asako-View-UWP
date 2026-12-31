//! 显示层与缩略图的面积降采样。固定二倍时，每级像素面积约为上一级的 1/4，全部预览层合计只增加
//! 约 1/3 原图大小；拿到最小层后反向交给画布，原图始终不参与二次放大。
use super::Level;
use image::{GenericImageView, RgbaImage};
use rayon::prelude::*;

pub(super) const PREVIEW_EDGE: u32 = 2300;

/// 仅用于已经通过整图硬限制的尺寸。与实际快览使用同一截止边长及奇数边取整，
/// 不能直接套 4/3：细长图、恰好跨档的图片和小图都会算错。
pub(super) fn chain_bytes(mut w: u32, mut h: u32) -> u64 {
    let mut bytes = u64::from(w) * u64::from(h) * 4;
    while w.max(h) > PREVIEW_EDGE {
        w = w.div_ceil(2);
        h = h.div_ceil(2);
        bytes += u64::from(w) * u64::from(h) * 4;
    }
    bytes
}

/// 将直通 RGBA8（或 BGRA8，输出保持相同顺序）缩到任意较小尺寸。
/// 用目标像素数作分母表示源坐标：横向每个源像素宽 dw，每个目标像素宽 sw。
/// 因而奇数边也能精确分摊，不必重复末行/列。两轴权重相乘后统一舍入，
/// 不建全幅浮点中间图。返回 None 表示取消或尺寸不适用。
pub fn shrink_area(
    bytes: &[u8],
    (sw, sh): (u32, u32),
    (dw, dh): (u32, u32),
    active: impl Fn() -> bool + Sync,
) -> Option<RgbaImage> {
    let area = u64::from(sw) * u64::from(sh);
    if !(1..=sw).contains(&dw)
        || !(1..=sh).contains(&dh)
        || area.checked_mul(4) != Some(bytes.len() as u64)
        || !active()
    {
        return None;
    }
    if (sw, sh) == (dw, dh) {
        return RgbaImage::from_raw(sw, sh, bytes.to_vec());
    }
    let mut dst = RgbaImage::new(dw, dh);
    let src = bytes.as_chunks::<4>().0;
    let span = |i: u32, from: u32, to: u32| {
        let left = u64::from(i) * u64::from(from);
        let right = left + u64::from(from);
        let step = u64::from(to);
        (left / step..right.div_ceil(step)).map(move |j| {
            let overlap = right.min((j + 1) * step) - left.max(j * step);
            (j as usize, overlap)
        })
    };
    // 水平区间跨行复用。行内顺序读，按行并行；缩到单行时也能在源行间撤销。
    let columns: Vec<_> = (0..dw).map(|x| span(x, sw, dw)).collect();
    dst.as_mut()
        .par_chunks_mut(dw as usize * 4)
        .enumerate()
        .with_min_len(8)
        .try_for_each_init(
            || vec![[0u64; 4]; dw as usize],
            |sums, (y, row)| {
                if !active() {
                    return None;
                }
                sums.fill([0; 4]);
                for (sy, wy) in span(y as u32, sh, dh) {
                    if sy % 32 == 0 && !active() {
                        return None;
                    }
                    let src = &src[sy * sw as usize..][..sw as usize];
                    for (sum, xs) in sums.iter_mut().zip(&columns) {
                        for (sx, wx) in xs.clone() {
                            let [r, g, b, a] = src[sx];
                            let weight = wx * wy * u64::from(a);
                            sum[0] += weight * u64::from(r);
                            sum[1] += weight * u64::from(g);
                            sum[2] += weight * u64::from(b);
                            sum[3] += weight;
                        }
                    }
                }
                for (dst, [r, g, b, a]) in row
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(sums.iter().copied())
                {
                    if a != 0 {
                        let color = |sum| ((sum + a / 2) / a) as u8;
                        *dst = [color(r), color(g), color(b), ((a + area / 2) / area) as u8];
                    }
                }
                Some(())
            },
        )?;
    active().then_some(dst)
}

pub(super) fn publish(
    pixels: RgbaImage,
    active: impl Fn() -> bool,
    mut send: impl FnMut(Level) -> bool,
) {
    let (width, height) = pixels.dimensions();
    let mut layers = vec![pixels];
    let mut scale = 1;
    // 快览即便是正方形也在 21 MiB 内。小图直接走原图，不建多余的层和线程。
    while width.max(height).div_ceil(scale) > PREVIEW_EDGE {
        if !active() {
            return;
        }
        layers.push(half(layers.last().unwrap()));
        scale *= 2;
    }
    for pixels in layers.into_iter().rev() {
        if !active()
            || !send(Level {
                width,
                height,
                scale,
                pyramid: None,
                pixels,
            })
        {
            break;
        }
        scale /= 2;
    }
}

/// 仅需最小预览层时原地逐级降采样并立即释放上一级大缓冲，避免编辑预览、缩略图、
/// 成片核对和反向预读在内存中同时保留 1.33× 原图体积。
pub(super) fn into_preview(mut pixels: RgbaImage, active: impl Fn() -> bool) -> Option<Level> {
    let (width, height) = pixels.dimensions();
    let mut scale = 1;
    while width.max(height).div_ceil(scale) > PREVIEW_EDGE {
        if !active() {
            return None;
        }
        pixels = half(&pixels);
        scale *= 2;
    }
    active().then_some(Level {
        width,
        height,
        scale,
        pyramid: None,
        pixels,
    })
}

pub(super) fn half(src: &RgbaImage) -> RgbaImage {
    let (w, h) = src.dimensions();
    let mut dst = src.buffer_with_dimensions(w.div_ceil(2), h.div_ceil(2));
    half_into(src, &mut dst);
    dst
}

/// 大图的相邻条带共用同一批缓冲。每次覆盖所有输出像素，包括全透明区域。
pub(super) fn half_into(src: &RgbaImage, dst: &mut RgbaImage) {
    let (w, h) = src.dimensions();
    debug_assert_eq!(dst.dimensions(), (w.div_ceil(2), h.div_ceil(2)));
    let stride = w as usize * 4;
    let row_size = dst.width() as usize * 4;
    let bytes = src.as_raw();
    dst.par_chunks_mut(row_size)
        .enumerate()
        .for_each(|(y, out)| {
            let first = y * 2 * stride;
            let second = (first + stride).min(bytes.len() - stride);
            let a = &bytes[first..first + stride];
            let b = &bytes[second..second + stride];
            for ((top, bottom), pixel) in
                a.chunks(8).zip(b.chunks(8)).zip(out.as_chunks_mut::<4>().0)
            {
                // 末尾只有一个像素时重复边界，既不截掉奇数边，也不混入透明黑。
                let right = top.len() - 4;
                let quad = [top, &top[right..], bottom, &bottom[right..]];
                let alpha = quad.map(|p| u32::from(p[3]));
                let sum: u32 = alpha.iter().sum();
                pixel[3] = ((sum + 2) / 4) as u8;
                // 全透明块必须清掉前一条带的颜色，不透明块可用移位。边界部分必须先
                // 按 alpha 加权，否则透明像素中的隐藏底色会污染线稿、表情边缘。
                if sum == 0 {
                    *pixel = [0; 4];
                    continue;
                }
                for c in 0..3 {
                    let [p, q, r, s] = quad.map(|p| u32::from(p[c]));
                    pixel[c] = if sum == 4 * 255 {
                        ((p + q + r + s + 2) >> 2) as u8
                    } else {
                        let weighted = p * alpha[0] + q * alpha[1] + r * alpha[2] + s * alpha[3];
                        ((weighted + sum / 2) / sum) as u8
                    };
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn area_covers_hidden_rgb_alpha_and_partial_texels() {
        let shrink = |src: &RgbaImage, size| {
            shrink_area(src.as_raw(), src.dimensions(), size, || true).unwrap()
        };
        for hidden in [[0; 4], [0, 255, 0, 0]] {
            let mut src = RgbaImage::from_pixel(2, 1, Rgba(hidden));
            src[(0, 0)] = Rgba([255; 4]);
            assert_eq!(shrink(&src, (1, 1))[(0, 0)].0, [255, 255, 255, 128]);
            assert_eq!(shrink(&src, (2, 1)), src);
        }
        let pair = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 128, 0, 0, 255, 64]).unwrap();
        assert_eq!(shrink(&pair, (1, 1))[(0, 0)].0, [170, 0, 85, 96]);
        let mut odd = RgbaImage::new(1, 3);
        odd[(0, 1)] = Rgba([91, 2, 3, 255]);
        assert_eq!(
            shrink(&odd, (1, 2)),
            RgbaImage::from_pixel(1, 2, Rgba([91, 2, 3, 85]))
        );
        for x in 0..8 {
            let mut line = RgbaImage::new(8, 1);
            line[(x, 0)] = Rgba([255; 4]);
            assert_eq!(shrink(&line, (2, 1))[(x / 4, 0)].0, [255, 255, 255, 64]);
        }
        assert!(shrink_area(odd.as_raw(), (1, 3), (1, 1), || false).is_none());
    }

    #[test]
    fn translucent_boundaries_and_unpaired_edges() {
        let mut image = RgbaImage::from_pixel(3, 3, Rgba([255, 255, 255, 0]));
        image.put_pixel(0, 0, Rgba([5, 100, 80, 255]));
        image.put_pixel(2, 2, Rgba([45, 55, 65, 255]));
        let small = half(&image);
        assert_eq!(small.dimensions(), (2, 2));
        assert_eq!(small[(0, 0)].0, [5, 100, 80, 64]);
        assert_eq!(small[(1, 0)].0, [0; 4]);
        assert_eq!(small[(1, 1)], image[(2, 2)]);
    }

    #[test]
    fn preview_first_unchanged_original_last_and_early_exit() {
        let image = RgbaImage::from_fn(11555, 1, |x, _| Rgba([x as u8, 0, 255, 255]));
        let mut scales = Vec::new();
        publish(
            image.clone(),
            || true,
            |level| {
                assert_eq!((level.width, level.height), image.dimensions());
                assert_eq!(level.pixels.width(), 11555_u32.div_ceil(level.scale));
                scales.push(level.scale);
                if level.scale == 1 {
                    assert_eq!(image, level.pixels);
                }
                true
            },
        );
        assert_eq!(scales, [8, 4, 2, 1]);
        let mut count = 0;
        publish(
            image,
            || true,
            |_| {
                count += 1;
                false
            },
        );
        assert_eq!(count, 1);
    }
}
