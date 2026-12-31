//! 缩放时复用分档贴图；停稳后允许按屏幕物理像素直接生成底图或高清瓦片。
//! 网格坐标是物理像素；切勿将按 DPI 放大的整页尺寸当作待分配的位图尺寸。
use crate::{DocumentId, PageMetrics, TextRect, viewport::Rotation};
use lru::LruCache;
use std::{
    collections::VecDeque,
    hash::Hash,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

pub const TILE: u32 = 512;
pub const BASE_LONG_EDGE: u32 = 1440;
// 在 360 / 512 / 720 / 1024 / 1440 之间各加一档。相邻比最多 1.2，
// 即使降档要等 10% 回差，区间内最大缩小比也只有 1.2 × 1.05 / 0.9 = 1.4。
pub const BASE_TIERS: [u32; 9] = [360, 432, 512, 608, 720, 864, 1024, 1216, BASE_LONG_EDGE];

/// physical_long 已含 zoom 和 DPI，不能再按倍率单独设门槛。只申请满足
/// 5% 余量的最小一档；缩小时须再越过回差线，避免动画在边界反复派工。
/// 低于最小档仍复用 360，超过底图上限的细节交给 visible_tiles。
pub fn base_edge(_zoom: f64, physical_long: f64, previous: Option<u32>) -> u32 {
    let target = physical_long * 1.05;
    for edge in BASE_TIERS {
        let margin = if previous.is_some_and(|old| old > edge) {
            0.9
        } else {
            1.
        };
        if target <= edge as f64 * margin {
            return edge;
        }
    }
    BASE_LONG_EDGE
}

#[test]
fn tiny_base_has_sampling_margin_and_hysteresis() {
    assert_eq!(base_edge(0.1, 90., None), 360);
    assert_eq!(base_edge(0.5, 450., None), 512);
    assert_eq!(base_edge(0.85, 800., None), 864);
    assert_eq!(base_edge(1., 800., None), 864);
    assert_eq!(base_edge(0.3, 2000., None), BASE_LONG_EDGE);
    for pair in BASE_TIERS.windows(2) {
        let (lo, hi) = (pair[0], pair[1]);
        let up = f64::from(lo) / 1.05;
        let down = up * 0.9;
        assert_eq!(base_edge(0.6, up - 1., Some(lo)), lo);
        assert_eq!(base_edge(0.6, up + 1., Some(lo)), hi);
        assert_eq!(base_edge(0.6, up - 1., Some(hi)), hi);
        assert_eq!(base_edge(0.6, down + 1., Some(hi)), hi);
        assert_eq!(base_edge(0.6, down - 1., Some(hi)), lo);
    }
    for previous in [None, Some(360), Some(1440)] {
        for px in 360..=1440 {
            let physical = f64::from(px);
            let ratio = f64::from(base_edge(0.5, physical, previous)) / physical;
            assert!((1.0..=1.42).contains(&ratio), "{px} {previous:?}");
        }
    }
}

/// 键只接受正的有限倍率，因此可用 f64 位型做无损比较与散列。
/// 分档与原生倍率若恰好相同（如 200%），共用同一组瓦片和在途工单。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Level(u64);
impl Level {
    /// 向上取整保证采样不低于屏幕密度；64 倍、DPI=1 对应第 12 级。
    pub fn for_scale(scale: f64) -> Self {
        Self::device(2f64.powf((scale.log2() * 2.).ceil() * 0.5))
    }
    /// 直接使用 zoom × DPI。绝不能把滚动偏移、画布位置或裁切尺寸纳入键。
    pub fn device(scale: f64) -> Self {
        assert!(scale.is_finite() && scale > 0.);
        Self(scale.to_bits())
    }
    pub fn scale(self) -> f64 {
        f64::from_bits(self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Tile {
    pub level: Level,
    pub col: u32,
    pub row: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    /// 缩略图复用 Base 管线，实际长边不超过 BASE_LONG_EDGE。
    Base {
        long_edge: u32,
    },
    /// 单页能放进底图预算时，直接以屏幕倍率画整页，不再先取整长边反推倍率。
    DeviceBase(Level),
    Detail(Tile),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RasterKey {
    pub document: DocumentId,
    pub page: usize,
    pub rotation: Rotation,
    pub layer: Layer,
}

/// 光栅指令。仅分配 width × height；x/y 是完整页面中的整数偏移。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub scale: f64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
impl Layer {
    pub fn region(self, size: PageMetrics) -> Option<Region> {
        let long = size.width.max(size.height);
        let (scale, x, y, limit) = match self {
            Self::DeviceBase(level) => {
                if long * level.scale() > f64::from(BASE_LONG_EDGE) {
                    return None;
                }
                (level.scale(), 0, 0, BASE_LONG_EDGE)
            }
            Self::Base { long_edge } => (
                long_edge.min(BASE_LONG_EDGE) as f64 / long,
                0,
                0,
                BASE_LONG_EDGE,
            ),
            Self::Detail(t) => (
                t.level.scale(),
                t.col.checked_mul(TILE)?,
                t.row.checked_mul(TILE)?,
                TILE,
            ),
        };
        let edge = |n: f64, offset: u32| {
            ((n * scale).ceil() as u32)
                .saturating_sub(offset)
                .min(limit)
        };
        let (width, height) = (edge(size.width, x), edge(size.height, y));
        (width > 0 && height > 0 && scale.is_finite()).then_some(Region {
            scale,
            x,
            y,
            width,
            height,
        })
    }
}

/// visible 为旋转后、相对页左上角的逻辑矩形（1 倍），scale = zoom × 设备像素比。
/// 先在连续坐标中求交，再只枚举相交行列；右下边界开区间，整除时不多申请一块。
pub fn visible_tiles(size: PageMetrics, visible: TextRect, scale: f64) -> Vec<Tile> {
    visible_tiles_at(size, visible, scale, Level::for_scale(scale))
}

/// 物理长边决定是否需要分块，实际光栅倍率决定网格；两者必须分别计算，
/// 否则缩放过渡时可能越过底图上限重复申请一整页。
pub fn visible_tiles_at(
    size: PageMetrics,
    visible: TextRect,
    scale: f64,
    level: Level,
) -> Vec<Tile> {
    if size.width.max(size.height) * scale <= BASE_LONG_EDGE as f64
        || visible.width <= 0.
        || visible.height <= 0.
    {
        return vec![];
    }
    let span = |start: f64, length: f64, limit: f64| {
        let k = level.scale() / TILE as f64;
        (start.max(0.) * k).floor() as u32..((start + length).min(limit) * k).ceil() as u32
    };
    let cols = span(visible.x, visible.width, size.width);
    let rows = span(visible.y, visible.height, size.height);
    if cols.is_empty() || rows.is_empty() {
        return vec![];
    }
    rows.flat_map(|row| cols.clone().map(move |col| Tile { level, col, row }))
        .collect()
}

#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// P0：当前视野缺失的基础页底图。
    VisibleBase,
    /// P1：当前视野中心优先的高清瓦片。
    VisibleTile,
    /// P2：用户正在进行的划词与页面字符提取。
    Text,
    /// P3：滚动/缩放落点与预测方向图块。
    Landing,
    /// P4：相邻页面预渲染。
    Prefetch,
    /// P5：侧栏缩略图与右侧 Minimap。
    Thumbnail,
    /// P6：全文搜索后台分页索引（最低优先级，每页主动让出）。
    Search,
}

/// 各级独立 FIFO，避免同一优先级任务在快速连续输入时倒序或饥饿。
pub struct PriorityQueue<T>([VecDeque<T>; 7]);
impl<T> Default for PriorityQueue<T> {
    fn default() -> Self {
        Self(Default::default())
    }
}
impl<T> PriorityQueue<T> {
    pub fn push(&mut self, p: Priority, item: T) {
        self.0[p as usize].push_back(item);
    }
    pub fn pop(&mut self) -> Option<T> {
        self.0.iter_mut().find_map(VecDeque::pop_front)
    }
    /// 工作者每次取件时读取最新顺序。视口只覆盖少量块，用一次线性选择代替
    /// 跨线程撤回再投递；预取变成可见时，原来的工作项原地升档。同分仍按 FIFO。
    pub fn pop_ranked(&mut self, rank: impl Fn(&T) -> Option<usize>) -> Option<T> {
        let (q, index, _) = self
            .0
            .iter()
            .enumerate()
            .flat_map(|(q, items)| {
                let rank = &rank;
                items
                    .iter()
                    .enumerate()
                    .map(move |(index, item)| (q, index, rank(item).unwrap_or(q * RANK_STRIDE)))
            })
            .min_by_key(|&(_, _, order)| order)?;
        self.0[q].remove(index)
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        for q in &mut self.0 {
            q.retain(&mut keep);
        }
    }
}

// 低位存中心距离排序，高位存优先级；另留两个哨兵表示已开工和已撤回。
const RANK_STRIDE: usize = 1 << 24;
const STARTED: usize = usize::MAX - 1;
const CANCELLED: usize = usize::MAX;

/// 每个键的一张派工单。仅在排队时允许更新顺序或取消；一旦 PDF 线程领到，
/// 即使临时滚出视口也让它完成。没有先检查再取消的竞态，内容失效另由代次处理。
#[derive(Debug, Clone)]
pub struct PaintTicket(Arc<AtomicUsize>);
impl PaintTicket {
    fn order(p: Priority, index: usize) -> usize {
        p as usize * RANK_STRIDE + index.min(RANK_STRIDE - 1)
    }
    pub fn new(p: Priority, index: usize) -> Self {
        Self(Arc::new(AtomicUsize::new(Self::order(p, index))))
    }
    pub fn rank(&self) -> usize {
        self.0.load(Ordering::Acquire)
    }
    fn transition(&self, next: usize) -> bool {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                (old < STARTED).then_some(next)
            })
            .is_ok()
    }
    pub fn reprioritize(&self, p: Priority, index: usize) {
        let order = Self::order(p, index);
        let current = self.rank();
        if current != order && current < STARTED {
            self.transition(order);
        }
    }
    pub fn start(&self) -> bool {
        self.transition(STARTED)
    }
    pub fn withdraw(&self) -> bool {
        self.transition(CANCELLED)
    }
    pub fn withdrawn(&self) -> bool {
        self.rank() == CANCELLED
    }
}

/// 后端通用的失效令牌。阅读器每会话一条内容时间线，不随滚动、缩放或尺寸变化推进。
/// 关闭、写回、旋转及切换滤镜才使旧任务失效，其他窗口不受影响。
#[derive(Debug, Default)]
pub struct ViewportClock(Arc<AtomicU64>);
#[derive(Clone, Debug)]
pub struct ViewportGen {
    clock: Arc<AtomicU64>,
    pub value: u64,
}
impl ViewportClock {
    pub fn current(&self) -> ViewportGen {
        ViewportGen {
            clock: self.0.clone(),
            value: self.0.load(Ordering::Acquire),
        }
    }
    pub fn advance(&self) -> ViewportGen {
        let value = self.0.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        ViewportGen {
            clock: self.0.clone(),
            value,
        }
    }
}
impl ViewportGen {
    pub fn is_current(&self) -> bool {
        self.clock.load(Ordering::Acquire) == self.value
    }
}

/// 缓存只负责所有权和计费；GPU 资源的实际释放需要窗口上下文，故把淘汰项交还调用者。
pub struct LruByteBudget<K, V> {
    budget: usize,
    used: usize,
    entries: LruCache<K, (usize, V)>,
}
impl<K: Hash + Eq, V> LruByteBudget<K, V> {
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            used: 0,
            entries: LruCache::unbounded(),
        }
    }
    /// 仅判断键是否存在，不改变 LRU 热度顺序，避免高优任务反被低优预取推向淘汰端。
    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains(key)
    }
    /// 仅读取键，不刷新 LRU；只有确实参与合成的旧级瓦片才应提升热度。
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries.iter().map(|(key, _)| key)
    }
    pub fn budget(&self) -> usize {
        self.budget
    }
    pub fn used(&self) -> usize {
        self.used
    }
    /// 切换文档时仅清理该文档的图集项，不改变其余窗口的 LRU 顺序。
    #[must_use = "请释放返回的图集纹理"]
    pub fn remove_where(&mut self, matches: impl Fn(&K) -> bool) -> Vec<V>
    where
        K: Clone,
    {
        let keys: Vec<_> = self
            .entries
            .iter()
            .filter(|(k, _)| matches(k))
            .map(|(k, _)| k.clone())
            .collect();
        keys.iter().filter_map(|k| self.remove(k)).collect()
    }
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(_, v)| v)
    }
    /// 探测已读帧能否满足当前投影，不提升热度；实际呈现时再调用 get。
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.entries.peek(key).map(|(_, v)| v)
    }
    /// 按最旧优先临时让出空间（如给另一组在途解码），不改变配置的长期字节预算。
    /// 返回值仍持有资源，调用者释放后才能把对应字节重新分配给其他任务。
    #[must_use = "请释放返回的图集纹理"]
    pub fn trim_to(&mut self, target: usize) -> Vec<V> {
        let mut removed = Vec::new();
        while self.used > target {
            let (_, (bytes, v)) = self.entries.pop_lru().expect("非零计费必有缓存项");
            self.used -= bytes;
            removed.push(v);
        }
        removed
    }
    #[must_use = "请释放返回的图集纹理"]
    pub fn set_budget(&mut self, budget: usize) -> Vec<V> {
        self.budget = budget;
        self.trim_to(budget)
    }
    #[must_use = "请释放返回的图集纹理"]
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let (bytes, v) = self.entries.pop(key)?;
        self.used -= bytes;
        Some(v)
    }
    /// 超大单项直接退回，不驱逐仍可用的整个工作集；同键替换也要退回旧纹理。
    #[must_use = "请释放返回的图集纹理"]
    pub fn insert(&mut self, key: K, value: V, bytes: usize) -> Vec<V> {
        if bytes > self.budget {
            return vec![value];
        }
        let old = self.remove(&key);
        let mut evicted = self.trim_to(self.budget - bytes);
        evicted.extend(old);
        self.entries.put(key, (bytes, value));
        self.used += bytes;
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewport_not_sheet_bounds_memory() {
        let size = PageMetrics {
            width: 612.,
            height: 792.,
        };
        for scale in [0.1, 1., 4., 9.1, 32., 64., 128.] {
            let visible = TextRect {
                x: 100.17,
                y: 230.9,
                width: 1920. / scale,
                height: 1080. / scale,
            };
            let tiles = visible_tiles(size, visible, scale);
            if scale <= 1. {
                assert!(tiles.is_empty());
                continue;
            }
            // 上取整最多增加 sqrt(2) 倍，外加起点恰好跨格的一块。
            assert!(!tiles.is_empty() && tiles.len() <= 7 * 4);
            if scale == 64. {
                assert!(tiles.len() <= 5 * 4);
            }
            for tile in tiles {
                let region = Layer::Detail(tile).region(size).unwrap();
                assert!(region.width * region.height * 4 <= 1_048_576);
                assert!(region.scale >= scale);
            }
        }
    }
    #[test]
    fn clipping_edges() {
        let size = PageMetrics {
            width: 600.,
            height: 800.,
        };
        let t = visible_tiles(
            size,
            TextRect {
                x: 8.,
                y: 8.,
                width: 8.,
                height: 8.,
            },
            64.,
        );
        assert_eq!(
            t,
            vec![Tile {
                level: Level::device(64.),
                col: 1,
                row: 1
            }]
        );
        let t = visible_tiles(
            size,
            TextRect {
                x: 599.,
                y: 799.,
                width: 5.,
                height: 6.,
            },
            4.,
        );
        let r = Layer::Detail(t[0]).region(size).unwrap();
        assert_eq!((r.x + r.width, r.y + r.height), (2400, 3200));
        assert_eq!(
            Layer::Base { long_edge: 100000 }
                .region(size)
                .unwrap()
                .height,
            1440
        );
    }
    #[test]
    fn lru_refresh_replace_reject_resize() {
        let mut l = LruByteBudget::new(10);
        assert!(l.insert(0, "A", 5).is_empty());
        assert!(l.insert(1, "B", 4).is_empty());
        assert_eq!(l.get(&0), Some(&"A"));
        assert_eq!(l.insert(2, "C", 5), ["B"]);
        assert_eq!(l.insert(0, "D", 3), ["A"]);
        assert_eq!(l.used(), 8);
        assert_eq!(l.insert(3, "XL", 11), ["XL"]);
        assert_eq!(l.set_budget(4), ["C"]);
        assert_eq!(l.remove(&0), Some("D"));
        assert_eq!(l.used(), 0);
    }
    #[test]
    fn probing_and_temporarily_lending_bytes_preserve_policy() {
        let mut cache = LruByteBudget::new(10);
        assert!(cache.insert(1, "A", 4).is_empty());
        assert!(cache.insert(2, "B", 6).is_empty());
        assert_eq!(cache.peek(&1), Some(&"A"));
        assert_eq!(cache.trim_to(6), ["A"]);
        assert_eq!((cache.used(), cache.budget()), (6, 10));
        assert!(cache.insert(3, "C", 4).is_empty());
        assert_eq!(cache.trim_to(0), ["B", "C"]);
        assert_eq!(cache.used(), 0);
    }
    #[test]
    fn priority_fifo_and_view_isolation() {
        let (a, b) = (ViewportClock::default(), ViewportClock::default());
        let mut q = PriorityQueue::default();
        for (p, id) in [
            (Priority::Search, 5),
            (Priority::Thumbnail, 4),
            (Priority::VisibleTile, 0),
            (Priority::Text, 6),
            (Priority::VisibleBase, 2),
            (Priority::Prefetch, 3),
            (Priority::VisibleTile, 1),
        ] {
            q.push(p, (id, b.current()));
        }
        q.push(Priority::VisibleTile, (99, a.current()));
        a.advance();
        q.retain(|(_, g)| g.is_current());
        assert_eq!(
            std::iter::from_fn(|| q.pop())
                .map(|v| v.0)
                .collect::<Vec<_>>(),
            [2, 0, 1, 6, 3, 4, 5]
        );
    }

    #[test]
    fn moving_view_reorders_in_place_without_cancelling_started_work() {
        let mut q = PriorityQueue::default();
        let a = PaintTicket::new(Priority::Prefetch, 8);
        q.push(Priority::Prefetch, a.clone());
        for p in [
            Priority::Thumbnail,
            Priority::Landing,
            Priority::VisibleTile,
        ] {
            q.push(p, PaintTicket::new(p, 2));
        }
        a.reprioritize(Priority::VisibleBase, 0);
        let first = q.pop_ranked(|t| Some(t.rank())).unwrap();
        assert!(first.start());
        assert!(!a.withdraw());
        a.reprioritize(Priority::Thumbnail, 0);
        assert!(!a.start());
        let next = q.pop_ranked(|t| Some(t.rank())).unwrap();
        assert_eq!(
            next.rank(),
            PaintTicket::new(Priority::VisibleTile, 2).rank()
        );
        assert!(next.withdraw() && !next.start());
        assert_eq!(
            q.pop_ranked(|t| Some(t.rank())).unwrap().rank(),
            PaintTicket::new(Priority::Landing, 2).rank()
        );
    }
}
