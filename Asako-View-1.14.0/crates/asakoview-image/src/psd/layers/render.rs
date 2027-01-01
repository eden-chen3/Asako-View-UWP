//! 图层显隐预览。自顶向下计算最终可见性，再自底向上 source-over。
//! 穿透组默认直接绘入父画布；隔离组只为可见子层的包围矩形分配临时画布。
use super::{
    rows::{Plane, Scratch},
    *,
};
use image::RgbaImage;
use rayon::prelude::*;
use std::collections::HashMap;

pub struct PsdCompositeResult {
    /// 与普通图片管线相同的直通 RGBA8，透明背景不铺白底。
    pub image: RgbaImage,
    /// 有可见的调整层、裁剪组或不能完整重放的特效。原兼容合成图始终可单独读取。
    pub approximate: bool,
}

/// visibility 只需提交用户改过的 ID；缺失项沿用源文件眼睛状态。不复用上次
/// 打开时的通道偏移，避免文件被外部替换后从错误位置解压。
pub fn render_psd_layers(
    path: &Path,
    visibility: &HashMap<u32, bool>,
    active: &dyn Fn() -> bool,
) -> Result<PsdCompositeResult> {
    ensure!(active(), "已切换图片");
    let file = File::open(path)?;
    let tree = index(&file, active)?.context("文件没有可预览的图层")?;
    ensure!(
        matches!(tree.bit_depth, 8 | 16) && matches!(tree.color_mode, 1 | 3),
        "仅支持 8/16 位 RGB 或灰度图层预览"
    );
    let canvas = (0, 0, tree.height as i32, tree.width as i32);
    let mut plans = vec![Plan::default(); tree.layers.len()];
    let mut approximate = false;
    // 计入图层索引、可见性表、最坏组栈，以及条带、扫描行、五个通道的读缓冲
    // 和 zlib 工作区。画布按实际范围扣费，组关闭后立即退还。
    let mut reserved = 8u64 << 20;
    for (i, l) in tree.layers.iter().enumerate() {
        reserved += (size_of::<PsdLayer>()
            + size_of::<Plan>()
            + size_of::<Surface>()
            + l.name.capacity()
            + l.channels.capacity() * size_of::<Channel>()) as u64;
        if l.kind == PsdLayerKind::GroupEnd {
            continue;
        }
        let visible = visibility.get(&l.id).copied().unwrap_or(l.visible)
            && l.opacity != 0
            && l.parent.is_none_or(|j| plans[j].visible);
        plans[i].visible = visible;
        if visible {
            approximate |= l.complex;
            if l.kind == PsdLayerKind::Normal {
                plans[i].rect = clip(l.bounds, canvas);
            }
        }
    }
    for (i, l) in tree.layers.iter().enumerate().rev() {
        if let Some(parent) = l.parent
            && let Some(r) = plans[i].rect
        {
            plans[parent].rect = Some(plans[parent].rect.map_or(r, |p| {
                (p.0.min(r.0), p.1.min(r.1), p.2.max(r.2), p.3.max(r.3))
            }));
        }
    }
    ensure!(active(), "已切换图片");
    let mut budget = crate::MAX_BYTES
        .checked_sub(reserved)
        .context("PSD 图层索引超过内存预算")?;
    let mut stack = vec![Surface::new(canvas, &mut budget)?];
    let task = Task {
        tree: &tree,
        file: &file,
        active,
    };
    for (i, layer) in tree.layers.iter().enumerate().rev() {
        ensure!(active(), "已切换图片");
        match layer.kind {
            PsdLayerKind::GroupEnd => {
                let group = layer.group_start.context("缺少组信息")?;
                let Some(rect) = plans[group].rect else {
                    continue;
                };
                let l = &tree.layers[group];
                if flattened(l) {
                    continue;
                }
                let mut isolated = Surface::new(rect, &mut budget)?;
                if l.blend_mode == PsdBlendMode::PassThrough {
                    // 非全不透明的穿透组先保留底图参与子层混合，出组时在原底图与
                    // 合成结果间插值，不能把透明度乘到每个子层（重叠区会变深）。
                    let parent = stack.last().unwrap();
                    for y in rect.0..rect.2 {
                        if y % 64 == 0 {
                            ensure!(active(), "已切换图片")
                        }
                        let src = parent.range(y, rect);
                        let dst = isolated.range(y, rect);
                        isolated.pixels.as_mut()[dst].copy_from_slice(&parent.pixels.as_raw()[src]);
                    }
                }
                stack.push(isolated);
            }
            PsdLayerKind::GroupStart => {
                if let Some(rect) = plans[i].rect
                    && !flattened(layer)
                {
                    let group = stack.pop().context("图层组不匹配")?;
                    task.paint(
                        layer,
                        rect,
                        Some(&group),
                        stack.last_mut().context("缺少父画布")?,
                    )?;
                    budget += group.pixels.len() as u64;
                }
            }
            PsdLayerKind::Normal => {
                if let Some(rect) = plans[i].rect {
                    task.paint(layer, rect, None, stack.last_mut().unwrap())?
                }
            }
            PsdLayerKind::AdjustmentOrSpecial => {}
        }
    }
    ensure!(active(), "已切换图片");
    Ok(PsdCompositeResult {
        image: stack.pop().unwrap().pixels,
        approximate,
    })
}

#[derive(Clone, Default)]
struct Plan {
    visible: bool,
    rect: Option<Bounds>,
}

fn flattened(l: &PsdLayer) -> bool {
    l.blend_mode == PsdBlendMode::PassThrough && l.opacity == 255 && l.mask.is_none()
}
fn clip(a: Bounds, b: Bounds) -> Option<Bounds> {
    let r = (a.0.max(b.0), a.1.max(b.1), a.2.min(b.2), a.3.min(b.3));
    (r.0 < r.2 && r.1 < r.3).then_some(r)
}
fn width(r: Bounds) -> usize {
    (r.3 - r.1) as usize
}
struct Surface {
    rect: Bounds,
    pixels: RgbaImage,
}
impl Surface {
    fn new(rect: Bounds, budget: &mut u64) -> Result<Self> {
        let (w, h) = (width(rect) as u32, (rect.2 - rect.0) as u32);
        *budget = budget
            .checked_sub(u64::from(w) * u64::from(h) * 4)
            .context("图层合成所需内存超过 512 MiB")?;
        Ok(Self {
            rect,
            pixels: RgbaImage::new(w, h),
        })
    }
    fn range(&self, y: i32, r: Bounds) -> std::ops::Range<usize> {
        let start =
            ((y - self.rect.0) as usize * width(self.rect) + (r.1 - self.rect.1) as usize) * 4;
        start..start + width(r) * 4
    }
}

struct Task<'a> {
    file: &'a File,
    tree: &'a PsdLayerTree,
    active: &'a dyn Fn() -> bool,
}
impl Task<'_> {
    fn paint(
        &self,
        l: &PsdLayer,
        r: Bounds,
        group: Option<&Surface>,
        dst: &mut Surface,
    ) -> Result<()> {
        let bytes = (self.tree.bit_depth / 8) as usize;
        let gray = self.tree.color_mode == 1;
        let find = |id| {
            l.channels
                .iter()
                .find(|ch| ch.id == id && ch.len > 0)
                .copied()
        };
        let mut planes = Vec::new();
        if group.is_none() {
            for id in 0..if gray { 1 } else { 3 } {
                let ch = find(id).context("可见图层缺少颜色通道")?;
                planes.push((
                    id as usize,
                    Plane::open(self.file, self.tree, ch, l.bounds, self.active)?,
                ));
            }
            if let Some(ch) = find(-1) {
                planes.push((
                    3,
                    Plane::open(self.file, self.tree, ch, l.bounds, self.active)?,
                ));
            }
        }
        let mask = l.mask.filter(|m| m.flags & 2 == 0);
        let mut mask_plane = None;
        if let Some(m) = mask
            && let Some(area) = clip(m.bounds, r)
            && let Some(ch) = find(-2)
        {
            mask_plane = Some((
                area,
                Plane::open(self.file, self.tree, ch, m.bounds, self.active)?,
            ));
        }
        let w = width(r);
        let rows = ((1 << 20) / (4 * w)).max(1).min((r.2 - r.0) as usize);
        let mut rgba = if group.is_none() {
            vec![255u8; rows * w * 4]
        } else {
            Vec::new()
        };
        let mut coverage = vec![l.opacity; rows * w];
        let mut scratch = Scratch::default();
        let pass = group.is_some() && l.blend_mode == PsdBlendMode::PassThrough;
        let mode = l.blend_mode;
        let pitch = width(dst.rect) * 4;
        let left = (r.1 - dst.rect.1) as usize * 4;
        for top in (r.0..r.2).step_by(rows) {
            ensure!((self.active)(), "已切换图片");
            let count = rows.min((r.2 - top) as usize);
            for j in 0..count {
                if j % 64 == 0 {
                    ensure!((self.active)(), "已切换图片")
                }
                let y = top + j as i32;
                for (channel, plane) in &mut planes {
                    let row = plane.samples((y - l.bounds.0) as usize, &mut scratch)?;
                    let x = (r.1 - l.bounds.1) as usize * bytes;
                    let out = &mut rgba[j * w * 4..(j + 1) * w * 4];
                    for (p, sample) in out
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(row[x..].chunks_exact(bytes))
                    {
                        // 与兼容合成图一致：16 位样本保留大端高字节。
                        if gray && *channel == 0 {
                            p[..3].fill(sample[0])
                        } else {
                            p[*channel] = sample[0]
                        }
                    }
                }
                if let Some(m) = mask {
                    let line = &mut coverage[j * w..(j + 1) * w];
                    let alpha = |v: u8| mul(l.opacity, if m.flags & 4 != 0 { 255 - v } else { v });
                    line.fill(alpha(m.default));
                    // 蒙版有独立的画布坐标和外部默认值，不能假定与图层同宽同高。
                    if let Some((area, plane)) = &mut mask_plane
                        && (area.0..area.2).contains(&y)
                    {
                        let row = plane.samples((y - m.bounds.0) as usize, &mut scratch)?;
                        for x in area.1..area.3 {
                            line[(x - r.1) as usize] =
                                alpha(row[(x - m.bounds.1) as usize * bytes]);
                        }
                    }
                }
            }
            let src = if let Some(g) = group {
                &g.pixels.as_raw()[(top - r.0) as usize * w * 4..]
            } else {
                &rgba
            };
            let start = (top - dst.rect.0) as usize * pitch;
            let band = &mut dst.pixels.as_mut()[start..start + count * pitch];
            let line = |(j, out): (usize, &mut [u8])| {
                let src = &src[j * w * 4..(j + 1) * w * 4];
                let pixels = &mut out[left..left + w * 4];
                for ((p, s), &a) in pixels
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0)
                    .zip(&coverage[j * w..(j + 1) * w])
                {
                    if pass {
                        interpolate(p, *s, a)
                    } else {
                        blend(p, *s, a, mode)
                    }
                }
            };
            if count * w >= 16384 && count > 1 {
                band.par_chunks_mut(pitch).enumerate().for_each(line);
            } else {
                band.chunks_mut(pitch).enumerate().for_each(line);
            }
        }
        Ok(())
    }
}

fn mul(a: u8, b: u8) -> u8 {
    ((u16::from(a) * u16::from(b) + 127) / 255) as u8
}

/// 穿透组的插值在预乘空间进行，写回时再还原直通颜色。
fn interpolate(dst: &mut [u8; 4], src: [u8; 4], opacity: u8) {
    let a = u32::from(opacity) * u32::from(src[3]);
    let b = u32::from(255 - opacity) * u32::from(dst[3]);
    if a + b == 0 {
        *dst = [0; 4];
        return;
    }
    for k in 0..3 {
        dst[k] = ((u32::from(src[k]) * a + u32::from(dst[k]) * b + (a + b) / 2) / (a + b)) as u8
    }
    dst[3] = ((a + b + 127) / 255) as u8;
}

/// 直通色 source-over：只有前景与背景同时覆盖的部分使用混合函数，
/// 背景透明处保留前景本色。常见的不透明 Normal 无须做浮点运算。
fn blend(dst: &mut [u8; 4], src: [u8; 4], opacity: u8, mode: PsdBlendMode) {
    let a = mul(src[3], opacity);
    if a == 0 {
        return;
    }
    if dst[3] == 0 || (a == 255 && mode == PsdBlendMode::Normal) {
        *dst = src;
        dst[3] = a;
        return;
    }
    let s = u32::from(a);
    let d = u32::from(dst[3]);
    let weight = s * 255 + d * (255 - s);
    for k in 0..3 {
        let mixed = match mode {
            PsdBlendMode::Normal | PsdBlendMode::PassThrough | PsdBlendMode::Other(_) => src[k],
            _ => mix(mode, dst[k], src[k]),
        };
        let c = u32::from(src[k]) * s * (255 - d)
            + u32::from(mixed) * s * d
            + u32::from(dst[k]) * d * (255 - s);
        dst[k] = ((c + weight / 2) / weight) as u8;
    }
    dst[3] = ((weight + 127) / 255) as u8;
}

fn mix(mode: PsdBlendMode, back: u8, front: u8) -> u8 {
    use PsdBlendMode::*;
    let b = f32::from(back) / 255.;
    let s = f32::from(front) / 255.;
    let hard = |x: f32, y: f32| {
        if y <= 0.5 {
            2. * x * y
        } else {
            1. - 2. * (1. - x) * (1. - y)
        }
    };
    let c = match mode {
        Multiply => b * s,
        Screen => b + s - b * s,
        Overlay => hard(s, b),
        HardLight => hard(b, s),
        Darken => b.min(s),
        Lighten => b.max(s),
        ColorDodge if back == 0 => 0.,
        ColorDodge if front == 255 => 1.,
        ColorDodge => b / (1. - s),
        ColorBurn if back == 255 => 1.,
        ColorBurn if front == 0 => 0.,
        ColorBurn => 1. - (1. - b) / s,
        SoftLight if s <= 0.5 => b - (1. - 2. * s) * b * (1. - b),
        SoftLight => {
            let d = if b <= 0.25 {
                ((16. * b - 12.) * b + 4.) * b
            } else {
                b.sqrt()
            };
            b + (2. * s - 1.) * (d - b)
        }
        Difference => (b - s).abs(),
        Exclusion => b + s - 2. * b * s,
        _ => s,
    };
    (c.clamp(0., 1.) * 255.).round() as u8
}

#[test]
fn photoshop_keys_and_opaque_blend_values() {
    for (key, expected) in [
        (b"norm", 192),
        (b"mul ", 48),
        (b"scrn", 208),
        (b"over", 96),
        (b"dark", 64),
        (b"lite", 192),
        (b"div ", 255),
        (b"idiv", 1),
        (b"sLit", 96),
        (b"hLit", 161),
        (b"diff", 128),
        (b"smud", 160),
    ] {
        let mut dst = [64, 64, 64, 255];
        blend(
            &mut dst,
            [192, 192, 192, 255],
            255,
            PsdBlendMode::parse(*key),
        );
        assert_eq!(dst, [expected, expected, expected, 255], "{key:?}");
    }
    assert_eq!(mix(PsdBlendMode::ColorDodge, 0, 255), 0);
    assert_eq!(mix(PsdBlendMode::ColorBurn, 255, 0), 255);
}
