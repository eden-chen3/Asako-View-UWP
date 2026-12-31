//! 视口与成片走同一条管线：逆投影请求 → 自顶向下算滤镜依赖 → 自底向上合成 → 逆采样。
//! 导出默认 768px，交互网格可调，涂画缓存仍为 256px。所有中间区域均在原图像素坐标系。
pub use super::export::{export_document, overwrite_document, proof_document_full};
use super::{
    Dimensions,
    doc::*,
    geometry::{Affine, Point, Rect, Sampling},
    raster::{self, TileKey, alpha, blocks, mul, over},
};
use anyhow::{Context, Result, ensure};
use image::{Rgba, RgbaImage, imageops};
use std::collections::BTreeSet;
use tiny_skia::{FillRule, LineCap, LineJoin, Mask, PathBuilder, Stroke, Transform};

pub const TILE: u32 = 768;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}
impl From<(u32, u32, u32, u32)> for PixelRect {
    fn from((x, y, w, h): (u32, u32, u32, u32)) -> Self {
        Self { x, y, w, h }
    }
}
impl PixelRect {
    pub fn full((w, h): Dimensions) -> Self {
        Self { x: 0, y: 0, w, h }
    }
    pub fn rect(self) -> Rect {
        Rect::new(self.x as f64, self.y as f64, self.w as f64, self.h as f64)
    }
    pub fn clipped(r: Rect, size: Dimensions) -> Option<Self> {
        let r = r.intersect(Rect::canvas(size))?;
        let (x, y) = (r.x as u32, r.y as u32);
        Some(Self {
            x,
            y,
            w: r.right().ceil() as u32 - x,
            h: r.bottom().ceil() as u32 - y,
        })
    }
    fn validate(self, size: Dimensions) -> Result<()> {
        ensure!(
            self.w > 0
                && self.h > 0
                && self.x.checked_add(self.w).is_some_and(|n| n <= size.0)
                && self.y.checked_add(self.h).is_some_and(|n| n <= size.1),
            "图块超出画布"
        );
        ensure!(
            self.w as u64 * self.h as u64 <= crate::MAX_BYTES / 4,
            "图块超过工作内存预算"
        );
        Ok(())
    }
    fn sub(self, r: Rect) -> Option<Self> {
        let area = self.rect().intersect(r)?;
        Self::clipped(area, (self.x + self.w, self.y + self.h))
    }
    fn regions(self, step: u32) -> impl Iterator<Item = Self> {
        (self.y..self.y + self.h)
            .step_by(step as usize)
            .flat_map(move |y| {
                (self.x..self.x + self.w)
                    .step_by(step as usize)
                    .map(move |x| Self {
                        x,
                        y,
                        w: step.min(self.x + self.w - x),
                        h: step.min(self.y + self.h - y),
                    })
            })
    }
}

/// 两翼与箭尾连线的比例受线宽和箭身长度同时约束。
fn arrow_wings(s: &Shape) -> impl Iterator<Item = Point> {
    let (u, v) = s.end;
    let (dx, dy) = (u - s.start.0, v - s.start.1);
    let k = (5. * s.width_px.max(0.) as f64 / dx.hypot(dy)).min(0.45);
    [-0.55, 0.55]
        .into_iter()
        .map(move |side| (u - k * (dx + side * dy), v - k * (dy - side * dx)))
}

/// 构造一次矢量轮廓，显示、成片和整笔命中共用。内边框外缘距画布 inset_px。
type ColoredPath = (tiny_skia::Path, [u8; 4]);
type HitOutline = (f32, Vec<tiny_skia::Path>);

#[derive(Debug)]
pub(crate) struct ShapePaths {
    body: Vec<ColoredPath>,
    // 同一倍率的悬停共用一套容差外轮廓；切换倍率替换而非无限追加。
    outline: std::sync::Mutex<Option<HitOutline>>,
}
fn paths<'a>(layer: &'a Layer, shape: &Shape) -> &'a ShapePaths {
    layer.paths.get_or_init(|| ShapePaths {
        body: build_paths(shape),
        outline: Default::default(),
    })
}
fn build_paths(shape: &Shape) -> Vec<ColoredPath> {
    let mut out = vec![];
    let mut path = PathBuilder::new();
    let ((x, y), (u, v)) = (shape.start, shape.end);
    let width = shape.width_px.max(0.);
    match shape.kind {
        ShapeKind::Line | ShapeKind::Arrow => {
            path.move_to(x as f32, y as f32);
            path.line_to(u as f32, v as f32);
            let (dx, dy) = (u - x, v - y);
            if dx == 0. && dy == 0. {
                path.line_to(u as f32 + 0.01, v as f32);
            } else if shape.kind == ShapeKind::Arrow {
                for (x, y) in arrow_wings(shape) {
                    path.move_to(u as f32, v as f32);
                    path.line_to(x as f32, y as f32);
                }
            }
        }
        _ => {
            let mut r = Rect::between(shape.start, shape.end);
            if shape.kind == ShapeKind::InnerBorder {
                r = r.expand(-shape.inset_px.max(0.) as f64);
            }
            let rect = |r: Rect| {
                tiny_skia::Rect::from_xywh(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
            };
            let Some(outer) = rect(r) else { return out };
            if shape.kind == ShapeKind::Ellipse {
                path.push_oval(outer)
            } else {
                path.push_rect(outer)
            }
            if shape.kind == ShapeKind::InnerBorder
                && let Some(inner) = rect(r.expand(-width as f64))
            {
                // 内外环绕向相反，填充非零环绕数得到内边框。
                path.move_to(inner.left(), inner.top());
                path.line_to(inner.left(), inner.bottom());
                path.line_to(inner.right(), inner.bottom());
                path.line_to(inner.right(), inner.top());
                path.close();
            }
        }
    }
    let Some(path) = path.finish() else {
        return out;
    };
    match shape.kind {
        ShapeKind::Cover => out.push((path, shape.fill.unwrap_or(shape.stroke))),
        ShapeKind::InnerBorder => out.push((path, shape.stroke)),
        _ => {
            if let Some(fill) = shape
                .fill
                .filter(|_| matches!(shape.kind, ShapeKind::Ellipse | ShapeKind::Rectangle))
            {
                out.push((path.clone(), fill));
            }
            if width > 0.
                && let Some(stroke) = path.stroke(
                    &Stroke {
                        width,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Default::default()
                    },
                    1.,
                )
            {
                out.push((stroke, shape.stroke));
            }
        }
    }
    out
}
pub(crate) fn shape_hit(layer: &Layer, s: &Shape, p: Point, tolerance: f64) -> bool {
    if s.bounds()
        .expand(tolerance)
        .intersect(Rect::new(p.0 - 0.5, p.1 - 0.5, 1., 1.))
        .is_none()
    {
        return false;
    }
    let r = tolerance.max(0.) as f32;
    let mut mask = Mask::new(1, 1).unwrap();
    let ts = Transform::from_translate(0.5 - p.0 as f32, 0.5 - p.1 as f32);
    let cached = paths(layer, s);
    for (path, c) in &cached.body {
        if c[3] == 0 {
            continue;
        }
        mask.fill_path(path, FillRule::Winding, true, ts);
        // 实心区或描边本身命中时，无需再生成昂贵的容差描边。
        if mask.data()[0] != 0 {
            return true;
        }
    }
    if r <= 0. {
        return false;
    }
    let mut cache = cached.outline.lock().unwrap();
    if cache.as_ref().is_none_or(|(radius, _)| *radius != r) {
        let style = Stroke {
            width: r * 2.,
            ..Default::default()
        };
        *cache = Some((
            r,
            cached
                .body
                .iter()
                .filter(|(_, c)| c[3] != 0)
                .filter_map(|(path, _)| path.stroke(&style, 1.))
                .collect(),
        ));
    }
    cache.as_ref().unwrap().1.iter().any(|path| {
        mask.fill_path(path, FillRule::Winding, true, ts);
        mask.data()[0] != 0
    })
}
/// 圆头线段直接计算到中心线的距离，不以命中点周围 1px 的抗锯齿值代替容差。
/// 箭头两翼与绘制使用同一对端点。闭合图形则复用含描边、填充和内框的真实路径。
pub(crate) fn object_hit(layer: &Layer, s: &Shape, p: Point, tolerance: f64) -> bool {
    if !matches!(s.kind, ShapeKind::Line | ShapeKind::Arrow) {
        return shape_hit(layer, s, p, tolerance);
    }
    let r = s.width_px as f64 * 0.5 + tolerance;
    s.stroke[3] != 0
        && s.width_px > 0.
        && (raster::segment_distance(p, s.start, s.end) <= r
            || s.kind == ShapeKind::Arrow
                && arrow_wings(s).any(|a| raster::segment_distance(p, a, s.end) <= r))
}

/// 橡皮只在第一次进入某个矢量块时需要原始轮廓的 alpha；与显示走同一光栅化路径，
/// 这样在字间空白、空心框内部扫过，不会为整个对象凭空生成擦除记录。
pub(crate) fn object_alpha(layer: &Layer, key: TileKey) -> Result<Vec<u8>> {
    let n = raster::BLOCK;
    let block = raster::block_rect(key);
    let mut out = vec![0; (n * n) as usize];
    let bounds = match layer.kind() {
        LayerKind::Shape(s) => {
            // 无需构造两张 RGBA 临时图：直接算与 over 相同的 alpha。
            shape_masks(&paths(layer, s).body, block, |color, mask| {
                for (d, &v) in out.iter_mut().zip(mask) {
                    let a = mul(color[3], v);
                    *d = a + mul(*d, 255 - a);
                }
            })?;
            s.bounds()
        }
        LayerKind::Text(_) => {
            let layout = layer.text_layout()?;
            let mut pixels = RgbaImage::new(n, n);
            layout.rasterize(&mut pixels, (block.x, block.y), 1.)?;
            for (d, p) in out.iter_mut().zip(pixels.pixels()) {
                *d = p[3]
            }
            layout.bounds
        }
        _ => unreachable!(),
    };
    let opacity = alpha(layer.opacity);
    let patch = layer.raster.patch(key);
    for (i, d) in out.iter_mut().enumerate().filter(|(_, v)| **v != 0) {
        let (x, y) = (i as u32 % n, i as u32 / n);
        let hit = Rect::new(block.x + x as f64, block.y + y as f64, 1., 1.);
        let keep = patch.map_or(255, |p| p.keep(x, y));
        *d = if bounds.intersect(hit).is_some() {
            mul(*d, mul(opacity, keep))
        } else {
            0
        };
    }
    Ok(out)
}

fn shape_masks(
    shape: &[ColoredPath],
    block: Rect,
    mut visit: impl FnMut([u8; 4], &[u8]),
) -> Result<()> {
    let mut mask = Mask::new(raster::BLOCK, raster::BLOCK).context("无法分配形状蒙版")?;
    let ts = Transform::from_translate(-(block.x as f32), -(block.y as f32));
    for (path, color) in shape {
        if color[3] == 0 {
            continue;
        }
        mask.clear();
        mask.fill_path(path, FillRule::Winding, true, ts);
        visit(*color, mask.data());
    }
    Ok(())
}

fn render_object(out: &mut RgbaImage, region: PixelRect, layer: &Layer) -> Result<()> {
    let opacity = alpha(layer.opacity);
    let (bounds, shape, text) = match &layer.kind {
        LayerKind::Text(_) => {
            let layout = layer.text_layout()?;
            (layout.bounds, &[][..], Some(layout))
        }
        LayerKind::Shape(s) => {
            if region.sub(s.bounds()).is_none() {
                return Ok(());
            }
            (s.bounds(), &paths(layer, s).body[..], None)
        }
        _ => unreachable!(),
    };
    let Some(hit) = region.sub(bounds) else {
        return Ok(());
    };
    // 固定光栅化块的整数原点，避免 tiny-skia 在不同裁片边界剪裁曲线导致覆盖率相差 1。
    for key in blocks(hit.rect()) {
        let block = raster::block_rect(key);
        let Some(area) = hit.sub(block) else { continue };
        let (bx, by) = (block.x as u32, block.y as u32);
        let mut pixels = RgbaImage::new(raster::BLOCK, raster::BLOCK);
        if let Some(layout) = text {
            layout.rasterize(&mut pixels, (block.x, block.y), 1.)?;
        } else {
            shape_masks(shape, block, |color, mask| {
                for (d, &a) in pixels.pixels_mut().zip(mask) {
                    if a != 0 {
                        over(d, Rgba(color), a)
                    }
                }
            })?;
        }
        // 先合成填充、描边或字形，再把擦除应用一次，避免重叠部分被重复减淡。
        let patch = layer.raster.patch(key);
        for y in area.y..area.y + area.h {
            for x in area.x..area.x + area.w {
                let keep = patch.map_or(255, |p| p.keep(x - bx, y - by));
                over(
                    &mut out[(x - region.x, y - region.y)],
                    pixels[(x - bx, y - by)],
                    mul(opacity, keep),
                );
            }
        }
    }
    Ok(())
}

fn apply_patches(out: &mut RgbaImage, r: PixelRect, l: &Layer, paint: bool) {
    if l.raster.tile_count() == 0 {
        return;
    }
    for key in blocks(r.rect()) {
        let Some(patch) = l.raster.patch(key) else {
            continue;
        };
        let block = raster::block_rect(key);
        let Some(area) = patch.bounds(key).and_then(|b| r.sub(b)) else {
            continue;
        };
        for y in area.y..area.y + area.h {
            for x in area.x..area.x + area.w {
                let d = &mut out[(x - r.x, y - r.y)];
                let (u, v) = (x - block.x as u32, y - block.y as u32);
                if paint {
                    let mut src = Rgba([0; 4]);
                    patch.pixel(u, v, &mut src);
                    if src[3] > 0 {
                        over(d, src, alpha(l.opacity));
                    }
                } else {
                    patch.pixel(u, v, d);
                }
            }
        }
    }
}
fn adjust(out: &mut RgbaImage, a: Adjustment, opacity: f32) {
    let norm = |i: i16| i.clamp(-100, 100) as f32 / 100.;
    let brightness = norm(a.brightness) * 255.;
    let contrast = norm(a.contrast);
    let contrast = if contrast > 0. {
        1. / (1. - contrast * 0.99)
    } else {
        1. + contrast
    };
    let saturation = norm(a.saturation) + 1.;
    let temp = norm(a.temperature) * 64.;
    let hue = a.hue_deg.clamp(-180, 180) as f32 / 60.;
    for p in out.pixels_mut() {
        if p[3] == 0 {
            continue;
        }
        let gray = 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
        let mut rgb = [0.; 3];
        for (i, shift) in [temp, 0., -temp].iter().enumerate() {
            let src = p[i] as f32;
            let new = ((gray + (src - gray) * saturation - 127.5) * contrast
                + 127.5
                + brightness
                + shift)
                .clamp(0., 255.);
            rgb[i] = new;
        }
        if hue != 0. {
            rgb = super::color::rotate(rgb, hue);
        }
        for i in 0..3 {
            let src = p[i] as f32;
            p[i] = (src + (rgb[i] - src) * opacity).round() as u8;
        }
    }
}

/// 蒙版约束输出，不裁断滤镜的输入。卷积外沿与全局马赛克网格由合成和实时标脏共用。
/// 马赛克不能简单地两边各膨胀一个块，否则靠近 768 边界时会无故刷新相邻视口块。
pub(crate) fn footprint(filter: Filter, r: Rect) -> Rect {
    match filter {
        Filter::Mosaic { block_px } => {
            let n = block_px.max(1) as f64;
            Rect::between(
                ((r.x / n).floor() * n, (r.y / n).floor() * n),
                ((r.right() / n).ceil() * n, (r.bottom() / n).ceil() * n),
            )
        }
        Filter::Gaussian { sigma_px } if sigma_px > 0. => {
            r.expand(4. * (sigma_px as f64).ceil() + 4.)
        }
        Filter::Gaussian { .. } => r,
    }
}
fn dependency(mut area: Rect, e: &Effect, size: Dimensions) -> Rect {
    if let Some(bounds) = e.mask.bounds().and_then(|b| area.intersect(b))
        && let Some(full) = footprint(e.filter, bounds).intersect(Rect::canvas(size))
    {
        area = area.union(full);
    }
    area
}
fn filter(out: &mut RgbaImage, r: PixelRect, e: &Effect, l: &Layer, needed: Rect) -> Result<()> {
    let Some(hit) = e
        .mask
        .bounds()
        .and_then(|b| needed.intersect(b))
        .and_then(|a| r.sub(a))
    else {
        return Ok(());
    };
    let Some(input) = r.sub(footprint(e.filter, hit.rect())) else {
        return Ok(());
    };
    let mut filtered = match e.filter {
        Filter::Mosaic { block_px } => {
            let n = block_px.max(1);
            // 分块起点向左上取整；只对覆盖目标的完整网格计算 alpha 加权均值。
            let (dx, dy) = (hit.x % n, hit.y % n);
            let left = hit.x - dx;
            let top = hit.y - dy;
            let mut tmp = imageops::crop_imm(
                out,
                left - r.x,
                top - r.y,
                input.x + input.w - left,
                input.y + input.h - top,
            )
            .to_image();
            let (width, height) = tmp.dimensions();
            super::mosaic(
                &mut tmp,
                super::LegacyArea {
                    x: 0,
                    y: 0,
                    width,
                    height,
                },
                n.min(width.max(height)),
            );
            imageops::crop_imm(&tmp, dx, dy, hit.w, hit.h).to_image()
        }
        Filter::Gaussian { sigma_px } => {
            ensure!(
                sigma_px.is_finite() && sigma_px >= 0. && sigma_px <= crate::MAX_EDGE as f32,
                "模糊半径无效"
            );
            if sigma_px == 0. {
                return Ok(());
            }
            let mut tmp =
                imageops::crop_imm(out, input.x - r.x, input.y - r.y, input.w, input.h).to_image();
            for p in tmp.pixels_mut() {
                for i in 0..3 {
                    p[i] = mul(p[i], p[3]);
                }
            }
            let mut blurred = if sigma_px <= 8. {
                imageops::blur(&tmp, sigma_px)
            } else {
                imageops::fast_blur(&tmp, sigma_px)
            };
            for p in blurred.pixels_mut() {
                let a = p[3] as u32;
                if (1..255).contains(&a) {
                    for i in 0..3 {
                        p[i] = ((p[i] as u32 * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
            imageops::crop_imm(&blurred, hit.x - input.x, hit.y - input.y, hit.w, hit.h).to_image()
        }
    };
    let opacity = alpha(l.opacity);
    for (x, y, p) in filtered.enumerate_pixels_mut() {
        let (u, v) = (x + hit.x, y + hit.y);
        // 擦掉的是效果的混合权重，不能对已经合并的底图做 destination-out。
        let k = mul(opacity, mul(e.mask.coverage(u, v), l.raster.keep(u, v)));
        if k == 0 {
            continue;
        }
        // 效果层插值的是两幅预乘图，不是把滤镜结果当作一张新图叠在半透明原图上。
        p[3] = mul(p[3], k);
        raster::combine(&mut out[(hit.x + x - r.x, hit.y + y - r.y)], *p, 255 - k);
    }
    Ok(())
}

/// 代理分组保留原顺序、可见性和层不透明度；Raw 专供提取层内像素，忽略这两项。
#[derive(Clone, Copy, Debug, Default)]
pub enum LayerSet<'a> {
    #[default]
    All,
    Only(&'a [LayerId]),
    Exclude(&'a [LayerId]),
    Below(LayerId),
    Above(LayerId),
    Raw(LayerId),
}

pub(crate) fn read_document(
    doc: &EditDocument,
    source: &EditSource,
    want: PixelRect,
    only: Option<LayerId>,
    active: &dyn Fn() -> bool,
) -> Result<RgbaImage> {
    render_region(
        doc,
        source,
        want,
        only.map_or(LayerSet::All, LayerSet::Raw),
        active,
    )
}

/// 原图坐标区域，不经过构图变换；筛选后再逆推依赖，避免被排除的滤镜扩大读取范围。
pub fn render_region(
    doc: &EditDocument,
    source: &EditSource,
    want: PixelRect,
    layers: LayerSet<'_>,
    active: impl Fn() -> bool,
) -> Result<RgbaImage> {
    ensure!(source.dimensions() == doc.size, "文档与原图尺寸不符");
    let only = if let LayerSet::Raw(id) = layers {
        doc.index(id)?;
        Some(id)
    } else {
        None
    };
    let pivot = match layers {
        LayerSet::Below(id) | LayerSet::Above(id) => doc.index(id)?,
        _ => 0,
    };
    want.validate(doc.size)?;
    let mut area = want.rect();
    let mut stack = Vec::new();
    let mut paired = None;
    for (i, l) in doc.layers().iter().enumerate().rev() {
        if match layers {
            LayerSet::Only(ids) => !ids.contains(&l.id),
            LayerSet::Exclude(ids) => ids.contains(&l.id),
            LayerSet::Above(_) => i <= pivot,
            LayerSet::Below(_) => i >= pivot,
            _ => false,
        } {
            continue;
        }
        if let Some(id) = only {
            if l.id != id {
                continue;
            }
            ensure!(
                !matches!(l.kind, LayerKind::Effect(_) | LayerKind::Adjustment(_)),
                "效果与调色层请使用合并取样"
            );
        } else if !l.visible || l.opacity == 0. {
            continue;
        }
        // 只有两个成员均参与这次合成时才走原位无缝路径。Raw/分组仍能单独取出两半。
        if let Some(pair) = &l.cut
            && i > 0
            && only.is_none()
            && let LayerKind::Bitmap(b) = &l.kind
            && b.offset == pair.offset
            && l.raster.tile_count() == 0
            && l.raster.marks().len() == 0
        {
            let src = &doc.layers[i - 1];
            let includes_source = match layers {
                LayerSet::Only(ids) => ids.contains(&src.id),
                LayerSet::Exclude(ids) => !ids.contains(&src.id),
                LayerSet::Above(_) => i - 1 > pivot,
                _ => true,
            };
            if includes_source
                && src.visible
                && src.opacity == l.opacity
                && src.id == pair.source
                && std::sync::Arc::ptr_eq(&pair.after, &src.raster.version)
            {
                paired = Some(&pair.original);
                continue;
            }
        }
        stack.push((l, area, paired.take()));
        if let LayerKind::Effect(e) = &l.kind {
            area = dependency(area, e, doc.size);
        }
    }
    let r = PixelRect::clipped(area, doc.size).context("合成区域为空")?;
    r.validate(doc.size)?;
    let mut out = None;
    for (l, needed, original) in stack.into_iter().rev() {
        let mut restored;
        let l = if let Some(before) = original {
            restored = l.clone();
            restored.raster = before.clone();
            &restored
        } else {
            l
        };
        ensure!(active(), "合成已取消");
        let opacity = if only.is_some() { 1. } else { l.opacity };
        if matches!(l.kind, LayerKind::Background) {
            let mut bg = source.read((r.x, r.y, r.w, r.h), &active)?;
            apply_patches(&mut bg, r, l, false);
            if let Some(dst) = &mut out {
                image_over(dst, &bg, alpha(opacity));
            } else {
                if opacity < 1. {
                    let a = alpha(opacity);
                    for p in bg.pixels_mut() {
                        p[3] = mul(a, p[3]);
                    }
                }
                out = Some(bg);
            }
            continue;
        }
        let out = out.get_or_insert_with(|| RgbaImage::new(r.w, r.h));
        // 单层复制取得原始层像素，不把图层面板的不透明度烘焙两次。
        let mut raw;
        let l = if only.is_some() && opacity != l.opacity {
            raw = l.clone();
            raw.opacity = opacity;
            &raw
        } else {
            l
        };
        match &l.kind {
            LayerKind::Paint => apply_patches(out, r, l, true),
            LayerKind::Bitmap(b) => {
                if l.raster.tile_count() == 0 {
                    if let Some(hit) = r.sub(b.bounds()) {
                        for y in hit.y..hit.y + hit.h {
                            for x in hit.x..hit.x + hit.w {
                                over(&mut out[(x - r.x, y - r.y)], b.pixel(x, y), alpha(opacity));
                            }
                        }
                    }
                } else {
                    let mut layer = RgbaImage::from_fn(r.w, r.h, |x, y| b.pixel(x + r.x, y + r.y));
                    apply_patches(&mut layer, r, l, false);
                    image_over(out, &layer, alpha(opacity));
                }
            }
            LayerKind::Text(_) | LayerKind::Shape(_) => render_object(out, r, l)?,
            LayerKind::Adjustment(a) => adjust(out, *a, opacity),
            LayerKind::Effect(e) => filter(out, r, e, l, needed)?,
            LayerKind::Background => unreachable!(),
        }
    }
    let out = out.unwrap_or_else(|| RgbaImage::new(r.w, r.h));
    if want == r {
        Ok(out)
    } else {
        Ok(imageops::crop_imm(&out, want.x - r.x, want.y - r.y, want.w, want.h).to_image())
    }
}
fn image_over(dst: &mut RgbaImage, src: &RgbaImage, opacity: u8) {
    for (d, &s) in dst.pixels_mut().zip(src.pixels()) {
        over(d, s, opacity);
    }
}

/// 吸管读原图坐标，不含扩画底色，不随视口缩放量化。越界或源读取失败返回 None。
pub fn sample_pixel(
    doc: &EditDocument,
    source: &EditSource,
    x: u32,
    y: u32,
    merged: bool,
) -> Option<[u8; 4]> {
    let image = if merged {
        read_document(doc, source, (x, y, 1, 1).into(), None, &|| true)
    } else {
        source.read((x, y, 1, 1), || true)
    }
    .ok()?;
    Some(image[(0, 0)].0)
}

/// 一次源读取/合成得到的完整取色窗口。偶数边长时中心下标为 side/2。
/// 越界格不分配像素：pixels 只包含 valid，get 区分透明像素与无效格。
#[derive(Clone, Debug)]
pub struct SampleRegion {
    pub center: [u8; 4],
    pub pixels: RgbaImage,
    pub valid: PixelRect,
    pub origin: (i64, i64),
}
impl SampleRegion {
    pub fn get(&self, col: u32, row: u32) -> Option<[u8; 4]> {
        let x = self.origin.0 + col as i64 - self.valid.x as i64;
        let y = self.origin.1 + row as i64 - self.valid.y as i64;
        Some(
            self.pixels
                .get_pixel_checked(u32::try_from(x).ok()?, u32::try_from(y).ok()?)?
                .0,
        )
    }
}
/// side 是窗口边长，例如半径 5 传 11。中心越界返回 None，读取失败单独报错。
pub fn sample_region(
    doc: &EditDocument,
    source: &EditSource,
    x: i64,
    y: i64,
    side: u32,
    merged: bool,
) -> Result<Option<SampleRegion>> {
    ensure!(doc.size == source.dimensions(), "文档与原图尺寸不符");
    crate::check_size(side, side)?;
    if x < 0 || y < 0 || x >= doc.size.0 as i64 || y >= doc.size.1 as i64 {
        return Ok(None);
    }
    let half = (side / 2) as i64;
    let origin = (x - half, y - half);
    let valid = PixelRect::clipped(
        Rect::new(origin.0 as f64, origin.1 as f64, side as f64, side as f64),
        doc.size,
    )
    .context("取色区域为空")?;
    let pixels = if merged {
        read_document(doc, source, valid, None, &|| true)?
    } else {
        source.read((valid.x, valid.y, valid.w, valid.h), || true)?
    };
    let center = pixels[(x as u32 - valid.x, y as u32 - valid.y)].0;
    Ok(Some(SampleRegion {
        center,
        pixels,
        valid,
        origin,
    }))
}

/// 代理是否必须重算上层。以原图像素为单位，检查真正的效果权重，
/// 包括画笔孔洞、局部擦痕及采样范围伸入区域的相邻马赛克格/模糊。
pub fn has_upper_dependency(doc: &EditDocument, id: LayerId, area: Rect) -> Result<bool> {
    let index = doc.index(id)?;
    let Some(input) = PixelRect::clipped(area, doc.size) else {
        return Ok(false);
    };
    for l in &doc.layers[index + 1..] {
        if !l.visible || l.opacity <= 0. {
            continue;
        }
        match &l.kind {
            LayerKind::Adjustment(a) if *a != Adjustment::default() => return Ok(true),
            LayerKind::Effect(e) => {
                if matches!(
                    e.filter,
                    Filter::Gaussian { sigma_px: 0. } | Filter::Mosaic { block_px: 0..=1 }
                ) {
                    continue;
                }
                let Some(hit) = e
                    .mask
                    .bounds()
                    .and_then(|b| b.intersect(footprint(e.filter, input.rect())))
                    .and_then(|r| PixelRect::clipped(r, doc.size))
                else {
                    continue;
                };
                let opacity = alpha(l.opacity);
                for key in blocks(hit.rect()) {
                    if let EffectMask::Brush(m) = &e.mask
                        && !m.has_tile(key)
                    {
                        continue;
                    }
                    let Some(r) = hit.sub(raster::block_rect(key)) else {
                        continue;
                    };
                    for y in r.y..r.y + r.h {
                        for x in r.x..r.x + r.w {
                            if mul(opacity, mul(e.mask.coverage(x, y), l.raster.keep(x, y))) != 0 {
                                return Ok(true);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(false)
}

/// 显示网格与原图 A8 块相互独立。dirty 返回内容区，render 使用 sample 区，
/// 显示时只画 content（相对 sample 的偏移即纹理裁切量）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileGrid {
    side: u32,
    guard: u32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridTile {
    pub content: PixelRect,
    pub sample: PixelRect,
}
impl Default for TileGrid {
    fn default() -> Self {
        Self {
            side: TILE,
            guard: 0,
        }
    }
}
impl TileGrid {
    pub fn new(side: u32, guard: u32) -> Result<Self> {
        let full = side
            .checked_add(guard.saturating_mul(2))
            .context("显示块尺寸溢出")?;
        ensure!(side > 0, "显示块尺寸无效");
        crate::check_size(full, full)?;
        Ok(Self { side, guard })
    }
    pub fn side(self) -> u32 {
        self.side
    }
    pub fn guard(self) -> u32 {
        self.guard
    }
    /// size 是 scaled_size 的结果，key 为显示网格列、行。
    pub fn tile(self, size: Dimensions, key: TileKey) -> Option<GridTile> {
        let x = key.0.checked_mul(self.side)?;
        let y = key.1.checked_mul(self.side)?;
        if x >= size.0 || y >= size.1 {
            return None;
        }
        let content = PixelRect {
            x,
            y,
            w: self.side.min(size.0 - x),
            h: self.side.min(size.1 - y),
        };
        let sample = PixelRect::clipped(content.rect().expand(self.guard as f64), size)?;
        Some(GridTile { content, sample })
    }
    pub fn dirty_tiles(
        self,
        doc: &EditDocument,
        layer: LayerId,
        keys: &[TileKey],
        scale: f64,
    ) -> Result<Vec<PixelRect>> {
        let index = doc.index(layer)?;
        self.dirty_regions(
            doc,
            keys.iter().map(|&k| (index, raster::block_rect(k))),
            scale,
        )
    }
}

/// 把原图脏块投影到当前缩放下的 768 网格。滤镜只向其蒙版内传播变化。
pub fn dirty_tiles(
    doc: &EditDocument,
    layer: LayerId,
    keys: &[TileKey],
    scale: f64,
) -> Result<Vec<PixelRect>> {
    TileGrid::default().dirty_tiles(doc, layer, keys, scale)
}

impl TileGrid {
    /// 输入是自底向上的图层序号和原图变化区，输出已去重。一次建立可见滤镜索引，
    /// 不让每条擦痕重复遍历整叠普通图层。
    pub fn dirty_regions(
        self,
        doc: &EditDocument,
        regions: impl IntoIterator<Item = (usize, Rect)>,
        scale: f64,
    ) -> Result<Vec<PixelRect>> {
        let effects: Vec<_> = doc
            .layers()
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                if l.visible
                    && l.opacity > 0.
                    && let LayerKind::Effect(e) = &l.kind
                {
                    Some((i, e))
                } else {
                    None
                }
            })
            .collect();
        let side = self.side;
        let transform = doc.composition.transform(doc.size)?;
        let size = scaled_size(transform.output_size, scale)?;
        let m = output_mapping(transform.forward, transform.output_size, size);
        let mut ids = BTreeSet::new();
        for (index, bounds) in regions {
            let Some(mut area) = bounds.intersect(Rect::canvas(doc.size)) else {
                continue;
            };
            ensure!(index < doc.layers.len(), "图层不存在");
            for &(i, e) in &effects {
                if i > index
                    && let Some(hit) = e
                        .mask
                        .bounds()
                        .and_then(|b| footprint(e.filter, area).intersect(b))
                {
                    area = area.union(hit);
                }
            }
            let padding = if integer_mapping(m) { 0. } else { 2. };
            if let Some(r) = PixelRect::clipped(
                m.bounds(area.expand(padding)).expand(self.guard as f64),
                size,
            ) {
                for j in r.y / side..(r.y + r.h).div_ceil(side) {
                    for i in r.x / side..(r.x + r.w).div_ceil(side) {
                        ids.insert((j * side, i * side));
                    }
                }
            }
        }
        Ok(ids
            .into_iter()
            .map(|(y, x)| PixelRect {
                x,
                y,
                w: side.min(size.0 - x),
                h: side.min(size.1 - y),
            })
            .collect())
    }
}
pub fn scaled_size(size: Dimensions, scale: f64) -> Result<Dimensions> {
    let (w, h) = (
        (size.0 as f64 * scale).ceil(),
        (size.1 as f64 * scale).ceil(),
    );
    ensure!(
        scale > 0. && w <= u32::MAX as f64 && h <= u32::MAX as f64,
        "显示倍率无效"
    );
    Ok((w as u32, h as u32))
}
/// 最后一列也要落到原图内。若显示尺寸向上取了整，就用取整后的真实比例，
/// 而不是让最后半个像素反投影到画布之外。脏块和取样必须用同一变换。
pub fn output_mapping(mut m: Affine, original: Dimensions, scaled: Dimensions) -> Affine {
    for (row, factor) in m.0.iter_mut().zip([
        scaled.0 as f64 / original.0 as f64,
        scaled.1 as f64 / original.1 as f64,
    ]) {
        for v in row {
            *v *= factor;
        }
    }
    m
}
fn integer_mapping(m: Affine) -> bool {
    let [[a, b, x], [c, d, y]] = m.0;
    x.fract() == 0.
        && y.fract() == 0.
        && ((a.abs() == 1. && d.abs() == 1. && b == 0. && c == 0.)
            || (a == 0. && d == 0. && b.abs() == 1. && c.abs() == 1.))
}
fn weights(t: f64, cubic: bool) -> [f64; 4] {
    if !cubic {
        return [1. - t, t, 0., 0.];
    }
    // Catmull-Rom 核。负瓣在反预乘前统一裁限，避免透明 RGB 渗入细边。
    let t2 = t * t;
    let t3 = t2 * t;
    [
        (-t + 2. * t2 - t3) * 0.5,
        1. - 2.5 * t2 + 1.5 * t3,
        (t + 4. * t2 - 3. * t3) * 0.5,
        (t3 - t2) * 0.5,
    ]
}
fn sample(image: &RgbaImage, (x, y): Point, cubic: bool) -> Rgba<u8> {
    let (x, y) = (x - 0.5, y - 0.5);
    let wx = weights(x - x.floor(), cubic);
    let wy = weights(y - y.floor(), cubic);
    let (x0, y0) = (
        x.floor() as i64 - cubic as i64,
        y.floor() as i64 - cubic as i64,
    );
    let mut sum = [0.; 4];
    let n = if cubic { 4 } else { 2 };
    for (j, b) in wy.iter().take(n).enumerate() {
        for (i, a) in wx.iter().take(n).enumerate() {
            let p = image[(
                (x0 + i as i64).clamp(0, image.width() as i64 - 1) as u32,
                (y0 + j as i64).clamp(0, image.height() as i64 - 1) as u32,
            )];
            let k = a * b * p[3] as f64;
            for c in 0..3 {
                sum[c] += p[c] as f64 * k;
            }
            sum[3] += k;
        }
    }
    let mut p = Rgba([0; 4]);
    p[3] = sum[3].round() as u8;
    if p[3] > 0 {
        for c in 0..3 {
            p[c] = (sum[c] / sum[3]).round() as u8;
        }
    }
    p
}

struct View<'a> {
    doc: &'a EditDocument,
    source: &'a EditSource,
    inv: Affine,
    layers: LayerSet<'a>,
    active: &'a dyn Fn() -> bool,
}
impl View<'_> {
    fn render(&self, tile: PixelRect) -> Result<RgbaImage> {
        ensure!((self.active)(), "合成已取消");
        let doc = self.doc;
        let inv = self.inv;
        let fill = if matches!(self.layers, LayerSet::All) {
            Rgba(doc.composition.fill.color())
        } else {
            Rgba([0; 4])
        };
        let integer = integer_mapping(inv);
        let bounds = inv.bounds(tile.rect());
        let Some(input) =
            PixelRect::clipped(bounds.expand(if integer { 0. } else { 2. }), doc.size)
        else {
            return Ok(RgbaImage::from_pixel(tile.w, tile.h, fill));
        };
        // 远距离缩小时，一个显示块可能反投影到整幅巨图。沿输出长边二分，
        // 使工作集随图块而非画布增长；分片始终用全局坐标，不重新对齐采样相位。
        if input.w as u64 * input.h as u64 > 4_194_304 && tile.w.max(tile.h) > 1 {
            let (mut a, mut b) = (tile, tile);
            if tile.w >= tile.h {
                a.w /= 2;
                b.x += a.w;
                b.w -= a.w;
            } else {
                a.h /= 2;
                b.y += a.h;
                b.h -= a.h;
            }
            let mut out = RgbaImage::new(tile.w, tile.h);
            for part in [a, b] {
                imageops::replace(
                    &mut out,
                    &self.render(part)?,
                    (part.x - tile.x) as i64,
                    (part.y - tile.y) as i64,
                );
            }
            return Ok(out);
        }
        let pixels = render_region(doc, self.source, input, self.layers, self.active)?;
        if integer && bounds == input.rect() {
            let [[a, b, _], [c, d, _]] = inv.0;
            if a == 1. && d == 1. {
                return Ok(pixels);
            }
            // 四个直角加翻转只有整数置换；保留 alpha=0 下的原 RGB，不经滤波。
            let map = |a: f64, b: f64, x: u32, y: u32, len: u32| {
                let i = if a != 0. { x } else { y };
                if a + b < 0. { len - 1 - i } else { i }
            };
            return Ok(RgbaImage::from_fn(tile.w, tile.h, |x, y| {
                pixels[(map(a, b, x, y, input.w), map(c, d, x, y, input.h))]
            }));
        }
        let mut out = RgbaImage::from_pixel(tile.w, tile.h, fill);
        for (j, row) in out.rows_mut().enumerate() {
            if j % 32 == 0 {
                ensure!((self.active)(), "合成已取消");
            }
            for (i, p) in row.enumerate() {
                let (x, y) = inv.map((
                    (tile.x + i as u32) as f64 + 0.5,
                    (tile.y + j as u32) as f64 + 0.5,
                ));
                if x >= 0. && x < doc.size.0 as f64 && y >= 0. && y < doc.size.1 as f64 {
                    *p = sample(
                        &pixels,
                        (x - input.x as f64, y - input.y as f64),
                        doc.composition.sampling == Sampling::Bicubic,
                    );
                }
            }
        }
        Ok(out)
    }
}

/// tile 是缩放后输出空间的半开像素矩形；取消、预算不足或缓存读取错误会明确返回。
pub fn try_render_tile(
    doc: &EditDocument,
    source: &EditSource,
    tile: impl Into<PixelRect>,
    scale: f64,
    active: impl Fn() -> bool,
) -> Result<RgbaImage> {
    render_layers_tile(doc, source, tile.into(), scale, LayerSet::All, active)
}

/// 缩放、旋转及裁切后的分组代理，分组之外（含扩画区）保持透明。
pub fn render_layers_tile(
    doc: &EditDocument,
    source: &EditSource,
    tile: PixelRect,
    scale: f64,
    layers: LayerSet<'_>,
    active: impl Fn() -> bool,
) -> Result<RgbaImage> {
    let t = doc.composition.transform(doc.size)?;
    let scaled = scaled_size(t.output_size, scale)?;
    tile.validate(scaled)?;
    ensure!(source.dimensions() == doc.size, "文档与原图尺寸不符");
    let inv = output_mapping(t.forward, t.output_size, scaled).inverse();
    View {
        doc,
        source,
        inv,
        layers,
        active: &active,
    }
    .render(tile)
}
/// 快速显示入口：0×0 是不可提交的无效块（取消或失败），不要缓存。
/// 需要分阶段诊断时用 try_render_tile；成片和保存一律走可报告错误的路径。
pub fn render_tile(
    doc: &EditDocument,
    source: &EditSource,
    tile: impl Into<PixelRect>,
    scale: f64,
    active: impl Fn() -> bool,
) -> RgbaImage {
    try_render_tile(doc, source, tile, scale, active).unwrap_or_default()
}
pub fn render_document(doc: &EditDocument, source: &EditSource) -> Result<RgbaImage> {
    let t = doc.composition.transform(doc.size)?;
    crate::check_size(t.output_size.0, t.output_size.1)?;
    let view = View {
        doc,
        source,
        inv: t.inverse,
        layers: LayerSet::All,
        active: &|| true,
    };
    let full = PixelRect::full(t.output_size);
    if full.w.max(full.h) <= TILE {
        return view.render(full);
    }
    let mut out = RgbaImage::new(full.w, full.h);
    for tile in full.regions(TILE) {
        let block = view.render(tile)?;
        imageops::replace(&mut out, &block, tile.x as i64, tile.y as i64);
    }
    Ok(out)
}
