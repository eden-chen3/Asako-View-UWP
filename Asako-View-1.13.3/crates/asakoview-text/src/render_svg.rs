//! 离线公式排版与静态 SVG 边界。图表宿主留在应用层，文本库不依赖桌面或浏览器。
//! 图与公式的缓存分别由源码、主题和字号决定，错误也属于当前修订，不要覆盖原文。
use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
use ratex_types::{color::Color, math_style::MathStyle};
use std::fmt;

/// 发布包的第三方声明可直接引用这段原文，勿漏掉字体自己的 OFL。
pub const LICENSES: &str = concat!(
    "RaTeX 0.1.16\n",
    include_str!("../licenses/RaTeX-MIT.txt"),
    "\n",
    include_str!("../licenses/Mermaid-MIT.txt"),
    "\n",
    include_str!("../licenses/FONT_NOTICE.txt"),
    "\n",
    include_str!("../licenses/KaTeX-fonts-NOTICE.txt"),
    "\n",
    include_str!("../licenses/OFL.txt"),
    "\n",
    include_str!("../licenses/Markdown-dependencies.txt")
);

pub const MAX_TEX_BYTES: usize = 64 * 1024;
pub const MAX_DIAGRAM_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    Limit(&'static str),
    Unsupported(&'static str),
    Formula(String),
    Diagram(String),
    InvalidSvg(String),
}
impl std::error::Error for RenderError {}
impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Limit(s) => write!(f, "超出渲染限制：{s}"),
            Self::Unsupported(s) => write!(f, "不支持：{s}"),
            Self::Formula(s) => write!(f, "公式排版失败：{s}"),
            Self::Diagram(s) => write!(f, "图表排版失败：{s}"),
            Self::InvalidSvg(s) => write!(f, "无效的矢量输出：{s}"),
        }
    }
}

#[derive(Debug)]
pub struct MathSvg {
    pub svg: String,
    pub width_em: f32,
    /// 基线以上的高度。无额外内边距，基线位置为 height_em × 字号。
    pub height_em: f32,
    pub depth_em: f32,
}

fn check_tex(tex: &str) -> Result<(), RenderError> {
    if tex.len() > MAX_TEX_BYTES {
        return Err(RenderError::Limit("公式超过 64 KiB"));
    }
    // 按控制词读，跳过注释和转义符。递归宏由 RaTeX 的展开次数和分配预算终止，
    // 不把普通定义或 \includegraphics、\href 当成文件操作。
    let mut depth = 0usize;
    let mut chars = tex.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        match ch {
            '%' => {
                chars.find(|(_, ch)| *ch == '\n');
            }
            '\\' => {
                let Some((_, first)) = chars.next() else {
                    break;
                };
                if !first.is_ascii_alphabetic() {
                    continue;
                }
                while chars.next_if(|(_, c)| c.is_ascii_alphabetic()).is_some() {}
                let end = chars.peek().map_or(tex.len(), |&(j, _)| j);
                if matches!(&tex[i + 1..end], "write" | "openout") {
                    return Err(RenderError::Unsupported("公式写文件命令"));
                }
            }
            '{' => {
                depth += 1;
                if depth > 128 {
                    return Err(RenderError::Limit("公式嵌套超过 128 层"));
                }
            }
            '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

#[test]
fn tex_control_words() {
    assert!(check_tex(r"\includegraphics{a.png}\href{file:x}{x}\url{u}\\write").is_ok());
    assert!(check_tex(r"\openout1").is_err());
}

/// 排版颜色作为默认值进入盒模型，不覆盖公式局部的显式颜色。
pub fn render_math(
    tex: &str,
    display: bool,
    ink_rgb: u32,
    font_size_px: f32,
) -> Result<MathSvg, RenderError> {
    render_math_on_paper(tex, display, ink_rgb, font_size_px, None)
}

/// 普通排版传 None，保留作者指定的颜色。高对比放大版传入已配对的纸色：
/// 仅替换显示列表的颜料，不改写 LaTeX、字形、几何尺寸和字形抗锯齿遮罩。
pub fn render_math_on_paper(
    tex: &str,
    display: bool,
    ink_rgb: u32,
    font_size_px: f32,
    paper_rgb: Option<u32>,
) -> Result<MathSvg, RenderError> {
    check_tex(tex)?;
    if !(1.0..=1024.).contains(&font_size_px) {
        return Err(RenderError::Limit("字号应在 1..=1024 px"));
    }
    let ast = ratex_parser::parse(tex).map_err(|e| RenderError::Formula(e.to_string()))?;
    // 纸墨均使用相同的 sRGB 字节转换，避免单独对某一种颜色进行伽马变换。
    let pigment = |rgb: u32| {
        let channel = |n: u32| ((rgb >> n) & 255) as f32 / 255.;
        Color::rgb(channel(16), channel(8), channel(0))
    };
    let options = LayoutOptions {
        style: if display {
            MathStyle::Display
        } else {
            MathStyle::Text
        },
        color: pigment(ink_rgb),
        ..Default::default()
    };
    let tree = layout(&ast, &options);
    validate_layout(&tree).map_err(RenderError::Formula)?;
    let mut list = to_display_list(&tree);
    if list.items.len() > 16384 {
        return Err(RenderError::Limit("公式绘制项超过 16384"));
    }
    if list.items.is_empty() || list.width <= 0. || list.height + list.depth <= 0. {
        return Err(RenderError::Formula("没有可见内容".into()));
    }
    if let Some(paper) = paper_rgb {
        use ratex_types::display_item::DisplayItem::*;
        // 分数线、根号与字符同为墨色；色盒是底而不是实心字块，不能一起染黑。
        for item in &mut list.items {
            match item {
                GlyphPath { color, .. } | Line { color, .. } | Path { color, .. } => {
                    *color = options.color;
                }
                Rect { color, .. } => *color = pigment(paper),
            }
        }
    }
    let svg = ratex_svg::render_to_svg_with_color_syntax(
        &list,
        &ratex_svg::SvgOptions {
            font_size: font_size_px.into(),
            padding: 0.,
            stroke_width: f64::from(font_size_px) * 0.0375,
            embed_glyphs: true,
            ..Default::default()
        },
        ratex_svg::SvgColorSyntax::Rgb,
    );
    static_svg(&svg)?;
    Ok(MathSvg {
        svg,
        width_em: list.width as f32,
        height_em: list.height as f32,
        depth_em: list.depth as f32,
    })
}

#[derive(Debug)]
pub struct DiagramSvg {
    pub svg: String,
    pub width: f32,
    pub height: f32,
}

/// 窗口传入 0xRRGGBB 主题色；不要让笔记覆盖站点配置。
#[derive(Clone, Copy, Debug)]
pub struct DiagramPalette {
    pub surface: u32,
    pub ink: u32,
    pub accent: u32,
    pub node: u32,
}
impl DiagramPalette {
    pub fn for_theme(dark: bool) -> Self {
        if dark {
            Self {
                surface: 0x1c2029,
                ink: 0xe4eaf2,
                accent: 0x91b7eb,
                node: 0x293951,
            }
        } else {
            Self {
                surface: 0xffffff,
                ink: 0x20334b,
                accent: 0x3c6693,
                node: 0xe5effb,
            }
        }
    }
}

/// 在分配渲染任务、启动任何浏览器进程之前检查源码。
pub fn check_diagram(source: &str) -> Result<(), RenderError> {
    if source.len() > MAX_DIAGRAM_BYTES {
        return Err(RenderError::Limit("图表超过 1 MiB"));
    }
    // 静态 click 链接可以保留；回调不属于离线绘制。节点文字、样式由图表引擎解析。
    for line in source.split(['\n', ';']) {
        let mut words = line.split_whitespace();
        if words.next() == Some("click")
            && let Some(action) = words.nth(1)
            && !action.starts_with(['"', '\''])
            && action != "href"
            && !action.contains("://")
        {
            return Err(RenderError::Unsupported("图表脚本回调"));
        }
    }
    Ok(())
}

/// 统一检查实际输出的元素和属性，不因标签文字、CSS 或静态子图而拒绝整张图。
pub fn static_svg(svg: &str) -> Result<roxmltree::Document<'_>, RenderError> {
    if svg.len() > 32 << 20 {
        return Err(RenderError::Limit("SVG 超过 32 MiB"));
    }
    let xml = roxmltree::Document::parse_with_options(
        svg,
        roxmltree::ParsingOptions {
            nodes_limit: 262144,
            ..Default::default()
        },
    )
    .map_err(|e| RenderError::InvalidSvg(e.to_string()))?;
    if !xml.root_element().has_tag_name("svg") {
        return Err(RenderError::InvalidSvg("根元素不是 SVG".into()));
    }
    for node in xml.descendants().filter(|n| n.is_element()) {
        // 只保留静态绘制。按 XML 局部名检查，不能用命名空间前缀绕过；
        // href 允许普通静态链接，但浏览器会忽略协议中的制表符和换行。
        if [
            "script",
            "foreignObject",
            "animate",
            "animateTransform",
            "animateMotion",
            "set",
        ]
        .iter()
        .any(|tag| node.tag_name().name().eq_ignore_ascii_case(tag))
            || node.attributes().any(|a| {
                a.name()
                    .get(..2)
                    .is_some_and(|p| p.eq_ignore_ascii_case("on"))
                    || (a.name().eq_ignore_ascii_case("href")
                        && a.value()
                            .trim_start()
                            .bytes()
                            .filter(|c| !c.is_ascii_whitespace())
                            .map(|c| c.to_ascii_lowercase())
                            .take(11)
                            .eq(b"javascript:".iter().copied()))
            })
        {
            return Err(RenderError::Unsupported("SVG 脚本、动态元素或事件"));
        }
    }
    Ok(xml)
}

impl DiagramSvg {
    /// 不信任 WebView 报回的尺寸。复用校验得到的同一份 XML，避免重复解析大图；
    /// viewBox 原点可以为负，但四个值必须有限，且宽高为正。
    pub fn from_svg(svg: String) -> Result<Self, RenderError> {
        let xml = static_svg(&svg)?;
        let mut values = xml
            .root_element()
            .attribute("viewBox")
            .unwrap_or("")
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty());
        let invalid = || RenderError::InvalidSvg("缺少有效的 viewBox".into());
        let mut number = || {
            values
                .next()
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|n| n.is_finite())
                .ok_or_else(invalid)
        };
        let (_, _, width, height) = (number()?, number()?, number()?, number()?);
        if width <= 0. || height <= 0. || values.next().is_some() {
            return Err(invalid());
        }
        Ok(Self { width, height, svg })
    }
}
