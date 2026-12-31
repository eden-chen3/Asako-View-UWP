//! 文档只描述编辑意图，不持有第二份原图。坐标、字号和笔径均为未旋转原图的像素。
//! LayerId 不依赖堆叠下标，后台渲染可借用文档快照，前台继续修改下一版本。
use super::{
    Dimensions,
    geometry::{Composition, Point, Rect},
    raster::{Mark, PaintLayer, SparseMask, TileKey},
    typography::TextObject,
};
use anyhow::{Context, Result, ensure};
use image::{Rgba, RgbaImage, metadata::Orientation};
use std::sync::Arc;

mod objects;
pub use super::Area;

#[derive(Clone)]
pub enum EditSource {
    Pixels(Arc<RgbaImage>),
    Pyramid(Arc<crate::Pyramid>),
}
impl From<Arc<RgbaImage>> for EditSource {
    fn from(i: Arc<RgbaImage>) -> Self {
        Self::Pixels(i)
    }
}
impl From<RgbaImage> for EditSource {
    fn from(i: RgbaImage) -> Self {
        Self::Pixels(Arc::new(i))
    }
}
impl From<Arc<crate::Pyramid>> for EditSource {
    fn from(p: Arc<crate::Pyramid>) -> Self {
        Self::Pyramid(p)
    }
}
impl EditSource {
    /// 由旧编辑器的预览升级：在解码前后都核对用户打开的版本。
    /// 已有无损分块源可直接 EditSource::from(pyramid)，不要传 Level.pixels 概览。
    pub fn open(path: &std::path::Path, expected: super::SourceStamp) -> Result<Self> {
        ensure!(
            super::SourceStamp::read(path)? == expected,
            "原件已变化，请重新打开"
        );
        let pixels = crate::decode(path)?;
        ensure!(
            super::SourceStamp::read(path)? == expected,
            "读取期间原件有变，请重新打开"
        );
        Ok(Self::from(pixels))
    }
    pub fn dimensions(&self) -> Dimensions {
        match self {
            Self::Pixels(p) => p.dimensions(),
            Self::Pyramid(p) => p.dimensions(),
        }
    }
    /// 原图坐标；金字塔第 1 倍是无损原始像素，绝不拿概览当底图。
    pub fn read(
        &self,
        (x, y, w, h): (u32, u32, u32, u32),
        active: impl Fn() -> bool,
    ) -> Result<RgbaImage> {
        let size = self.dimensions();
        ensure!(active(), "读取已取消");
        ensure!(
            w > 0
                && h > 0
                && x.checked_add(w).is_some_and(|n| n <= size.0)
                && y.checked_add(h).is_some_and(|n| n <= size.1)
                && w as u64 * h as u64 <= crate::MAX_BYTES / 4,
            "原图读取区域无效"
        );
        match self {
            Self::Pixels(p) => {
                // RGBA8 连续行直接复制，避免每次笔尖移动逐像素调用 GenericImageView。
                let mut out = RgbaImage::new(w, h);
                let stride = p.width() as usize * 4;
                for (j, row) in out.as_mut().chunks_exact_mut(w as usize * 4).enumerate() {
                    let start = (y as usize + j) * stride + x as usize * 4;
                    row.copy_from_slice(&p.as_raw()[start..start + row.len()]);
                }
                Ok(out)
            }
            Self::Pyramid(p) => p
                .read_region_while(1, (x, y, w, h), Orientation::NoTransforms, active)?
                .context("读取已取消"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct LayerId(pub u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShapeKind {
    Line,
    Arrow,
    Rectangle,
    Ellipse,
    Cover,
    InnerBorder,
}
#[derive(Clone, Debug)]
pub struct Shape {
    pub kind: ShapeKind,
    pub start: Point,
    pub end: Point,
    pub width_px: f32,
    pub stroke: [u8; 4],
    pub fill: Option<[u8; 4]>,
    pub inset_px: f32,
}
impl Shape {
    pub fn new(kind: ShapeKind, start: Point, end: Point, stroke: [u8; 4], width_px: f32) -> Self {
        Self {
            kind,
            start,
            end,
            width_px,
            stroke,
            fill: None,
            inset_px: 0.,
        }
    }
    pub fn bounds(&self) -> Rect {
        let margin = if self.kind == ShapeKind::Arrow {
            7.
        } else {
            1.
        };
        Rect::between(self.start, self.end).expand(1. + margin * self.width_px as f64)
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Filter {
    Mosaic { block_px: u32 },
    Gaussian { sigma_px: f32 },
}
#[derive(Clone, Debug)]
pub enum EffectMask {
    Rectangle(Rect),
    Ellipse(Rect),
    Brush(Arc<SparseMask>),
}
impl EffectMask {
    pub fn bounds(&self) -> Option<Rect> {
        match self {
            Self::Rectangle(r) | Self::Ellipse(r) => Some(*r),
            Self::Brush(m) => m.bounds(),
        }
    }
    pub fn coverage(&self, x: u32, y: u32) -> u8 {
        use super::selection::Selection;
        match self {
            Self::Rectangle(r) => Selection::rectangle(*r).coverage(x, y),
            Self::Ellipse(r) => Selection::ellipse(*r).coverage(x, y),
            Self::Brush(m) => m.coverage(x, y),
        }
    }
}
#[derive(Clone, Debug)]
pub struct Effect {
    pub filter: Filter,
    pub mask: EffectMask,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Adjustment {
    pub brightness: i16,
    pub contrast: i16,
    pub saturation: i16,
    pub temperature: i16,
    /// 相对色相偏移（度），渲染时限制在 -180..=180，零值保留旧量化路径。
    pub hue_deg: i16,
}

/// 像素层只保留非透明包围盒。offset 可为负，移出画布的像素仍可移回来。
#[derive(Clone, Debug)]
pub struct Bitmap {
    pub offset: (i32, i32),
    pixels: Arc<RgbaImage>,
}
impl Bitmap {
    pub fn new(mut pixels: RgbaImage, offset: (i32, i32)) -> Option<Self> {
        let (mut l, mut t) = pixels.dimensions();
        let (mut r, mut b) = (0, 0);
        for (x, y, p) in pixels.enumerate_pixels() {
            if p[3] != 0 {
                l = l.min(x);
                t = t.min(y);
                r = r.max(x + 1);
                b = b.max(y + 1);
            }
        }
        if l >= r {
            return None;
        }
        if (r - l, b - t) != pixels.dimensions() {
            // 在原缓冲上自上而下紧缩，避免 8K 浮选为裁掉一圈透明像素再分配整幅副本。
            let stride = pixels.width() as usize * 4;
            let width = (r - l) as usize * 4;
            let mut data = pixels.into_raw();
            for (row, y) in (t..b).enumerate() {
                let start = y as usize * stride + l as usize * 4;
                data.copy_within(start..start + width, row * width);
            }
            data.truncate(width * (b - t) as usize);
            data.shrink_to_fit();
            pixels = RgbaImage::from_raw(r - l, b - t, data)?;
        }
        Some(Self {
            pixels: Arc::new(pixels),
            offset: (
                offset.0.checked_add_unsigned(l)?,
                offset.1.checked_add_unsigned(t)?,
            ),
        })
    }
    pub fn pixels(&self) -> &RgbaImage {
        &self.pixels
    }
    pub fn bounds(&self) -> Rect {
        Rect::new(
            self.offset.0 as f64,
            self.offset.1 as f64,
            self.pixels.width() as f64,
            self.pixels.height() as f64,
        )
    }
    pub(crate) fn pixel(&self, x: u32, y: u32) -> Rgba<u8> {
        let (u, v) = (
            x as i64 - self.offset.0 as i64,
            y as i64 - self.offset.1 as i64,
        );
        self.pixels
            .get_pixel_checked(u as u32, v as u32)
            .copied()
            .unwrap_or(Rgba([0; 4]))
    }
}

#[derive(Clone, Debug)]
pub enum LayerKind {
    Background,
    Paint,
    Text(TextObject),
    Shape(Shape),
    Effect(Effect),
    Adjustment(Adjustment),
    Bitmap(Bitmap),
}
/// 原位剪切的两半不能普通 over：半覆盖的 127 与 128 叠回只剩约 191。
/// 只有版本、层序、偏移和样式都匹配才允许复用剪切前的源平面。
#[derive(Debug)]
pub(super) struct CutPair {
    pub source: LayerId,
    pub original: Arc<PaintLayer>,
    pub after: Arc<()>,
    pub offset: (i32, i32),
}
#[derive(Clone, Debug)]
pub struct Layer {
    pub(super) cut: Option<Arc<CutPair>>,
    pub(crate) id: LayerId,
    pub(crate) name: String,
    pub(crate) visible: bool,
    pub(crate) locked: bool,
    pub(crate) opacity: f32,
    pub(crate) kind: LayerKind,
    // 绘制层存墨迹，背景/贴图可叠加像素操作，形状/文字/效果只写稀疏 A8 擦除平面。
    // 未被擦过的对象不分配任何像素缓冲；图层复制和历史快照仍按图块写时复制。
    pub(crate) raster: Arc<PaintLayer>,
    pub(crate) paths: Arc<std::sync::OnceLock<super::compose::ShapePaths>>,
    pub(crate) layout: Arc<std::sync::OnceLock<super::typography::TextLayout>>,
}
impl Layer {
    /// 供 PSD 等外部适配器按底→顶构造；导入时由文档重新分配唯一 id。
    pub fn new(name: impl Into<String>, kind: LayerKind) -> Self {
        Self {
            id: LayerId(0),
            cut: None,
            name: name.into(),
            visible: true,
            locked: matches!(kind, LayerKind::Background),
            opacity: 1.,
            kind,
            raster: Arc::default(),
            paths: Arc::default(),
            layout: Arc::default(),
        }
    }
    pub fn properties(mut self, visible: bool, opacity: f32, locked: bool) -> Self {
        self.visible = visible;
        self.opacity = opacity.clamp(0., 1.);
        self.locked = locked;
        self
    }
    pub fn id(&self) -> LayerId {
        self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn visible(&self) -> bool {
        self.visible
    }
    pub fn locked(&self) -> bool {
        self.locked
    }
    pub fn opacity(&self) -> f32 {
        self.opacity
    }
    pub fn kind(&self) -> &LayerKind {
        &self.kind
    }
    /// 文本内容或样式替换时换新缓存。视口平移和并行导出共用同一套塑形轮廓。
    pub fn text_layout(&self) -> Result<&super::typography::TextLayout> {
        let LayerKind::Text(obj) = &self.kind else {
            anyhow::bail!("不是文字层")
        };
        if let Some(layout) = self.layout.get() {
            return Ok(layout);
        }
        let layout = super::typography::TextLayout::new(obj)?;
        Ok(self.layout.get_or_init(|| layout))
    }
    pub fn raster(&self) -> &PaintLayer {
        &self.raster
    }
    /// COW 快照中复用的图层无需逐笔比较；改名或锁定不改变合成结果。
    pub fn same_pixels(&self, other: &Self) -> bool {
        self.id == other.id
            && self.visible == other.visible
            && self.opacity == other.opacity
            && Arc::ptr_eq(&self.layout, &other.layout)
            && Arc::ptr_eq(&self.raster, &other.raster)
    }
    pub fn pixel_bytes(&self) -> usize {
        self.raster.bytes()
            + match &self.kind {
                LayerKind::Bitmap(b) => b.pixels.len(),
                LayerKind::Effect(Effect {
                    mask: EffectMask::Brush(m),
                    ..
                }) => m.bytes(),
                _ => 0,
            }
    }
    pub(crate) fn editable_pixels(&self) -> Result<()> {
        ensure!(!self.locked, "图层已锁定");
        ensure!(
            matches!(
                self.kind,
                LayerKind::Paint | LayerKind::Background | LayerKind::Bitmap(_)
            ),
            "请先选择绘制层、贴图层或解锁的背景层"
        );
        Ok(())
    }
    /// 放宽橡皮的目标，而不是顺带开放对象层的填充、粘贴和浮选。
    pub(crate) fn check_stroke(&self, erase: bool) -> Result<()> {
        if !erase {
            return self.editable_pixels();
        }
        ensure!(!self.locked, "图层已锁定");
        ensure!(
            !matches!(self.kind, LayerKind::Adjustment(_)),
            "调色层不支持局部擦除"
        );
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct EditDocument {
    pub(crate) size: Dimensions,
    pub composition: Composition,
    pub(crate) layers: Arc<Vec<Layer>>,
    pub(crate) selected: Option<LayerId>,
    pub(crate) next: u64,
}
impl EditDocument {
    pub fn new(source: &EditSource) -> Self {
        Self::from_layers(source, [Layer::new("背景", LayerKind::Background)])
    }
    pub fn from_layers(source: &EditSource, layers: impl IntoIterator<Item = Layer>) -> Self {
        let mut doc = Self {
            size: source.dimensions(),
            composition: Composition::default(),
            layers: Arc::default(),
            selected: None,
            next: 1,
        };
        for l in layers {
            doc.insert(l);
        }
        doc
    }
    pub fn dimensions(&self) -> Dimensions {
        self.size
    }
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }
    pub fn selected(&self) -> Option<LayerId> {
        self.selected
    }
    pub fn layer(&self, id: LayerId) -> Result<&Layer> {
        self.layers
            .iter()
            .find(|l| l.id == id)
            .context("找不到指定图层")
    }
    pub fn current(&self) -> Result<&Layer> {
        self.layer(self.selected.context("请先选择图层")?)
    }
    pub(crate) fn index(&self, id: LayerId) -> Result<usize> {
        self.layers
            .iter()
            .position(|l| l.id == id)
            .context("找不到指定图层")
    }
    pub(crate) fn get_mut(&mut self, id: LayerId) -> Result<&mut Layer> {
        let i = self.index(id)?;
        Ok(&mut Arc::make_mut(&mut self.layers)[i])
    }
    pub fn select(&mut self, id: LayerId) -> Result<()> {
        self.index(id)?;
        self.selected = Some(id);
        Ok(())
    }
    pub fn insert(&mut self, mut layer: Layer) -> LayerId {
        let id = LayerId(self.next);
        self.next += 1;
        layer.id = id;
        Arc::make_mut(&mut self.layers).push(layer);
        self.selected = Some(id);
        id
    }
    pub fn add(&mut self, name: impl Into<String>, kind: LayerKind) -> LayerId {
        self.insert(Layer::new(name, kind))
    }
    pub fn duplicate(&mut self, id: LayerId) -> Result<LayerId> {
        let index = self.index(id)?;
        let mut l = self.layers[index].clone();
        l.name.push_str(" 副本");
        l.cut = None;
        let new = self.insert(l);
        let layers = Arc::make_mut(&mut self.layers);
        layers[index + 1..].rotate_right(1);
        Ok(new)
    }
    pub fn delete(&mut self, id: LayerId) -> Result<()> {
        let i = self.index(id)?;
        ensure!(!self.layers[i].locked, "图层已锁定");
        Arc::make_mut(&mut self.layers).remove(i);
        if self.selected == Some(id) {
            self.selected = self
                .layers
                .get(i.min(self.layers.len().saturating_sub(1)))
                .map(Layer::id);
        }
        Ok(())
    }
    pub fn reorder(&mut self, id: LayerId, to: usize) -> Result<()> {
        let i = self.index(id)?;
        ensure!(
            !self.layers[i].locked && to < self.layers.len(),
            "图层已锁定或位置无效"
        );
        let layers = Arc::make_mut(&mut self.layers);
        let l = layers.remove(i);
        layers.insert(to, l);
        Ok(())
    }
    pub fn set_visible(&mut self, id: LayerId, v: bool) -> Result<()> {
        self.get_mut(id)?.visible = v;
        Ok(())
    }
    pub fn set_locked(&mut self, id: LayerId, v: bool) -> Result<()> {
        self.get_mut(id)?.locked = v;
        Ok(())
    }
    pub fn set_opacity(&mut self, id: LayerId, v: f32) -> Result<()> {
        ensure!(v.is_finite(), "不透明度无效");
        self.get_mut(id)?.opacity = v.clamp(0., 1.);
        Ok(())
    }
    pub fn rename(&mut self, id: LayerId, name: impl Into<String>) -> Result<()> {
        self.get_mut(id)?.name = name.into();
        Ok(())
    }
    /// 对象层替换参数即可；位图移动用 move_bitmap，让历史擦除也跟随像素。
    pub fn replace_object(&mut self, id: LayerId, kind: LayerKind) -> Result<()> {
        let size = self.size;
        let l = self.get_mut(id)?;
        ensure!(
            !l.locked
                && std::mem::discriminant(&l.kind) == std::mem::discriminant(&kind)
                && matches!(
                    kind,
                    LayerKind::Text(_)
                        | LayerKind::Shape(_)
                        | LayerKind::Effect(_)
                        | LayerKind::Adjustment(_)
                ),
            "请先解锁并选择同类对象层"
        );
        l.follow_object(&kind, size)?;
        l.kind = kind;
        l.paths = Arc::default();
        l.layout = Arc::default();
        Ok(())
    }
    pub fn mark(&mut self, id: LayerId, mark: Mark) -> Result<Vec<TileKey>> {
        let size = self.size;
        let l = self.get_mut(id)?;
        l.check_stroke(matches!(mark, Mark::Erase(_)))?;
        let base = !matches!(l.kind, LayerKind::Paint);
        Ok(Arc::make_mut(&mut l.raster).append(mark, size, base))
    }
    pub fn rebuild_tiles(&mut self, id: LayerId, keys: &[TileKey]) -> Result<()> {
        let size = self.size;
        let l = self.get_mut(id)?;
        Arc::make_mut(&mut l.raster).rebuild(keys, size, !matches!(l.kind, LayerKind::Paint));
        Ok(())
    }
    /// 从顶层向下命中；一次调用最多删除一条轨迹或一个形状对象。
    pub fn delete_stroke_at(&mut self, p: Point, tolerance: f64) -> Result<bool> {
        let size = self.size;
        for l in Arc::make_mut(&mut self.layers).iter_mut().rev() {
            if !l.visible || l.locked || l.opacity == 0. {
                continue;
            }
            match &l.kind {
                LayerKind::Paint => {
                    if Arc::make_mut(&mut l.raster)
                        .remove_hit(p, tolerance, size)
                        .is_some()
                    {
                        self.selected = Some(l.id);
                        return Ok(true);
                    }
                }
                LayerKind::Shape(shape) if super::compose::shape_hit(l, shape, p, tolerance) => {
                    let id = l.id;
                    self.delete(id)?;
                    return Ok(true);
                }
                _ => {}
            }
        }
        Ok(false)
    }
    /// 当前逻辑图层的像素量，不含原图和轨迹；复制层之间共享的块按各层分别计数。
    pub fn pixel_bytes(&self) -> usize {
        self.layers.iter().map(Layer::pixel_bytes).sum()
    }
}

/// 一个事务对应一次手势。闭包失败时抛弃工作副本，撤销分叉后也不会误命中旧保存点。
/// 快照只保存栈和稀疏块的 Arc；导出、IME 预编辑和拖动中的中间帧无需进入历史。
#[derive(Clone)]
pub struct EditHistory {
    doc: EditDocument,
    past: Vec<(u64, EditDocument)>,
    future: Vec<(u64, EditDocument)>,
    revision: u64,
    next: u64,
    saved: u64,
}
impl EditHistory {
    pub fn new(doc: EditDocument) -> Self {
        Self {
            doc,
            past: vec![],
            future: vec![],
            revision: 0,
            next: 1,
            saved: 0,
        }
    }
    pub fn document(&self) -> &EditDocument {
        &self.doc
    }
    pub fn select(&mut self, id: LayerId) -> Result<()> {
        self.doc.select(id)
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn is_dirty(&self) -> bool {
        self.saved != self.revision
    }
    pub fn mark_saved(&mut self) {
        self.saved = self.revision;
    }
    pub fn transaction<T>(&mut self, f: impl FnOnce(&mut EditDocument) -> Result<T>) -> Result<T> {
        let mut work = self.doc.clone();
        let value = f(&mut work)?;
        self.future.clear();
        self.past
            .push((self.revision, std::mem::replace(&mut self.doc, work)));
        self.revision = self.next;
        self.next += 1;
        Ok(value)
    }
    /// UI 的步数展示不依赖单调递增的修订号（撤销后分叉，两者不再相等）。
    pub fn depth(&self) -> usize {
        self.past.len()
    }
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
    pub fn undo(&mut self) -> bool {
        let Some((id, doc)) = self.past.pop() else {
            return false;
        };
        self.future
            .push((self.revision, std::mem::replace(&mut self.doc, doc)));
        self.revision = id;
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some((id, doc)) = self.future.pop() else {
            return false;
        };
        self.past
            .push((self.revision, std::mem::replace(&mut self.doc, doc)));
        self.revision = id;
        true
    }
}
