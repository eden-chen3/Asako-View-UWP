//! 实时手势独占工作副本，视口随时可借用 preview 或克隆快照送到后台。
//! 鼠标按下就 push 一次，移动继续 push；取消只需丢弃手势，抬手才进入历史。
use super::{BLOCK, Brush, LiveStroke, Patch, Span, TileKey, blocks, mul};
use crate::edit::{
    compose::{self, PixelRect, TileGrid},
    doc::{EditDocument, EditHistory, Effect, EffectMask, Filter, Layer, LayerId, LayerKind},
    geometry::{Point, Rect},
};
use anyhow::{Result, ensure};
use image::Rgba;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EraseTarget {
    /// 不依赖当前选择。即使背景已经解锁，也只擦可见且未锁定的标注。
    #[default]
    Annotations,
    /// 严格限于落笔时选中的图层，允许对已解锁背景做 destination-out。
    CurrentLayer,
}

pub(super) fn validate_brush(brush: Brush) -> Result<()> {
    ensure!(
        brush.diameter_px.is_finite()
            && brush.diameter_px > 0.
            && brush.hardness.is_finite()
            && brush.opacity.is_finite(),
        "笔刷参数无效"
    );
    Ok(())
}

/// 不同于 UI 的 finish → 自有提交入口，直接用内核历史时要防止旧草稿覆盖新操作。
fn submit(
    history: &mut EditHistory,
    original: &EditDocument,
    finished: Option<EditDocument>,
) -> Result<bool> {
    let Some(draft) = finished else {
        return Ok(false);
    };
    let now = history.document();
    ensure!(
        Arc::ptr_eq(&original.layers, &now.layers)
            && original.composition == now.composition
            && original.selected == now.selected,
        "落笔后文档已更改，请重新操作"
    );
    history.transaction(|d| {
        *d = draft;
        Ok(true)
    })
}

/// 只记录最后一次 push 的像素变化。原图块键用于已有缓存；投影视口时直接用小范围，
/// 保留层序、旋转、裁剪、缩放和上方滤镜的依赖，最终按显示网格去重。
#[derive(Default)]
struct Frame(Vec<(usize, Rect)>);
impl Frame {
    fn keys(&self, doc: &EditDocument) -> Vec<TileKey> {
        self.0
            .iter()
            .filter_map(|(_, r)| r.intersect(Rect::canvas(doc.size)))
            .flat_map(blocks)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    // 每组只含同一层同一块。合并所有相接框（新行有时会跨接上一行的多个碎片）。
    // 软边量化会产生许多孤立像素，每块最多保留四个簇，超出时选面积增量最小的框。
    fn compact(
        &mut self,
        index: usize,
        spans: impl IntoIterator<Item = Span>,
        filter: Option<Filter>,
    ) {
        let begin = self.0.len();
        for span in spans {
            let mut r = span.rect();
            let mut i = begin;
            while i < self.0.len() {
                let p = self.0[i].1;
                if p.bottom() >= r.y && r.bottom() >= p.y && p.x <= r.right() && r.x <= p.right() {
                    r = r.union(self.0.swap_remove(i).1);
                    i = begin;
                } else {
                    i += 1
                }
            }
            if self.0.len() - begin == 4 {
                let cost = |p: Rect| {
                    let b = p.union(r);
                    b.w * b.h - p.w * p.h
                };
                let (_, p) = self.0[begin..]
                    .iter_mut()
                    .min_by(|a, b| cost(a.1).total_cmp(&cost(b.1)))
                    .unwrap();
                *p = p.union(r);
            } else {
                self.0.push((index, r));
            }
        }
        if let Some(f) = filter {
            for (_, r) in &mut self.0[begin..] {
                *r = compose::footprint(f, *r)
            }
        }
    }
}

/// 缓存由本笔独占，original 在整个手势内不可变；其层序号是该快照里的唯一版本键，
/// 不以可被撤销分叉复用的 LayerId 作全局键。所有层共用 32 块（最多 2 MiB）。
#[derive(Default)]
struct Outlines {
    entries: Vec<(usize, TileKey, Vec<u8>)>,
    #[cfg(test)]
    misses: usize,
}
impl Outlines {
    fn get(&mut self, original: &EditDocument, index: usize, key: TileKey) -> Result<&[u8]> {
        if let Some(i) = self
            .entries
            .iter()
            .position(|(v, k, _)| (*v, *k) == (index, key))
        {
            self.entries[i..].rotate_left(1);
        } else {
            if self.entries.len() == 32 {
                self.entries.remove(0);
            }
            self.entries.push((
                index,
                key,
                compose::object_alpha(&original.layers[index], key)?,
            ));
            #[cfg(test)]
            {
                self.misses += 1;
            }
        }
        Ok(&self.entries.last().unwrap().2)
    }
}

struct Erasable {
    index: usize,
    bounds: Rect,
    touched: BTreeSet<TileKey>,
}
impl Erasable {
    fn overlaps(&self, layer: &Layer, span: Span, outline: Option<&[u8]>) -> bool {
        if self.bounds.intersect(span.rect()).is_none() {
            return false;
        }
        let y = span.y;
        (span.x0..span.x1).any(|x| {
            let raster = layer.raster();
            match &layer.kind {
                LayerKind::Background => {
                    raster.keep(x, y) != 0 || raster.pixel_alpha(x, y, Rgba([0; 4])) != 0
                }
                LayerKind::Paint => raster.pixel_alpha(x, y, Rgba([0; 4])) != 0,
                LayerKind::Bitmap(b) => raster.pixel_alpha(x, y, b.pixel(x, y)) != 0,
                LayerKind::Effect(e) => mul(e.mask.coverage(x, y), raster.keep(x, y)) != 0,
                LayerKind::Text(_) | LayerKind::Shape(_) => {
                    outline.is_some_and(|a| a[((y % BLOCK) * BLOCK + x % BLOCK) as usize] != 0)
                }
                LayerKind::Adjustment(_) => false,
            }
        })
    }
}

pub struct LiveErase {
    original: EditDocument,
    draft: EditDocument,
    live: LiveStroke,
    targets: Vec<Erasable>,
    outlines: Outlines,
    frame: Frame,
}

impl LiveErase {
    pub fn new(doc: &EditDocument, brush: Brush, target: EraseTarget) -> Result<Self> {
        validate_brush(brush)?;
        if target == EraseTarget::CurrentLayer {
            doc.current()?.check_stroke(true)?;
        }
        let canvas = Rect::canvas(doc.size);
        let mut targets = vec![];
        for (index, layer) in doc.layers().iter().enumerate() {
            let eligible = match target {
                EraseTarget::Annotations => {
                    layer.visible
                        && layer.opacity > 0.
                        && !layer.locked
                        && !matches!(layer.kind, LayerKind::Background | LayerKind::Adjustment(_))
                }
                EraseTarget::CurrentLayer => Some(layer.id) == doc.selected,
            };
            if !eligible {
                continue;
            }
            // 贴图外仍可能有补画，绘制层也不应在每次落笔前遍历所有历史墨迹。
            let bounds = match &layer.kind {
                LayerKind::Shape(s) => s.bounds(),
                LayerKind::Text(_) => layer.text_layout()?.bounds,
                LayerKind::Effect(e) => {
                    let Some(b) = e.mask.bounds() else { continue };
                    b
                }
                LayerKind::Paint => {
                    let Some(b) = layer.raster.ink_bounds() else {
                        continue;
                    };
                    b
                }
                LayerKind::Bitmap(b) if layer.raster.tile_count() == 0 => b.bounds(),
                _ => canvas,
            };
            if let Some(bounds) = bounds.intersect(canvas) {
                targets.push(Erasable {
                    index,
                    bounds,
                    touched: BTreeSet::new(),
                });
            }
        }
        Ok(Self {
            original: doc.clone(),
            draft: doc.clone(),
            live: LiveStroke::new(doc.size, brush),
            targets,
            outlines: Outlines::default(),
            frame: Frame::default(),
        })
    }

    /// 首点是起终点相同的胶囊，无需等待 MouseMove。返回本段实际触及各层的
    /// 256 原图块的并集；重复扫过同一点不会二次扣除半透明笔刷的流量。
    pub fn push(&mut self, point: Point) -> Result<Vec<TileKey>> {
        ensure!(point.0.is_finite() && point.1.is_finite(), "笔迹坐标无效");
        self.frame.0.clear();
        let mut groups = BTreeMap::<TileKey, Vec<Span>>::new();
        self.live.push(point);
        for &s in self.live.spans() {
            groups.entry(s.key).or_default().push(s)
        }
        let mut hits = vec![];
        for target in &mut self.targets {
            let layer = &self.original.layers[target.index];
            let base = !matches!(layer.kind, LayerKind::Paint);
            for (&key, spans) in &groups {
                let old = layer.raster.patch(key);
                if (!base && old.is_none())
                    || target.bounds.intersect(super::block_rect(key)).is_none()
                {
                    continue;
                }
                let outline = if matches!(layer.kind, LayerKind::Shape(_) | LayerKind::Text(_)) {
                    Some(self.outlines.get(&self.original, target.index, key)?)
                } else {
                    None
                };
                hits.clear();
                hits.extend(
                    spans
                        .iter()
                        .copied()
                        .filter(|&s| target.overlaps(layer, s, outline)),
                );
                if hits.is_empty() {
                    continue;
                }
                let coverage = &self.live.mask.tiles[&key].data;
                let draft = &mut Arc::make_mut(&mut self.draft.layers)[target.index];
                let raster = Arc::make_mut(&mut draft.raster);
                raster.version = Arc::new(());
                raster.tight.take();
                let dst = raster.tiles.entry(key).or_default();
                let empty = Patch::default();
                for &span in &hits {
                    dst.write(span, base, Some(old.unwrap_or(&empty)), false, |_, i| {
                        (None, coverage[i])
                    });
                }
                target.touched.insert(key);
                self.frame.compact(target.index, hits.iter().copied(), None);
            }
        }
        Ok(self.frame.keys(&self.draft))
    }

    pub fn preview(&self) -> &EditDocument {
        &self.draft
    }
    pub fn dirty_tiles(&self, scale: f64) -> Result<Vec<PixelRect>> {
        self.dirty_tiles_on(TileGrid::default(), scale)
    }
    pub fn dirty_tiles_on(&self, grid: TileGrid, scale: f64) -> Result<Vec<PixelRect>> {
        grid.dirty_regions(&self.draft, self.frame.0.iter().copied(), scale)
    }

    /// 复用已算好的草稿，只补可重放的轨迹。无命中返回 None，UI 无需制造空撤销步。
    pub fn finish(mut self) -> Option<EditDocument> {
        if self.targets.iter().all(|t| t.touched.is_empty()) {
            return None;
        }
        let mark = Arc::new(self.live.finish(None));
        let layers = Arc::make_mut(&mut self.draft.layers);
        for t in self.targets.into_iter().filter(|t| !t.touched.is_empty()) {
            let keys: Vec<_> = t.touched.into_iter().collect();
            Arc::make_mut(&mut layers[t.index].raster).record(mark.clone(), &keys);
        }
        Some(self.draft)
    }
    /// 多个受影响层作为同一个事务保存。false 表示整笔没有命中。
    pub fn commit(self, history: &mut EditHistory) -> Result<bool> {
        submit(history, &self.original.clone(), self.finish())
    }
}

/// 一笔一个可独立调参、移动、擦除和撤销的效果层。只保存蒙版，不把当前底图或
/// 滤镜结果烘焙进图层；下层内容变化后，会从同一份蒙版重新计算。
pub struct LiveEffectStroke {
    original: EditDocument,
    draft: EditDocument,
    index: usize,
    brush: Brush,
    last: Option<Point>,
    frame: Frame,
}

impl LiveEffectStroke {
    pub fn new(doc: &EditDocument, filter: Filter, brush: Brush) -> Result<Self> {
        filter.validate()?;
        validate_brush(brush)?;
        let name = match filter {
            Filter::Mosaic { .. } => "马赛克画笔",
            Filter::Gaussian { .. } => "模糊画笔",
        };
        let mut draft = doc.clone();
        draft.add(
            name,
            LayerKind::Effect(Effect {
                filter,
                mask: EffectMask::Brush(Arc::default()),
            }),
        );
        Ok(Self {
            original: doc.clone(),
            index: doc.layers.len(),
            draft,
            brush,
            last: None,
            frame: Frame::default(),
        })
    }
    pub fn layer_id(&self) -> LayerId {
        self.draft.layers[self.index].id
    }
    pub fn preview(&self) -> &EditDocument {
        &self.draft
    }

    /// 返回本段新增覆盖区所需的 256 原图块，含高斯外沿或完整马赛克网格。
    /// 首点立即成圆；同一笔按最大覆盖率合并，拖动采样频率不影响最终强度。
    pub fn push(&mut self, point: Point) -> Result<Vec<TileKey>> {
        ensure!(point.0.is_finite() && point.1.is_finite(), "笔迹坐标无效");
        self.frame.0.clear();
        let from = self.last.replace(point);
        let layer = &mut Arc::make_mut(&mut self.draft.layers)[self.index];
        let LayerKind::Effect(Effect {
            filter,
            mask: EffectMask::Brush(mask),
        }) = &mut layer.kind
        else {
            unreachable!("手势独占新增的画笔效果层")
        };
        let mut groups = BTreeMap::<TileKey, Vec<Span>>::new();
        Arc::make_mut(mask).sweep_clipped(
            self.draft.size,
            (from.unwrap_or(point), point),
            self.brush,
            None,
            from.is_some(),
            |s| groups.entry(s.key).or_default().push(s),
        );
        for spans in groups.into_values() {
            self.frame.compact(self.index, spans, Some(*filter));
        }
        if !self.frame.0.is_empty() {
            // same_pixels 以 layout 的 Arc 身份标识对象内容，不能让前后两帧共享旧标记。
            layer.layout = Arc::default();
        }
        Ok(self.frame.keys(&self.draft))
    }

    pub fn dirty_tiles(&self, scale: f64) -> Result<Vec<PixelRect>> {
        self.dirty_tiles_on(TileGrid::default(), scale)
    }
    pub fn dirty_tiles_on(&self, grid: TileGrid, scale: f64) -> Result<Vec<PixelRect>> {
        grid.dirty_regions(&self.draft, self.frame.0.iter().copied(), scale)
    }
    pub fn finish(self) -> Option<EditDocument> {
        (self.draft.layers[self.index].pixel_bytes() != 0).then_some(self.draft)
    }
    pub fn commit(self, history: &mut EditHistory) -> Result<bool> {
        submit(history, &self.original.clone(), self.finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::doc::{EditSource, Shape, ShapeKind};
    use image::RgbaImage;

    #[test]
    fn erase_reuses_outlines_and_compacts_rows() -> Result<()> {
        let source = EditSource::from(RgbaImage::new(800, 330));
        let mut doc = EditDocument::new(&source);
        let id = doc.add(
            "跨块",
            LayerKind::Shape(Shape::new(
                ShapeKind::Cover,
                (0., 0.),
                (800., 330.),
                [255; 4],
                1.,
            )),
        );
        let brush = Brush {
            hardness: 0.4,
            ..Brush::round(360.)
        };
        let mut live = LiveErase::new(&doc, brush, EraseTarget::CurrentLayer)?;
        live.push((415., 145.))?;
        let n = live.outlines.misses;
        assert!(n >= 4 && live.frame.0.len() <= n);
        for p in [(420., 145.), (411., 146.), (418., 141.)] {
            live.push(p)?;
            assert_eq!(live.outlines.misses, n);
            assert!(live.frame.0.len() <= 4 * n);
        }
        let mut got = live.finish().unwrap();
        let draft = compose::render_document(&got, &source)?;
        got.rebuild_tiles(id, &got.layer(id)?.raster().tile_keys().collect::<Vec<_>>())?;
        assert_eq!(draft, compose::render_document(&got, &source)?);
        Ok(())
    }
}
