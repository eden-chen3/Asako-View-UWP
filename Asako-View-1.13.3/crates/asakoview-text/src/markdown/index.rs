//! 文档索引唯一持有的是坐标，不复制段落或脚注正文。嵌套块也指向所属虚拟行。
use super::*;
use unicase::UniCase;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockTarget {
    pub top: usize,
    pub raw: Range<usize>,
}

#[derive(Debug)]
pub struct Note {
    pub label: String,
    /// 孤立定义没有编号，重复定义不覆盖首次声明。
    pub number: Option<usize>,
    pub definition: BlockTarget,
    pub duplicates: Vec<BlockTarget>,
    pub references: Vec<BlockTarget>,
}

#[derive(Debug, Default)]
pub struct NoteIndex {
    pub entries: Vec<Note>,
    /// 按正文第一次引用排序的 entries 下标，孤立定义不进文末列表。
    pub order: Vec<usize>,
    labels: HashMap<UniCase<String>, usize>,
}
impl NoteIndex {
    pub fn get(&self, label: &str) -> Option<&Note> {
        self.labels
            .get(&UniCase::new(label.to_owned()))
            .map(|&i| &self.entries[i])
    }
    fn define(&mut self, label: &str, definition: BlockTarget) {
        let id = *self
            .labels
            .entry(UniCase::new(label.to_owned()))
            .or_insert(self.entries.len());
        if let Some(note) = self.entries.get_mut(id) {
            note.duplicates.push(definition);
        } else {
            self.entries.push(Note {
                label: label.to_owned(),
                number: None,
                definition,
                duplicates: vec![],
                references: vec![],
            });
        }
    }
}

/// 与 GitHub 相同，保留字母、数字、组合音标、连接符和 ASCII 连字符；每个空格变一横。
pub fn github_slug(title: &str) -> String {
    title
        .to_lowercase()
        .chars()
        .filter_map(|c| {
            if c == ' ' {
                return Some('-');
            }
            let cat = unicode_general_category::get_general_category(c).abbreviation();
            (c == '-' || cat == "Pc" || cat.starts_with(['L', 'N', 'M'])).then_some(c)
        })
        .collect()
}

#[derive(Default)]
struct Index {
    notes: NoteIndex,
    outline: Vec<TextOutlineItem>,
    anchors: HashMap<String, BlockTarget>,
    suffix: HashMap<String, usize>,
    refs: Vec<(String, BlockTarget)>,
}
impl Index {
    fn spans(&mut self, spans: &[Inline], top: usize) {
        for span in spans {
            if let Some(label) = &span.style.footnote {
                self.refs.push((
                    label.clone(),
                    BlockTarget {
                        top,
                        raw: span.source_range.clone(),
                    },
                ));
            }
        }
    }
    fn visit(&mut self, block: &Block, top: usize, lines: &[usize]) {
        let target = BlockTarget {
            top,
            raw: block.source_range.clone(),
        };
        match &block.kind {
            BlockKind::Heading { level, content } => {
                self.spans(content, top);
                let title = plain_text(content);
                let byte_offset = target.raw.start;
                let root = github_slug(&title);
                let mut slug = root.clone();
                // 同时避开天然带 -1 的标题，连续重复标题只作线性次探测。
                while self.anchors.contains_key(&slug) {
                    let n = self.suffix.entry(root.clone()).or_default();
                    *n += 1;
                    slug = format!("{root}-{n}");
                }
                self.anchors.insert(slug, target);
                self.outline.push(TextOutlineItem {
                    title,
                    level: *level,
                    byte_offset,
                    line: lines
                        .partition_point(|&n| n <= byte_offset)
                        .saturating_sub(1),
                });
            }
            BlockKind::Paragraph(spans) => self.spans(spans, top),
            BlockKind::List { items, .. } => {
                for child in items.iter().flat_map(|i| &i.blocks) {
                    self.visit(child, top, lines);
                }
            }
            BlockKind::Table { rows, .. } => {
                for cell in rows.iter().flatten() {
                    self.spans(cell, top);
                }
            }
            BlockKind::Footnote { blocks, .. }
            | BlockKind::BlockQuote { blocks, .. }
            | BlockKind::Details { blocks, .. }
            | BlockKind::HtmlGroup { blocks } => {
                if let BlockKind::Footnote { label, .. } = &block.kind {
                    self.notes.define(label, target);
                }
                if let BlockKind::Details { summary, .. } = &block.kind {
                    self.spans(summary, top);
                }
                for child in blocks {
                    self.visit(child, top, lines);
                }
            }
            _ => {}
        }
    }
}

/// 窗口两端可能带上未改动的相邻标题。先排除原文范围不变的标题，
/// 再判断中间是否全是无索引项；新出现或被吞并的标题仍走完整索引。
pub(super) fn plain_edit(
    mut before: &[Block],
    mut after: &[Block],
    old: &Range<usize>,
    delta: isize,
) -> bool {
    let same_heading = |a: &Block, b: &Block, shift: isize| {
        matches!(a.kind, BlockKind::Heading { .. })
            && matches!(b.kind, BlockKind::Heading { .. })
            && a.source_range.start.checked_add_signed(shift) == Some(b.source_range.start)
            && a.source_range.len() == b.source_range.len()
    };
    if let ([a, left @ ..], [b, right @ ..]) = (before, after)
        && a.source_range.end < old.start
        && same_heading(a, b, 0)
    {
        (before, after) = (left, right);
    }
    if let ([left @ .., a], [right @ .., b]) = (before, after)
        && a.source_range.start > old.end
        && same_heading(a, b, delta)
    {
        (before, after) = (left, right);
    }
    before.iter().chain(after).all(|block| match &block.kind {
        BlockKind::Paragraph(spans) => spans.iter().all(|s| s.style.footnote.is_none()),
        BlockKind::LiteralLine
        | BlockKind::Image { .. }
        | BlockKind::Rule
        | BlockKind::CodeBlock { .. }
        | BlockKind::DisplayMath(_)
        | BlockKind::HiddenComment => true,
        _ => false,
    })
}

impl MarkdownDoc {
    /// 普通段落不改变标题、编号和引用关系。只平移后面的目标，不重新生成 slug 或扫描正文。
    pub(super) fn shift_index(
        &mut self,
        text: &str,
        old: Range<usize>,
        inserted: usize,
        blocks: isize,
    ) {
        let bytes = inserted as isize - old.len() as isize;
        let first = self.line_starts.partition_point(|&n| n <= old.start);
        let tail = self.line_starts.partition_point(|&n| n <= old.end);
        let added = text[old.start..old.start + inserted]
            .match_indices('\n')
            .map(|(i, _)| old.start + i + 1);
        let n = self.line_starts.len();
        if bytes != 0 {
            for at in &mut self.line_starts[tail..] {
                *at = at.saturating_add_signed(bytes);
            }
        }
        self.line_starts.splice(first..tail, added);
        let lines = self.line_starts.len() as isize - n as isize;
        if bytes == 0 && lines == 0 && blocks == 0 {
            return;
        }
        let from = self
            .outline
            .partition_point(|item| item.byte_offset < old.end);
        for item in &mut self.outline[from..] {
            item.byte_offset = item.byte_offset.saturating_add_signed(bytes);
            item.line = item.line.saturating_add_signed(lines);
        }
        let shift = |target: &mut BlockTarget| {
            if target.raw.start >= old.end {
                target.top = target.top.saturating_add_signed(blocks);
                target.raw.start = target.raw.start.saturating_add_signed(bytes);
                target.raw.end = target.raw.end.saturating_add_signed(bytes);
            }
        };
        self.anchors.values_mut().for_each(shift);
        for note in &mut self.notes.entries {
            shift(&mut note.definition);
            note.duplicates
                .iter_mut()
                .chain(&mut note.references)
                .for_each(shift);
        }
    }

    pub(super) fn index(&mut self, source: &str) {
        self.line_starts = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let mut index = Index::default();
        for (top, block) in self.blocks.iter().enumerate() {
            index.visit(block, top, &self.line_starts);
        }
        let mut notes = index.notes;
        for (label, target) in index.refs {
            if let Some(&id) = notes.labels.get(&UniCase::new(label)) {
                let note = &mut notes.entries[id];
                if note.number.is_none() {
                    notes.order.push(id);
                    note.number = Some(notes.order.len());
                }
                note.references.push(target);
            }
        }
        self.notes = notes;
        self.anchors = index.anchors;
        self.outline = index.outline;
    }
}
