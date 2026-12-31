//! 选区 A8 平面：外部只读块，不暴露内部索引。所有减选相对于按下前的版本，
//! 与文档的画笔、橡皮轨迹及历史完全独立。
use super::*;
use anyhow::{Result, ensure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskOp {
    Replace,
    Add,
    Subtract,
}
impl MaskOp {
    fn apply(self, a: u8, b: u8) -> u8 {
        match self {
            Self::Replace => b,
            Self::Add => a.max(b),
            Self::Subtract => mul(a, 255 - b),
        }
    }
}

fn tight(key: TileKey, data: &[u8]) -> Option<Rect> {
    let base = block_rect(key);
    data.as_chunks::<{ BLOCK as usize }>()
        .0
        .iter()
        .enumerate()
        .filter_map(|(y, row)| {
            let x = row.iter().position(|&a| a > 0)?;
            let right = row.iter().rposition(|&a| a > 0)? + 1;
            Some(Rect::new(
                base.x + x as f64,
                base.y + y as f64,
                (right - x) as f64,
                1.,
            ))
        })
        .reduce(Rect::union)
}
impl SparseMask {
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }
    pub fn has_tile(&self, key: TileKey) -> bool {
        self.tiles.contains_key(&key)
    }
    pub fn tile(&self, key: TileKey) -> Option<&[u8]> {
        Some(&self.tiles.get(&key)?.data)
    }
    pub fn non_empty_tiles(&self) -> impl Iterator<Item = (TileKey, Rect)> + '_ {
        self.tiles.iter().map(|(&key, t)| (key, t.bounds))
    }
    fn shrink(&mut self) {
        self.bounds = self.tiles.values().map(|t| t.bounds).reduce(Rect::union);
    }

    /// 覆写、添加或扣除单个完整的 256² A8 块。校验失败不改变原蒙版。
    pub fn merge_tile(&mut self, key: TileKey, data: &[u8], op: MaskOp) -> Result<bool> {
        ensure!(
            data.len() == LEN && key.0 < u32::MAX / BLOCK && key.1 < u32::MAX / BLOCK,
            "蒙版块无效"
        );
        let old = self.tile(key);
        if old.is_none() && (op == MaskOp::Subtract || data.iter().all(|&v| v == 0)) {
            return Ok(false);
        }
        let next: Vec<_> = data
            .iter()
            .enumerate()
            .map(|(i, &b)| op.apply(old.map_or(0, |v| v[i]), b))
            .collect();
        if old == Some(next.as_slice()) {
            return Ok(false);
        }
        ensure!(
            old.is_some() || self.bytes() + LEN <= crate::MAX_BYTES as usize,
            "蒙版超过工作内存预算"
        );
        let new_block = old.is_none();
        self.stroke = None;
        self.polygon = None;
        if let Some(bounds) = tight(key, &next) {
            self.tiles.insert(
                key,
                MaskTile {
                    data: Arc::new(next),
                    bounds,
                },
            );
            if new_block || op == MaskOp::Add {
                self.bounds = Some(self.bounds.map_or(bounds, |b| b.union(bounds)));
                return Ok(true);
            }
        } else {
            self.tiles.remove(&key);
        }
        self.shrink();
        Ok(true)
    }
    /// 整体新建时也返回消失的旧块；合并失败不发布中间版本。
    pub fn merge(&mut self, other: &Self, op: MaskOp) -> Result<Vec<TileKey>> {
        let mut dirty = vec![];
        if op == MaskOp::Replace {
            dirty.extend(
                self.tiles
                    .keys()
                    .chain(other.tiles.keys())
                    .copied()
                    .filter(|k| self.tile(*k) != other.tile(*k)),
            );
            *self = other.clone();
        } else {
            let mut next = self.clone();
            for (&key, tile) in &other.tiles {
                if next.merge_tile(key, &tile.data, op)? {
                    dirty.push(key)
                }
            }
            *self = next;
        }
        dirty.sort_unstable();
        dirty.dedup();
        Ok(dirty)
    }

    /// 多边形扫描线的整行先算全局奇偶交点，再拆给相交块，避免从块左缘重置奇偶性。
    /// y 方向八次积分，x 按实际交叠长度积分。半开边规则保证共享顶点只计一次。
    pub(crate) fn polygon_mask(size: Dimensions, points: &[Point]) -> Result<Self> {
        ensure!(
            points.len() >= 3 && points.iter().all(|(x, y)| x.is_finite() && y.is_finite()),
            "多边形顶点无效"
        );
        let (x0, y0) = points[0];
        ensure!(
            points
                .windows(2)
                .any(|p| (p[0].0 - x0) * (p[1].1 - y0) != (p[0].1 - y0) * (p[1].0 - x0)),
            "多边形至少需要三个非共线点"
        );
        let edges: Vec<_> = points
            .iter()
            .copied()
            .zip(points.iter().copied().cycle().skip(1))
            .filter(|(a, b)| a.1 != b.1)
            .map(|(a, b)| if a.1 < b.1 { (a, b) } else { (b, a) })
            .collect();
        let top = edges.iter().map(|(p, _)| p.1 as u32).min().unwrap_or(0);
        let bottom = edges
            .iter()
            .map(|(_, p)| p.1.ceil() as u32)
            .max()
            .unwrap_or(0)
            .min(size.1);
        let mut out = Self::default();
        let mut xs = vec![];
        let mut row = std::collections::BTreeMap::<u32, [f32; BLOCK as usize]>::new();
        for y in top..bottom {
            row.clear();
            for j in 0..8 {
                let v = y as f64 + (j as f64 + 0.5) / 8.;
                xs.clear();
                for &(a, b) in &edges {
                    if a.1 <= v && v < b.1 {
                        xs.push(a.0 + (v - a.1) / (b.1 - a.1) * (b.0 - a.0));
                    }
                }
                xs.sort_unstable_by(f64::total_cmp);
                for pair in xs.as_chunks::<2>().0 {
                    let (l, r) = (pair[0].max(0.), pair[1].min(size.0 as f64));
                    if r <= l {
                        continue;
                    }
                    let start = l as u32;
                    let end = r.ceil() as u32;
                    let mut x = start;
                    while x < end {
                        let col = x / BLOCK;
                        let dst = row.entry(col).or_insert([0.; BLOCK as usize]);
                        let stop = end.min((col + 1) * BLOCK);
                        for i in x..stop {
                            dst[(i % BLOCK) as usize] +=
                                ((i as f64 + 1.).min(r) - (i as f64).max(l)) as f32;
                        }
                        x = stop;
                    }
                }
            }
            for (&col, values) in &row {
                let key = (col, y / BLOCK);
                let data = values.map(|n| alpha(n / 8.));
                let Some(r) = tight(key, &data) else { continue };
                let r = Rect::new(r.x, y as f64, r.w, 1.);
                ensure!(
                    out.has_tile(key) || out.bytes() + LEN <= crate::MAX_BYTES as usize,
                    "蒙版超过工作内存预算"
                );
                let t = out.tiles.entry(key).or_insert_with(|| MaskTile {
                    data: Arc::new(vec![0; LEN]),
                    bounds: r,
                });
                let i = ((y % BLOCK) * BLOCK) as usize;
                Arc::make_mut(&mut t.data)[i..i + BLOCK as usize].copy_from_slice(&data);
                t.bounds = t.bounds.union(r);
            }
        }
        out.shrink();
        out.polygon = Some(Arc::from(points));
        Ok(out)
    }

    /// 区域操作缩小时按面积积分，放大时按像素中心插值；不能借用马赛克的 max 降采样。
    pub(crate) fn resample(
        &self,
        offset: (i32, i32),
        scale: Point,
        size: Dimensions,
    ) -> Result<Self> {
        let (sx, sy) = scale;
        if let Some(points) = &self.polygon {
            let points: Vec<_> = points
                .iter()
                .map(|&(x, y)| ((x + offset.0 as f64) * sx, (y + offset.1 as f64) * sy))
                .collect();
            return Self::polygon_mask(size, &points);
        }
        // 先反向索引目标块与有墨源块。即使 9 万宽的两座小岛缩进同一像素，
        // 也只积分小岛，不扫中间的空白；固定源块顺序使舍入与 HashMap 种子无关。
        let mut jobs = HashMap::<TileKey, Vec<(&MaskTile, Rect)>>::new();
        let mut tiles: Vec<_> = self.tiles.iter().collect();
        tiles.sort_unstable_by_key(|(key, _)| **key);
        for (_, tile) in tiles {
            let r = tile
                .bounds
                .translate(offset.0 as f64, offset.1 as f64)
                .expand(0.5);
            let Some(dst) =
                Rect::new(r.x * sx, r.y * sy, r.w * sx, r.h * sy).intersect(Rect::canvas(size))
            else {
                continue;
            };
            for key in blocks(dst) {
                if let Some(part) = block_rect(key).intersect(dst) {
                    jobs.entry(key).or_default().push((tile, part));
                    ensure!(
                        jobs.len() <= crate::MAX_BYTES as usize / LEN,
                        "蒙版超过工作内存预算"
                    );
                }
            }
        }
        // 放大时用宽度为 1 的箱子覆盖源像素，恰好等价于双线性。
        let axis = |i: u32, k: f64, delta: i32, min: f64, max: f64| {
            let w = (1. / k).max(1.);
            let l = (i as f64 + 0.5) / k - delta as f64 - w * 0.5;
            let r = l + w;
            (l.max(min) as u32..r.ceil().min(max) as u32)
                .map(move |j| (j, ((j as f64 + 1.).min(r) - (j as f64).max(l)) / w))
        };
        let mut out = Self::default();
        let mut weights = vec![0.; LEN];
        for (key, parts) in jobs {
            weights.fill(0.);
            for (t, dst) in parts {
                let b = t.bounds;
                for y in dst.y as u32..dst.bottom().ceil() as u32 {
                    for (v, wy) in axis(y, sy, offset.1, b.y, b.bottom()) {
                        let row = v % BLOCK * BLOCK;
                        for x in dst.x as u32..dst.right().ceil() as u32 {
                            let sum = &mut weights[((y % BLOCK) * BLOCK + x % BLOCK) as usize];
                            for (u, wx) in axis(x, sx, offset.0, b.x, b.right()) {
                                *sum += t.data[(row + u % BLOCK) as usize] as f64 * wx * wy;
                            }
                        }
                    }
                }
            }
            let data: Vec<u8> = weights.iter().map(|v| v.round() as u8).collect();
            if let Some(bounds) = tight(key, &data) {
                out.tiles.insert(
                    key,
                    MaskTile {
                        data: Arc::new(data),
                        bounds,
                    },
                );
            }
        }
        out.shrink();
        Ok(out)
    }
}

/// 一次选区手势。原图坐标；新建时在第一次 push 一并返回原内容需要清屏的键。
pub struct SelectionBrush {
    before: Arc<SparseMask>,
    draft: SparseMask,
    live: LiveStroke,
    op: MaskOp,
}
impl SelectionBrush {
    pub fn new(
        size: Dimensions,
        before: Arc<SparseMask>,
        brush: Brush,
        op: MaskOp,
    ) -> Result<Self> {
        live::validate_brush(brush)?;
        ensure!(
            size.0 > 0 && size.1 > 0 && size.0.max(size.1) <= crate::MAX_EDGE,
            "选区尺寸无效"
        );
        let draft = if op == MaskOp::Replace {
            SparseMask::default()
        } else {
            (*before).clone()
        };
        Ok(Self {
            before,
            draft,
            live: LiveStroke::new(size, brush),
            op,
        })
    }
    pub fn preview(&self) -> &SparseMask {
        if self.op == MaskOp::Replace {
            &self.live.mask
        } else {
            &self.draft
        }
    }
    pub fn finish(self) -> Arc<SparseMask> {
        Arc::new(if self.op == MaskOp::Replace {
            self.live.mask
        } else {
            self.draft
        })
    }
    pub fn push(&mut self, p: Point) -> Result<Vec<TileKey>> {
        ensure!(p.0.is_finite() && p.1.is_finite(), "笔迹坐标无效");
        let first = self.live.points.is_empty();
        // 对超大画布按本段实际经过的行带做预算，而非要求整张图能连续解码。
        // 在修改 draft 前拦截超限的超宽笔尖，窄笔仍能编辑相距甚远的区域。
        let size = self.live.size;
        let cap = crate::MAX_BYTES as usize / LEN;
        if size.0.div_ceil(BLOCK) as usize * size.1.div_ceil(BLOCK) as usize > cap {
            let a = self.live.points.last().copied().unwrap_or(p);
            let radius = self.live.brush.diameter_px as f64 * 0.5 + 0.5;
            if let Some(bounds) = Rect::between(a, p)
                .expand(radius)
                .intersect(Rect::canvas(size))
            {
                let mut remaining = cap.saturating_sub(self.live.mask.tiles.len());
                let mut extra = cap.saturating_sub(self.draft.tiles.len());
                for key in blocks(bounds) {
                    if self.live.mask.has_tile(key) {
                        continue;
                    }
                    let center = block_rect(key).center();
                    if segment_distance(center, a, p)
                        > radius + BLOCK as f64 * std::f64::consts::FRAC_1_SQRT_2
                    {
                        continue;
                    }
                    ensure!(remaining > 0, "蒙版超过工作内存预算");
                    remaining -= 1;
                    if self.op == MaskOp::Add && !self.draft.has_tile(key) {
                        ensure!(extra > 0, "蒙版超过工作内存预算");
                        extra -= 1;
                    }
                }
            }
        }
        let changed = self.live.push(p);
        let mut dirty = HashSet::new();
        if first && self.op == MaskOp::Replace {
            dirty.extend(self.before.tiles.keys().copied());
        }
        if self.op == MaskOp::Replace {
            dirty.extend(changed);
        } else {
            let mut shrink = HashSet::new();
            for &s in self.live.spans() {
                let old = self.before.tile(s.key);
                // 已扣空的块不可能因同一笔的覆盖率再次增大而复活。
                if self.op == MaskOp::Subtract && !self.draft.has_tile(s.key) {
                    continue;
                }
                let b = &self.live.mask.tiles[&s.key].data;
                let tile = self.draft.tiles.entry(s.key).or_insert_with(|| MaskTile {
                    data: Arc::new(vec![0; LEN]),
                    bounds: s.rect(),
                });
                let dst = Arc::make_mut(&mut tile.data);
                let mut changed = false;
                for x in s.x0..s.x1 {
                    let i = ((s.y % BLOCK) * BLOCK + x % BLOCK) as usize;
                    let value = self.op.apply(old.map_or(0, |v| v[i]), b[i]);
                    if value != dst[i] {
                        changed = true;
                        dst[i] = value;
                    }
                }
                if !changed {
                    continue;
                }
                dirty.insert(s.key);
                let r = s.rect();
                if self.op == MaskOp::Add {
                    tile.bounds = tile.bounds.union(r);
                } else if r.y <= tile.bounds.y
                    || r.bottom() >= tile.bounds.bottom()
                    || r.x <= tile.bounds.x
                    || r.right() >= tile.bounds.right()
                {
                    shrink.insert(s.key);
                }
            }
            for key in shrink {
                let tile = self.draft.tiles.get_mut(&key).unwrap();
                if let Some(bounds) = tight(key, &tile.data) {
                    tile.bounds = bounds
                } else {
                    self.draft.tiles.remove(&key);
                }
            }
            if !dirty.is_empty() {
                self.draft.stroke = None;
                self.draft.polygon = None;
                self.draft.shrink();
            }
        }
        let mut keys: Vec<_> = dirty.into_iter().collect();
        keys.sort_unstable();
        Ok(keys)
    }
}
