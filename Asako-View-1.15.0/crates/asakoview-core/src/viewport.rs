//! 连续滚动的虚拟布局。累加逻辑高度而非缩放后的像素，避免滚轮每跳一次重建整本书。
use crate::{
    PageMetrics, TextRect,
    config::{PageLayoutMode, SpreadOrder},
};
use std::ops::Range;

pub const MIN_ZOOM: f64 = 0.1;
pub const MAX_ZOOM: f64 = 64.0;

#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum Rotation {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

impl Rotation {
    pub fn size(self, p: PageMetrics) -> PageMetrics {
        match self {
            Self::R90 | Self::R270 => PageMetrics {
                width: p.height,
                height: p.width,
            },
            _ => p,
        }
    }
    /// 将原页上的字框和搜索框送入顺时针旋转后的显示页。
    pub fn rect(self, r: TextRect, p: PageMetrics) -> TextRect {
        let TextRect {
            x,
            y,
            width: w,
            height: h,
        } = r;
        let (x, y, width, height) = match self {
            Self::R0 => (x, y, w, h),
            Self::R90 => (p.height - y - h, x, h, w),
            Self::R180 => (p.width - x - w, p.height - y - h, w, h),
            Self::R270 => (y, p.width - x - w, h, w),
        };
        TextRect {
            x,
            y,
            width,
            height,
        }
    }
}

pub struct ContinuousLayout {
    pages: Vec<PageMetrics>,
    rotations: Vec<Rotation>,
    prefix: Vec<f64>,
    /// 单张与成对行分别取最大纸宽；缩放后才加固定装订缝，宽度冠军可能随倍率改变。
    single_width: f64,
    pair_width: f64,
    columns: usize,
    cover_page: bool,
    order: SpreadOrder,
    gap: f64,
}
impl ContinuousLayout {
    pub(crate) fn len(&self) -> usize {
        self.pages.len()
    }
    pub fn new(pages: &[PageMetrics], gap: f64) -> Self {
        let mut layout = Self {
            pages: pages.to_vec(),
            rotations: vec![Rotation::R0; pages.len()],
            prefix: Vec::with_capacity(pages.len() + 1),
            single_width: 0.,
            pair_width: 0.,
            columns: 1,
            cover_page: false,
            order: SpreadOrder::default(),
            gap: gap.max(0.),
        };
        layout.rebuild();
        layout
    }
    /// 换顺序只改变槽位，不用重建行高。每行最多两张，除二分定位外所有查询均为常数时间。
    pub fn arrange(&mut self, mode: PageLayoutMode, order: SpreadOrder) {
        self.order = order;
        let columns = if mode == PageLayoutMode::Double { 2 } else { 1 };
        if columns != self.columns {
            self.columns = columns;
            self.rebuild();
        }
    }
    /// 控制双页模式下首页（封面）是否单独成行。单页模式不受影响。
    pub fn set_cover_page(&mut self, cover: bool) {
        if self.cover_page != cover {
            self.cover_page = cover;
            if self.columns == 2 {
                self.rebuild();
            }
        }
    }
    pub fn cover_page(&self) -> bool {
        self.cover_page
    }
    /// 是否正在启用双页封面独立行（第 0 行仅放第 0 页，其余两两配对）。
    fn cover_active(&self) -> bool {
        self.columns == 2 && self.cover_page && !self.pages.is_empty()
    }
    fn row_range(&self, row: usize) -> Range<usize> {
        let len = self.pages.len();
        if self.cover_active() {
            if row == 0 {
                0..1.min(len)
            } else {
                let first = (row - 1) * 2 + 1;
                first.min(len)..(first + 2).min(len)
            }
        } else {
            let first = row * self.columns;
            first.min(len)..(first + self.columns).min(len)
        }
    }
    pub fn rtl(&self) -> bool {
        self.columns == 2 && self.order == SpreadOrder::RightToLeft
    }
    pub fn row_of(&self, page: usize) -> usize {
        if self.cover_active() {
            if page == 0 { 0 } else { 1 + (page - 1) / 2 }
        } else {
            page / self.columns
        }
    }
    pub fn row_count(&self) -> usize {
        let len = self.pages.len();
        if len == 0 {
            0
        } else if self.cover_active() {
            1 + (len - 1).div_ceil(2)
        } else {
            len.div_ceil(self.columns)
        }
    }
    pub fn spread_range(&self, page: usize) -> Range<usize> {
        self.row_range(self.row_of(page))
    }
    /// 按显示行跳转，而不是直接给页码加二。这样从右页、独立封面或落单末页
    /// 出发，都能一步定位目标组的首页；到达首尾后不再重置当前组的阅读位置。
    pub fn offset_spread(&self, page: usize, offset: isize) -> Option<usize> {
        let row = self.row_of(page);
        let last = self.row_count().checked_sub(1)?;
        let next = row.saturating_add_signed(offset).min(last);
        (next != row).then(|| self.row_range(next).start)
    }
    fn measure(&self, row: usize) -> PageMetrics {
        let pages = self.row_range(row);
        let mut p = self.size(pages.start);
        if pages.len() == 2 {
            let q = self.size(pages.start + 1);
            p.width += q.width;
            p.height = p.height.max(q.height);
        }
        p
    }
    fn rebuild(&mut self) {
        self.prefix.clear();
        self.prefix.push(0.);
        self.single_width = 0.;
        self.pair_width = 0.;
        for row in 0..self.row_count() {
            let p = self.measure(row);
            if self.row_range(row).len() == 2 {
                self.pair_width = self.pair_width.max(p.width);
            } else {
                self.single_width = self.single_width.max(p.width);
            }
            self.prefix.push(self.prefix[row] + p.height);
        }
    }
    pub fn set_rotation(&mut self, page: usize, rotation: Rotation) {
        if self.rotations[page] != rotation {
            self.rotations[page] = rotation;
            self.rebuild();
        }
    }
    pub fn rotation(&self, page: usize) -> Rotation {
        self.rotations[page]
    }
    /// 整本旋转只重建一次前缀和，不能逐页调用 set_rotation 退化为平方复杂度。
    pub fn rotate_all(&mut self, rotation: Rotation) {
        self.rotations.fill(rotation);
        self.rebuild();
    }
    pub fn set_gap(&mut self, gap: f64) {
        self.gap = gap.max(0.);
    }
    pub fn size(&self, i: usize) -> PageMetrics {
        self.rotations[i].size(self.pages[i])
    }
    fn top(&self, i: usize, z: f64) -> f64 {
        self.prefix[i] * z + i as f64 * self.gap
    }
    /// 装订缝采用逻辑像素，既不乘倍率，也不为落单的末页预留空槽。
    fn gutter(&self, row: usize) -> f64 {
        if self.row_range(row).len() == 2 {
            self.gap.min(12.)
        } else {
            0.
        }
    }
    pub fn bounds(&self, z: f64) -> PageMetrics {
        let n = self.row_count();
        let gutter = if self.pair_width > 0. {
            self.gap.min(12.)
        } else {
            0.
        };
        PageMetrics {
            width: (self.single_width * z).max(self.pair_width * z + gutter),
            height: self.prefix[n] * z + n.saturating_sub(1) as f64 * self.gap,
        }
    }
    pub fn row_bounds(&self, row: usize, z: f64) -> TextRect {
        let p = self.measure(row);
        let width = p.width * z + self.gutter(row);
        TextRect {
            x: (self.bounds(z).width - width) * 0.5,
            y: self.top(row, z),
            width,
            height: p.height * z,
        }
    }
    /// 先扣掉固定缝宽，再分配给两张纸；直接除以 1 倍行宽会在高倍时误放大装订缝。
    pub fn fit_zoom(&self, page: usize, width: f64, height: f64, width_only: bool) -> f64 {
        if self.pages.is_empty() || page >= self.pages.len() {
            return 1.;
        }
        let row = self.row_of(page);
        let p = self.measure(row);
        if p.width <= 0. || p.height <= 0. || width <= 0. || (!width_only && height <= 0.) {
            return 1.;
        }
        let z = (width - self.gutter(row)).max(1.) / p.width;
        if width_only {
            z
        } else {
            z.min(height / p.height)
        }
    }
    pub fn page_rect(&self, i: usize, z: f64) -> TextRect {
        let row = self.row_of(i);
        let r = self.row_bounds(row, z);
        let p = self.size(i);
        let pages = self.spread_range(i);
        let right = pages.len() == 2 && (i == pages.start) == self.rtl();
        let dx = if right {
            // 双页开启首页独立后，同对页码为 (1,2)/(3,4)，不能用 i ^ 1 推导另一页。
            let other = if i == pages.start {
                pages.start + 1
            } else {
                pages.start
            };
            self.size(other).width * z + self.gutter(row)
        } else {
            0.
        };
        TextRect {
            x: r.x + dx,
            y: r.y + (r.height - p.height * z) * 0.5,
            width: p.width * z,
            height: p.height * z,
        }
    }
    /// 缩放锚点分成「纸面距离」与「固定缝内像素」两部分，左右页、缝内和超宽末页均不漂移。
    fn rescale_x(&self, x: f64, y: f64, old: f64, new: f64) -> f64 {
        if self.columns == 1 || self.gap == 0. {
            return x * new / old;
        }
        let row = self
            .first_after(y, old)
            .min(self.row_count().saturating_sub(1));
        let mut dx = x - self.bounds(old).width / 2.;
        let g = self.gutter(row);
        let fixed = if g > 0. {
            let pages = self.row_range(row);
            let left = self.size(pages.start + usize::from(self.rtl())).width;
            let seam = (left - self.measure(row).width / 2.) * old;
            (dx - seam).clamp(-g / 2., g / 2.)
        } else {
            0.
        };
        dx = (dx - fixed) * new / old + fixed;
        self.bounds(new).width / 2. + dx
    }
    // 固定像素的页间距依赖页序号，因此二分判断需要同时拿到索引。
    fn partition(&self, before: impl Fn(usize) -> bool) -> usize {
        let (mut lo, mut hi) = (0, self.row_count());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if before(mid) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }
    // 以页底二分；恰好落在拼缝上时，只归下一页。
    fn first_after(&self, y: f64, z: f64) -> usize {
        self.partition(|i| self.prefix[i + 1] * z + i as f64 * self.gap <= y)
    }
    pub fn visible(&self, y: f64, height: f64, z: f64) -> Range<usize> {
        // 以整行返回候选页；不等高的两张纸由实际矩形继续裁切/命中。
        let row_start = |row: usize| {
            if row >= self.row_count() {
                self.len()
            } else {
                self.row_range(row).start
            }
        };
        let first = row_start(self.first_after(y, z));
        if height <= 0. {
            return first..first;
        }
        let end = self.partition(|i| self.top(i, z) < y + height);
        first..row_start(end)
    }
    // 光标落在页间空隙时保留它到下一页的像素距离，不把装订间距随书页放大。
    fn rescale_y(&self, y: f64, old: f64, new: f64) -> f64 {
        let i = self.first_after(y, old);
        if i == self.row_count() {
            return self.bounds(new).height + (y - self.bounds(old).height);
        }
        let dy = y - self.top(i, old);
        self.top(i, new) + if dy < 0. { dy } else { dy * new / old }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ViewportState {
    zoom: f64,
    /// 文档中与视口左上角重合的位置。允许负值，便于居中和光标锚定，边缘弹性由 UI 决定。
    pub scroll_x: f64,
    pub scroll_y: f64,
}
impl Default for ViewportState {
    fn default() -> Self {
        Self {
            zoom: 1.,
            scroll_x: 0.,
            scroll_y: 0.,
        }
    }
}
impl ViewportState {
    pub fn zoom(&self) -> f64 {
        self.zoom
    }
    pub fn zoom_at(&mut self, layout: &ContinuousLayout, cursor: (f64, f64), requested: f64) {
        if requested.is_nan() {
            return;
        }
        let next = requested.clamp(MIN_ZOOM, MAX_ZOOM);
        if self.zoom == next {
            return;
        }
        let (x, y) = cursor;
        self.scroll_x = layout.rescale_x(self.scroll_x + x, self.scroll_y + y, self.zoom, next) - x;
        self.scroll_y = layout.rescale_y(self.scroll_y + y, self.zoom, next) - y;
        self.zoom = next;
    }
    /// 输入为 GPUI 的逻辑像素增量（正 y 表示向上）。指数缩放使正、反向操作互为逆变换。
    pub fn wheel(
        &mut self,
        layout: &ContinuousLayout,
        cursor: (f64, f64),
        delta: (f64, f64),
        ctrl: bool,
        shift: bool,
        swap_wheel_zoom: bool,
    ) {
        let (dx, dy) = delta;
        if shift {
            self.scroll_x -= if dx == 0. { dy } else { dx };
        } else if ctrl ^ swap_wheel_zoom {
            self.zoom_at(layout, cursor, self.zoom * 2f64.powf(dy / 360.));
        } else {
            self.scroll_x -= dx;
            self.scroll_y -= dy;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAGE: PageMetrics = PageMetrics {
        width: 600.,
        height: 800.,
    };
    #[test]
    fn seams_cards_and_rotation() {
        let mut l = ContinuousLayout::new(&[PAGE; 3], 0.);
        assert_eq!(l.visible(800., 800., 1.), 1..2);
        assert_eq!(l.visible(-30., 30., 1.), 0..0);
        assert_eq!(l.visible(2400., 10., 1.), 3..3);
        l.set_gap(12.);
        assert_eq!(l.visible(1600., 12., 2.), 1..1);
        assert_eq!(l.visible(1599., 14., 2.), 0..2);
        for (r, h) in [
            (Rotation::R90, 600.),
            (Rotation::R180, 800.),
            (Rotation::R270, 600.),
            (Rotation::R0, 800.),
        ] {
            l.set_rotation(1, r);
            assert_eq!(l.page_rect(2, 1.).y, 824. + h);
        }
        assert!(
            ContinuousLayout::new(&[], 5.)
                .visible(0., 10., 1.)
                .is_empty()
        );
    }
    #[test]
    fn extreme_anchor_with_fixed_gaps() {
        let l = ContinuousLayout::new(&[PAGE; 700], 11.);
        let mut v = ViewportState {
            scroll_y: 650. * 811. + 0.75,
            scroll_x: 23.3,
            ..Default::default()
        };
        for z in [90., 0.01, 1.7777, 64., 1.] {
            v.zoom_at(&l, (175.25, 233.5), z);
            assert_eq!(v.zoom(), z.clamp(0.1, 64.));
            let y = (v.scroll_y + 233.5 - l.page_rect(650, v.zoom()).y) / v.zoom();
            assert!((y - 234.25).abs() < 1e-8);
            assert!(((v.scroll_x + 175.25) / v.zoom() - 198.55).abs() < 1e-10);
        }
    }
    #[test]
    fn spreads_share_a_row_not_page_coordinates() {
        let mut l = ContinuousLayout::new(&[PAGE; 5], 0.);
        l.set_rotation(0, Rotation::R90);
        for order in [SpreadOrder::LeftToRight, SpreadOrder::RightToLeft] {
            l.arrange(PageLayoutMode::Double, order);
            for gap in [0_f64, 18.] {
                l.set_gap(gap);
                let g = gap.min(12.);
                let (a, b) = (l.page_rect(0, 2.), l.page_rect(1, 2.));
                assert_eq!((a.y, b.y), (200., 0.));
                let (left, right) = if l.rtl() { (b, a) } else { (a, b) };
                assert_eq!(left.x + left.width + g, right.x);
                assert_eq!(l.row_bounds(0, 2.).width, 2800. + g);
                assert_eq!(l.fit_zoom(1, 2800. + g, 800., true), 2.);
                assert_eq!(l.fit_zoom(0, 2800. + g, 800., false), 1.);
                assert_eq!(l.visible(1600. + gap, 1600., 2.), 2..4);
                assert_eq!(l.visible(1600., gap, 2.), 2..2);
                assert_eq!(l.spread_range(4), 4..5);
                assert_eq!(l.page_rect(4, 2.).x, 800. + g / 2.);
                assert_eq!(l.bounds(2.).height, 4800. + 2. * gap);
                for i in 0..5 {
                    let mut v = ViewportState::default();
                    let p = l.page_rect(i, 1.);
                    v.scroll_x = p.x;
                    v.scroll_y = p.y;
                    for z in [0.1, 64., 1.33, 1.] {
                        v.zoom_at(&l, (51., 70.), z);
                        let r = l.page_rect(i, z);
                        assert!((v.scroll_x + 51. - r.x - 51. * z).abs() < 1e-7);
                        assert!((v.scroll_y + 70. - r.y - 70. * z).abs() < 1e-7);
                    }
                }
            }
        }
        l.arrange(PageLayoutMode::Single, SpreadOrder::RightToLeft);
        assert_eq!(l.row_count(), 5);
        assert_eq!(l.page_rect(1, 1.).y, 618.);
    }

    #[test]
    fn wheel_contract() {
        let l = ContinuousLayout::new(&[PAGE], 0.);
        let mut v = ViewportState::default();
        for swap in [false, true] {
            let z = v.zoom();
            v.wheel(&l, (0., 0.), (0., 360.), !swap, false, swap);
            assert_eq!(v.zoom(), z * 2.);
            v.wheel(&l, (0., 0.), (0., -50.), swap, false, swap);
            assert_eq!(v.scroll_y, 50.);
            v.scroll_y = 0.;
        }
        v.wheel(&l, (0., 0.), (0., -10.), false, true, false);
        assert_eq!(v.scroll_x, 10.);
    }

    #[test]
    fn wheel_steps_follow_rows_and_clamp_at_the_ends() {
        let mut l = ContinuousLayout::new(&[PAGE; 6], 0.);
        assert_eq!(l.offset_spread(1, 3), Some(4));
        assert_eq!(l.offset_spread(0, -1), None);
        l.arrange(PageLayoutMode::Double, SpreadOrder::RightToLeft);
        assert_eq!(l.offset_spread(3, 1), Some(4));
        assert_eq!(l.offset_spread(3, -1), Some(0));
        assert_eq!(l.offset_spread(5, 1), None);
        l.set_cover_page(true);
        assert_eq!(l.offset_spread(0, 2), Some(3));
        assert_eq!(l.offset_spread(2, 10), Some(5));
        assert_eq!(l.offset_spread(5, -1), Some(3));
        assert_eq!(l.offset_spread(4, -10), Some(0));
    }

    #[test]
    fn double_cover_page_layout_and_anchors() {
        let mut l = ContinuousLayout::new(&[PAGE; 5], 12.);
        l.arrange(PageLayoutMode::Double, SpreadOrder::LeftToRight);
        l.set_cover_page(true);
        assert_eq!(l.row_count(), 3);
        assert_eq!(l.spread_range(0), 0..1);
        assert_eq!(l.spread_range(1), 1..3);
        assert_eq!(l.spread_range(2), 1..3);
        assert_eq!(l.spread_range(3), 3..5);
        assert_eq!(l.visible(0., 800., 1.), 0..1);
        assert_eq!(l.visible(812., 800., 1.), 1..3);
        assert_eq!(l.visible(0., 1620., 1.), 0..3);
        for order in [SpreadOrder::LeftToRight, SpreadOrder::RightToLeft] {
            l.arrange(PageLayoutMode::Double, order);
            let (p1, p2) = (l.page_rect(1, 2.), l.page_rect(2, 2.));
            let (left, right) = if l.rtl() { (p2, p1) } else { (p1, p2) };
            assert_eq!(left.x + left.width + 12., right.x);
            for i in 0..5 {
                let mut v = ViewportState::default();
                let r0 = l.page_rect(i, 1.);
                v.scroll_x = r0.x;
                v.scroll_y = r0.y;
                for z in [0.25, 4., 1.] {
                    v.zoom_at(&l, (40., 60.), z);
                    let r = l.page_rect(i, z);
                    assert!((v.scroll_x + 40. - r.x - 40. * z).abs() < 1e-7);
                    assert!((v.scroll_y + 60. - r.y - 60. * z).abs() < 1e-7);
                }
            }
        }
        assert_eq!(l.fit_zoom(0, -10., -10., false), 1.);
    }
}
