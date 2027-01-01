//! 三个坐标系均以像素边界为原点：原图 → 翻转/旋转后的展开画布 → 裁切输出。
//! 像素中心为 (i+0.5,j+0.5)。鼠标、文字和导出都用同一个逆矩阵，避免半像素漂移。
use super::Dimensions;
use anyhow::{Result, ensure};

pub type Point = (f64, f64);

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
pub type CropRect = Rect;

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn between((x, y): Point, (u, v): Point) -> Self {
        Self::new(x.min(u), y.min(v), (x - u).abs(), (y - v).abs())
    }
    pub fn canvas((w, h): Dimensions) -> Self {
        Self::new(0., 0., w as f64, h as f64)
    }
    pub fn valid(self) -> bool {
        self.w > 0. && self.h > 0. && self.right().is_finite() && self.bottom().is_finite()
    }
    pub fn right(self) -> f64 {
        self.x + self.w
    }
    pub fn bottom(self) -> f64 {
        self.y + self.h
    }
    pub fn center(self) -> Point {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
    pub fn corners(self) -> [Point; 4] {
        [
            (self.x, self.y),
            (self.right(), self.y),
            (self.right(), self.bottom()),
            (self.x, self.bottom()),
        ]
    }
    pub fn expand(self, v: f64) -> Self {
        Self::new(self.x - v, self.y - v, self.w + 2. * v, self.h + 2. * v)
    }
    pub fn translate(self, x: f64, y: f64) -> Self {
        Self::new(self.x + x, self.y + y, self.w, self.h)
    }
    pub(crate) fn contains(self, (x, y): Point) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub(crate) fn union(self, b: Self) -> Self {
        Self::between(
            (self.x.min(b.x), self.y.min(b.y)),
            (self.right().max(b.right()), self.bottom().max(b.bottom())),
        )
    }
    pub fn intersect(self, b: Self) -> Option<Self> {
        let (x, y) = (self.x.max(b.x), self.y.max(b.y));
        let r = Self::new(
            x,
            y,
            self.right().min(b.right()) - x,
            self.bottom().min(b.bottom()) - y,
        );
        r.valid().then_some(r)
    }
    /// 顺时针排列，和 Handle 的判别值一致。
    pub fn handles(self) -> [Point; 8] {
        let (x, y) = self.center();
        let [a, b, c, d] = self.corners();
        [a, (x, a.1), b, (b.0, y), c, (x, c.1), d, (a.0, y)]
    }
    pub fn thirds(self) -> [[Point; 2]; 4] {
        std::array::from_fn(|i| {
            let f = (1 + i % 2) as f64 / 3.;
            let (x, y) = (self.x + f * self.w, self.y + f * self.h);
            if i < 2 {
                [(x, self.y), (x, self.bottom())]
            } else {
                [(self.x, y), (self.right(), y)]
            }
        })
    }
    pub fn fit(self, ratio: f64) -> Self {
        let (x, y) = self.center();
        let w = self.w.min(self.h * ratio);
        let h = w / ratio;
        Self::new(x - w / 2., y - h / 2., w, h)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum CropAspect {
    #[default]
    Free,
    Square,
    FourThree,
    ThreeTwo,
    SixteenNine,
    Custom(f64, f64),
}
impl CropAspect {
    pub fn ratio(self) -> Option<f64> {
        match self {
            Self::Free => None,
            Self::Square => Some(1.),
            Self::FourThree => Some(4. / 3.),
            Self::ThreeTwo => Some(1.5),
            Self::SixteenNine => Some(16. / 9.),
            Self::Custom(w, h) => Some(w / h),
        }
    }
}

/// 以按下鼠标时的框为基准；角点按锁定方向正交投影，边点则保持对边中点不动。
/// 越过锚点只会压到最小尺寸，不会突然交换左右手柄。
pub fn drag_handle(
    start: CropRect,
    handle: Handle,
    p: Point,
    aspect: CropAspect,
    shift: bool,
) -> CropRect {
    let i = handle as usize;
    let (x, y) = start.handles()[(i + 4) % 8];
    let (sx, sy) = [
        (-1., -1.),
        (0., -1.),
        (1., -1.),
        (1., 0.),
        (1., 1.),
        (0., 1.),
        (-1., 1.),
        (-1., 0.),
    ][i];
    let mut w = if sx == 0. {
        start.w
    } else {
        ((p.0 - x) * sx).max(1.)
    };
    let mut h = if sy == 0. {
        start.h
    } else {
        ((p.1 - y) * sy).max(1.)
    };
    if let Some(r) = aspect
        .ratio()
        .or_else(|| shift.then_some(start.w / start.h))
        .filter(|r| r.is_finite() && *r > 0.)
    {
        h = if sx == 0. {
            h
        } else if sy == 0. {
            w / r
        } else {
            (w * r + h) / (r * r + 1.)
        };
        h = h.max(1.).max(1. / r);
        w = r * h;
    }
    Rect::new(x + (sx - 1.) * w / 2., y + (sy - 1.) * h / 2., w, h)
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum CanvasFill {
    #[default]
    Transparent,
    White,
    Black,
    Custom([u8; 4]),
}
impl CanvasFill {
    pub fn color(self) -> [u8; 4] {
        match self {
            Self::Transparent => [0; 4],
            Self::White => [255; 4],
            Self::Black => [0, 0, 0, 255],
            Self::Custom(c) => c,
        }
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum Sampling {
    #[default]
    Bilinear,
    Bicubic,
}
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Composition {
    pub rotation_deg: f64,
    pub straighten_deg: f64,
    pub flip_horizontal: bool,
    pub flip_vertical: bool,
    /// 始终相对展开画布；取消或重新进入裁剪时，清空 crop 并暂关 auto_inscribe 即可。
    pub crop: Option<CropRect>,
    pub aspect: CropAspect,
    pub auto_inscribe: bool,
    pub fill: CanvasFill,
    pub sampling: Sampling,
}

/// 行主序 2×3 矩阵，最后一行为隐含的 (0,0,1)。
#[derive(Clone, Copy, Debug)]
pub struct Affine(pub [[f64; 3]; 2]);
impl Affine {
    pub fn map(self, (x, y): Point) -> Point {
        let [[a, b, c], [d, e, f]] = self.0;
        (a * x + b * y + c, d * x + e * y + f)
    }
    pub fn inverse(self) -> Self {
        let [[a, b, c], [d, e, f]] = self.0;
        let det = a * e - b * d;
        Self([
            [e / det, -b / det, (b * f - c * e) / det],
            [-d / det, a / det, (c * d - a * f) / det],
        ])
    }
    pub fn bounds(self, r: Rect) -> Rect {
        let pts = r.corners().map(|p| self.map(p));
        let (mut l, mut t) = pts[0];
        let (mut u, mut v) = pts[0];
        for (x, y) in pts {
            l = l.min(x);
            t = t.min(y);
            u = u.max(x);
            v = v.max(y);
        }
        Rect::new(l, t, u - l, v - t)
    }
    pub fn viewport(mut self, scale: f64, offset: Point) -> Self {
        for (row, delta) in self.0.iter_mut().zip([offset.0, offset.1]) {
            for item in &mut *row {
                *item *= scale;
            }
            row[2] += delta;
        }
        self
    }
}
#[derive(Clone, Copy, Debug)]
pub struct CanvasTransform {
    pub expanded: Affine,
    pub expanded_size: Dimensions,
    pub crop: CropRect,
    pub forward: Affine,
    pub inverse: Affine,
    pub output_size: Dimensions,
}

impl Composition {
    pub fn expanded(self, (w, h): Dimensions) -> Result<(Affine, Dimensions)> {
        ensure!(
            w > 0 && h > 0 && self.rotation_deg.is_finite() && self.straighten_deg.is_finite(),
            "无效的尺寸或旋转角度"
        );
        let deg = (self.rotation_deg.rem_euclid(360.) + self.straighten_deg.clamp(-45., 45.))
            .rem_euclid(360.);
        // 不让 sin(π) 的微小残差撑大一列，保证四个直角完全可逆。
        let (s, c) = if deg % 90. == 0. {
            [(0., 1.), (1., 0.), (0., -1.), (-1., 0.)][(deg / 90.) as usize % 4]
        } else {
            deg.to_radians().sin_cos()
        };
        let (w, h) = (w as f64, h as f64);
        let (u, v) = (
            (c.abs() * w + s.abs() * h).ceil(),
            (s.abs() * w + c.abs() * h).ceil(),
        );
        ensure!(
            u <= u32::MAX as f64 && v <= u32::MAX as f64,
            "旋转后尺寸过大"
        );
        let fx = if self.flip_horizontal { -1. } else { 1. };
        let fy = if self.flip_vertical { -1. } else { 1. };
        let (a, b, d, e) = (c * fx, -s * fy, s * fx, c * fy);
        Ok((
            Affine([
                [a, b, (u - a * w - b * h) / 2.],
                [d, e, (v - d * w - e * h) / 2.],
            ]),
            (u as u32, v as u32),
        ))
    }
    pub fn transform(self, size: Dimensions) -> Result<CanvasTransform> {
        let (expanded, expanded_size) = self.expanded(size)?;
        let mut crop = self.crop.unwrap_or(Rect::canvas(expanded_size));
        ensure!(crop.valid(), "裁剪框无效");
        let ratio = self.aspect.ratio();
        ensure!(
            ratio.is_none_or(|r| r > 0. && r.is_finite()),
            "裁剪比例无效"
        );
        if self.auto_inscribe {
            crop = inscribe(size, expanded, crop, ratio)?;
        } else if let Some(r) = ratio {
            crop = crop.fit(r);
        }
        ensure!(
            crop.valid() && crop.w <= u32::MAX as f64 && crop.h <= u32::MAX as f64,
            "构图尺寸无效"
        );
        let output_size = (
            (crop.w.round() as u32).max(1),
            (crop.h.round() as u32).max(1),
        );
        // 把精确裁框映射到整数输出，而不是先取整左上角，避免内切后露出一线黑边。
        let mut forward = expanded;
        for (row, start, len, n) in [
            (0, crop.x, crop.w, output_size.0),
            (1, crop.y, crop.h, output_size.1),
        ] {
            forward.0[row][2] -= start;
            for v in &mut forward.0[row] {
                *v *= f64::from(n) / len;
            }
        }
        let inverse = forward.inverse();
        ensure!(
            inverse.0.iter().flatten().all(|v| v.is_finite()),
            "裁剪变换无效"
        );
        Ok(CanvasTransform {
            expanded,
            expanded_size,
            crop,
            forward,
            inverse,
            output_size,
        })
    }
}

/// 偏心框中心逆投影到原图，离两对边的较小距离就是可用半径。
/// 对半宽 x、半高 y，四角都在图内等价于两条线性约束 ax+by≤d，再加原框上限。
/// 面积 xy 在每条直线的最大值只能取于端点或切点；枚举可避免 45° 附近的奇异公式。
pub fn inscribe(
    (w, h): Dimensions,
    m: Affine,
    frame: CropRect,
    ratio: Option<f64>,
) -> Result<CropRect> {
    let inv = m.inverse();
    let (cx, cy) = frame.center();
    let (u, v) = inv.map((cx, cy));
    let [[a, b, _], [c, d, _]] = inv.0;
    let lines = [
        (a.abs(), b.abs(), u.min(w as f64 - u)),
        (c.abs(), d.abs(), v.min(h as f64 - v)),
        (1., 0., frame.w / 2.),
        (0., 1., frame.h / 2.),
    ];
    ensure!(lines.iter().all(|&(_, _, k)| k > 0.), "裁剪中心在原图之外");
    let mut best = (0., 0.);
    let mut consider = |x: f64, y: f64| {
        if !(x > 0. && y > 0. && x.is_finite() && y.is_finite()) {
            return;
        }
        // 最后沿射线收紧，吸收交点除法误差，也适用于固定比例。
        let scale = lines
            .iter()
            .map(|&(a, b, k)| k / (a * x + b * y))
            .fold(f64::INFINITY, f64::min);
        let (x, y) = (x * scale, y * scale);
        if x * y > best.0 * best.1 {
            best = (x, y);
        }
    };
    if let Some(r) = ratio {
        consider(r, 1.);
    } else {
        for (i, &(a, b, k)) in lines.iter().enumerate() {
            if a * b > 0. {
                consider(k / (2. * a), k / (2. * b));
            }
            for &(c, d, l) in &lines[..i] {
                let det = a * d - b * c;
                if det.abs() > 1e-14 {
                    consider((k * d - b * l) / det, (a * l - k * c) / det);
                }
            }
        }
    }
    let (x, y) = best;
    ensure!(x > 0. && y > 0., "没有可内切区域");
    Ok(Rect::new(cx - x, cy - y, 2. * x, 2. * y))
}
