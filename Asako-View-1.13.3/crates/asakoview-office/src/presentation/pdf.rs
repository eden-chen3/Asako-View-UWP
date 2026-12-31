//! 仅输出静态 PDF 1.7 的一个小子集。对象号连续；动态文本只以十六进制 CID 写入，
//! 文件名、关系和原始 XML 绝不拼入内容流。所有页面共享资源，重复的母版底图只编码一次。
use super::*;
use flate2::{Compression, write::ZlibEncoder};
use std::{
    fmt::Write as _,
    io::{Cursor, Write as _},
};
use subsetter::GlyphRemapper;

macro_rules! op {
 ($dst:expr,$($arg:tt)*) => { {use std::fmt::Write as _; writeln!($dst,$($arg)*).unwrap();} };
}
pub(super) use op;

#[derive(Default)]
pub(super) struct Canvas {
    pub ops: String,
    pub warnings: Vec<Warning>,
}
impl Canvas {
    pub fn warn(&mut self, w: Warning) {
        if !self.warnings.contains(&w) {
            self.warnings.push(w)
        }
    }
    pub fn matrix(&mut self, m: [f32; 6]) {
        let [a, b, c, d, x, y] = m;
        op!(self.ops, "{a:.6} {b:.6} {c:.6} {d:.6} {x:.4} {y:.4} cm");
    }
}
#[derive(Default)]
struct Objects {
    data: Vec<u8>,
    offsets: Vec<usize>,
}
impl Objects {
    fn start(&mut self) -> usize {
        if self.data.is_empty() {
            self.data
                .extend_from_slice(b"%PDF-1.7\n%\xD0\xD4\xC5\xD8\n")
        }
        self.offsets.push(self.data.len());
        let id = self.offsets.len();
        writeln!(self.data, "{id} 0 obj").unwrap();
        id
    }
    fn object(&mut self, body: String) -> usize {
        let id = self.start();
        writeln!(self.data, "{body}\nendobj").unwrap();
        id
    }
    fn stream(&mut self, attrs: &str, bytes: &[u8], jpeg: bool) -> Result<usize> {
        let id = self.start();
        let packed;
        let (filter, bytes) = if jpeg {
            ("DCTDecode", bytes)
        } else {
            let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
            z.write_all(bytes)?;
            packed = z.finish()?;
            ("FlateDecode", packed.as_slice())
        };
        writeln!(
            self.data,
            "<<{attrs} /Filter /{filter} /Length {}>>\nstream",
            bytes.len()
        )?;
        self.data.extend_from_slice(bytes);
        self.data.extend_from_slice(b"\nendstream\nendobj\n");
        Ok(id)
    }
    fn finish(mut self, root: usize) -> Result<Vec<u8>> {
        let pos = self.data.len();
        let size = self.offsets.len() + 1;
        writeln!(self.data, "xref\n0 {size}\n0000000000 65535 f ")?;
        for offset in self.offsets {
            writeln!(self.data, "{offset:010} 00000 n ")?
        }
        writeln!(
            self.data,
            "trailer\n<< /Root {root} 0 R /Size {size} >>\nstartxref\n{pos}\n%%EOF"
        )?;
        Ok(self.data)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Glyph {
    pub font: usize,
    pub cid: u16,
    pub advance: f32,
    pub missing: bool,
}
struct Face {
    data: Vec<u8>,
    chars: Vec<(char, u16, u16)>,
    map: GlyphRemapper,
    lookup: HashMap<char, Glyph>,
}
impl Face {
    fn load(name: &str, editable: bool) -> Option<Self> {
        // 仅从白名单选择机器字体，文档内的 typeface 不是路径。TTC 的第 0 面为对应常规字族。
        let root = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| "C:/Windows".into());
        let path = root.join("Fonts").join(name);
        let data = std::fs::read(path).ok()?;
        let f = ttf_parser::Face::parse(&data, 0).ok()?;
        use ttf_parser::Permissions::*;
        if editable
            && (f.tables().glyf.is_none()
                || !f.is_subsetting_allowed()
                || !f.is_outline_embedding_allowed()
                || !matches!(f.permissions(), Some(Installable | Editable)))
        {
            return None;
        }
        Some(Self {
            data,
            chars: Vec::new(),
            map: GlyphRemapper::new(),
            lookup: HashMap::new(),
        })
    }
    fn glyph(&mut self, font: usize, ch: char, force: bool) -> Option<Glyph> {
        if let Some(g) = self.lookup.get(&ch) {
            return Some(*g);
        }
        let face = ttf_parser::Face::parse(&self.data, 0).ok()?;
        let gid = face.glyph_index(ch);
        let g = gid.or_else(|| if force { face.glyph_index('?') } else { None })?;
        let width =
            (face.glyph_hor_advance(g)? as f32 * 1000. / face.units_per_em() as f32).round() as u16;
        let cid = u16::try_from(self.chars.len() + 1).ok()?;
        self.chars.push((ch, self.map.remap(g.0), width));
        let glyph = Glyph {
            font,
            cid,
            advance: width as f32 / 1000.,
            missing: gid.is_none(),
        };
        self.lookup.insert(ch, glyph);
        Some(glyph)
    }
    fn embed(self, i: usize, o: &mut Objects) -> Result<usize> {
        let bytes = subsetter::subset(&self.data, 0, &self.map).map_err(|_| Issue::Font)?;
        let file = o.stream(&format!("/Length1 {}", bytes.len()), &bytes, false)?;
        let name = format!("ASAKOV+Slide{i}");
        let desc=o.object(format!("<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [-1200 -600 2400 1600] /ItalicAngle 0 /Ascent 960 /Descent -240 /CapHeight 730 /StemV 80 /FontFile2 {file} 0 R >>"));
        // 用「字符」而非字形作 CID。普通空格和不换行空格即便共用字形，复制也能还原。
        let mut gids = vec![0, 0];
        let mut widths = String::new();
        let mut cmap="/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Asako-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n".to_string();
        let mut cid = 0;
        for chunk in self.chars.chunks(100) {
            writeln!(cmap, "{} beginbfchar", chunk.len())?;
            for &(ch, g, w) in chunk {
                cid += 1;
                gids.extend(g.to_be_bytes());
                write!(widths, "{w} ")?;
                write!(cmap, "<{cid:04X}> <")?;
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    write!(cmap, "{unit:04X}")?
                }
                cmap.push_str(">\n");
            }
            cmap.push_str("endbfchar\n");
        }
        cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend end");
        let map = o.stream("", &gids, false)?;
        let unicode = o.stream("", cmap.as_bytes(), false)?;
        let child=o.object(format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {desc} 0 R /CIDToGIDMap {map} 0 R /W [1 [{widths}]] >>"));
        Ok(o.object(format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{child} 0 R] /ToUnicode {unicode} 0 R >>")))
    }
}

#[derive(Default)]
pub(super) struct Pdf {
    objs: Objects,
    fonts: Vec<Face>,
    names: HashMap<&'static str, Option<usize>>,
    pages: Vec<usize>,
    images: HashMap<String, (usize, u32, u32)>,
    shading: String,
    alpha: HashMap<u8, usize>,
    pixels: u64,
    editable: bool,
}
impl Pdf {
    pub fn glyph(&mut self, ch: char, family: &str, b: bool) -> Result<Glyph> {
        let east = ch as u32 >= 0x2e80;
        let ya = if b { "msyhbd.ttc" } else { "msyh.ttc" };
        let ui = if b { "segoeuib.ttf" } else { "segoeui.ttf" };
        let name = match family.to_ascii_lowercase().as_str() {
            "宋体" | "simsun" => "simsun.ttc",
            "黑体" | "simhei" => "simhei.ttf",
            "等线" | "dengxian" => {
                if b {
                    "Dengb.ttf"
                } else {
                    "Deng.ttf"
                }
            }
            "微软雅黑" | "microsoft yahei" | "microsoft yahei ui" => ya,
            "consolas" => "consola.ttf",
            "arial" => {
                if b {
                    "arialbd.ttf"
                } else {
                    "arial.ttf"
                }
            }
            "times new roman" => {
                if b {
                    "timesbd.ttf"
                } else {
                    "times.ttf"
                }
            }
            "segoe ui" => ui,
            _ if east => ya,
            _ if b => "calibrib.ttf",
            _ => "calibri.ttf",
        };
        for (idx, n) in [
            name,
            if east { ya } else { ui },
            "arial.ttf",
            "msyh.ttc",
            "simsun.ttc",
            "seguisym.ttf",
            "msgothic.ttc",
            "malgun.ttf",
            "simsunb.ttf",
            "msjh.ttc",
        ]
        .into_iter()
        .enumerate()
        {
            if idx > 0 && n == name {
                continue;
            }
            if let Some(i) = *self.names.entry(n).or_insert_with(|| {
                let face = Face::load(n, self.editable)?;
                self.fonts.push(face);
                Some(self.fonts.len() - 1)
            }) && let Some(g) = self.fonts[i].glyph(i, ch, false)
            {
                return Ok(g);
            }
        }
        self.fonts
            .first_mut()
            .and_then(|f| f.glyph(0, ch, true))
            .context(Issue::Font)
    }
    pub fn image(
        &mut self,
        name: &str,
        data: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<(usize, u32, u32)> {
        if let Some(id) = self.images.get(name) {
            return Ok(*id);
        }
        let bytes = data()?;
        let mut reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
        let jpeg = reader.format() == Some(image::ImageFormat::Jpeg);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(16384);
        limits.max_image_height = Some(16384);
        limits.max_alloc = Some(128 * MIB as u64);
        reader.limits(limits);
        let decoder = reader.into_decoder()?;
        use image::ImageDecoder;
        let (w, h) = decoder.dimensions();
        let pixels = w as u64 * h as u64;
        ensure!(
            pixels <= 24_000_000
                && self.pixels + pixels <= 240_000_000
                && self.objs.data.len() < 256 * MIB,
            Issue::Limit
        );
        self.pixels += pixels;
        let prefix =
            format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /BitsPerComponent 8");
        let mut attrs = format!("{prefix} /ColorSpace /DeviceRGB");
        let id = if jpeg && decoder.color_type() == image::ColorType::Rgb8 {
            self.objs.stream(&attrs, &bytes, true)?
        } else {
            let img = image::DynamicImage::from_decoder(decoder)?;
            if img.color().has_alpha() {
                let a = img
                    .to_luma_alpha8()
                    .pixels()
                    .map(|p| p[1])
                    .collect::<Vec<_>>();
                if a.iter().any(|&n| n != 255) {
                    let mask = self.objs.stream(
                        &format!("{prefix} /ColorSpace /DeviceGray"),
                        &a,
                        false,
                    )?;
                    write!(attrs, " /SMask {mask} 0 R")?;
                }
            }
            self.objs.stream(&attrs, &img.into_rgb8(), false)?
        };
        self.images.insert(name.into(), (id, w, h));
        Ok((id, w, h))
    }
    pub fn gradient(&mut self, spec: String) -> usize {
        let id = self.objs.object(spec);
        write!(self.shading, "/S{id} {id} 0 R ").unwrap();
        id
    }
    pub fn opacity(&mut self, a: u8) -> usize {
        *self.alpha.entry(a).or_insert_with(|| {
            self.objs
                .object(format!("<< /ca {:.4} >>", a as f32 / 255.))
        })
    }
    pub fn page(&mut self, canvas: &Canvas, h: f32) -> Result<()> {
        ensure!(
            canvas.ops.len() <= 16 * MIB && self.objs.data.len() < 256 * MIB,
            Issue::Limit
        );
        let content = format!("q 1 0 0 -1 0 {h:.5} cm\n{}\nQ", canvas.ops);
        self.pages
            .push(self.objs.stream("", content.as_bytes(), false)?);
        Ok(())
    }
    pub fn finish(mut self, w: f32, h: f32) -> Result<Vec<u8>> {
        let o = &mut self.objs;
        let mut resources = String::from("<< /Font << ");
        for (i, font) in self.fonts.into_iter().enumerate() {
            if !font.chars.is_empty() {
                write!(resources, "/F{i} {} 0 R ", font.embed(i, o)?)?
            }
        }
        resources.push_str(">> /XObject << ");
        for (id, _, _) in self.images.values() {
            write!(resources, "/I{id} {id} 0 R ")?
        }
        write!(
            resources,
            ">> /Shading << {} >> /ExtGState << ",
            self.shading
        )?;
        for id in self.alpha.values() {
            write!(resources, "/A{id} {id} 0 R ")?
        }
        resources.push_str(">> >>");
        let res = o.object(resources);
        let count = self.pages.len();
        let parent = o.offsets.len() + count + 1;
        let mut kids = String::new();
        for stream in self.pages {
            let page=o.object(format!("<< /Type /Page /Parent {parent} 0 R /Resources {res} 0 R /MediaBox [0 0 {w:.5} {h:.5}] /Contents {stream} 0 R >>"));
            write!(kids, "{page} 0 R ")?;
        }
        o.object(format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>"));
        let root = o.object(format!("<< /Type /Catalog /Pages {parent} 0 R >>"));
        self.objs.finish(root)
    }
}

/// 与幻灯片共享 Type0 字体、宽度、CID 映射及图片资源。所有尺寸均为 PDF 点。
#[derive(Clone, Copy)]
pub struct Paper {
    pub width: f32,
    pub height: f32,
    pub margin: f32,
    pub size: f32,
    pub leading: f32,
    pub wrap: bool,
    pub numbers: bool,
}
#[derive(Debug)]
pub enum PaperError {
    Margins,
    LineTooLong,
    MissingGlyph(char),
    Empty,
}
impl std::fmt::Display for PaperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for PaperError {}
pub struct Typesetter {
    paper: Paper,
    pdf: Pdf,
    canvas: Canvas,
    y: f32,
}
impl Typesetter {
    pub fn new(p: Paper) -> Result<Self> {
        ensure!(
            p.size >= 5.
                && p.margin >= 0.
                && p.leading >= 1.
                && p.width > p.margin * 2. + p.size * 2.
                && p.height > p.margin * 2. + p.size * 4.,
            PaperError::Margins
        );
        Ok(Self {
            paper: p,
            pdf: Pdf {
                editable: true,
                ..Default::default()
            },
            canvas: Canvas::default(),
            y: p.margin,
        })
    }
    /// 每个字体连续段只写一个文字对象。测量与最终排版使用同一份子集宽度。
    fn draw(&mut self, glyphs: &[Glyph], x: f32, y: f32, sz: f32) {
        let mut at = x;
        for run in glyphs.chunk_by(|a, b| a.font == b.font) {
            let ops = &mut self.canvas.ops;
            write!(
                ops,
                "BT /F{} {sz:.3} Tf 1 0 0 -1 {at:.3} {y:.3} Tm <",
                run[0].font
            )
            .unwrap();
            for g in run {
                write!(ops, "{:04X}", g.cid).unwrap();
                at += g.advance * sz;
            }
            ops.push_str("> Tj ET\n");
        }
    }
    pub fn page_break(&mut self) -> Result<()> {
        if self.canvas.ops.is_empty() {
            return Ok(());
        }
        let p = self.paper;
        if p.numbers {
            let n = (self.pdf.pages.len() + 1).to_string();
            let glyphs = n
                .chars()
                .map(|c| self.pdf.glyph(c, "Arial", false))
                .collect::<Result<Vec<_>>>()?;
            self.draw(
                &glyphs,
                p.width / 2. - n.len() as f32 * 2.5,
                p.height - (p.margin / 2.).max(6.),
                9.,
            );
        }
        self.pdf.page(&self.canvas, p.height)?;
        self.canvas.ops.clear();
        self.y = p.margin;
        Ok(())
    }
    fn line(&mut self, run: &[Glyph], size: f32, width: f32) -> Result<()> {
        let p = self.paper;
        let sz = size.min((p.width - 2. * p.margin) / width.max(0.01));
        ensure!(sz >= 2., PaperError::LineTooLong);
        if self.y + size * 1.22 > p.height - p.margin.max(if p.numbers { 20. } else { 0. }) {
            self.page_break()?;
        }
        self.draw(run, p.margin, self.y + sz, sz);
        self.y += size * p.leading;
        Ok(())
    }
    pub fn paragraph(&mut self, text: &str, level: u8, code: bool) -> Result<()> {
        let p = self.paper;
        let size = p.size
            * match level {
                0 => 1.,
                1 => 1.7,
                2 => 1.4,
                _ => 1.18,
            };
        let family = if code { "Consolas" } else { "Segoe UI" };
        for line in text.split(['\n', '\u{2028}']) {
            let mut run = Vec::new();
            let mut width = 0.;
            for c in line.chars() {
                if c.is_control() && c != '\t' {
                    continue;
                }
                let g = self
                    .pdf
                    .glyph(if c == '\t' { ' ' } else { c }, family, level > 0)?;
                ensure!(!g.missing, PaperError::MissingGlyph(c));
                for _ in 0..if c == '\t' { 4 } else { 1 } {
                    if (p.wrap || !code)
                        && (width + g.advance) * size > p.width - 2. * p.margin
                        && !run.is_empty()
                    {
                        self.line(&run, size, width)?;
                        run.clear();
                        width = 0.;
                    }
                    width += g.advance;
                    run.push(g);
                }
            }
            self.line(&run, size, width)?;
        }
        if level > 0 {
            self.y += size * 0.3;
        }
        Ok(())
    }
    pub fn picture(&mut self, name: &str, data: impl FnOnce() -> Result<Vec<u8>>) -> Result<()> {
        let (id, w, h) = self.pdf.image(name, data)?;
        let p = self.paper;
        let scale = ((p.width - 2. * p.margin) / w as f32)
            .min((p.height - 2. * p.margin - 20.) / h as f32)
            .min(0.75);
        let (w, h) = (w as f32 * scale, h as f32 * scale);
        if self.y + h > p.height - p.margin {
            self.page_break()?;
        }
        op!(
            self.canvas.ops,
            "q {w:.4} 0 0 -{h:.4} {:.4} {:.4} cm /I{id} Do Q",
            p.margin,
            self.y + h
        );
        self.y += h + p.size * 0.5;
        Ok(())
    }
    pub fn finish(mut self) -> Result<Vec<u8>> {
        self.page_break()?;
        ensure!(!self.pdf.pages.is_empty(), PaperError::Empty);
        self.pdf.finish(self.paper.width, self.paper.height)
    }
}
