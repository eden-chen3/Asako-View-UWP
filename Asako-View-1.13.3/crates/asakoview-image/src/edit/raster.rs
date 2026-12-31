//! 画笔、橡皮和选区共用一个稀疏平面。直通 RGBA 只在混合时临时预乘。
//! 不为透明层预分配画布；历史版本、复制层仅共享未变的 Arc 图块。
use super::{
    Dimensions,
    doc::{Bitmap, EditDocument, LayerId},
    geometry::{Point, Rect},
    selection::{PixelSelection, Selection},
};
use image::{Rgba, RgbaImage};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, OnceLock},
};

mod live;
mod mask;
pub use live::{EraseTarget, LiveEffectStroke, LiveErase};
pub use mask::{MaskOp, SelectionBrush};

pub const BLOCK: u32 = 256;
pub type TileKey = (u32, u32);
const LEN: usize = (BLOCK * BLOCK) as usize;

#[derive(Clone, Copy, Debug)]
pub struct Brush {
    pub diameter_px: f32,
    /// 硬芯占半径比例，0..=1；外围线性羽化。
    pub hardness: f32,
    pub opacity: f32,
}
impl Brush {
    pub fn round(diameter_px: f32) -> Self {
        Self {
            diameter_px,
            hardness: 1.,
            opacity: 1.,
        }
    }
}
#[derive(Clone, Debug)]
pub struct PaintStroke {
    pub points: Vec<Point>,
    pub brush: Brush,
    pub color: [u8; 4],
}
#[derive(Clone, Debug)]
pub struct EraseStroke {
    pub points: Vec<Point>,
    pub brush: Brush,
}
#[derive(Clone, Debug)]
pub enum Mark {
    Paint(PaintStroke),
    Erase(EraseStroke),
    Clear(Selection),
    Fill(Selection, [u8; 4]),
    Paste(Bitmap),
    Move(Selection, Bitmap),
    ClearRegion(PixelSelection),
    FillRegion(PixelSelection, [u8; 4]),
    MoveRegion(PixelSelection, Bitmap),
    /// 与上方贴图配对，批量映射必须整体略过，不能降级成普通 Clear。
    LocalCut {
        area: PixelSelection,
        destination: LayerId,
    },
}

#[inline]
pub(crate) fn mul(a: u8, b: u8) -> u8 {
    ((a as u32 * b as u32 + 127) / 255) as u8
}
pub(crate) fn alpha(opacity: f32) -> u8 {
    (opacity.clamp(0., 1.) * 255.).round() as u8
}
/// 直通色下的 destination-out：把 RGB 也乘一次覆盖率，会在透明边缘留下暗线。
#[inline]
pub fn destination_out(dst: &mut Rgba<u8>, coverage: u8) {
    dst[3] = mul(dst[3], 255 - coverage);
}
/// 合并预乘量后只做一次反预乘。keep 是底层仍能透过的比例。
#[inline]
pub(crate) fn combine(dst: &mut Rgba<u8>, src: Rgba<u8>, keep: u8) {
    if src[3] == 0 {
        dst[3] = mul(dst[3], keep);
        return;
    }
    if keep == 0 || dst[3] == 0 {
        *dst = src;
        return;
    }
    let a = src[3] as u32 * 255;
    let b = dst[3] as u32 * keep as u32;
    for i in 0..3 {
        dst[i] = ((src[i] as u32 * a + dst[i] as u32 * b + (a + b) / 2) / (a + b)) as u8;
    }
    dst[3] = ((a + b + 127) / 255).min(255) as u8;
}
#[inline]
pub(crate) fn over(dst: &mut Rgba<u8>, mut src: Rgba<u8>, opacity: u8) {
    src[3] = mul(src[3], opacity);
    combine(dst, src, 255 - src[3]);
}

pub(crate) fn block_rect((x, y): TileKey) -> Rect {
    Rect::new(
        x as f64 * BLOCK as f64,
        y as f64 * BLOCK as f64,
        BLOCK as f64,
        BLOCK as f64,
    )
}
pub(crate) fn blocks(bounds: Rect) -> impl Iterator<Item = TileKey> {
    let (x0, y0) = (bounds.x as u32 / BLOCK, bounds.y as u32 / BLOCK);
    let (x1, y1) = (
        (bounds.right().ceil() as u32).div_ceil(BLOCK),
        (bounds.bottom().ceil() as u32).div_ceil(BLOCK),
    );
    (y0..y1).flat_map(move |y| (x0..x1).map(move |x| (x, y)))
}
pub(crate) fn segment_distance((x, y): Point, (u, v): Point, (a, b): Point) -> f64 {
    let (dx, dy) = (a - u, b - v);
    let t =
        (((x - u) * dx + (y - v) * dy) / (dx * dx + dy * dy).max(f64::MIN_POSITIVE)).clamp(0., 1.);
    let (x, y) = (x - u - t * dx, y - v - t * dy);
    (x * x + y * y).sqrt()
}
pub(crate) fn path_hit(points: &[Point], p: Point, r: f64) -> bool {
    points
        .iter()
        .enumerate()
        .any(|(i, &b)| segment_distance(p, points[i.saturating_sub(1)], b) <= r)
}

type A8 = Arc<Vec<u8>>;
/// 0 表示不生效，255 表示完全覆盖。既能作实时手势的最大覆盖率，也能作效果层蒙版。
#[derive(Clone, Debug, Default)]
pub struct SparseMask {
    tiles: HashMap<TileKey, MaskTile>,
    polygon: Option<Arc<[Point]>>,
    // public LiveStroke.mask 允许旧调用方直接替换/写入；外部更新必须令草稿失效。
    stroke: Option<Arc<()>>,
    // 按块保存紧框。增选直接扩张，减选只重算被切到的块。
    bounds: Option<Rect>,
}

#[derive(Clone, Debug)]
struct MaskTile {
    data: A8,
    bounds: Rect,
}

/// 一行内本次真正增大的连续覆盖区间。x1 是开端点；区间永不跨越图块。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub key: TileKey,
    pub y: u32,
    pub x0: u32,
    pub x1: u32,
}
impl Span {
    pub fn rect(self) -> Rect {
        Rect::new(
            self.x0 as f64,
            self.y as f64,
            (self.x1 - self.x0) as f64,
            1.,
        )
    }
}
impl SparseMask {
    pub fn bytes(&self) -> usize {
        self.tiles.len() * LEN
    }
    pub fn coverage(&self, x: u32, y: u32) -> u8 {
        self.tiles
            .get(&(x / BLOCK, y / BLOCK))
            .map_or(0, |a| a.data[((y % BLOCK) * BLOCK + x % BLOCK) as usize])
    }
    pub fn bounds(&self) -> Option<Rect> {
        self.bounds
    }
    /// 只处理分配过的块。放大时按目标像素中心分配区间，不留缝；
    /// 缩小时把源像素中心投到目标桶并取最大覆盖率，避免细小的打码点恰好被跳过。
    pub(crate) fn scaled(&self, sx: f64, sy: f64, size: Dimensions) -> Self {
        self.remap(sx, sy, (0., 0.), size)
    }
    pub(crate) fn remap(&self, sx: f64, sy: f64, (dx, dy): Point, size: Dimensions) -> Self {
        if (sx, sy, dx, dy) == (1., 1., 0., 0.) {
            return self.clone();
        }
        let axis = |p: u32, scale: f64, offset: f64, limit: u32| {
            let start = p as f64 * scale + offset;
            let (a, b) = if scale < 1. {
                let i = (start + scale * 0.5).floor();
                (i, i + 1.)
            } else {
                ((start - 0.5).ceil(), (start + scale - 0.5).ceil())
            };
            (a as u32).min(limit)..(b as u32).min(limit)
        };
        let mut out = Self::default();
        for tile in self.tiles.values() {
            let r = tile.bounds;
            for v in r.y as u32..r.bottom() as u32 {
                let ys = axis(v, sy, dy, size.1);
                if ys.is_empty() {
                    continue;
                }
                for u in r.x as u32..r.right() as u32 {
                    let a = tile.data[((v % BLOCK) * BLOCK + u % BLOCK) as usize];
                    if a == 0 {
                        continue;
                    }
                    let xs = axis(u, sx, dx, size.0);
                    for y in ys.clone() {
                        for x in xs.clone() {
                            out.max_at(x, y, a);
                        }
                    }
                }
            }
        }
        out
    }
    fn max_at(&mut self, x: u32, y: u32, value: u8) {
        if value == 0 {
            return;
        }
        let p = Rect::new(x as f64, y as f64, 1., 1.);
        let tile = self
            .tiles
            .entry((x / BLOCK, y / BLOCK))
            .or_insert_with(|| MaskTile {
                data: Arc::new(vec![0; LEN]),
                bounds: p,
            });
        let i = ((y % BLOCK) * BLOCK + x % BLOCK) as usize;
        if value > tile.data[i] {
            Arc::make_mut(&mut tile.data)[i] = value;
            tile.bounds = tile.bounds.union(p);
            self.bounds = Some(self.bounds.map_or(p, |b| b.union(p)));
        }
    }
    /// 独立线段不能假设起点已在蒙版上。连续手势才可跳过上次已饱和的圆盘。
    pub fn sweep(&mut self, size: Dimensions, a: Point, b: Point, brush: Brush) -> Vec<TileKey> {
        self.sweep_clipped(size, (a, b), brush, None, false, |_| {})
    }
    fn sweep_clipped(
        &mut self,
        size: Dimensions,
        (start_point, end_point): (Point, Point),
        brush: Brush,
        only: Option<&HashSet<TileKey>>,
        continuous: bool,
        mut visit: impl FnMut(Span),
    ) -> Vec<TileKey> {
        let radius = brush.diameter_px as f64 * 0.5;
        let opacity = brush.opacity.clamp(0., 1.);
        if radius <= 0.
            || !radius.is_finite()
            || !brush.hardness.is_finite()
            || alpha(opacity) == 0
            || (continuous && start_point == end_point)
            || ![start_point.0, start_point.1, end_point.0, end_point.1]
                .into_iter()
                .all(f64::is_finite)
        {
            return vec![];
        }
        let edge = radius + 0.5;
        let band = (0.5 + radius * (1. - brush.hardness.clamp(0., 1.) as f64)).max(1.);
        let core = edge - band;
        let (edge2, core2) = (edge * edge, core.max(0.).powi(2));
        let full = alpha(opacity);
        let (a, b) = if start_point.1 <= end_point.1 {
            (start_point, end_point)
        } else {
            (end_point, start_point)
        };
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len2 = (dx * dx + dy * dy).max(f64::MIN_POSITIVE);
        let x_at = |y: f64| a.0 + dx * ((y - a.1) / dy).clamp(0., 1.);
        let mut dirty = HashSet::new();
        for y in (a.1 - edge) as u32..((b.1 + edge).ceil() as u32).min(size.1) {
            let cy = y as f64 + 0.5;
            let (left, right) = if dy == 0. {
                (a.0, b.0)
            } else {
                (x_at(cy - edge), x_at(cy + edge))
            };
            let start = (left.min(right) - edge) as u32;
            let end = ((left.max(right) + edge).ceil() as u32).min(size.0);
            if start >= end {
                continue;
            }
            let v = cy - a.1;
            let amount = |x: u32| {
                let u = x as f64 + 0.5 - a.0;
                // 保留旧投影的除法和 f32 量化顺序，避免在恰好半级时相差 1。
                let t = ((u * dx + v * dy) / len2).clamp(0., 1.);
                let (rx, ry) = (u - t * dx, v - t * dy);
                let d2 = rx * rx + ry * ry;
                if d2 >= edge2 {
                    0
                } else if core >= 0. && d2 <= core2 {
                    full
                } else {
                    alpha(
                        ((edge - d2.sqrt()) / band).clamp(0., 1.).min(2. * radius) as f32 * opacity,
                    )
                }
            };
            // 每行最多扣掉一个区间，取严格在上个端点硬芯内的像素中心。
            let disc = core2 - (cy - start_point.1).powi(2);
            let (lo, hi) = if continuous && disc > 0. {
                let d = disc.sqrt();
                let l = (start_point.0 - d - 0.5).ceil() as u32;
                let h = (start_point.0 + d - 0.5).ceil() as u32;
                (l.clamp(start, end), h.clamp(start, end))
            } else {
                (end, end)
            };
            for range in [start..lo, hi..end] {
                if range.is_empty() {
                    continue;
                }
                for col in range.start / BLOCK..range.end.div_ceil(BLOCK) {
                    let key = (col, y / BLOCK);
                    if only.is_some_and(|k| !k.contains(&key)) {
                        continue;
                    }
                    let begin = range.start.max(col * BLOCK);
                    let stop = range.end.min((col + 1).saturating_mul(BLOCK));
                    let row = ((y % BLOCK) * BLOCK) as usize;
                    let at = |x: u32| row + (x % BLOCK) as usize;
                    let entry = self.tiles.entry(key);
                    // 先只读查找首次增加，空白角落或折返不分配块，也不触发 COW。
                    let first = (begin..stop).find_map(|x| {
                        let old = match &entry {
                            std::collections::hash_map::Entry::Occupied(e) => e.get().data[at(x)],
                            _ => 0,
                        };
                        if old == full {
                            return None;
                        }
                        let value = amount(x);
                        (value > old).then_some((x, value))
                    });
                    let Some((first, value)) = first else {
                        continue;
                    };
                    let tile = entry.or_insert_with(|| MaskTile {
                        data: Arc::new(vec![0; LEN]),
                        bounds: Rect::new(first as f64, y as f64, 1., 1.),
                    });
                    let data = Arc::make_mut(&mut tile.data);
                    data[at(first)] = value;
                    let mut run = Some(first);
                    let mut last = first;
                    for x in first + 1..stop {
                        let cell = &mut data[at(x)];
                        let value = if *cell == full { 0 } else { amount(x) };
                        if value > *cell {
                            *cell = value;
                            last = x;
                            run.get_or_insert(x);
                        } else if let Some(x0) = run.take() {
                            visit(Span { key, y, x0, x1: x });
                        }
                    }
                    if let Some(x0) = run {
                        visit(Span {
                            key,
                            y,
                            x0,
                            x1: stop,
                        })
                    }
                    let r = Span {
                        key,
                        y,
                        x0: first,
                        x1: last + 1,
                    }
                    .rect();
                    tile.bounds = tile.bounds.union(r);
                    self.bounds = Some(self.bounds.map_or(r, |b| b.union(r)));
                    dirty.insert(key);
                }
            }
        }
        if !dirty.is_empty() {
            self.stroke = None;
            self.polygon = None;
        }
        let mut keys: Vec<_> = dirty.into_iter().collect();
        keys.sort_unstable();
        keys
    }
}

// 旧 UI 松手时提交 original，而非 draft。只缓存精确且完整的预览版本；
// 下次写前释放额外的 Arc 引用，避免仅为预览缓存复制上帧图块。
struct Preview {
    original: Arc<PaintLayer>,
    draft: Arc<PaintLayer>,
    id: LayerId,
    color: Option<[u8; 4]>,
    serial: u64,
    touched: HashSet<TileKey>,
}

/// 一笔内往返只取最大值。界面可在按下及移动时调用 push，松手时一次提交。
pub struct LiveStroke {
    pub mask: SparseMask,
    spans: Vec<Span>,
    dirty: Vec<TileKey>,
    serial: u64,
    preview: Mutex<Option<Preview>>,
    token: Arc<()>,
    points: Vec<Point>,
    brush: Brush,
    size: Dimensions,
}
impl LiveStroke {
    pub fn new(size: Dimensions, brush: Brush) -> Self {
        let token = Arc::new(());
        Self {
            size,
            brush,
            mask: SparseMask {
                stroke: Some(token.clone()),
                ..Default::default()
            },
            token,
            spans: vec![],
            dirty: vec![],
            serial: 0,
            preview: Mutex::default(),
            points: vec![],
        }
    }
    fn owns_mask(&self) -> bool {
        self.mask
            .stroke
            .as_ref()
            .is_some_and(|t| Arc::ptr_eq(t, &self.token))
    }
    pub fn push(&mut self, p: Point) -> Vec<TileKey> {
        self.spans.clear();
        let owned = self.owns_mask();
        if !owned {
            self.preview.get_mut().unwrap().take();
        }
        let from = self.points.last().copied();
        let keys = self.mask.sweep_clipped(
            self.size,
            (from.unwrap_or(p), p),
            self.brush,
            None,
            owned && from.is_some(),
            |s| self.spans.push(s),
        );
        if owned && !keys.is_empty() {
            self.token = Arc::new(());
            self.mask.stroke = Some(self.token.clone());
        }
        if from != Some(p) && p.0.is_finite() && p.1.is_finite() {
            self.points.push(p)
        }
        if !keys.is_empty() {
            self.serial += 1
        }
        self.dirty.clone_from(&keys);
        keys
    }
    /// 最后一次 push 真正增大的半开区间，按原图行、列排序。
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// 正常路径每段只更新新增 Span。旧调用方可累积多次 push 或换草稿，
    /// 这些情况下仍按请求块从原稿恢复并盖完整蒙版。
    pub fn update_preview(
        &self,
        original: &EditDocument,
        draft: &mut EditDocument,
        id: LayerId,
        color: Option<[u8; 4]>,
        dirty: &[TileKey],
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.size == original.dimensions() && self.size == draft.dimensions(),
            "笔迹与文档尺寸不符"
        );
        let layer = original.layer(id)?;
        layer.check_stroke(color.is_none())?;
        let base = !matches!(layer.kind(), super::doc::LayerKind::Paint);
        let target = &mut draft.get_mut(id)?.raster;
        let mut cache = self.preview.lock().unwrap();
        let previous = cache.take().filter(|p| {
            p.id == id
                && p.color == color
                && Arc::ptr_eq(&p.original, &layer.raster)
                && Arc::ptr_eq(&p.draft, target)
        });
        if dirty.is_empty() {
            *cache = previous;
            return Ok(());
        }
        let next = previous.as_ref().map_or(1, |p| p.serial + 1);
        let incremental = self.owns_mask()
            && next == self.serial
            && dirty == self.dirty
            && (previous.is_some() || Arc::ptr_eq(target, &layer.raster));
        let mut touched = previous.map(|p| p.touched).unwrap_or_default();
        let dst = Arc::make_mut(target);
        dst.version = Arc::new(());
        dst.tight.take();
        if incremental {
            let empty = Patch::default();
            for &span in &self.spans {
                let key = span.key;
                let old = layer.raster.patch(key);
                if (!base && color.is_none() && old.is_none()) || color.is_some_and(|c| c[3] == 0) {
                    continue;
                }
                let mask = &self.mask.tiles[&key].data;
                let patch = dst.tiles.entry(key).or_default();
                if patch.write(
                    span,
                    base,
                    Some(old.unwrap_or(&empty)),
                    color.is_some(),
                    |_, i| (color, mask[i]),
                ) {
                    touched.insert(key);
                } else if patch.extent.is_none() {
                    dst.tiles.remove(&key);
                }
            }
        } else {
            for &key in dirty {
                if let Some(tile) = layer.raster.patch(key) {
                    dst.tiles.insert(key, tile.clone());
                } else {
                    dst.tiles.remove(&key);
                }
                if let Some(tile) = self.mask.tiles.get(&key) {
                    dst.stamp(key, tile, color, base);
                }
            }
            return Ok(());
        }
        *cache = Some(Preview {
            original: layer.raster.clone(),
            draft: target.clone(),
            id,
            color,
            serial: self.serial,
            touched,
        });
        Ok(())
    }

    /// 同一快照、同一颜色且没有未预览的增量时直接接管工作平面，松手只追加一条轨迹。
    pub fn commit(
        mut self,
        doc: &mut EditDocument,
        id: LayerId,
        color: Option<[u8; 4]>,
    ) -> anyhow::Result<Vec<TileKey>> {
        anyhow::ensure!(self.size == doc.dimensions(), "笔迹与文档尺寸不符");
        let layer = doc.get_mut(id)?;
        layer.check_stroke(color.is_none())?;
        let base = !matches!(layer.kind(), super::doc::LayerKind::Paint);
        let mut keys = vec![];
        let owned = self.owns_mask();
        if let Some(p) = self.preview.get_mut().unwrap().take().filter(|p| {
            owned
                && p.id == id
                && p.serial == self.serial
                && p.color == color
                && (Arc::ptr_eq(&p.original, &layer.raster) || Arc::ptr_eq(&p.draft, &layer.raster))
        }) {
            if p.touched.is_empty() {
                return Ok(keys);
            }
            layer.raster = p.draft;
            keys.extend(p.touched);
        } else {
            let raster = Arc::make_mut(&mut layer.raster);
            for (key, tile) in self.mask.tiles.drain() {
                if raster.stamp(key, &tile, color, base) {
                    keys.push(key)
                }
            }
        }
        keys.sort_unstable();
        if !keys.is_empty() {
            Arc::make_mut(&mut layer.raster).record(self.finish(color), &keys);
        }
        Ok(keys)
    }
    pub fn finish(self, color: Option<[u8; 4]>) -> Mark {
        match color {
            Some(color) => Mark::Paint(PaintStroke {
                points: self.points,
                brush: self.brush,
                color,
            }),
            None => Mark::Erase(EraseStroke {
                points: self.points,
                brush: self.brush,
            }),
        }
    }
}

/// 每行只存首尾非透明像素（半开），[0,0] 为空。缓存与墨迹一起 COW，
/// 历史、后台渲染与新草稿不会互相污染。纯擦除的对象层无需分配它。
#[derive(Clone, Debug)]
struct InkRows {
    rows: [[u16; 2]; BLOCK as usize],
    tight: OnceLock<Option<Rect>>,
}
impl Default for InkRows {
    fn default() -> Self {
        Self {
            rows: [[0; 2]; BLOCK as usize],
            tight: OnceLock::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Patch {
    /// 纯橡皮只分配 removed；透明画层只需 ink。底图混合形式为 ink + base × (1-removed)。
    ink: Option<Arc<RgbaImage>>,
    rows: Option<Arc<InkRows>>,
    removed: Option<A8>,
    /// 同块内也只混合笔迹触及的行列，末端为开区间。
    extent: Option<[u32; 4]>,
}
impl Patch {
    /// 擦除平面存“已去掉多少”，未分配即完整保留。参数是块内坐标。
    #[inline]
    pub(crate) fn keep(&self, x: u32, y: u32) -> u8 {
        self.removed
            .as_ref()
            .map_or(255, |a| 255 - a[(y * BLOCK + x) as usize])
    }
    pub(crate) fn bounds(&self, key: TileKey) -> Option<Rect> {
        let [x, y, x1, y1] = self.extent?;
        Some(Rect::new(
            (key.0 * BLOCK + x) as f64,
            (key.1 * BLOCK + y) as f64,
            (x1 - x) as f64,
            (y1 - y) as f64,
        ))
    }
    fn tight(&self, key: TileKey) -> Option<Rect> {
        let rows = self.rows.as_ref()?;
        let local = (*rows.tight.get_or_init(|| {
            rows.rows
                .iter()
                .enumerate()
                .filter(|(_, row)| row[0] < row[1])
                .map(|(y, &[a, b])| Rect::new(a as f64, y as f64, (b - a) as f64, 1.))
                .reduce(Rect::union)
        }))?;
        Some(local.translate((key.0 * BLOCK) as f64, (key.1 * BLOCK) as f64))
    }

    /// 一次借用一行。restore 存在时从落笔快照而不是上一次预览取底色；
    /// 增墨只扩张行端点，只有端点确实变透明时才向内寻找新的极值。
    fn write(
        &mut self,
        span: Span,
        base: bool,
        restore: Option<&Patch>,
        paint: bool,
        mut sample: impl FnMut(u32, usize) -> (Option<[u8; 4]>, u8),
    ) -> bool {
        let y = span.y % BLOCK;
        let index = |x: u32| (y * BLOCK + x % BLOCK) as usize;
        let effective = |(c, a): (Option<[u8; 4]>, u8)| c.map_or(a, |c| mul(c[3], a));
        let Some(first) = (span.x0..span.x1).find(|&x| effective(sample(x, index(x))) != 0) else {
            return false;
        };
        if paint {
            self.ink
                .get_or_insert_with(|| Arc::new(RgbaImage::new(BLOCK, BLOCK)));
            self.rows.get_or_insert_with(Arc::default);
        } else if !base && self.ink.is_none() {
            return false;
        }
        let mut ink = self.ink.as_mut().map(Arc::make_mut);
        let mut removed =
            base.then(|| Arc::make_mut(self.removed.get_or_insert_with(|| Arc::new(vec![0; LEN]))));
        let old = self
            .rows
            .as_ref()
            .map_or([0; 2], |rows| rows.rows[y as usize]);
        let [mut left, mut right] = old;
        let mut last = first;
        let mut changed = false;
        for x in first..span.x1 {
            let i = index(x);
            let (color, coverage) = sample(x, i);
            let amount = effective((color, coverage));
            if amount == 0 {
                continue;
            }
            let u = x % BLOCK;
            if let Some(image) = ink.as_deref_mut() {
                let dst = &mut image[(u, y)];
                let before = *dst;
                if let Some(src) = restore {
                    *dst = src.ink.as_ref().map_or(Rgba([0; 4]), |img| img[(u, y)]);
                }
                if let Some(c) = color {
                    over(dst, Rgba(c), coverage)
                } else {
                    destination_out(dst, coverage)
                }
                changed |= *dst != before;
                if dst[3] != 0 {
                    left = if right == 0 {
                        u as u16
                    } else {
                        left.min(u as u16)
                    };
                    right = right.max(u as u16 + 1);
                }
            }
            if let Some(mask) = removed.as_deref_mut() {
                let keep = restore.map_or(255 - mask[i], |p| p.keep(u, y));
                let next = 255 - mul(keep, 255 - amount);
                changed |= mask[i] != next;
                mask[i] = next;
            }
            last = x;
        }
        if !changed {
            return false;
        }
        if let Some(image) = ink {
            while left < right && image[(left as u32, y)][3] == 0 {
                left += 1
            }
            while left < right && image[(right as u32 - 1, y)][3] == 0 {
                right -= 1
            }
            let new = if left == right { [0, 0] } else { [left, right] };
            if new != old {
                let rows = Arc::make_mut(self.rows.as_mut().unwrap());
                rows.rows[y as usize] = new;
                rows.tight.take();
            }
        }
        let (x0, x1) = (first % BLOCK, last % BLOCK + 1);
        let r = self.extent.get_or_insert([x0, y, x1, y + 1]);
        *r = [r[0].min(x0), r[1].min(y), r[2].max(x1), r[3].max(y + 1)];
        true
    }
    pub(crate) fn pixel(&self, x: u32, y: u32, dst: &mut Rgba<u8>) {
        let ink = self
            .ink
            .as_ref()
            .map_or(Rgba([0; 4]), |image| image[(x, y)]);
        if let Some(mask) = &self.removed {
            combine(dst, ink, 255 - mask[(y * BLOCK + x) as usize]);
        } else {
            *dst = ink;
        }
    }
}
#[derive(Clone, Debug)]
struct Record {
    mark: Arc<Mark>,
    keys: Vec<TileKey>,
}
#[derive(Clone, Debug, Default)]
pub struct PaintLayer {
    // 内容身份与像素缓冲分开：局部重建不改变内容，增删记录、实时落笔才换版本。
    pub(super) version: Arc<()>,
    records: Vec<Arc<Record>>,
    tiles: HashMap<TileKey, Patch>,
    tight: OnceLock<Option<Rect>>,
}
impl PaintLayer {
    pub(crate) fn keep(&self, x: u32, y: u32) -> u8 {
        self.patch((x / BLOCK, y / BLOCK))
            .map_or(255, |p| p.keep(x % BLOCK, y % BLOCK))
    }

    /// 命中、擦除都看本层最终 alpha，包含贴图上的补画、选区移动和旧擦痕。
    pub(crate) fn pixel_alpha(&self, x: u32, y: u32, mut base: Rgba<u8>) -> u8 {
        if let Some(patch) = self.patch((x / BLOCK, y / BLOCK)) {
            patch.pixel(x % BLOCK, y % BLOCK, &mut base);
        }
        base[3]
    }

    /// 每个不可变版本只归并一次块紧框；重复悬停、取手柄无需扫描像素或块表。
    pub(crate) fn ink_bounds(&self) -> Option<Rect> {
        *self.tight.get_or_init(|| {
            self.tiles
                .iter()
                .filter_map(|(&k, p)| p.tight(k))
                .reduce(Rect::union)
        })
    }

    pub(crate) fn ink_hit(&self, (x, y): Point, tolerance: f64) -> bool {
        if self.pixel_alpha(x as u32, y as u32, Rgba([0; 4])) != 0 {
            return true;
        }
        if tolerance == 0. {
            return false;
        }
        let area = Rect::new(x - tolerance, y - tolerance, tolerance * 2., tolerance * 2.);
        let hit = |key: TileKey, p: &Patch| {
            let Some(r) = p.tight(key).and_then(|r| r.intersect(area)) else {
                return false;
            };
            let Some(ink) = &p.ink else { return false };
            (r.y as u32..r.bottom().ceil() as u32).any(|v| {
                (r.x as u32..r.right().ceil() as u32).any(|u| {
                    ink[(u % BLOCK, v % BLOCK)][3] != 0
                        && (u as f64 + 0.5 - x).hypot(v as f64 + 0.5 - y) <= tolerance
                })
            })
        };
        let cols = (area.right().ceil() as u32)
            .div_ceil(BLOCK)
            .saturating_sub(area.x as u32 / BLOCK);
        let rows = (area.bottom().ceil() as u32)
            .div_ceil(BLOCK)
            .saturating_sub(area.y as u32 / BLOCK);
        if cols as u64 * rows as u64 > self.tiles.len() as u64 {
            self.tiles.iter().any(|(&key, p)| hit(key, p))
        } else {
            blocks(area).any(|key| self.tiles.get(&key).is_some_and(|p| hit(key, p)))
        }
    }
    pub fn marks(&self) -> impl DoubleEndedIterator<Item = &Mark> + ExactSizeIterator {
        self.records.iter().map(|r| r.mark.as_ref())
    }
    pub fn bytes(&self) -> usize {
        self.tiles
            .values()
            .map(|p| LEN * (4 * usize::from(p.ink.is_some()) + usize::from(p.removed.is_some())))
            .sum()
    }
    /// 只暴露稀疏键，图层面板切换显隐/排序无需扫描画布。
    pub fn tile_keys(&self) -> impl Iterator<Item = TileKey> + '_ {
        self.tiles.keys().copied()
    }
    /// 历史回退与前进时只比较稀疏图块的 Arc 身份。墨水和底图擦除掩码各自 COW，
    /// 任一端增删、任一缓冲被替换都要重画；无需遍历 256×256 的像素。
    pub fn changed_tiles(&self, previous: &Self) -> Vec<TileKey> {
        fn shared<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
            match (a, b) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
        }
        self.tiles
            .iter()
            .filter_map(|(&k, v)| {
                let same = previous.tiles.get(&k).is_some_and(|old| {
                    shared(&v.ink, &old.ink) && shared(&v.removed, &old.removed)
                });
                (!same).then_some(k)
            })
            .chain(
                previous
                    .tiles
                    .keys()
                    .filter(|k| !self.tiles.contains_key(k))
                    .copied(),
            )
            .collect()
    }
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }
    pub(crate) fn patch(&self, key: TileKey) -> Option<&Patch> {
        self.tiles.get(&key)
    }
    fn stamp(&mut self, key: TileKey, tile: &MaskTile, color: Option<[u8; 4]>, base: bool) -> bool {
        if color.is_some_and(|c| c[3] == 0)
            || (!base && color.is_none() && !self.tiles.contains_key(&key))
        {
            return false;
        }
        self.tight.take();
        let patch = self.tiles.entry(key).or_default();
        let mut changed = false;
        // 直接提交（未预览）和重放也只访问本笔在当前块上的紧框。
        let bounds = tile.bounds;
        for y in bounds.y as u32..bounds.bottom() as u32 {
            let span = Span {
                key,
                y,
                x0: bounds.x as u32,
                x1: bounds.right() as u32,
            };
            changed |= patch.write(span, base, None, color.is_some(), |_, i| {
                (color, tile.data[i])
            });
        }
        if patch.extent.is_none() {
            self.tiles.remove(&key);
        }
        changed
    }
    fn record(&mut self, mark: impl Into<Arc<Mark>>, keys: &[TileKey]) {
        self.version = Arc::new(());
        self.records.push(Arc::new(Record {
            mark: mark.into(),
            keys: keys.to_vec(),
        }));
    }
    /// 贴图移到画布外仍保留轨迹，返回时能从原始命令重建擦痕。
    pub(crate) fn relocate_paint(&mut self, mark: Mark, size: Dimensions) {
        let keys = self.apply(&mark, size, false, None);
        self.record(mark, &keys);
    }
    pub(crate) fn relocate(&mut self, mark: Mark, size: Dimensions) {
        let keys = self.apply(&mark, size, true, None);
        self.record(mark, &keys);
    }
    pub(crate) fn append(&mut self, mark: Mark, size: Dimensions, base: bool) -> Vec<TileKey> {
        let keys = self.apply(&mark, size, base, None);
        if !keys.is_empty() {
            self.record(mark, &keys);
        }
        keys
    }
    fn apply(
        &mut self,
        mark: &Mark,
        size: Dimensions,
        base: bool,
        only: Option<&HashSet<TileKey>>,
    ) -> Vec<TileKey> {
        let mut keys = vec![];
        match mark {
            Mark::Move(_, bitmap) | Mark::MoveRegion(_, bitmap) => {
                let clear = match mark {
                    Mark::Move(s, _) => Mark::Clear(*s),
                    Mark::MoveRegion(s, _) => Mark::ClearRegion(s.clone()),
                    _ => unreachable!(),
                };
                let mut touched = self.apply(&clear, size, base, only);
                touched.extend(self.apply(&Mark::Paste(bitmap.clone()), size, base, only));
                touched.sort_unstable();
                touched.dedup();
                return touched;
            }
            Mark::Paint(PaintStroke { points, brush, .. })
            | Mark::Erase(EraseStroke { points, brush }) => {
                let mut mask = SparseMask::default();
                for (i, &p) in points.iter().enumerate() {
                    let a = points[i.saturating_sub(1)];
                    mask.sweep_clipped(size, (a, p), *brush, only, i > 0, |_| {});
                }
                let color = if let Mark::Paint(p) = mark {
                    Some(p.color)
                } else {
                    None
                };
                for (key, coverage) in mask.tiles {
                    if self.stamp(key, &coverage, color, base) {
                        keys.push(key);
                    }
                }
                keys.sort_unstable();
            }
            _ => {
                let region = match mark {
                    Mark::Clear(s) | Mark::Fill(s, _) => PixelSelection::from(*s),
                    Mark::ClearRegion(s)
                    | Mark::FillRegion(s, _)
                    | Mark::LocalCut { area: s, .. } => s.clone(),
                    Mark::Paste(b) => Selection::rectangle(b.bounds()).into(),
                    _ => unreachable!(),
                };
                let paint = matches!(mark, Mark::Fill(..) | Mark::FillRegion(..) | Mark::Paste(_));
                self.tight.take();
                // 任意偏移下一个蒙版块可跨越四个目标块。每个目标像素只处理一次。
                for area in region.regions(size) {
                    for key in blocks(area) {
                        if only.is_some_and(|keys| !keys.contains(&key)) {
                            continue;
                        }
                        let Some(r) = area.intersect(block_rect(key)) else {
                            continue;
                        };
                        let patch = self.tiles.entry(key).or_default();
                        let mut changed = false;
                        for y in r.y as u32..r.bottom().ceil() as u32 {
                            let span = Span {
                                key,
                                y,
                                x0: r.x as u32,
                                x1: r.right().ceil() as u32,
                            };
                            changed |= patch.write(span, base, None, paint, |x, _| match mark {
                                Mark::Paste(b) => (Some(b.pixel(x, y).0), 255),
                                Mark::Fill(_, c) | Mark::FillRegion(_, c) => {
                                    (Some(*c), region.coverage(x, y))
                                }
                                _ => (None, region.coverage(x, y)),
                            });
                        }
                        if patch.extent.is_none() {
                            self.tiles.remove(&key);
                        }
                        if changed {
                            keys.push(key)
                        }
                    }
                }
                keys.sort_unstable();
                keys.dedup();
            }
        }
        keys
    }
    /// 丢弃脏块并只回放与脏块相交的记录，其他块继续与历史版本共享。
    pub(crate) fn rebuild(&mut self, keys: &[TileKey], size: Dimensions, base: bool) {
        self.tight.take();
        let set: HashSet<_> = keys.iter().copied().collect();
        for k in keys {
            self.tiles.remove(k);
        }
        for i in 0..self.records.len() {
            let r = self.records[i].clone();
            // 多层橡皮共用同一条轨迹，但只在本层实际相交的块重放。不能把别层命中
            // 的部分带到本层，否则局部重建会凭空新增空白块的擦痕。
            let affected: HashSet<_> = r.keys.iter().copied().filter(|k| set.contains(k)).collect();
            if !affected.is_empty() {
                self.apply(&r.mark, size, base, Some(&affected));
            }
        }
    }
    pub(crate) fn remove_hit(
        &mut self,
        p: Point,
        tolerance: f64,
        size: Dimensions,
    ) -> Option<Vec<TileKey>> {
        let i = self.records.iter().rposition(|r| {
            let Mark::Paint(s) = r.mark.as_ref() else {
                return false;
            };
            path_hit(&s.points, p, s.brush.diameter_px as f64 / 2. + tolerance)
        })?;
        self.version = Arc::new(());
        let keys = self.records.remove(i).keys.clone();
        self.rebuild(&keys, size, false);
        Some(keys)
    }
}
