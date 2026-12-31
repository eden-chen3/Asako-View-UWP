//! 用 pulldown-cmark 的 offset 事件流一次构建可按块渲染的模型。
//! 顶层块是虚拟列表单元；列表项与引用保留嵌套子块，表格按行存储。
//! source_range 始终指向原始 Markdown，而非去掉标记、合并实体后的显示文字。
use crate::{TextBuffer, TextOutlineItem};
pub use pulldown_cmark::{Alignment, BlockQuoteKind as CalloutKind};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{collections::HashMap, mem, ops::Range};
mod code;
mod html;
mod index;
mod math;
pub use code::{CodeLine, CodeMetadata, Fence, MapPiece, code_language};
pub use html::{HtmlAlign, ScriptPosition};
pub use index::{BlockTarget, Note, NoteIndex, github_slug};

/// raw 含定界符与容器前缀；body 可直接送入 RaTeX，永远不做实体解码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Math {
    pub raw: Range<usize>,
    pub body: String,
    pub display: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineBreak {
    Soft,
    Hard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub url: String,
    pub alt: String,
    pub title: String,
    pub link: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub align: Option<HtmlAlign>,
}

// CommonMark 会将 UNC 的两个前导反斜杠解成一个，也会吞掉 \_ 等目录分隔符。
// 只对盘符和 UNC 取回原文，普通地址仍走解析器的转义和实体规则。
fn windows_path(raw: &str) -> Option<&str> {
    let raw = raw.trim_start();
    let path = if let Some(s) = raw.strip_prefix('<') {
        s.split_once('>')?.0
    } else {
        raw.split_whitespace().next()?
    };
    (path.starts_with(r"\\")
        || matches!(
            path.as_bytes(),
            [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\', ..]
        ))
    .then_some(path)
}

impl Image {
    /// 仅消费末尾合法的 |宽、|宽x高 和可选对齐，普通 alt 里的竖线保持原样。
    fn caption(&mut self, text: &mut String) {
        let Some((prefix, size)) = text.rsplit_once('|') else {
            return;
        };
        let dimension = |s: &str| s.trim().parse::<u32>().ok().filter(|&v| v > 0);
        let (width, height) = match size.split_once(['x', 'X', '×']) {
            Some((w, h)) => {
                let Some(h) = dimension(h) else { return };
                (dimension(w), Some(h))
            }
            None => (dimension(size), None),
        };
        let Some(width) = width else { return };
        self.width = Some(width);
        self.height = height;
        let mut len = prefix.len();
        if let Some((alt, side)) = prefix.rsplit_once('|') {
            let align = match side.trim().to_ascii_lowercase().as_str() {
                "left" => Some(HtmlAlign::Left),
                "center" => Some(HtmlAlign::Center),
                "right" => Some(HtmlAlign::Right),
                _ => None,
            };
            if align.is_some() {
                self.align = align;
                len = alt.len();
            }
        }
        text.truncate(len);
    }
}

/// cell_range 是两根分隔竖线之间的完整原文，包括留白；补齐格指向本行末尾。
#[derive(Debug)]
pub struct TableCell {
    pub cell_range: Range<usize>,
    pub content: Inlines,
}
impl std::ops::Deref for TableCell {
    type Target = Inlines;
    fn deref(&self) -> &Inlines {
        &self.content
    }
}

#[derive(Debug, Default)]
pub struct MarkdownDoc {
    pub blocks: Vec<Block>,
    pub outline: Vec<TextOutlineItem>,
    pub notes: NoteIndex,
    /// fragment 不含 #，目标使用全文 UTF-8 坐标。
    pub anchors: HashMap<String, BlockTarget>,
    pub definitions: Vec<Range<usize>>,
    // 编辑时复用行起点，换行增删只需统计改动区间。
    line_starts: Vec<usize>,
}
#[derive(Debug)]
pub struct Block {
    pub source_range: Range<usize>,
    pub kind: BlockKind,
}
#[derive(Debug)]
pub enum BlockKind {
    /// 阅读器占位行。普通 Markdown 解析不会生成它，避免改变导出与目录语义。
    LiteralLine,
    HiddenDefinition,
    HiddenComment,
    /// 只保存 YAML 正文范围，不展开别名或向文件写入规范化结果。
    Frontmatter {
        body: Range<usize>,
    },
    DisplayMath(Math),
    Details {
        open: bool,
        summary: Inlines,
        blocks: Vec<Block>,
    },
    /// 同一物理行可有多个 HTML 子块；编辑器仍只有一个顶层行容器。
    HtmlGroup {
        blocks: Vec<Block>,
    },
    Heading {
        level: u8,
        content: Inlines,
    },
    Paragraph(Inlines),
    CodeBlock {
        language: String,
        code: String,
        meta: Box<CodeMetadata>,
    },
    BlockQuote {
        callout: Option<Callout>,
        blocks: Vec<Block>,
    },
    List {
        start: Option<u64>,
        items: Vec<ListItem>,
    },
    /// 第一行是表头。
    Table {
        alignments: Vec<Alignment>,
        rows: Vec<Vec<TableCell>>,
    },
    Rule,
    Image {
        url: String,
        alt: String,
        title: String,
        width: Option<u32>,
        height: Option<u32>,
        align: Option<HtmlAlign>,
    },
    HtmlBlock(String),
    Footnote {
        label: String,
        blocks: Vec<Block>,
    },
}
#[derive(Debug)]
pub struct Callout {
    pub kind: CalloutKind,
    pub title: String,
    /// 同行 [!NOTE]+ / [!NOTE]- 指定初始开合，普通 GFM 标记由视图决定。
    pub initially_open: Option<bool>,
}
#[derive(Debug)]
pub struct ListItem {
    pub source_range: Range<usize>,
    pub task: Option<TaskMarker>,
    pub blocks: Vec<Block>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskMarker {
    pub checked: bool,
    /// 包含方括号的三字节区间。
    pub source_range: Range<usize>,
}
impl TaskMarker {
    /// 只替换中间一个字节，保留缩进、项目编号与行尾空白；过期的勾选状态不能覆盖新编辑。
    pub fn toggle(&self, buf: &mut TextBuffer) -> bool {
        let ok = match buf.text().get(self.source_range.clone()) {
            Some("[ ]") => !self.checked,
            Some("[x]" | "[X]") => self.checked,
            _ => false,
        };
        let i = self.source_range.start;
        ok && buf.replace(i + 1..i + 2, if self.checked { " " } else { "x" })
    }
}
pub type Inlines = Vec<Inline>;
#[derive(Debug, Clone)]
pub struct Inline {
    pub text: String,
    pub style: InlineStyle,
    pub source_range: Range<usize>,
}
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct InlineStyle {
    /// 实时阅览补回的源语法，使用同一排版，仅降低颜色对比度。
    pub marker: bool,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub highlight: bool,
    pub link: Option<String>,
    pub link_title: Option<String>,
    /// 段落中的图片保留在原位置，不打断前后文字。
    pub image: Option<Box<Image>>,
    pub math: Option<Box<Math>>,
    pub line_break: Option<LineBreak>,
    pub align: Option<HtmlAlign>,
    pub script: Option<ScriptPosition>,
    pub underline: bool,
    pub kbd: bool,
    pub hidden: bool,
    pub footnote: Option<String>,
}
pub fn plain_text(spans: &[Inline]) -> String {
    spans.iter().map(|s| s.text.as_str()).collect()
}

// 仅在一个行内上下文中配对 ==。代码、转义符与 HTML 实体不能引入标记。
// 把标记本身分成独立段，才能支持 ==外层 **粗体**==，也能保留孤立的 ==。
fn highlights(input: Inlines, source: &str) -> Inlines {
    if !input.iter().any(|s| s.text.contains("==")) {
        return input;
    }
    let mut result = vec![];
    let mut open: Option<usize> = None;
    for span in input {
        let r = span.source_range.clone();
        if span.style.code
            || span.style.math.is_some()
            || span.style.image.is_some()
            || !span.text.contains("==")
            || source.get(r.clone()) != Some(&span.text)
        {
            result.push(span);
            continue;
        }
        let slice = |start, end| Inline {
            text: span.text[start..end].into(),
            style: span.style.clone(),
            source_range: r.start + start..r.start + end,
        };
        let mut from = 0;
        for (i, _) in span.text.match_indices("==") {
            if i > from {
                result.push(slice(from, i));
            }
            if let Some(index) = open.take() {
                if index + 1 == result.len() {
                    result.push(slice(i, i + 2));
                } else {
                    result.remove(index);
                    for part in &mut result[index..] {
                        part.style.highlight = true;
                    }
                }
            } else {
                open = Some(result.len());
                result.push(slice(i, i + 2));
            }
            from = i + 2;
        }
        if from < span.text.len() {
            result.push(slice(from, span.text.len()));
        }
    }
    result
}

/// 基于解析器给出的 UTF-8 区间补齐行内语法；不再用正则猜测嵌套的强调、链接或高亮。
/// 行首的块级标记由视图悬挂在左侧；这里仅负责一条物理行。
pub fn reveal_line(source: &str, range: Range<usize>, spans: &[Inline]) -> Inlines {
    let mut out = Vec::new();
    let mut cursor = range.start;
    let mut append = |r: Range<usize>, style: InlineStyle| {
        if let Some(text) = source.get(r.clone()) {
            out.push(Inline {
                text: text.into(),
                source_range: r,
                style,
            });
        }
    };
    let marker = || InlineStyle {
        marker: true,
        ..Default::default()
    };
    for span in spans {
        let mut r = span.source_range.clone();
        r.start = r.start.max(cursor);
        r.end = r.end.min(range.end);
        if r.start >= r.end {
            continue;
        }
        if span.style.code
            && let Some(raw) = source.get(r.clone())
        {
            r.start += raw.len() - raw.trim_start_matches('\u{60}').len();
            r.end = r
                .start
                .max(r.end - (raw.len() - raw.trim_end_matches('\u{60}').len()));
        }
        if r.start > cursor {
            append(cursor..r.start, marker());
        }
        cursor = r.end;
        let mut style = span.style.clone();
        style.hidden = false;
        style.line_break = None;
        if style.image.take().is_some()
            || style.math.take().is_some()
            || style.footnote.take().is_some()
        {
            style.marker = true;
        }
        append(r, style);
    }
    if cursor < range.end || range.is_empty() {
        append(cursor..range.end, marker());
    }
    out
}

fn paragraph(content: Inlines) -> BlockKind {
    if let [span] = content.as_slice() {
        if let Some(image) = &span.style.image
            && image.link.is_none()
        {
            return BlockKind::Image {
                url: image.url.clone(),
                alt: image.alt.clone(),
                title: image.title.clone(),
                width: image.width,
                height: image.height,
                align: image.align,
            };
        }
        if let Some(math) = &span.style.math
            && math.display
            && span.style.link.is_none()
        {
            return BlockKind::DisplayMath((**math).clone());
        }
        if span.style.hidden {
            return BlockKind::HiddenComment;
        }
    }
    BlockKind::Paragraph(content)
}

/// 解析器的 GFM 模式只覆盖独占一行的标记。直接读引用首行来兼容
/// Obsidian 的同行标题，并记录正文起点以免把标题再次渲染到正文中。
fn callout(source: &str, range: &Range<usize>) -> Option<(Callout, usize)> {
    let raw = &source[range.clone()];
    let first = raw.split_inclusive('\n').next()?;
    let marker = first
        .trim_start()
        .strip_prefix('>')?
        .trim_start()
        .strip_prefix("[!")?;
    let (name, title) = marker.split_once(']')?;
    let kind = match name.to_ascii_uppercase().as_str() {
        "NOTE" => CalloutKind::Note,
        "TIP" => CalloutKind::Tip,
        "IMPORTANT" => CalloutKind::Important,
        "WARNING" => CalloutKind::Warning,
        "CAUTION" => CalloutKind::Caution,
        _ => return None,
    };
    Some((
        Callout {
            kind,
            initially_open: match title.as_bytes().first() {
                Some(b'+') => Some(true),
                Some(b'-') => Some(false),
                _ => None,
            },
            title: title
                .strip_prefix(['+', '-'])
                .unwrap_or(title)
                .trim()
                .into(),
        },
        range.start + first.len(),
    ))
}

/// 使用显式栈，解析嵌套引用与列表时不递归扫描 Markdown 子串。
#[derive(Default)]
struct Frame<'a> {
    tag: Option<Tag<'a>>,
    range: Range<usize>,
    content: Inlines,
    blocks: Vec<Block>,
    callout: Option<Callout>,
    items: Vec<ListItem>,
    task: Option<TaskMarker>,
    rows: Vec<Vec<TableCell>>,
    cells: Vec<TableCell>,
    html: html::InlineTags,
}
impl Frame<'_> {
    /// 紧凑列表的子文本没有 Paragraph 事件；遇到嵌套块前需先结算它。
    fn flush(&mut self, source: &str) {
        if let (Some(a), Some(b)) = (self.content.first(), self.content.last()) {
            let source_range = a.source_range.start..b.source_range.end;
            let kind = paragraph(highlights(mem::take(&mut self.content), source));
            self.blocks.push(Block { source_range, kind });
        }
    }

    fn finish(mut self, parent: &mut Self, source: &str) {
        let range = self.range.clone();
        if matches!(
            self.tag,
            Some(Tag::Item | Tag::BlockQuote(_) | Tag::FootnoteDefinition(_))
        ) {
            self.flush(source);
        }
        html::group_details(&mut self.blocks);
        let kind = match self.tag.unwrap() {
            Tag::Paragraph => {
                if self.content.is_empty() {
                    return;
                }
                paragraph(highlights(self.content, source))
            }
            Tag::Heading { level, .. } => {
                let content = highlights(self.content, source);
                let level = level as u8;
                BlockKind::Heading { level, content }
            }
            Tag::CodeBlock(info) => code::block(source, &range, info, self.content),
            Tag::HtmlBlock => {
                html::expand(source, range, self.content, &mut parent.blocks);
                return;
            }
            Tag::BlockQuote(_) => BlockKind::BlockQuote {
                callout: self.callout,
                blocks: self.blocks,
            },
            Tag::FootnoteDefinition(label) => BlockKind::Footnote {
                label: label.into_string(),
                blocks: self.blocks,
            },
            Tag::List(start) => BlockKind::List {
                start,
                items: self.items,
            },
            Tag::Item => {
                parent.items.push(ListItem {
                    source_range: range,
                    task: self.task,
                    blocks: self.blocks,
                });
                return;
            }
            Tag::Table(alignments) => BlockKind::Table {
                alignments,
                rows: self.rows,
            },
            Tag::TableHead | Tag::TableRow => {
                parent.rows.push(self.cells);
                return;
            }
            Tag::TableCell => {
                let mut range = range;
                if range.end > 0 && source.as_bytes()[range.end - 1] == b'\n' {
                    range.end -= 1;
                    range.start = range.start.min(range.end);
                }
                // 空单元格也要保留可点击的源位置，不能把输入送到文档开头。
                if self.content.is_empty() {
                    self.content.push(Inline {
                        text: String::new(),
                        style: Default::default(),
                        source_range: range.start..range.start,
                    });
                }
                parent.cells.push(TableCell {
                    cell_range: range,
                    content: highlights(self.content, source),
                });
                return;
            }
            _ => return,
        };
        parent.blocks.push(Block {
            kind,
            source_range: range,
        });
    }
}

/// 局部重排后，未触及的块只平移坐标，保留已解析的样式、链接与嵌套结构。
/// 子块和文字命中区与顶层块共用全文坐标，移动时必须一起修改。
impl Block {
    fn shift(&mut self, delta: isize) {
        let shift = |r: &mut Range<usize>| {
            r.start = r.start.saturating_add_signed(delta);
            r.end = r.end.saturating_add_signed(delta);
        };
        let inline = |s: &mut Inline| {
            shift(&mut s.source_range);
            if let Some(m) = &mut s.style.math {
                shift(&mut m.raw);
            }
        };
        shift(&mut self.source_range);
        match &mut self.kind {
            BlockKind::Heading { content, .. } | BlockKind::Paragraph(content) => {
                content.iter_mut().for_each(inline)
            }
            BlockKind::DisplayMath(m) => shift(&mut m.raw),
            BlockKind::Frontmatter { body } => shift(body),
            BlockKind::CodeBlock { meta, .. } => meta.shift(shift),
            BlockKind::Details {
                summary, blocks, ..
            } => {
                summary.iter_mut().for_each(inline);
                blocks.iter_mut().for_each(|b| b.shift(delta));
            }
            BlockKind::HtmlGroup { blocks }
            | BlockKind::BlockQuote { blocks, .. }
            | BlockKind::Footnote { blocks, .. } => blocks.iter_mut().for_each(|b| b.shift(delta)),
            BlockKind::List { items, .. } => {
                for i in items {
                    shift(&mut i.source_range);
                    if let Some(task) = &mut i.task {
                        shift(&mut task.source_range);
                    }
                    i.blocks.iter_mut().for_each(|b| b.shift(delta));
                }
            }
            BlockKind::Table { rows, .. } => rows.iter_mut().flatten().for_each(|cell| {
                shift(&mut cell.cell_range);
                cell.content.iter_mut().for_each(inline);
            }),
            _ => {}
        }
    }
}

impl MarkdownDoc {
    /// 键入、撤销和重做共用的同步路径：替换覆盖到的完整块，不等防抖定时器。
    /// 一起解析前后相邻块，让刚输入的列表符、表格分隔线立即与上下文结合。
    /// 脚注和目录索引同步刷新，统计由上层异步完整解析统一校正。
    pub fn edit_blocks(
        &mut self,
        text: &str,
        old: Range<usize>,
        inserted: usize,
    ) -> (Range<usize>, usize) {
        let rebuild = |doc: &mut Self| {
            let previous = doc.blocks.len();
            *doc = Self::for_editor(text);
            (0..previous, doc.blocks.len())
        };
        if self.blocks.is_empty() {
            return rebuild(self);
        }
        let index = |n| {
            self.blocks
                .partition_point(|b| b.source_range.start <= n)
                .saturating_sub(1)
        };
        let first = index(old.start).saturating_sub(1);
        let end = (index(old.end) + 2).min(self.blocks.len());
        let delta = inserted as isize - old.len() as isize;
        let slice = if first < end {
            let from = self.blocks[first].source_range.start;
            self.blocks[end - 1]
                .source_range
                .end
                .checked_add_signed(delta)
                .filter(|&to| from <= to)
                .and_then(|to| text.get(from..to).map(|s| (from, s)))
        } else {
            None
        };
        let Some((from, slice)) = slice else {
            return rebuild(self);
        };
        // 普通段落打字不重跑整篇 Markdown。仅当切片可能消费全局引用、增删定义，
        // 或文首分隔符可能改变元数据边界时，重新解析全文核实跨块关系。
        let old_end = self.blocks[end - 1].source_range.end;
        let touches = |r: &Range<usize>| r.start <= old_end && r.end > from;
        let global = !self.notes.entries.is_empty() || !self.definitions.is_empty();
        if slice.contains("]:")
            || (global && slice.contains('['))
            || self.definitions.iter().any(touches)
            || self
                .notes
                .entries
                .iter()
                .any(|n| touches(&n.definition.raw) || n.duplicates.iter().any(|t| touches(&t.raw)))
            || (from == 0
                && (matches!(self.blocks[0].kind, BlockKind::Frontmatter { .. })
                    || text.starts_with("---") && frontmatter(text).is_some()))
        {
            return rebuild(self);
        }
        let mut part = Self::editor(slice, from == 0).blocks;
        let count = part.len();
        for b in &mut part {
            b.shift(from as isize);
        }
        if delta != 0 {
            for definition in &mut self.definitions {
                if definition.start >= old_end {
                    definition.start = definition.start.saturating_add_signed(delta);
                    definition.end = definition.end.saturating_add_signed(delta);
                }
            }
            for b in &mut self.blocks[end..] {
                b.shift(delta);
            }
        }
        let simple = index::plain_edit(&self.blocks[first..end], &part, &old, delta);
        self.blocks.splice(first..end, part);
        if simple {
            self.shift_index(text, old, inserted, count as isize - (end - first) as isize);
        } else {
            self.index(text);
        }
        (first..end, count)
    }

    /// CommonMark 会跳过段间空行、文末换行和引用定义；编辑器却必须能逐行落笔。
    /// 将解析器没有消费的物理行也放入同一张虚拟列表。块区间不含最后的 LF，
    /// 这样 “甲\n\n” 的三个光标位置不会在后台解析后合并成一个段落。
    pub fn for_editor(source: &str) -> Self {
        let mut doc = Self::editor(source, true);
        doc.index(source);
        doc
    }
    fn editor(source: &str, at_start: bool) -> Self {
        let mut doc = Self::parse_blocks(source, at_start);
        let mut rows = Vec::with_capacity(doc.blocks.len());
        let mut cursor = 0;
        let gap = |rows: &mut Vec<Block>, mut start: usize, until: usize| {
            while start < until {
                let end = source[start..]
                    .find('\n')
                    .map_or(source.len(), |n| start + n);
                rows.push(Block {
                    source_range: start..end,
                    kind: if doc
                        .definitions
                        .get(doc.definitions.partition_point(|r| r.end <= start))
                        .is_some_and(|r| r.start < end)
                    {
                        BlockKind::HiddenDefinition
                    } else {
                        BlockKind::LiteralLine
                    },
                });
                start = end + 1;
            }
        };
        let mut blocks = doc.blocks.into_iter().peekable();
        while let Some(mut block) = blocks.next() {
            // 同行的 details 尾文、HTML 标题和正文只拥有一条可编辑物理行。
            let mut siblings = vec![];
            let mut end = block.source_range.end;
            while blocks.peek().is_some_and(|b| {
                b.source_range.start >= end
                    && !source[..end].ends_with('\n')
                    && !source[end..b.source_range.start].contains('\n')
            }) {
                let next = blocks.next().unwrap();
                end = next.source_range.end;
                siblings.push(next);
            }
            if !siblings.is_empty() {
                let start = block.source_range.start;
                siblings.insert(0, block);
                block = Block {
                    source_range: start..end,
                    kind: BlockKind::HtmlGroup { blocks: siblings },
                };
            }
            let r = &mut block.source_range;
            let start = source[..r.start].rfind('\n').map_or(0, |n| n + 1);
            gap(&mut rows, cursor, start);
            // 列表等容器的事件范围有时吞掉尾部空白；只把最后一个有内容的行交给它。
            let last = r.start + source[r.clone()].trim_end().len();
            r.start = start;
            r.end = source[last..].find('\n').map_or(source.len(), |n| last + n);
            cursor = r.end + 1;
            rows.push(block);
        }
        gap(&mut rows, cursor, source.len() + 1);
        doc.blocks = rows;
        doc
    }

    pub fn parse(source: &str) -> Self {
        let mut doc = Self::parse_blocks(source, true);
        doc.index(source);
        doc
    }

    fn parse_blocks(full: &str, at_start: bool) -> Self {
        let front = at_start.then(|| frontmatter(full)).flatten();
        let base = front.as_ref().map_or(0, |b| b.source_range.end);
        let source = &full[base..];
        let opts = Options::ENABLE_TABLES
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_GFM;
        let masked = math::mask(source, opts);
        let parser = Parser::new_ext(&masked, opts | Options::ENABLE_MATH);
        let paths: HashMap<_, _> = parser
            .reference_definitions()
            .iter()
            .filter_map(|(id, d)| {
                let (_, raw) = source[d.span.clone()].split_once("]:")?;
                let path = windows_path(raw)?;
                Some((unicase::UniCase::new(id.to_owned()), path))
            })
            .collect();
        let destination = |dest: pulldown_cmark::CowStr<'_>, id: &str, raw: &str| {
            if !dest.starts_with('\\') && dest.as_bytes().get(1) != Some(&b':') {
                return dest.into_string();
            }
            let path = if id.is_empty() {
                raw.strip_suffix(')')
                    .and_then(|s| s.rsplit_once("]("))
                    .and_then(|(_, s)| windows_path(s))
            } else {
                paths.get(&unicase::UniCase::new(id.to_owned())).copied()
            };
            path.map_or_else(|| dest.into_string(), str::to_owned)
        };
        let mut doc = Self {
            definitions: parser
                .reference_definitions()
                .iter()
                .map(|(_, d)| base + d.span.start..base + d.span.end)
                .collect(),
            ..Default::default()
        };
        doc.definitions.sort_unstable_by_key(|r| r.start);
        let mut stack = vec![Frame::default()];
        let mut styles = vec![InlineStyle::default()];
        let mut skip_to = 0;
        let mut images = vec![];
        let mut skipped = 0;
        for (event, range) in parser.into_offset_iter() {
            // 过深子树只保留原文，限制索引、移位和析构的递归深度。
            if skipped > 0 {
                match event {
                    Event::Start(_) => skipped += 1,
                    Event::End(_) => skipped -= 1,
                    _ => {}
                }
                continue;
            }
            if stack.len() + styles.len() >= 96 && matches!(event, Event::Start(_)) {
                skipped = 1;
                stack.last_mut().unwrap().content.push(Inline {
                    text: source[range.clone()].into(),
                    source_range: range,
                    style: Default::default(),
                });
                continue;
            }
            let current = stack.last_mut().unwrap();
            match event {
                Event::Start(
                    tag @ (Tag::Strong
                    | Tag::Emphasis
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }),
                ) => {
                    let mut style = styles.last().unwrap().clone();
                    match tag {
                        Tag::Strong => style.bold = true,
                        Tag::Emphasis => style.italic = true,
                        Tag::Strikethrough => style.strike = true,
                        Tag::Link {
                            dest_url,
                            title,
                            id,
                            ..
                        } => {
                            let url = destination(dest_url, &id, &source[range.clone()]);
                            style.link = html::valid_url(&url).then_some(url);
                            style.link_title = (!title.is_empty()).then(|| title.into_string());
                        }
                        Tag::Image {
                            dest_url,
                            title,
                            id,
                            ..
                        } => {
                            current.html.apply(&mut style);
                            let raw = &source[range.clone()];
                            let wiki = raw
                                .strip_prefix("![[")
                                .and_then(|s| s.strip_suffix("]]"))
                                .filter(|_| masked[range.clone()].starts_with("![]("));
                            let url = wiki.map_or_else(
                                || destination(dest_url, &id, raw),
                                |body| body.split('|').next().unwrap().trim().to_owned(),
                            );
                            style.image = Some(Box::new(Image {
                                url: if html::valid_url(&url) {
                                    url
                                } else {
                                    String::new()
                                },
                                alt: String::new(),
                                title: title.into_string(),
                                link: style.link.clone(),
                                width: None,
                                height: None,
                                align: style.align,
                            }));
                            images.push((current.content.len(), range, wiki));
                        }
                        _ => unreachable!(),
                    }
                    styles.push(style);
                }
                Event::End(
                    end @ (TagEnd::Strong
                    | TagEnd::Emphasis
                    | TagEnd::Strikethrough
                    | TagEnd::Link
                    | TagEnd::Image),
                ) => {
                    let mut style = styles.pop().unwrap();
                    if end == TagEnd::Image
                        && let Some((from, r, wiki)) = images.pop()
                        && r.start >= skip_to
                    {
                        let mut text = plain_text(&current.content[from..]);
                        current.content.truncate(from);
                        if let Some(image) = &mut style.image {
                            if let Some(body) = wiki {
                                text = body.into();
                                image.caption(&mut text);
                                text = text
                                    .split_once('|')
                                    .map_or_else(|| image.url.clone(), |(_, alt)| alt.to_owned());
                            } else if !source[r.clone()].contains(r"\|") {
                                image.caption(&mut text);
                            }
                            image.alt.clone_from(&text);
                        }
                        current.content.push(Inline {
                            text,
                            style,
                            source_range: r,
                        });
                    }
                }
                Event::Start(tag) => {
                    current.flush(source);
                    let mut frame = Frame::default();
                    if let Tag::BlockQuote(kind) = tag {
                        if let Some((note, end)) = callout(source, &range) {
                            frame.callout = Some(note);
                            skip_to = end;
                        } else {
                            frame.callout = kind.map(|kind| Callout {
                                kind,
                                title: String::new(),
                                initially_open: None,
                            });
                        }
                    }
                    frame.range = range;
                    frame.tag = Some(tag);
                    stack.push(frame);
                }
                Event::End(_) => {
                    let frame = stack.pop().unwrap();
                    frame.finish(stack.last_mut().unwrap(), source);
                }
                Event::Rule => {
                    current.flush(source);
                    current.blocks.push(Block {
                        kind: BlockKind::Rule,
                        source_range: range,
                    });
                }
                Event::TaskListMarker(checked) => {
                    if let Some(item) = stack
                        .iter_mut()
                        .rev()
                        .find(|f| matches!(f.tag, Some(Tag::Item)))
                    {
                        item.task = Some(TaskMarker {
                            checked,
                            source_range: range,
                        });
                    }
                }
                _ if range.start < skip_to => {}
                leaf => {
                    let mut style = styles.last().unwrap().clone();
                    if let Event::InlineHtml(raw) = leaf {
                        current.html.token(&raw, range, style, &mut current.content);
                        continue;
                    }
                    current.html.apply(&mut style);
                    let text = match leaf {
                        Event::Text(s) if masked.get(range.clone()) == Some(s.as_ref()) => {
                            source[range.clone()].into()
                        }
                        Event::Text(s) | Event::Html(s) => s.into_string(),
                        Event::InlineMath(_) | Event::DisplayMath(_) => {
                            if !current.html.is_active() && !style.hidden {
                                style.math = Some(Box::new(math::formula(
                                    source,
                                    range.clone(),
                                    matches!(leaf, Event::DisplayMath(_)),
                                )));
                            }
                            source[range.clone()].into()
                        }
                        Event::Code(s) => {
                            style.code = true;
                            s.into_string()
                        }
                        Event::SoftBreak | Event::HardBreak => {
                            style.line_break = Some(if matches!(leaf, Event::HardBreak) {
                                LineBreak::Hard
                            } else {
                                LineBreak::Soft
                            });
                            "\n".into()
                        }
                        Event::FootnoteReference(label) => {
                            style.footnote = Some(label.to_string());
                            format!("[{label}]")
                        }
                        _ => continue,
                    };
                    current.content.push(Inline {
                        text: if style.hidden { String::new() } else { text },
                        style,
                        source_range: range,
                    });
                }
            }
        }
        doc.blocks = stack.pop().unwrap().blocks;
        html::group_details(&mut doc.blocks);
        if let Some(front) = front {
            for block in &mut doc.blocks {
                block.shift(base as isize);
            }
            doc.blocks.insert(0, front);
        }
        doc
    }
}

/// 只接受文首单个非空 YAML 映射。事件验证不构造值树，也不递归展开锚点。
fn frontmatter(src: &str) -> Option<Block> {
    use granit_parser::{Event as Y, Parser as Yaml};
    let mut lines = src.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end() != "---" {
        return None;
    }
    let mut end = first.len();
    for line in lines {
        if end + line.len() > 64 * 1024 {
            return None;
        }
        if matches!(line.trim_end(), "---" | "...") {
            let body = first.len()..end;
            let mut mapping = false;
            let mut scalar = false;
            let mut depth = 0;
            for event in Yaml::new_from_str(&src[body.clone()]) {
                match event.ok()?.0 {
                    Y::MappingStart { .. } => {
                        mapping = true;
                        depth += 1;
                    }
                    Y::SequenceStart { .. } if depth > 0 => depth += 1,
                    Y::MappingEnd { .. } | Y::SequenceEnd { .. } => depth -= 1,
                    Y::Scalar { .. } if depth > 0 => scalar = true,
                    Y::Scalar { .. } | Y::SequenceStart { .. } => return None,
                    _ => {}
                }
                if depth > 64 {
                    return None;
                }
            }
            return (mapping && scalar).then_some(Block {
                source_range: 0..end + line.len(),
                kind: BlockKind::Frontmatter { body },
            });
        }
        end += line.len();
    }
    None
}
#[cfg(test)]
mod tests;
