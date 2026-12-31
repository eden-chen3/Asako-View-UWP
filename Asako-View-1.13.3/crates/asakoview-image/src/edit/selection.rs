//! 选框独立于像素层；浮动选区只保存非空片段。预览在 COW 工作副本上进行，
//! Esc 丢弃片段即可；确认时才在同一事务中清除源区并把片段落回原层。
use super::{
    Dimensions,
    compose::{self, PixelRect},
    doc::{Bitmap, EditDocument, EditSource, LayerId, LayerKind},
    geometry::{CropAspect, Point, Rect},
    raster::{BLOCK, Mark, SparseMask, TileKey, alpha, block_rect, blocks, mul},
};
use anyhow::{Context, Result, ensure};
use std::sync::Arc;
mod contours;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    pub rect: Rect,
    pub elliptical: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sample {
    Current,
    Merged,
}

impl Selection {
    pub fn rectangle(rect: Rect) -> Self {
        Self {
            rect,
            elliptical: false,
        }
    }
    pub fn ellipse(rect: Rect) -> Self {
        Self {
            rect,
            elliptical: true,
        }
    }
    pub fn translated(self, dx: f64, dy: f64) -> Self {
        Self {
            rect: self.rect.translate(dx, dy),
            ..self
        }
    }
    /// 矩形直接计算像素交面积；椭圆内部和外部快速判定，仅在边界做子像素积分。
    pub fn coverage(&self, x: u32, y: u32) -> u8 {
        let r = self.rect;
        let Some(p) = r.intersect(Rect::new(x as f64, y as f64, 1., 1.)) else {
            return 0;
        };
        if !self.elliptical {
            return alpha((p.w * p.h) as f32);
        }
        let (cx, cy) = r.center();
        let norm = |dx: f64, dy: f64| (2. * dx / r.w).powi(2) + (2. * dy / r.h).powi(2);
        let (dx, dy) = ((x as f64 + 0.5 - cx).abs(), (y as f64 + 0.5 - cy).abs());
        if norm(dx + 0.5, dy + 0.5) <= 1. {
            return 255;
        }
        if norm((dx - 0.5).max(0.), (dy - 0.5).max(0.)) >= 1. {
            return 0;
        }
        let mut area = 0.;
        for j in 0..8 {
            let v = (p.y + (j as f64 + 0.5) * p.h / 8. - cy) * 2. / r.h;
            let u = r.w * 0.5 * (1. - v * v).max(0.).sqrt();
            area += ((cx + u).min(p.right()) - (cx - u).max(p.x)).max(0.);
        }
        alpha((area * p.h / 8.) as f32)
    }
    pub fn copy(&self, doc: &EditDocument, source: &EditSource, sample: Sample) -> Result<Bitmap> {
        PixelSelection::from(*self).copy(doc, source, sample)
    }
    pub fn copy_to_layer(
        &self,
        doc: &mut EditDocument,
        source: &EditSource,
        sample: Sample,
        name: impl Into<String>,
    ) -> Result<LayerId> {
        let bitmap = self.copy(doc, source, sample)?;
        Ok(doc.add(name, LayerKind::Bitmap(bitmap)))
    }
    pub fn delete(&self, doc: &mut EditDocument) -> Result<()> {
        doc.mark(doc.current()?.id(), Mark::Clear(*self))?;
        Ok(())
    }
    pub fn fill(&self, doc: &mut EditDocument, mut color: [u8; 4], opacity: f32) -> Result<()> {
        color[3] = mul(color[3], alpha(opacity));
        doc.mark(doc.current()?.id(), Mark::Fill(*self, color))?;
        Ok(())
    }
    pub fn crop(&self, doc: &mut EditDocument) -> Result<()> {
        let (m, _) = doc.composition.expanded(doc.dimensions())?;
        let r = self
            .rect
            .intersect(Rect::canvas(doc.dimensions()))
            .context("选区在画布之外")?;
        doc.composition.crop = Some(m.bounds(r));
        doc.composition.aspect = CropAspect::Free;
        doc.composition.auto_inscribe = false;
        Ok(())
    }
    pub fn float(&self, doc: &EditDocument, source: &EditSource) -> Result<FloatingSelection> {
        PixelSelection::from(*self).float(doc, source)
    }
    pub fn cut_to_layer(
        &self,
        doc: &mut EditDocument,
        source: &EditSource,
        name: impl Into<String>,
    ) -> Result<LayerId> {
        PixelSelection::from(*self).cut_to_layer(doc, source, name)
    }
}

/// 矩形、椭圆仍保留小数几何。位移仅替换有符号偏移，不复制或裁掉画布外的块。
#[derive(Clone, Debug)]
pub enum PixelSelection {
    Primitive(Selection),
    Mask {
        data: Arc<SparseMask>,
        offset: (i32, i32),
    },
}
impl From<Selection> for PixelSelection {
    fn from(value: Selection) -> Self {
        Self::Primitive(value)
    }
}
impl From<Arc<SparseMask>> for PixelSelection {
    fn from(data: Arc<SparseMask>) -> Self {
        Self::Mask {
            data,
            offset: (0, 0),
        }
    }
}

impl PixelSelection {
    pub fn polygon(size: Dimensions, points: &[Point]) -> Result<Self> {
        ensure!(
            size.0 > 0 && size.1 > 0 && size.0.max(size.1) <= crate::MAX_EDGE,
            "选区尺寸无效"
        );
        Ok(Arc::new(SparseMask::polygon_mask(size, points)?).into())
    }
    pub fn bounds(&self) -> Option<Rect> {
        match self {
            Self::Primitive(s) => s.rect.valid().then_some(s.rect),
            Self::Mask { data, offset } => {
                Some(data.bounds()?.translate(offset.0 as f64, offset.1 as f64))
            }
        }
    }
    pub fn is_empty(&self) -> bool {
        self.bounds().is_none()
    }
    fn signed_coverage(&self, x: i64, y: i64) -> u8 {
        match self {
            Self::Primitive(s) => {
                // 轮廓需访问负坐标，先把待查像素平移到原点。
                s.translated(-(x as f64), -(y as f64)).coverage(0, 0)
            }
            Self::Mask { data, offset } => {
                match (
                    u32::try_from(x - offset.0 as i64),
                    u32::try_from(y - offset.1 as i64),
                ) {
                    (Ok(u), Ok(v)) => data.coverage(u, v),
                    _ => 0,
                }
            }
        }
    }
    pub fn coverage(&self, x: u32, y: u32) -> u8 {
        if let Self::Primitive(s) = self {
            s.coverage(x, y)
        } else {
            self.signed_coverage(x as i64, y as i64)
        }
    }
    /// 与 50% 蚂蚁线使用同一个阈值；半透明边缘的实际操作仍使用完整 A8。
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x.is_finite()
            && y.is_finite()
            && self.bounds().is_some_and(|r| r.contains((x, y)))
            && self.signed_coverage(x.floor() as i64, y.floor() as i64) >= 128
    }
    pub fn translated(&self, dx: i32, dy: i32) -> Result<Self> {
        Ok(match self {
            Self::Primitive(s) => s.translated(dx as f64, dy as f64).into(),
            Self::Mask { data, offset } => Self::Mask {
                data: data.clone(),
                offset: (
                    offset.0.checked_add(dx).context("横向偏移过大")?,
                    offset.1.checked_add(dy).context("纵向偏移过大")?,
                ),
            },
        })
    }

    // 各块紧框在平移后仍不相交。按此读取不会把相距很远的两笔间的透明区域读入。
    pub(super) fn regions(&self, size: Dimensions) -> Vec<Rect> {
        let canvas = Rect::canvas(size);
        match self {
            Self::Primitive(s) => s.rect.intersect(canvas).into_iter().collect(),
            Self::Mask { data, offset } => data
                .non_empty_tiles()
                .filter_map(|(key, r)| {
                    let shifted = r.translate(offset.0 as f64, offset.1 as f64);
                    let clipped = shifted.intersect(canvas)?;
                    if clipped == shifted {
                        return Some(clipped);
                    }
                    // 边界截走极值后旧紧框不再可靠，尤其是同一块中只有两个远端小岛。
                    let tile = data.tile(key)?;
                    let origin = block_rect(key).translate(offset.0 as f64, offset.1 as f64);
                    let start = (clipped.x - origin.x) as usize;
                    let end = (clipped.right() - origin.x) as usize;
                    (clipped.y as u32..clipped.bottom() as u32)
                        .filter_map(|y| {
                            let i = (y as f64 - origin.y) as usize * BLOCK as usize;
                            let row = &tile[i + start..i + end];
                            let l = row.iter().position(|&v| v != 0)?;
                            let r = row.iter().rposition(|&v| v != 0)?;
                            Some(Rect::new(
                                clipped.x + l as f64,
                                y as f64,
                                (r - l + 1) as f64,
                                1.,
                            ))
                        })
                        .reduce(Rect::union)
                })
                .collect(),
        }
    }
    /// 以目标画布的块网格返回非空键（非整块平移时重新分桶、去重）。
    pub fn non_empty_tiles(&self, size: Dimensions) -> impl Iterator<Item = TileKey> {
        let mut keys = std::collections::BTreeSet::new();
        for area in self.regions(size) {
            for key in blocks(area) {
                let Some(r) = block_rect(key).intersect(area) else {
                    continue;
                };
                if (r.y as u32..r.bottom().ceil() as u32)
                    .any(|y| (r.x as u32..r.right().ceil() as u32).any(|x| self.coverage(x, y) > 0))
                {
                    keys.insert(key);
                }
            }
        }
        keys.into_iter()
    }
    /// 切换到加选/减选画笔时将几何或平移选区投到画布坐标。
    pub fn to_mask(&self, size: Dimensions) -> Result<Arc<SparseMask>> {
        ensure!(
            size.0 > 0 && size.1 > 0 && size.0.max(size.1) <= crate::MAX_EDGE,
            "选区尺寸无效"
        );
        if let Self::Mask {
            data,
            offset: (0, 0),
        } = self
            && data
                .bounds()
                .is_none_or(|b| b.right() <= size.0 as f64 && b.bottom() <= size.1 as f64)
        {
            return Ok(data.clone());
        }
        let mut out = SparseMask::default();
        for key in self.non_empty_tiles(size) {
            let mut data = vec![0; (BLOCK * BLOCK) as usize];
            for y in 0..BLOCK.min(size.1 - key.1 * BLOCK) {
                for x in 0..BLOCK.min(size.0 - key.0 * BLOCK) {
                    data[(y * BLOCK + x) as usize] =
                        self.coverage(key.0 * BLOCK + x, key.1 * BLOCK + y);
                }
            }
            out.merge_tile(key, &data, super::raster::MaskOp::Replace)?;
        }
        Ok(Arc::new(out))
    }

    pub fn copy(&self, doc: &EditDocument, source: &EditSource, sample: Sample) -> Result<Bitmap> {
        let areas = self.regions(doc.size);
        let bounds = areas
            .iter()
            .copied()
            .reduce(Rect::union)
            .context("选区在画布之外")?;
        let r = PixelRect::clipped(bounds, doc.size).context("选区在画布之外")?;
        // Bitmap 仍是连续载荷。先检查整张输出而非单块预算，拒绝超限的稀疏远岛。
        crate::check_size(r.w, r.h)?;
        let layer = if sample == Sample::Current {
            Some(doc.current()?.id())
        } else {
            None
        };
        let mut image = if areas.len() == 1 {
            None
        } else {
            Some(image::RgbaImage::new(r.w, r.h))
        };
        for area in areas {
            let part = PixelRect::clipped(area, doc.size).context("选区在画布之外")?;
            let mut piece = compose::read_document(doc, source, part, layer, &|| true)?;
            for (x, y, p) in piece.enumerate_pixels_mut() {
                p[3] = mul(p[3], self.coverage(x + part.x, y + part.y));
            }
            if let Some(dst) = &mut image {
                image::imageops::replace(dst, &piece, (part.x - r.x) as i64, (part.y - r.y) as i64);
            } else {
                image = Some(piece);
            }
        }
        Bitmap::new(
            image.context("选区为空")?,
            (r.x.try_into()?, r.y.try_into()?),
        )
        .context("选区中没有可见像素")
    }
    pub fn copy_to_layer(
        &self,
        doc: &mut EditDocument,
        source: &EditSource,
        sample: Sample,
        name: impl Into<String>,
    ) -> Result<LayerId> {
        let bitmap = self.copy(doc, source, sample)?;
        Ok(doc.add(name, LayerKind::Bitmap(bitmap)))
    }
    pub fn delete(&self, doc: &mut EditDocument) -> Result<()> {
        doc.mark(doc.current()?.id(), Mark::ClearRegion(self.clone()))?;
        Ok(())
    }
    pub fn fill(&self, doc: &mut EditDocument, mut color: [u8; 4], opacity: f32) -> Result<()> {
        color[3] = mul(color[3], alpha(opacity));
        doc.mark(doc.current()?.id(), Mark::FillRegion(self.clone(), color))?;
        Ok(())
    }
    pub fn crop(&self, doc: &mut EditDocument) -> Result<()> {
        let r = self
            .regions(doc.size)
            .into_iter()
            .reduce(Rect::union)
            .context("选区在画布之外")?;
        Selection::rectangle(r).crop(doc)
    }
    pub fn float(&self, doc: &EditDocument, source: &EditSource) -> Result<FloatingSelection> {
        let target = doc.current()?;
        target.editable_pixels()?;
        Ok(FloatingSelection {
            target: target.id(),
            area: self.clone(),
            bitmap: self.copy(doc, source, Sample::Current)?,
            delta: (0, 0),
        })
    }

    /// 仅在所有步骤成功后发布新文档。上层滤镜仍在两层之上，剪除与贴图均为本图内容。
    pub fn cut_to_layer(
        &self,
        doc: &mut EditDocument,
        source: &EditSource,
        name: impl Into<String>,
    ) -> Result<LayerId> {
        let target = doc.current()?;
        target.editable_pixels()?;
        ensure!(target.visible && target.opacity > 0., "图层不可见");
        let id = target.id();
        let index = doc.index(id)?;
        let bitmap = self.copy(doc, source, Sample::Current)?;
        let offset = bitmap.offset;
        let mut draft = doc.clone();
        let destination = draft.add(name, LayerKind::Bitmap(bitmap));
        let changed = draft.mark(
            id,
            Mark::LocalCut {
                area: self.clone(),
                destination,
            },
        )?;
        ensure!(!changed.is_empty(), "选区中没有可见像素");
        let pair = super::doc::CutPair {
            source: id,
            original: target.raster.clone(),
            after: draft.layer(id)?.raster.version.clone(),
            offset,
        };
        let layer = draft.get_mut(destination)?;
        layer.opacity = target.opacity;
        layer.cut = Some(Arc::new(pair));
        Arc::make_mut(&mut draft.layers)[index + 1..].rotate_right(1);
        *doc = draft;
        Ok(destination)
    }
}

#[derive(Clone, Debug)]
pub struct FloatingSelection {
    target: LayerId,
    area: PixelSelection,
    bitmap: Bitmap,
    pub delta: (i32, i32),
}
impl FloatingSelection {
    /// 兼容旧界面。非几何选区仅返回外框，新代码应取 pixel_area。
    pub fn area(&self) -> Selection {
        let s = match &self.area {
            PixelSelection::Primitive(s) => *s,
            _ => Selection::rectangle(self.area.bounds().unwrap_or_default()),
        };
        s.translated(self.delta.0 as f64, self.delta.1 as f64)
    }
    pub fn pixel_area(&self) -> Result<PixelSelection> {
        self.area.translated(self.delta.0, self.delta.1)
    }
    pub fn original_area(&self) -> &PixelSelection {
        &self.area
    }
    pub fn bitmap(&self) -> &Bitmap {
        &self.bitmap
    }
    pub fn target(&self) -> LayerId {
        self.target
    }
    pub fn preview(&self, doc: &EditDocument) -> Result<EditDocument> {
        let mut draft = doc.clone();
        self.commit(&mut draft)?;
        Ok(draft)
    }
    pub fn commit(&self, doc: &mut EditDocument) -> Result<()> {
        if self.delta == (0, 0) {
            return Ok(());
        }
        ensure!(doc.current()?.id() == self.target, "已切换图层，请重新选取");
        let mut bitmap = self.bitmap.clone();
        bitmap.offset.0 = bitmap
            .offset
            .0
            .checked_add(self.delta.0)
            .context("横向偏移过大")?;
        bitmap.offset.1 = bitmap
            .offset
            .1
            .checked_add(self.delta.1)
            .context("纵向偏移过大")?;
        let mark = match &self.area {
            PixelSelection::Primitive(s) => Mark::Move(*s, bitmap),
            area => {
                self.pixel_area()?;
                ensure!(
                    bitmap.bounds().intersect(Rect::canvas(doc.size)).is_some(),
                    "选区在画布之外"
                );
                Mark::MoveRegion(area.clone(), bitmap)
            }
        };
        doc.mark(self.target, mark)?;
        Ok(())
    }
}
