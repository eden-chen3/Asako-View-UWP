//! 先测量、断行和确定自适应比例，再一次性输出文字与装饰线。量宽和嵌入使用同一字形，
//! 分 run 换字体不丢字符间距，也不把整行烘焙为位图。
use super::*;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq)]
struct Style<'a> {
    size: f32,
    latin: &'a str,
    east: &'a str,
    bold: bool,
    italic: bool,
    under: bool,
    strike: bool,
    color: u32,
}
impl<'a> Style<'a> {
    fn new(size: f32, color: u32, bold: bool) -> Self {
        Self {
            size,
            color,
            bold,
            latin: "",
            east: "",
            italic: false,
            under: false,
            strike: false,
        }
    }
    fn apply(&mut self, n: N<'a>, t: &Theme) {
        self.size = (n.num("sz", self.size * 100.) / 100.).clamp(1., 600.);
        self.bold = n.flag("b", self.bold);
        self.italic = n.flag("i", self.italic);
        if n.has_attribute("u") {
            self.under = n.attr("u") != "none"
        }
        if n.has_attribute("strike") {
            self.strike = n.attr("strike") != "noStrike"
        }
        if let Some(s) = n.child("solidFill") {
            self.color = t.color(s, self.color)
        }
        if let Some(f) = n.child("latin") {
            self.latin = f.attr("typeface")
        }
        if let Some(f) = n.child("ea") {
            self.east = f.attr("typeface")
        }
    }
}
#[derive(Clone, Copy)]
struct Letter<'a> {
    ch: char,
    g: Glyph,
    s: Style<'a>,
}
impl Letter<'_> {
    fn width(&self) -> f32 {
        self.g.advance * self.s.size
    }
}
#[derive(Default)]
struct Para<'a> {
    letters: Vec<Letter<'a>>,
    align: &'a str,
    left: f32,
    right: f32,
    indent: f32,
    before: f32,
    after: f32,
    spacing: f32,
    exact: f32,
    size: f32,
}
fn append<'a>(p: &mut Para<'a>, s: Style<'a>, text: &str, pdf: &mut Pdf) -> Result<()> {
    for ch in text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
    {
        ensure!(p.letters.len() < 50000, Issue::Limit);
        let family = if ch as u32 >= 0x2e80 { s.east } else { s.latin };
        let g = pdf.glyph(if ch.is_control() { ' ' } else { ch }, family, s.bold)?;
        p.letters.push(Letter { ch, g, s });
    }
    Ok(())
}
fn paint_line(c: &mut Canvas, line: &[Letter], mut x: f32, y: f32, scale: f32) {
    let mut start = 0;
    while start < line.len() {
        let Letter { s, g, .. } = line[start];
        let mut end = start;
        let mut text = String::new();
        let mut w = 0.;
        while let Some(l) = line.get(end) {
            if l.s != s || l.g.font != g.font {
                break;
            }
            if l.g.missing {
                c.warn(Warning::Glyph)
            }
            write!(text, "{:04X}", l.g.cid).unwrap();
            w += l.width() * scale;
            end += 1;
        }
        let size = s.size * scale;
        op!(
            c.ops,
            "{} rg BT /F{} {size:.4} Tf 1 0 {} -1 {x:.4} {y:.4} Tm <{text}> Tj ET",
            rgb(s.color),
            g.font,
            if s.italic { -0.21 } else { 0. }
        );
        for (draw, dy) in [(s.under, 0.095), (s.strike, -0.31)] {
            if draw {
                op!(
                    c.ops,
                    "{} f",
                    Rect::new(x, y + dy * size, w, size / 19.).path()
                )
            }
        }
        x += w;
        start = end;
    }
}
fn layout(c: &mut Canvas, paras: &[Para], r: Rect, anchor: &str, wrap: bool) {
    if r.w <= 0. || r.h <= 0. {
        return;
    }
    let mut lines = Vec::new();
    let mut y = 0f32;
    let mut widest = r.w;
    for (idx, p) in paras.iter().enumerate() {
        if idx > 0 {
            y += p.before
        }
        let mut i = 0;
        loop {
            let left = (p.left + if i == 0 { p.indent } else { 0. }).max(0.);
            let available = (r.w - left - p.right).max(1.);
            let mut end = i;
            let mut width = 0.;
            let mut last_break = None;
            while let Some(l) = p.letters.get(end) {
                if l.ch == '\n' {
                    break;
                }
                if wrap && end > i && width + l.width() > available {
                    // 句末标点跟随上一个字，不能单独出现在下一行。
                    if "，。！？、；：）】》”’.,;:!?)]".contains(l.ch) {
                        end += 1;
                        break;
                    }
                    // 长单词比框略宽时整体缩小，避免把标题最后一个字母孤零零移到下一行。
                    if last_break.is_none()
                        && l.ch.is_ascii_alphanumeric()
                        && p.letters[i].ch.is_ascii_alphanumeric()
                    {
                        while end < p.letters.len() && p.letters[end].ch.is_ascii_alphanumeric() {
                            end += 1
                        }
                        break;
                    }
                    if let Some(at) = last_break
                        && l.ch.is_ascii_alphanumeric()
                    {
                        end = at
                    }
                    break;
                }
                width += l.width();
                end += 1;
                if l.ch.is_whitespace() || !l.ch.is_ascii() || l.ch == '-' {
                    last_break = Some(end)
                }
            }
            let slice = &p.letters[i..end];
            let width = slice.iter().map(Letter::width).sum::<f32>();
            let height = if slice.is_empty() {
                p.size
            } else {
                slice.iter().map(|l| l.s.size).fold(0., f32::max)
            };
            let step = if p.exact > 0. {
                p.exact
            } else {
                height * 1.18 * p.spacing
            };
            widest = widest.max(width + left + p.right);
            lines.push((slice, p.align, left, p.right, width, y + height * 0.94));
            y += step;
            if end == p.letters.len() {
                break;
            }
            i = end + usize::from(p.letters[end].ch == '\n');
        }
        if idx + 1 < paras.len() {
            y += p.after
        }
    }
    let scale = (r.w / widest).min(r.h / y.max(1.)).min(1.);
    let top = r.y
        + match anchor {
            "ctr" => (r.h - y * scale) / 2.,
            "b" => r.h - y * scale,
            _ => 0.,
        };
    for (slice, align, left, right, w, base) in lines {
        let free = r.w - (left + w + right) * scale;
        let x = r.x
            + left * scale
            + match align {
                "ctr" => free / 2.,
                "r" => free,
                _ => 0.,
            };
        paint_line(c, slice, x, top + base * scale, scale)
    }
}
pub(super) fn plain(
    c: &mut Canvas,
    pdf: &mut Pdf,
    r: Rect,
    text: &str,
    style: (f32, u32, bool),
) -> Result<()> {
    let (size, col, b) = style;
    let mut p = Para {
        spacing: 1.15,
        size,
        ..Default::default()
    };
    append(&mut p, Style::new(size, col, b), text, pdf)?;
    layout(c, &[p], r, "t", true);
    Ok(())
}
fn spacing(n: N, size: f32) -> f32 {
    if let Some(pts) = n.child("spcPts") {
        pts.num("val", 0.) / 100.
    } else {
        n.child("spcPct")
            .map_or(0., |s| s.num("val", 0.) * size / 100000.)
    }
    .clamp(0., 500.)
}
pub(super) struct TextBox<'a> {
    pub body: N<'a>,
    pub parents: Vec<N<'a>>,
    pub defaults: Vec<N<'a>>,
    pub title: bool,
    pub cell: Option<N<'a>>,
    pub color: u32,
}
impl TextBox<'_> {
    pub fn draw(&self, c: &mut Canvas, pdf: &mut Pdf, t: &Theme, mut r: Rect) -> Result<()> {
        let mut anchor = "t";
        let mut wrap = true;
        let mut pad = [7.2, 3.6, 7.2, 3.6];
        let mut font_scale = 1.;
        let inherited = self
            .parents
            .iter()
            .filter_map(|n| n.child("txBody"))
            .chain([self.body])
            .collect::<Vec<_>>();
        for body in inherited
            .iter()
            .filter_map(|b| b.child("bodyPr"))
            .chain(self.cell)
        {
            if body.has_attribute("anchor") {
                anchor = body.attr("anchor")
            }
            if body.has_attribute("wrap") {
                wrap = body.attr("wrap") != "none"
            }
            if let Some(fit) = body.child("normAutofit") {
                font_scale = fit.num("fontScale", 100000.).clamp(1000., 100000.) / 100000.
            }
            for (i, k) in [
                "lIns", "tIns", "rIns", "bIns", "marL", "marT", "marR", "marB",
            ]
            .iter()
            .enumerate()
            {
                if body.has_attribute(*k) {
                    pad[i % 4] = body.pt(k)
                }
            }
        }
        r.x += pad[0];
        r.y += pad[1];
        r.w -= pad[0] + pad[2];
        r.h -= pad[1] + pad[3];
        let mut paras = Vec::new();
        let mut numbering = [0usize; 9];
        let mut count = 0;
        for p in self.body.children().filter(|n| n.tag() == "p") {
            let props = p.child("pPr");
            let lvl = props.map_or(0, |n| n.num("lvl", 0.) as usize).min(8);
            let key = format!("lvl{}pPr", lvl + 1);
            let mut para = Para {
                spacing: 1.,
                ..Default::default()
            };
            let mut s = Style::new(
                if self.title {
                    30.
                } else if self.cell.is_some() {
                    14.
                } else {
                    18.
                },
                self.color,
                false,
            );
            let mut bullet = None;
            let mut before = None;
            let mut after = None;
            for pr in self
                .defaults
                .iter()
                .copied()
                .chain(inherited.iter().filter_map(|b| b.child("lstStyle")))
                .flat_map(|l| [l.child("defPPr"), l.child(&key)])
                .flatten()
                .chain(props)
            {
                if pr.has_attribute("algn") {
                    para.align = pr.attr("algn")
                }
                if pr.has_attribute("marL") {
                    para.left = pr.pt("marL")
                }
                if pr.has_attribute("marR") {
                    para.right = pr.pt("marR")
                }
                if pr.has_attribute("indent") {
                    para.indent = pr.pt("indent")
                }
                if let Some(n) = pr.child("lnSpc") {
                    para.spacing = n
                        .child("spcPct")
                        .map_or(1., |s| (s.num("val", 100000.) / 100000.).clamp(0.4, 6.));
                    para.exact = n.child("spcPts").map_or(0., |s| s.num("val", 0.) / 100.);
                }
                before = pr.child("spcBef").or(before);
                after = pr.child("spcAft").or(after);
                bullet = pr
                    .children()
                    .find(|n| matches!(n.tag(), "buNone" | "buChar" | "buAutoNum" | "buBlip"))
                    .or(bullet);
                if let Some(n) = pr.child("defRPr") {
                    s.apply(n, t)
                }
            }
            para.size = s.size * font_scale;
            para.before = before.map_or(0., |n| spacing(n, para.size));
            para.after = after.map_or(0., |n| spacing(n, para.size));
            if let Some(b) = bullet
                && b.tag() != "buNone"
                && p.find_tag("t").is_some()
            {
                let text = if b.tag() == "buAutoNum" {
                    numbering[lvl + 1..].fill(0);
                    if numbering[lvl] == 0 {
                        numbering[lvl] = b.num("startAt", 1.) as usize
                    } else {
                        numbering[lvl] += 1
                    }
                    format!("{}. ", numbering[lvl])
                } else {
                    let ch = b
                        .attr("char")
                        .chars()
                        .next()
                        .filter(|ch| (*ch as u32) < 0xe000)
                        .unwrap_or('•');
                    format!("{ch} ")
                };
                let mut style = s;
                style.size = para.size;
                append(&mut para, style, &text, pdf)?;
            } else {
                numbering[lvl] = 0
            }
            for run in p
                .children()
                .filter(|n| matches!(n.tag(), "r" | "fld" | "br"))
            {
                let mut style = s;
                if let Some(pr) = run.child("rPr") {
                    style.apply(pr, t)
                }
                style.size *= font_scale;
                let font = |name: &str, east: bool| {
                    let group = if name.starts_with("+mj") || name.is_empty() && self.title {
                        "majorFont"
                    } else {
                        "minorFont"
                    };
                    t.root
                        .and_then(|root| root.find_tag(group))
                        .and_then(|f| {
                            if east {
                                f.children().find(|n| n.attr("script") == "Hans")
                            } else {
                                f.child("latin")
                            }
                        })
                        .map_or("", |n| n.attr("typeface"))
                };
                if style.latin.is_empty() || style.latin.starts_with('+') {
                    style.latin = font(style.latin, false)
                }
                if style.east.is_empty() || style.east.starts_with('+') {
                    style.east = font(style.east, true)
                }
                let text = if run.tag() == "br" {
                    "\n"
                } else {
                    run.child("t").and_then(|n| n.text()).unwrap_or("")
                };
                count += text.len();
                ensure!(count < 250000, Issue::Limit);
                append(&mut para, style, text, pdf)?;
            }
            paras.push(para);
        }
        layout(c, &paras, r, anchor, wrap);
        Ok(())
    }
}
