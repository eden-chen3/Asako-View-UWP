//! 用 usvg 的整行塑形结果生成字素盒与轮廓，而不是按字符累加估计宽度。
//! 数据库只缓存系统字体索引。文本内容经 XML 转义，字体名只进 fontdb 查询，不插入标记。
use super::{
    geometry::{Affine, Point, Rect},
    raster::{alpha, mul, over},
};
use anyhow::{Context, Result, ensure};
use image::{Rgba, RgbaImage};
use resvg::{
    tiny_skia,
    usvg::{
        self,
        fontdb::{self, Family, Query, Weight},
    },
};
use std::{
    ops::Range,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Alignment {
    #[default]
    Left,
    Center,
    Right,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TextObject {
    pub position: Point,
    pub wrap_width: Option<f64>,
    pub text: String,
    pub family: String,
    pub weight: u16,
    pub size_px: f32,
    pub line_height: f32,
    pub align: Alignment,
    pub color: [u8; 4],
    pub opacity: f32,
    /// 以文字框左上角为旋转中心，顺时针为正。
    pub rotation_deg: f64,
    pub flip_vertical: bool,
}
impl Default for TextObject {
    fn default() -> Self {
        Self {
            position: (0., 0.),
            wrap_width: None,
            text: String::new(),
            family: "Microsoft YaHei".into(),
            weight: 400,
            size_px: 32.,
            line_height: 1.25,
            align: Alignment::Left,
            color: [0, 0, 0, 255],
            opacity: 1.,
            rotation_deg: 0.,
            flip_vertical: false,
        }
    }
}

pub fn font_database() -> &'static Arc<fontdb::Database> {
    static DB: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
}

#[derive(Debug, Clone)]
pub struct Cluster {
    pub bytes: Range<usize>,
    /// 字素的排版盒（含空格和字距），坐标相对未旋转的文字框。
    pub rect: Rect,
    pub rtl: bool,
    pub font: fontdb::ID,
}
#[derive(Debug)]
pub struct TextLine {
    pub bytes: Range<usize>,
    pub baseline: f64,
    pub rect: Rect,
    pub clusters: Vec<Cluster>,
    tree: Option<usvg::Tree>,
}
#[derive(Debug)]
pub struct TextLayout {
    pub lines: Vec<TextLine>,
    pub bounds: Rect,
    /// 旋转之前的排版框（含字形探出部分）。命中时反投影到这里，
    /// 不能直接拿旋转后大外框的四个空角当作文字。
    pub(crate) local_bounds: Rect,
    pub local_to_doc: Affine,
    opacity: u8,
}

type Fonts = (usvg::Options<'static>, fontdb::ID);
fn options(style: &TextObject) -> Result<Fonts> {
    let db = font_database().clone();
    let weight = Weight(style.weight.clamp(100, 900));
    let query = |name: &str| {
        db.query(&Query {
            families: &[Family::Name(name)],
            weight,
            ..Default::default()
        })
    };
    let primary = query(&style.family)
        .or_else(|| {
            [
                "Microsoft YaHei",
                "Noto Sans CJK SC",
                "Arial",
                "DejaVu Sans",
            ]
            .into_iter()
            .find_map(query)
        })
        .or_else(|| db.faces().next().map(|f| f.id))
        .context("未找到可用的系统字体")?;
    let fallback: Vec<_> = [
        "Microsoft YaHei",
        "Noto Sans CJK SC",
        "Segoe UI Symbol",
        "Segoe UI Emoji",
        "DejaVu Sans",
    ]
    .iter()
    .filter_map(|s| query(s))
    .collect();
    let default_fallback = usvg::FontResolver::default_fallback_selector();
    let mut opts = usvg::Options {
        fontdb: db,
        ..Default::default()
    };
    opts.font_resolver.select_font = Box::new(move |_, _| Some(primary));
    opts.font_resolver.select_fallback = Box::new(move |ch, used, db| {
        use ab_glyph::{Font, FontRef};
        fallback
            .iter()
            .copied()
            .find(|id| {
                !used.contains(id)
                    && db
                        .with_face_data(*id, |data, index| {
                            FontRef::try_from_slice_and_index(data, index)
                                .is_ok_and(|f| f.glyph_id(ch).0 != 0)
                        })
                        .unwrap_or(false)
            })
            .or_else(|| default_fallback(ch, used, db))
    });
    Ok((opts, primary))
}

fn rtl(c: char) -> bool {
    matches!(c as u32,0x590..=0x8ff|0xfb1d..=0xfdff|0xfe70..=0xfeff|0x1e900..=0x1e95f)
}

fn shape(s: &str, base: usize, style: &TextObject, fonts: &Fonts) -> Result<TextLine> {
    let h = (style.size_px * style.line_height) as f64;
    let mut line = TextLine {
        bytes: base..base + s.len(),
        baseline: style.size_px as f64,
        rect: Rect::new(0., 0., 0., h),
        clusters: vec![],
        tree: None,
    };
    if s.is_empty() {
        return Ok(line);
    }
    // 制表符展开为四格；映射回用户原始字节，不让光标进入半个制表符。
    let mut expanded = String::new();
    let mut ranges = Vec::new();
    for (i, c) in s.char_indices() {
        let begin = expanded.len();
        if c == '\t' {
            expanded.push_str("    ")
        } else {
            expanded.push(c)
        }
        ranges.resize(expanded.len(), base + i..base + i + c.len_utf8());
        debug_assert!(expanded.len() > begin);
    }
    let blanks = expanded.chars().all(char::is_whitespace);
    // 纯空格没有轮廓，追加一个不绘制的测量字形，取它的原点作为行尾。
    // usvg 在回退字体覆盖整行时会直接替换整行。y=0 让塑形器从上段的
    // 水平终点开启新 chunk，只给缺字的连续区间找回退，不牺牲英文 kerning。
    let (opts, primary) = fonts;

    let escaped = opts
        .fontdb
        .with_face_data(*primary, |data, index| {
            use ab_glyph::{Font, FontRef};
            let font = FontRef::try_from_slice_and_index(data, index).ok();
            let mut out = String::new();
            let mut prev = None;
            for ch in expanded.chars() {
                let covered = if matches!(ch, '\u{200d}' | '\u{fe0f}' | '\u{fe0e}') {
                    prev.unwrap_or(true)
                } else {
                    font.as_ref().is_none_or(|f| f.glyph_id(ch).0 != 0)
                };
                if prev != Some(covered) {
                    if prev.is_some() {
                        out.push_str("</tspan>");
                    }
                    out.push_str(r#"<tspan y="0">"#);
                    prev = Some(covered);
                }
                match ch {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    _ => out.push(ch),
                }
            }
            if blanks {
                out.push('|');
            }
            out.push_str("</tspan>");
            out
        })
        .context("无法映射主字体")?;
    let [r, g, b, _] = style.color;
    let xml = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><text xml:space="preserve" font-size="{}" font-weight="{}" fill="#{r:02x}{g:02x}{b:02x}">{escaped}</text></svg>"##,
        style.size_px,
        style.weight.clamp(100, 900),
    );
    let tree = usvg::Tree::from_str(&xml, opts).context("文字排版失败")?;
    let text = tree
        .root()
        .children()
        .iter()
        .find_map(|node| {
            if let usvg::Node::Text(t) = node {
                Some(t)
            } else {
                None
            }
        })
        .context("无法取得字形")?;
    let box_ = text.bounding_box();
    line.baseline = -box_.y() as f64 + (h - box_.height() as f64) / 2.;
    line.rect.w = box_.right() as f64;
    let glyphs: Vec<_> = text
        .layouted()
        .iter()
        .flat_map(|span| &span.positioned_glyphs)
        .collect();
    let mut cursor = 0;
    let mut j = 0;
    while j < glyphs.len() {
        let g = glyphs[j];
        let x = g.transform().tx as f64;
        if blanks && g.text == "|" {
            line.rect.w = x;
            break;
        }
        if g.text.is_empty() {
            j += 1;
            continue;
        }
        // usvg 输出视觉顺序；右向左段需从逻辑末端还原范围，连字保留一个盒。
        let right_to_left = g.text.chars().next().is_some_and(rtl);
        let mut end = j + 1;
        if right_to_left {
            while end < glyphs.len() && glyphs[end].text.chars().next().is_none_or(rtl) {
                end += 1;
            }
        }
        let run_bytes: usize = glyphs[j..end].iter().map(|g| g.text.len()).sum();
        let mut offset = cursor + run_bytes;
        for k in j..end {
            let glyph = glyphs[k];
            if glyph.text.is_empty() {
                continue;
            }
            offset -= glyph.text.len();
            let last = offset + glyph.text.len() - 1;
            ensure!(last < ranges.len(), "字素映射超出文本");
            let bytes = ranges[offset].start..ranges[last].end;
            let left = glyph.transform().tx as f64;
            let right = glyphs[k + 1..]
                .iter()
                .find(|n| !n.text.is_empty())
                .map_or(line.rect.w, |n| n.transform().tx as f64);
            if let Some(prev) = line.clusters.last_mut().filter(|c| c.bytes == bytes) {
                prev.rect.w = right - prev.rect.x;
            } else {
                line.clusters.push(Cluster {
                    bytes,
                    rect: Rect::new(left, 0., (right - left).max(0.), h),
                    rtl: right_to_left,
                    font: glyph.font,
                });
            }
        }
        cursor += run_bytes;
        j = end;
    }
    if !blanks {
        line.tree = Some(tree);
    }
    Ok(line)
}

impl TextObject {
    // 排版、控制框与擦痕共用同一个局部坐标系，原点是旋转前的文字定位点。
    pub(crate) fn transform(&self) -> Affine {
        let (s, c) = self.rotation_deg.to_radians().sin_cos();
        let fy = if self.flip_vertical { -1. } else { 1. };
        Affine([[c, -s * fy, self.position.0], [s, c * fy, self.position.1]])
    }
}

impl TextLayout {
    /// 排版局部框含字形外溢，不含光栅抗锯齿留白。
    pub fn local_frame(&self) -> Rect {
        self.local_bounds
    }

    /// 局部左上、右上、右下、左下依次投影到原图；翻转不交换手柄身份。
    pub fn quad(&self) -> [Point; 4] {
        self.local_bounds
            .corners()
            .map(|p| self.local_to_doc.map(p))
    }

    /// 和 hit_test 一样接收原图坐标，反投影后判断是否落在局部框中。
    pub fn contains_local(&self, x: f64, y: f64) -> bool {
        self.local_bounds
            .contains(self.local_to_doc.inverse().map((x, y)))
    }

    pub fn new(style: &TextObject) -> Result<Self> {
        let h = (style.size_px * style.line_height) as f64;
        ensure!(
            style.size_px > 0.
                && h > 0.
                && h.is_finite()
                && style.rotation_deg.is_finite()
                && style.wrap_width.is_none_or(|w| w > 0. && w.is_finite()),
            "无效的字号、行距或段落宽度"
        );
        let opts = options(style)?;
        let mut lines = Vec::new();
        let mut base = 0;
        for raw in style.text.split('\n') {
            let paragraph = raw.strip_suffix('\r').unwrap_or(raw);
            let measured = shape(paragraph, base, style, &opts)?;
            if let Some(limit) = style.wrap_width.filter(|&limit| limit < measured.rect.w) {
                // 先测整段，按逻辑字素边界分行，再对每行单独塑形，不能切开连字或组合音标。
                let mut clusters = measured.clusters;
                clusters.sort_by_key(|c| c.bytes.start);
                let mut start = base;
                let mut width = 0.;
                for c in clusters {
                    if width + c.rect.w > limit && c.bytes.start > start {
                        lines.push(shape(
                            &paragraph[start - base..c.bytes.start - base],
                            start,
                            style,
                            &opts,
                        )?);
                        start = c.bytes.start;
                        width = 0.;
                    }
                    width += c.rect.w;
                }
                lines.push(shape(&paragraph[start - base..], start, style, &opts)?);
            } else {
                lines.push(measured);
            }
            base += raw.len() + 1;
        }
        let width = style
            .wrap_width
            .unwrap_or_else(|| lines.iter().map(|l| l.rect.w).fold(0., f64::max));
        let local_to_doc = style.transform();
        let mut x0 = 0f64;
        let mut y0 = 0f64;
        let mut x1 = width;
        let mut y1 = h * lines.len() as f64;
        for (i, line) in lines.iter_mut().enumerate() {
            let x = (width - line.rect.w)
                * match style.align {
                    Alignment::Left => 0.,
                    Alignment::Center => 0.5,
                    Alignment::Right => 1.,
                };
            let y = i as f64 * h;
            line.rect = line.rect.translate(x, y);
            line.baseline += y;
            for c in &mut line.clusters {
                c.rect = c.rect.translate(x, y);
            }
            if let Some(tree) = &line.tree {
                let r = tree.root().abs_stroke_bounding_box();
                x0 = x0.min(x + r.x() as f64);
                y0 = y0.min(line.baseline + r.y() as f64);
                x1 = x1.max(x + r.right() as f64);
                y1 = y1.max(line.baseline + r.bottom() as f64);
            }
        }
        let local_bounds = Rect::new(x0, y0, x1 - x0, y1 - y0);
        let bounds = local_to_doc.bounds(local_bounds).expand(1.);
        Ok(Self {
            lines,
            bounds,
            local_bounds,
            local_to_doc,
            opacity: mul(style.color[3], alpha(style.opacity)),
        })
    }
    /// 输入为原图坐标；即便文字已旋转，也返回原始字符串中的 UTF-8 字节边界。
    pub fn hit_test(&self, x: f64, y: f64) -> usize {
        let (x, y) = self.local_to_doc.inverse().map((x, y));
        let line = &self.lines[((y / self.lines[0].rect.h) as usize).min(self.lines.len() - 1)];
        for c in &line.clusters {
            if x < c.rect.center().0 {
                return if c.rtl { c.bytes.end } else { c.bytes.start };
            }
        }
        line.clusters.last().map_or(line.bytes.end, |c| {
            if c.rtl { c.bytes.start } else { c.bytes.end }
        })
    }
    /// 光标和选区都返回文字局部坐标，绘制四角或定位 IME 时再经 local_to_doc 投影。
    pub fn caret_rect(&self, byte: usize) -> Rect {
        let l = self
            .lines
            .iter()
            .rev()
            .find(|l| l.bytes.start <= byte)
            .unwrap_or(&self.lines[0]);
        for c in &l.clusters {
            if c.bytes.contains(&byte) {
                return Rect::new(
                    if c.rtl { c.rect.right() } else { c.rect.x },
                    l.rect.y,
                    0.,
                    l.rect.h,
                );
            }
        }
        let x = l
            .clusters
            .iter()
            .find(|c| c.bytes.end == l.bytes.end && c.rtl)
            .map_or(l.rect.right(), |c| c.rect.x);
        Rect::new(x, l.rect.y, 0., l.rect.h)
    }
    pub fn selection_rects(&self, bytes: Range<usize>) -> Vec<Rect> {
        let mut result: Vec<Rect> = Vec::new();
        if bytes.is_empty() {
            return result;
        }
        for l in &self.lines {
            for c in &l.clusters {
                if c.bytes.end <= bytes.start || c.bytes.start >= bytes.end {
                    continue;
                }
                if let Some(last) = result
                    .last_mut()
                    .filter(|r| r.y == c.rect.y && (r.right() - c.rect.x).abs() < 1e-4)
                {
                    last.w = c.rect.right() - last.x;
                } else {
                    result.push(c.rect);
                }
            }
        }
        result
    }
    /// origin 是缩放后的相机像素原点。只分配目标图块；彩色字形也由同一棵轮廓树绘制。
    pub fn rasterize(&self, dst: &mut RgbaImage, origin: Point, scale: f64) -> Result<()> {
        ensure!(scale.is_finite() && scale > 0., "无效的文字缩放");
        let mut pix =
            tiny_skia::Pixmap::new(dst.width(), dst.height()).context("无法分配文字图块")?;
        let m = self.local_to_doc.viewport(scale, (-origin.0, -origin.1));
        let [[a, b, _], [c, d, _]] = m.0;
        for line in &self.lines {
            let Some(tree) = &line.tree else { continue };
            let (x, y) = m.map((line.rect.x, line.baseline));
            let ts = tiny_skia::Transform::from_row(
                a as f32, c as f32, b as f32, d as f32, x as f32, y as f32,
            );
            resvg::render(tree, ts, &mut pix.as_mut());
        }
        for (dst, src) in dst.pixels_mut().zip(pix.pixels()) {
            if src.alpha() > 0 {
                let c = src.demultiply();
                over(
                    dst,
                    Rgba([c.red(), c.green(), c.blue(), c.alpha()]),
                    self.opacity,
                );
            }
        }
        Ok(())
    }
}
