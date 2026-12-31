use super::*;
use std::fmt::Write;

#[derive(Clone, Copy, Default)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn local(w: f32, h: f32) -> Self {
        Self::new(0., 0., w, h)
    }
    pub fn path(self) -> String {
        format!("{:.4} {:.4} {:.4} {:.4} re", self.x, self.y, self.w, self.h)
    }
    // 每层在自身局部坐标原点绘制。PDF 矩阵栈负责叠加，不能把旋转后的组压成外接矩形。
    pub fn enter(self, c: &mut Canvas, xf: Option<N>, group: bool) {
        let Self { x, y, w, h } = self;
        op!(c.ops, "q");
        let angle = xf.map_or(0., |n| n.num("rot", 0.) / 60000.).to_radians();
        let (s, t) = angle.sin_cos();
        let flip = |k| {
            if xf.is_some_and(|n| n.flag(k, false)) {
                -1.
            } else {
                1.
            }
        };
        let (a, b, d, e) = (
            t * flip("flipH"),
            s * flip("flipH"),
            -s * flip("flipV"),
            t * flip("flipV"),
        );
        c.matrix([
            a,
            b,
            d,
            e,
            x + (w - a * w - d * h) / 2.,
            y + (h - b * w - e * h) / 2.,
        ]);
        if group
            && let Some(xf) = xf
            && let Some(ext) = xf.child("chExt")
        {
            let off = xf.child("chOff");
            let scale = |l: f32, v: f32| {
                if v > 0. {
                    (l / v).clamp(0.0001, 10000.)
                } else {
                    1.
                }
            };
            let (sx, sy) = (scale(w, ext.pt("cx")), scale(h, ext.pt("cy")));
            c.matrix([
                sx,
                0.,
                0.,
                sy,
                -sx * off.map_or(0., |n| n.pt("x")),
                -sy * off.map_or(0., |n| n.pt("y")),
            ]);
        }
    }
}
pub(super) fn rgb(col: u32) -> String {
    format!(
        "{:.4} {:.4} {:.4}",
        ((col >> 16) & 255) as f32 / 255.,
        ((col >> 8) & 255) as f32 / 255.,
        (col & 255) as f32 / 255.
    )
}
#[derive(Default)]
pub(super) struct Theme<'a> {
    pub root: Option<N<'a>>,
    pub map: Option<N<'a>>,
    pub colors: HashMap<&'a str, u32>,
}
impl<'a> Theme<'a> {
    pub fn new(root: Option<N<'a>>, map: Option<N<'a>>) -> Self {
        let mut t = Self {
            root,
            map,
            ..Default::default()
        };
        if let Some(s) = root.and_then(|n| n.find_tag("clrScheme")) {
            for n in s.children().filter(N::is_element) {
                let col = t.color(n, 0);
                t.colors.insert(n.tag(), col);
            }
        }
        t
    }
    pub fn scheme(&self, key: &str, fallback: u32) -> u32 {
        let mapped = self.map.map_or("", |m| m.attr(key));
        let name = if mapped.is_empty() {
            match key {
                "bg1" => "lt1",
                "bg2" => "lt2",
                "tx1" => "dk1",
                "tx2" => "dk2",
                _ => key,
            }
        } else {
            mapped
        };
        self.colors.get(name).copied().unwrap_or(match name {
            "lt1" => 0xffffff,
            "dk1" => 0,
            "accent1" => 0x4472c4,
            _ => fallback,
        })
    }
    pub fn color(&self, n: N, fallback: u32) -> u32 {
        let Some(col) = n.children().find(|n| n.tag().ends_with("Clr")) else {
            return fallback;
        };
        let v = col.attr("val");
        let color = match col.tag() {
            "schemeClr" => self.scheme(v, fallback),
            "sysClr" => u32::from_str_radix(col.attr("lastClr"), 16).unwrap_or(fallback),
            "prstClr" => match v {
                "white" => 0xffffff,
                "black" => 0,
                "blue" => 255,
                "red" => 0xff0000,
                "green" => 0x008000,
                _ => fallback,
            },
            _ => u32::from_str_radix(v, 16).unwrap_or(fallback),
        };
        let mut channels = [(color >> 16) & 255, (color >> 8) & 255, color & 255].map(|a| a as f32);
        for m in col.children() {
            let f = m.num("val", 100000.) / 100000.;
            for x in &mut channels {
                *x = match m.tag() {
                    "tint" => *x * f + 255. * (1. - f),
                    "lumMod" | "shade" => *x * f,
                    "lumOff" => *x + 255. * f,
                    _ => *x,
                }
            }
        }
        channels
            .into_iter()
            .fold(0, |v, x| (v << 8) | x.round().clamp(0., 255.) as u32)
    }
    pub fn style(&self, idx: usize, line: bool) -> Option<N<'a>> {
        let (key, start) = if line {
            ("lnStyleLst", 1)
        } else if idx > 1000 {
            ("bgFillStyleLst", 1001)
        } else {
            ("fillStyleLst", 1)
        };
        self.root?
            .find_tag(key)?
            .children()
            .filter(N::is_element)
            .nth(idx.checked_sub(start)?)
    }
}
pub(super) fn blit(c: &mut Canvas, id: usize, r: Rect, crop: Option<N>, clip: &str) {
    let cut = |k| crop.map_or(0., |n| n.num(k, 0.) / 100000.);
    let (l, t) = (cut("l"), cut("t"));
    let (w, h) = (
        r.w / (1. - l - cut("r")).max(0.001),
        r.h / (1. - t - cut("b")).max(0.001),
    );
    op!(c.ops, "q {clip} W n");
    c.matrix([w, 0., 0., -h, r.x - l * w, r.y + (1. - t) * h]);
    op!(c.ops, "/I{id} Do Q")
}
pub(super) fn placeholder(c: &mut Canvas, r: Rect, why: Warning) {
    c.warn(why);
    let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
    let d = 14f32.min(r.h / 6.).min(r.w / 6.);
    op!(
        c.ops,
        "q 0.96 0.97 0.98 rg 0.57 0.64 0.72 RG 0.9 w {} B {} {} {} {} re S {} {} m {x} {} l {} {} l S Q",
        r.path(),
        x - d,
        y - d * 0.75,
        2. * d,
        1.5 * d,
        x - d,
        y + d * 0.6,
        y - d * 0.3,
        x + d,
        y + d * 0.6
    );
}
pub(super) fn gradient(n: N, t: &Theme, col: u32, r: Rect) -> Option<String> {
    let mut stops: Vec<_> = n
        .child("gsLst")?
        .children()
        .filter(|n| n.tag() == "gs")
        .take(32)
        .map(|s| (s.num("pos", 0.).clamp(0., 100000.) as u32, t.color(s, col)))
        .collect();
    stops.sort_by_key(|s| s.0);
    stops.dedup_by_key(|s| s.0);
    if stops.len() < 2 {
        return None;
    }
    let mut funcs = String::new();
    let mut bounds = String::new();
    for (i, ab) in stops.windows(2).enumerate() {
        write!(
            funcs,
            "<< /FunctionType 2 /Domain [0 1] /C0 [{}] /C1 [{}] /N 1 >> ",
            rgb(ab[0].1),
            rgb(ab[1].1)
        )
        .ok()?;
        if i != 0 {
            write!(bounds, "{:.6} ", ab[0].0 as f32 / 100000.).ok()?
        }
    }
    let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
    let axis = if n.child("path").is_some() {
        format!("3 /Coords [{x} {y} 0 {x} {y} {}]", r.w.hypot(r.h) / 2.)
    } else {
        let a = n
            .child("lin")
            .map_or(0., |l| l.num("ang", 0.) / 60000.)
            .to_radians();
        let (s, k) = a.sin_cos();
        let d = (r.w * k.abs() + r.h * s.abs()) / 2.;
        format!(
            "2 /Coords [{:.5} {:.5} {:.5} {:.5}]",
            x - k * d,
            y - s * d,
            x + k * d,
            y + s * d
        )
    };
    Some(format!(
        "<< /ShadingType {axis} /ColorSpace /DeviceRGB /Extend [true true] /Function << /FunctionType 3 /Domain [0 1] /Functions [{funcs}] /Bounds [{bounds}] /Encode [{}] >> >>",
        "0 1 ".repeat(stops.len() - 1)
    ))
}

pub(super) fn geometry(pr: Option<N>, w: f32, h: f32, line: bool) -> String {
    if let Some(paths) = pr
        .and_then(|p| p.child("custGeom"))
        .and_then(|g| g.child("pathLst"))
    {
        let mut d = String::new();
        for path in paths.children().filter(|n| n.tag() == "path") {
            let (pw, ph) = (
                path.num("w", w * 12700.).max(1.),
                path.num("h", h * 12700.).max(1.),
            );
            let mut last = (0., 0.);
            for cmd in path.children() {
                let mut points = cmd.children().filter(|n| n.tag() == "pt").map(|n| {
                    let val = |k, dim: f32, max: f32| match n.attr(k) {
                        "r" | "b" | "h" | "w" => dim,
                        "hc" | "vc" | "wd2" | "hd2" => dim / 2.,
                        _ => n.num(k, 0.) * dim / max,
                    };
                    (val("x", w, pw), val("y", h, ph))
                });
                match (cmd.tag(), points.next(), points.next(), points.next()) {
                    ("moveTo" | "lnTo", Some((x, y)), _, _) => {
                        op!(
                            d,
                            "{x} {y} {}",
                            if cmd.tag() == "moveTo" { "m" } else { "l" }
                        );
                        last = (x, y)
                    }
                    ("cubicBezTo", Some((a, b)), Some((u, v)), Some((x, y))) => {
                        op!(d, "{a} {b} {u} {v} {x} {y} c");
                        last = (x, y)
                    }
                    ("quadBezTo", Some((a, b)), Some((x, y)), _) => {
                        op!(
                            d,
                            "{} {} {} {} {x} {y} c",
                            (last.0 + 2. * a) / 3.,
                            (last.1 + 2. * b) / 3.,
                            (x + 2. * a) / 3.,
                            (y + 2. * b) / 3.
                        );
                        last = (x, y)
                    }
                    ("close", ..) => d.push_str("h "),
                    _ => {}
                }
            }
        }
        if d.contains(" m") {
            return d;
        }
    }
    let preset = pr
        .and_then(|p| p.child("prstGeom"))
        .map_or("", |g| g.attr("prst"));
    if line || matches!(preset, "line" | "straightConnector1") {
        return format!("0 0 m {w} {h} l");
    }
    let pts: &[(f32, f32)] = match preset {
        "triangle" => &[(0.5, 0.), (1., 1.), (0., 1.)],
        "rtTriangle" => &[(0., 0.), (1., 1.), (0., 1.)],
        "diamond" => &[(0.5, 0.), (1., 0.5), (0.5, 1.), (0., 0.5)],
        "hexagon" => &[
            (0.25, 0.),
            (0.75, 0.),
            (1., 0.5),
            (0.75, 1.),
            (0.25, 1.),
            (0., 0.5),
        ],
        "chevron" => &[
            (0., 0.),
            (0.75, 0.),
            (1., 0.5),
            (0.75, 1.),
            (0., 1.),
            (0.25, 0.5),
        ],
        "rightArrow" | "leftArrow" | "upArrow" | "downArrow" => &[
            (0., 0.25),
            (0.65, 0.25),
            (0.65, 0.),
            (1., 0.5),
            (0.65, 1.),
            (0.65, 0.75),
            (0., 0.75),
        ],
        "ellipse" | "roundRect" => {
            let rad = w.min(h) / 6.;
            let (a, b) = if preset == "ellipse" {
                (w / 2., h / 2.)
            } else {
                (rad, rad)
            };
            let (x, y) = (w - a, h - b);
            let (k, l) = (a * 0.447715, b * 0.447715);
            return format!(
                "{a} 0 m {x} 0 l {} 0 {w} {l} {w} {b} c {w} {y} l {w} {} {} {h} {x} {h} c {a} {h} l {k} {h} 0 {} 0 {y} c 0 {b} l 0 {l} {k} 0 {a} 0 c h",
                w - k,
                h - l,
                w - k,
                h - l
            );
        }
        _ => return Rect::local(w, h).path(),
    };
    let mut path = String::new();
    for (i, &(u, v)) in pts.iter().enumerate() {
        let (u, v) = match preset {
            "leftArrow" => (1. - u, v),
            "upArrow" => (v, 1. - u),
            "downArrow" => (v, u),
            _ => (u, v),
        };
        op!(
            path,
            "{} {} {}",
            u * w,
            v * h,
            if i == 0 { "m" } else { "l" }
        );
    }
    path.push('h');
    path
}

pub(super) fn stroke(c: &mut Canvas, ln: Option<N>, color: u32, d: &str, r: Rect) {
    let width = ln.map_or(1., |n| n.pt("w").max(0.6));
    let dash = if ln
        .and_then(|l| l.child("prstDash"))
        .is_some_and(|n| n.attr("val") != "solid")
    {
        "[4 3] 0 d"
    } else {
        ""
    };
    op!(c.ops, "q {} RG {width} w {dash} {d} S", rgb(color));
    for (name, x, y, dir) in [("headEnd", 0., 0., 1.), ("tailEnd", r.w, r.h, -1.)] {
        if ln
            .and_then(|l| l.child(name))
            .is_some_and(|e| !matches!(e.attr("type"), "" | "none"))
        {
            let a = r.h.atan2(r.w);
            let (v, u) = a.sin_cos();
            let len = dir * (width * 4.).max(6.);
            let (dx, dy) = (u * len, v * len);
            op!(
                c.ops,
                "{} rg {x} {y} m {} {} l {} {} l h f",
                rgb(color),
                x + dx + dy / 2.,
                y + dy - dx / 2.,
                x + dx - dy / 2.,
                y + dy + dx / 2.
            );
        }
    }
    op!(c.ops, "Q")
}
