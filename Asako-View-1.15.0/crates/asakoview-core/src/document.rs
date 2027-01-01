//! 页序号、字符序号从 0 开始。所有页内坐标以显示页左上为原点，向右、向下为正。
//! 后端负责消化源文件自带的旋转和裁切；用户旋转是视图变换，不改动标注原始坐标。
use crate::tile::{Priority, RasterKey, ViewportGen};
use serde::{Deserialize, Serialize};
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocumentId(pub u64);

/// 格式声明只定义工具契约，不意味着相应解码器已经安装。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum DocumentKind {
    Pdf,
    Image,
    Comic,
    Markdown,
    Code,
    #[serde(alias = "Ebook")]
    Epub,
    #[serde(alias = "Text")]
    PlainText,
    Word,
    Workbook,
    Presentation,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    Reading,
    Source,
}

/// 字节偏移相对于解码和统一换行后的文本。文件变更后可用滚动比例兜底。
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextBookmark {
    pub path: PathBuf,
    pub byte_offset: usize,
    pub scroll_ratio: f64,
    pub view_mode: ViewMode,
}

/// UI 和命令路由共用这张能力表。未声明的能力默认关闭，不能因有页图就假定有文字层。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DocumentCapabilities {
    /// 有稳定的页码，支持按页跳转。
    pub paginated: bool,
    /// 固定版面可以配成对开并交换左右槽。
    pub spread_layout: bool,
    /// 画布可自由缩放、适宽或适页，而非重排字号。
    pub canvas_zoom: bool,
    /// 允许旋转纸面。
    pub rotate: bool,
    /// 可命中字符、划词和复制。
    pub text_selection: bool,
    /// 有可索引的全文。
    pub text_search: bool,
    /// 有稳定的页内坐标，可叠加标注与墨迹；文字标注还要求划词能力。
    pub canvas_annotations: bool,
    /// 支持目录树，即便当前文件没有目录项。
    pub outline: bool,
    /// 可生成缩略图列表与右侧微缩导航。
    pub thumbnails: bool,
    /// 可保存修改；电子书写入排版副本，旧版 Office 需另存为 OOXML。
    pub save_back: bool,
    /// 正文或分页阅读副本支持独立纸墨；普通图片只切换衬底。
    pub paper_colors: bool,
    pub dual_mode: bool,
    /// 编辑的是文档正文；PDF 标注写回并不等于可以编辑 PDF 正文。
    pub editable: bool,
    pub font_scale: bool,
    /// 仅字节流文本有可更换的编码，Office 的 XML 封装不能走纯文本保存。
    pub text_encoding: bool,
}
impl DocumentKind {
    /// 可选系统图像解码器单列。关联界面要区分「内置可读」与「取决于这台电脑」。
    pub const SYSTEM_IMAGES: &'static [&'static str] = &[
        "jxr", "wdp", "hdp", "dng", "arw", "cr2", "cr3", "crw", "nef", "nrw", "orf", "raf", "rw2",
        "pef", "srw", "rwl", "3fr", "iiq", "erf", "kdc", "mrw", "x3f", "jp2", "j2k",
    ];
    // 唯一一份可按扩展名打开的格式表。文件树、文档分流和 Windows 关联从这里取值；
    // README、Dockerfile 等按整名匹配的文件没有通用后缀，不应注册为全局默认。
    pub const EXTENSIONS: &'static [(Self, &'static [&'static str])] = &[
        (Self::Pdf, &["pdf"]),
        (
            Self::Presentation,
            &[
                "pptx", "ppsx", "potx", "ppt", "pps", "pot", "pptm", "ppsm", "potm",
            ],
        ),
        (
            Self::Image,
            &[
                "png", "apng", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "bmp", "tif", "tiff",
                "ico", "psd", "psb", "tga", "qoi", "pnm", "ppm", "pgm", "pbm", "dds", "hdr", "pam",
                "ff", "farbfeld", "jif", "jfi", "mpo", "svgz", "exr", "heic", "heif", "hif",
                "avif", "jxl",
            ],
        ),
        (Self::Image, Self::SYSTEM_IMAGES),
        (
            Self::Epub,
            &[
                "epub", "mobi", "azw", "azw3", "fb2", "cbz", "cbr", "cb7", "cbc", "azw4", "fbz",
                "kepub", "lit", "lrf", "pobi", "prc", "pml", "pmlz", "snb", "tcr", "txtz", "htmlz",
                "odt", "rtf", "chm", "djvu", "djv",
            ],
        ),
        (Self::Word, &["doc", "docx"]),
        (Self::Workbook, &["xls", "xlsx"]),
        (
            Self::Markdown,
            &[
                "md", "mdx", "mdown", "markdown", "mkd", "mkdn", "mdwn", "rmd", "qmd", "mdtxt",
                "mdtext", "mkdown", "livemd",
            ],
        ),
        (
            Self::PlainText,
            &[
                "txt",
                "text",
                "log",
                "csv",
                "tsv",
                "rst",
                "org",
                "adoc",
                "asciidoc",
                "srt",
                "ass",
                "vtt",
                "nfo",
                "lst",
                "out",
                "tex",
                "diff",
                "patch",
                "ltx",
                "bib",
                "sty",
                "cls",
                "dtx",
                "lrc",
                "ssa",
                "smi",
                "sbv",
                "subrip",
                "usf",
                "cue",
                "m3u",
                "m3u8",
                "pls",
                "ics",
                "vcf",
                "asc",
                "textile",
                "wiki",
                "mediawiki",
                "man",
                "err",
                "diz",
                "todo",
                "readme",
                "tab",
                "psv",
                "po",
                "strings",
                "vcs",
                "typ",
            ],
        ),
        (
            Self::Code,
            &[
                "rs",
                "c",
                "cpp",
                "cc",
                "cxx",
                "h",
                "hpp",
                "hh",
                "hxx",
                "m",
                "mm",
                "cs",
                "fs",
                "fsx",
                "go",
                "java",
                "kt",
                "kts",
                "scala",
                "swift",
                "dart",
                "py",
                "pyw",
                "pyi",
                "rb",
                "php",
                "pl",
                "r",
                "lua",
                "rhai",
                "sql",
                "graphql",
                "js",
                "jsx",
                "mjs",
                "cjs",
                "ts",
                "tsx",
                "mts",
                "cts",
                "vue",
                "svelte",
                "html",
                "htm",
                "xhtml",
                "xml",
                "xaml",
                "svg",
                "css",
                "scss",
                "sass",
                "less",
                "json",
                "jsonc",
                "json5",
                "jsonl",
                "ndjson",
                "yaml",
                "yml",
                "toml",
                "ini",
                "conf",
                "config",
                "cfg",
                "env",
                "properties",
                "gradle",
                "cmake",
                "mk",
                "sh",
                "bash",
                "zsh",
                "fish",
                "ps1",
                "psm1",
                "bat",
                "cmd",
                "vbs",
                "hs",
                "zig",
                "ex",
                "exs",
                "jl",
                "clj",
                "vim",
                "proto",
                "asm",
                "s",
                "inc",
                "pas",
                "dpr",
                "vb",
                "vba",
                "vhd",
                "vhdl",
                "sv",
                "svh",
                "verilog",
                "f",
                "f90",
                "f95",
                "for",
                "nim",
                "sol",
                "groovy",
                "gql",
                "hcl",
                "tf",
                "tfvars",
                "nix",
                "nu",
                "psd1",
                "zshenv",
                "ksh",
                "csh",
                "psql",
                "pgsql",
                "hql",
                "prisma",
                "cuh",
                "cu",
                "cl",
                "hlsl",
                "glsl",
                "wgsl",
                "vert",
                "frag",
                "gd",
                "gdshader",
                "coffee",
                "astro",
                "shtml",
                "shtm",
                "xhtm",
                "xslt",
                "xsl",
                "xsd",
                "wsdl",
                "rss",
                "atom",
                "kml",
                "gpx",
                "csproj",
                "vbproj",
                "fsproj",
                "vcxproj",
                "props",
                "targets",
                "resx",
                "sln",
                "slnx",
                "manifest",
                "lock",
                "editorconfig",
                "ipynb",
                "geojson",
                "har",
                "webmanifest",
                "map",
                "jsonld",
                "ron",
                "edn",
                "graphqls",
                "thrift",
                "dts",
                "qrc",
                "ui",
                "tcl",
                "rake",
            ],
        ),
    ];
    /// 仅按文件名分流，不在 UI 线程试读文件。文本解码器另做二进制检测。
    pub fn from_path(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if let Some(&(kind, _)) = Self::EXTENSIONS
            .iter()
            .find(|(_, list)| list.contains(&ext.as_str()))
        {
            return Some(kind);
        }
        Some(match name.as_str() {
            _ if matches!(
                name.as_str(),
                "readme"
                    | "license"
                    | "licence"
                    | "copying"
                    | "authors"
                    | "changelog"
                    | "notice"
                    | "todo"
            ) =>
            {
                Self::PlainText
            }
            _ if matches!(
                name.as_str(),
                "makefile"
                    | "gnumakefile"
                    | "dockerfile"
                    | "containerfile"
                    | "gemfile"
                    | "rakefile"
                    | "procfile"
                    | ".env"
                    | ".eslintignore"
                    | ".eslintrc"
                    | ".prettierrc"
                    | ".prettierignore"
                    | ".gitmodules"
                    | ".npmignore"
                    | ".clang-format"
                    | ".clang-tidy"
                    | "justfile"
                    | "vagrantfile"
                    | "jenkinsfile"
                    | ".gitignore"
                    | ".gitattributes"
                    | ".gitconfig"
                    | ".editorconfig"
                    | ".dockerignore"
                    | ".bashrc"
                    | ".zshrc"
                    | ".profile"
                    | ".npmrc"
                    | "cargo.lock"
            ) || name.starts_with(".env.")
                || name.starts_with("dockerfile.") =>
            {
                Self::Code
            }
            _ => return None,
        })
    }

    pub fn capabilities(&self) -> DocumentCapabilities {
        let canvas = DocumentCapabilities {
            canvas_zoom: true,
            rotate: true,
            canvas_annotations: true,
            ..Default::default()
        };
        let book = DocumentCapabilities {
            paginated: true,
            spread_layout: true,
            thumbnails: true,
            ..canvas
        };
        let text = DocumentCapabilities {
            paper_colors: true,
            text_selection: true,
            text_search: true,
            ..Default::default()
        };
        match self {
            Self::Pdf => DocumentCapabilities {
                dual_mode: true,
                font_scale: true,
                text_selection: true,
                text_search: true,
                outline: true,
                save_back: true,
                paper_colors: true,
                ..book
            },
            // 文件夹就是图片的页序。图像编辑导出副本，不进入 PDF 墨迹/原地保存管线。
            Self::Image => DocumentCapabilities {
                canvas_annotations: false,
                ..book
            },
            Self::Comic => DocumentCapabilities {
                paper_colors: true,
                ..book
            },
            // 放映页使用 PDF 后端，但不是可标注或对开的纸张。
            Self::Presentation => DocumentCapabilities {
                paginated: true,
                canvas_zoom: true,
                outline: true,
                thumbnails: true,
                dual_mode: true,
                font_scale: true,
                ..text
            },
            // 格式适配层生成固定版面，允许保存标注的是本地阅读副本。
            Self::Epub => Self::Pdf.capabilities(),
            Self::Markdown | Self::Code | Self::PlainText | Self::Word | Self::Workbook => {
                DocumentCapabilities {
                    text_encoding: !matches!(self, Self::Word | Self::Workbook),
                    outline: true,
                    save_back: true,
                    dual_mode: true,
                    editable: true,
                    font_scale: true,
                    ..text
                }
            }
        }
    }
}

/// 1 倍时的逻辑尺寸（PDF 每点对应一个逻辑像素）。设备缩放只在光栅化边界参与。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageMetrics {
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone)]
pub struct OutlineItem {
    pub title: String,
    /// 纯分组或外部链接没有本地目标，不能假装它们指向第一页。
    pub page: Option<usize>,
    /// 深度优先的扁平表示，侧栏虚拟列表可直接按层级缩进。
    pub depth: usize,
}

#[derive(Debug, Clone)]
pub struct DocumentMetadata {
    pub id: DocumentId,
    pub path: PathBuf,
    pub kind: DocumentKind,
    pub title: Option<String>,
    pub author: Option<String>,
    pub pages: Vec<PageMetrics>,
    pub outline: Vec<OutlineItem>,
}

impl DocumentMetadata {
    /// 以后可在这里根据文件内容进一步细分能力，界面无需认识具体格式。
    pub fn capabilities(&self) -> DocumentCapabilities {
        self.kind.capabilities()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TextRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl TextRect {
    /// 不仅检查字段，也要防止两端相加溢出后把无穷大交给视口。
    pub fn valid(self) -> bool {
        self.width >= 0.
            && self.height >= 0.
            && self.x.is_finite()
            && self.y.is_finite()
            && (self.x + self.width).is_finite()
            && (self.y + self.height).is_finite()
    }
}

#[derive(Debug, Clone)]
pub struct CharBox {
    pub ch: char,
    /// 换行等合成字符仍占一个序号，但没有可命中的字框。
    pub bounds: Option<TextRect>,
}

#[derive(Debug, Clone)]
pub struct PageText {
    pub chars: Vec<CharBox>,
}

/// 原生链接和印刷目录统一使用字框坐标。多行链接保留各段，不能把行间空白也变成热区。
#[derive(Debug, Clone, PartialEq)]
pub struct PageLink {
    pub rects: Vec<TextRect>,
    pub target: LinkTarget,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LinkTarget {
    /// 物理页从零开始；top 是目标纸面自身的纵坐标，尚未应用阅读旋转和缩放。
    Page {
        page: usize,
        top: Option<f64>,
    },
    Uri(String),
    /// 无效或不允许执行的注释仍占据原位置，不能让下面的印刷页码“穿透”它。
    Inactive,
}

/// PDF 只向外部处理器交付明确的网络或邮件地址。拒绝控制符、反斜线和双向文字
/// 覆盖符，避免提示中的可见协议、主机与实际交给系统的字符串不一致。
pub fn safe_link_uri(uri: &str) -> bool {
    if uri.chars().any(|c| c.is_whitespace() || c.is_control()
        || matches!(c, '\\' | '"' | '<' | '>' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')) {
        return false;
    }
    let Some((scheme, path)) = uri.split_once(':') else {
        return false;
    };
    if scheme.eq_ignore_ascii_case("mailto") {
        return !path.is_empty() && !path.starts_with('/');
    }
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && path.strip_prefix("//").is_some_and(|tail| {
            let host = tail.split(['/', '?', '#']).next().unwrap_or_default();
            !host.is_empty() && !host.contains('@') && !host.starts_with(':')
        })
}

impl PageText {
    /// 逐字紧框适合命中测试，却不适合直接涂底色。把同一行且水平相邻的字、空格和
    /// 标点归到共同的行高；换行、跨栏、明显反向折返都断开。始终在原页坐标上聚合。
    pub fn ribbons(&self, range: Range<usize>) -> Vec<TextRect> {
        let mut lines: Vec<TextRect> = vec![];
        let mut new_line = true;
        for c in self.chars.get(range).unwrap_or_default() {
            if matches!(c.ch, '\r' | '\n') {
                new_line = true;
                continue;
            }
            let Some(b) = c.bounds else { continue };
            if b.width <= 0. || b.height <= 0. {
                continue;
            }
            if !new_line && let Some(row) = lines.last_mut() {
                let em = row.height.max(b.height).max(row.width.min(b.width));
                let overlap = (row.y + row.height).min(b.y + b.height) - row.y.max(b.y);
                let gap = (b.x - row.x - row.width).max(row.x - b.x - b.width);
                if overlap >= -0.12 * em && gap <= 1.25 * em {
                    let right = (row.x + row.width).max(b.x + b.width);
                    let bottom = (row.y + row.height).max(b.y + b.height);
                    row.x = row.x.min(b.x);
                    row.y = row.y.min(b.y);
                    row.width = right - row.x;
                    row.height = bottom - row.y;
                    continue;
                }
            }
            lines.push(b);
            new_line = false;
        }
        for r in &mut lines {
            let pad = r.height * 0.07;
            r.y -= pad;
            r.height += pad * 2.;
        }
        lines
    }
    /// 左闭右开，按字符而不是 UTF-8 字节切片；反向拖选由调用者交换首尾。
    pub fn selection(&self, range: Range<usize>) -> Option<String> {
        Some(self.chars.get(range)?.iter().map(|c| c.ch).collect())
    }
    pub fn text(&self) -> String {
        self.chars.iter().map(|c| c.ch).collect()
    }
}

#[derive(Debug, Clone)]
pub struct SearchMatch {
    pub page: usize,
    /// 同一处跨行命中可能包含多个矩形。
    pub rects: Vec<TextRect>,
}

/// 宽高单位是物理像素。紧密排列、从上至下、每像素 B G R A 四字节。
#[derive(Debug)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// 一次请求只回传一个结果。GPUI 使用 recv().await，命令行基准用 recv_blocking()。
pub type Reply<T> = async_channel::Receiver<anyhow::Result<T>>;

/// 由应用持有后端，窗口仅传文档 ID。换窗口无需重开文件；关闭最后一个引用时调用 close。
pub trait DocumentBackend: Send + Sync {
    fn open(&self, path: PathBuf) -> Reply<DocumentMetadata>;
    fn close(&self, id: DocumentId) -> Reply<()>;
    fn render(
        &self,
        key: RasterKey,
        priority: Priority,
        viewport_gen: ViewportGen,
    ) -> Reply<Raster>;
    fn page_text(&self, id: DocumentId, page: usize) -> Reply<PageText>;
    fn search(&self, id: DocumentId, query: String) -> Reply<Vec<SearchMatch>>;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_links_require_a_safe_literal_scheme() {
        assert!(safe_link_uri("HTTPS://example.com/目录"));
        assert!(safe_link_uri(
            "mailto:reader@example.com?subject=Hello%20there"
        ));
        for value in [
            "https:///missing-host",
            "file:///local",
            "data:text/plain,hello",
            "javascript:bad",
            " https://example.com",
            "https://example.com\0file:test",
            "https://trusted.example@other.example",
            "mailto:",
            "https://example.com/\u{202e}txt",
        ] {
            assert!(!safe_link_uri(value), "{value:?}");
        }
    }
    #[test]
    fn format_contracts() {
        use DocumentKind::*;
        // 位序与结构体字段顺序一致；完整检查每一个开、关位。
        for (kind, expected) in [
            (Pdf, "11111111111101"),
            (Presentation, "10101101101101"),
            (Image, "11110000100000"),
            (Comic, "11110010101000"),
            (Markdown, "00001101011111"),
            (Code, "00001101011111"),
            (Epub, "11111111111101"),
            (PlainText, "00001101011111"),
            (Word, "00001101011111"),
            (Workbook, "00001101011111"),
        ] {
            let c = kind.capabilities();
            let actual: String = [
                c.paginated,
                c.spread_layout,
                c.canvas_zoom,
                c.rotate,
                c.text_selection,
                c.text_search,
                c.canvas_annotations,
                c.outline,
                c.thumbnails,
                c.save_back,
                c.paper_colors,
                c.dual_mode,
                c.editable,
                c.font_scale,
            ]
            .into_iter()
            .map(|b| if b { '1' } else { '0' })
            .collect();
            assert_eq!(actual, expected, "{kind:?}");
        }
        assert_eq!(toml::Value::try_from(Pdf).unwrap().as_str(), Some("Pdf"));
    }
    #[test]
    fn dispatch_by_file_name() {
        use DocumentKind::*;
        for (file, kind) in [
            ("示例.PDF", Pdf),
            ("投影.PpSm", Presentation),
            ("图片.JpG", Image),
            ("大画布.PSB", Image),
            ("光照.ExR", Image),
            ("分层.PSD", Image),
            ("红楼梦.ePub", Epub),
            ("book.azw3", Epub),
            ("文档.DOCX", Word),
            ("报表.Xlsx", Workbook),
            ("a.Markdown", Markdown),
            ("目录/README", PlainText),
            ("LICENSE", PlainText),
            ("Dockerfile", Code),
            ("Makefile", Code),
            (".env.local", Code),
            ("页面.HTML", Code),
            ("a.Json", Code),
        ] {
            assert_eq!(DocumentKind::from_path(Path::new(file)), Some(kind));
        }
        assert_eq!(DocumentKind::from_path(Path::new("a.exe")), None);
    }
    #[test]
    fn chinese_punctuation_joins_line_without_crossing_columns() {
        let glyph = |ch, x, y, height| CharBox {
            ch,
            bounds: Some(TextRect {
                x,
                y,
                width: 9.,
                height,
            }),
        };
        let text = PageText {
            chars: vec![
                glyph('戏', 1., 1., 10.),
                glyph('剧', 12., 1., 10.),
                glyph('。', 24., 9., 2.),
                glyph('另', 55., 1., 10.),
                glyph('行', 1., 19., 10.),
            ],
        };
        let rows = text.ribbons(0..5);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].width, 32.);
        assert!(rows[0].height > 10.);
    }
}
