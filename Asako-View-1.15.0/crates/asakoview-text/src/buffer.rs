//! 统一坐标：区间左闭右开，行、列均从 0 开始。列是 Unicode 标量数，
//! GPUI/IME 传入的 UTF-16 码元位置另走专门的转换，不能直接当作字节下标。
use crate::encoding::{LineEnding, MixedEndings, normalize};
use std::{ops::Range, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextMatch {
    pub range: Range<usize>,
    pub line: usize,
}

#[derive(Default, Debug, Clone, Copy)]
struct Line {
    byte: usize,
    utf16: usize,
}

#[derive(Debug)]
struct Edit {
    start: usize,
    removed: String,
    removed_endings: Vec<LineEnding>,
    inserted: String,
    // 离散修改（例如逐行插列）重放时也要恢复夹在修改之间的原始行尾。
    inserted_endings: Vec<LineEnding>,
    before: u64,
    after: u64,
}
impl Edit {
    // 仅合并连续输入、同一段 IME 的反复替换、连续退格或 Delete。
    fn merge(&mut self, next: &Self) -> bool {
        if next.start == self.start + self.inserted.len() && next.removed.is_empty() {
            self.inserted.push_str(&next.inserted);
        } else if next.start == self.start && next.removed == self.inserted {
            self.inserted.clone_from(&next.inserted);
        } else if self.inserted.is_empty()
            && next.inserted.is_empty()
            && next.start + next.removed.len() == self.start
        {
            self.start = next.start;
            self.removed.insert_str(0, &next.removed);
            self.removed_endings
                .splice(0..0, next.removed_endings.iter().copied());
        } else {
            return false;
        }
        self.after = next.after;
        true
    }
}

/// 稀疏前缀和：端点查询最多补数 4 KiB，即便整篇只有一行也不在绘制时遍历全文。
/// 首尾均有哨兵，编辑只重数首尾残片和插入文本，后续检查点仅平移累计值。
#[derive(Debug, Default, Clone, Copy)]
struct Count {
    byte: usize,
    chars: usize,
    han: usize,
}
impl Count {
    fn advance(&mut self, part: &str) {
        self.byte += part.len();
        for ch in part.chars() {
            self.chars += 1;
            self.han += usize::from(crate::outline::is_han(ch));
        }
    }

    fn update(points: &mut Vec<Self>, text: &str, old: Range<usize>, len: usize) {
        // 连同相邻短片一起合并，避免每敲一个字就永久增加一个检查点。
        let first = points
            .partition_point(|p| p.byte < old.start)
            .saturating_sub(1);
        let last = points
            .partition_point(|p| p.byte <= old.end)
            .min(points.len() - 1);
        let previous = points[last];
        let end = previous.byte - old.len() + len;
        let mut at = points[first];
        let mut patch = vec![];
        while at.byte < end {
            // 把余量均摊给剩余片段。若每次都切满 4 KiB，连续在文首输入
            // 会在第一个检查点后堆出大量只有一个字的碎片。
            let remaining = end - at.byte;
            let n = remaining.div_ceil(4096);
            let next = text.floor_char_boundary(at.byte + remaining.div_ceil(n));
            at.advance(&text[at.byte..next]);
            patch.push(at);
        }
        for p in &mut points[last + 1..] {
            p.byte = p.byte - previous.byte + at.byte;
            p.chars = p.chars - previous.chars + at.chars;
            p.han = p.han - previous.han + at.han;
        }
        points.splice(first + 1..last + 1, patch);
    }
}

#[derive(Debug)]
pub struct TextBuffer {
    text: Arc<String>,
    lines: Vec<Line>,
    counts: Option<Vec<Count>>,
    pub(crate) mixed: Option<(LineEnding, MixedEndings)>,
    revision: u64,
    saved_revision: u64,
    // undo 会回到旧版本号，新分支必须从历史最大值往后分配，不能撞上旧存盘点。
    serial: u64,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    merging: bool,
}
impl Default for TextBuffer {
    fn default() -> Self {
        Self::new("")
    }
}
impl TextBuffer {
    pub fn new(text: &str) -> Self {
        Self::from_normalized(normalize(text))
    }
    /// 解码器已统一换行，直接接收正文所有权；其它调用仍从 new 进入。
    pub(crate) fn from_normalized(text: String) -> Self {
        debug_assert!(!text.contains('\r'));
        let mut lines = vec![Line::default()];
        lines.extend(Self::starts(&text, Line::default()));
        Self {
            text: Arc::new(text),
            lines,
            counts: None,
            mixed: None,
            revision: 0,
            saved_revision: 0,
            serial: 0,
            undo: vec![],
            redo: vec![],
            merging: false,
        }
    }
    fn starts(text: &str, start: Line) -> impl Iterator<Item = Line> + '_ {
        let mut utf16 = start.utf16;
        text.char_indices().filter_map(move |(i, ch)| {
            utf16 += ch.len_utf16();
            (ch == '\n').then_some(Line {
                byte: start.byte + i + 1,
                utf16,
            })
        })
    }
    /// 只给可编辑 Markdown 建索引，不给普通文本、代码或电子书增加每行开销。
    pub fn index_counts(&mut self, enabled: bool) {
        if !enabled {
            self.counts = None;
        } else if self.counts.is_none() {
            let mut points = vec![Count::default()];
            Count::update(&mut points, &self.text, 0..0, self.text.len());
            self.counts = Some(points);
        }
    }
    /// 返回原始 UTF-8 两个边界之间的 Unicode 标量与汉字数，不复制选区。
    pub fn counts(&self, range: Range<usize>) -> (usize, usize) {
        let prefix = |end: usize| {
            let mut base = Count::default();
            if let Some(points) = &self.counts {
                base = points[points.partition_point(|p| p.byte <= end) - 1];
            }
            base.advance(&self.text[base.byte..end]);
            base
        };
        if self.counts.is_none() {
            let mut n = Count::default();
            n.advance(&self.text[range]);
            return (n.chars, n.han);
        }
        let (a, b) = (prefix(range.start), prefix(range.end));
        (b.chars - a.chars, b.han - a.han)
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    /// 与搜索线程共享正文的现有分配。只有仍有人读取旧版时，首次编辑才复制。
    pub fn snapshot(&self) -> Arc<String> {
        Arc::clone(&self.text)
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn saved_revision(&self) -> u64 {
        self.saved_revision
    }
    pub fn is_dirty(&self) -> bool {
        self.revision != self.saved_revision
    }
    /// 后台写入完成时，当前版本可能已前进；只能标记实际写入磁盘的快照。
    pub fn saved_snapshot(&mut self, revision: u64) {
        self.saved_revision = revision;
    }
    /// 起点、将删除的字节数与重放的字节数，供所有共享视图同步光标。
    pub fn history_change(&self, redo: bool) -> Option<(usize, usize, usize)> {
        let e = if redo {
            self.redo.last()
        } else {
            self.undo.last()
        }?;
        let (a, b) = (e.removed.len(), e.inserted.len());
        Some(if redo {
            (e.start, a, b)
        } else {
            (e.start, b, a)
        })
    }
    pub fn mark_saved(&mut self) {
        self.saved_snapshot(self.revision);
        self.end_edit_group();
    }
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }
    pub fn line_start(&self, row: usize) -> Option<usize> {
        self.lines.get(row).map(|l| l.byte)
    }
    pub fn line_range(&self, row: usize) -> Option<Range<usize>> {
        let start = self.line_start(row)?;
        Some(start..self.line_start(row + 1).map_or(self.text.len(), |n| n - 1))
    }
    pub fn line(&self, row: usize) -> Option<&str> {
        Some(&self.text[self.line_range(row)?])
    }
    pub fn line_of(&self, byte: usize) -> usize {
        self.lines.partition_point(|l| l.byte <= byte) - 1
    }
    pub fn byte_to_line_col(&self, byte: usize) -> (usize, usize) {
        let row = self.line_of(byte);
        (
            row,
            self.text[self.lines[row].byte..self.text.floor_char_boundary(byte)]
                .chars()
                .count(),
        )
    }
    pub fn line_col_to_byte(&self, row: usize, col: usize) -> usize {
        let Some(line) = self.line(row) else {
            return self.text.len();
        };
        self.lines[row].byte + line.char_indices().nth(col).map_or(line.len(), |(i, _)| i)
    }
    pub fn byte_to_utf16(&self, byte: usize) -> usize {
        let start = self.lines[self.line_of(byte)];
        start.utf16
            + self.text[start.byte..self.text.floor_char_boundary(byte)]
                .encode_utf16()
                .count()
    }
    /// 非法的半个代理对、半个 UTF-8 字符均向前吸附，越界则落到文末。
    pub fn utf16_to_byte(&self, offset: usize) -> usize {
        let row = self.lines.partition_point(|l| l.utf16 <= offset) - 1;
        let mut pos = self.lines[row];
        for ch in self.text[pos.byte..].chars() {
            pos.utf16 += ch.len_utf16();
            if pos.utf16 > offset {
                break;
            }
            pos.byte += ch.len_utf8();
        }
        pos.byte
    }

    /// 仅扫描增删片段的字符。后续各行直接平移两个坐标，避免每敲一字解码整本书。
    fn apply(
        &mut self,
        range: Range<usize>,
        inserted: &str,
        restore: Option<&[LineEnding]>,
    ) -> Vec<LineEnding> {
        let start = Line {
            byte: range.start,
            utf16: self.byte_to_utf16(range.start),
        };
        let removed_units = self.text[range.clone()].encode_utf16().count();
        let added_units = inserted.encode_utf16().count();
        let first = self.line_of(range.start) + 1;
        let tail = self.line_of(range.end) + 1;
        if range.len() != inserted.len() || removed_units != added_units {
            for l in &mut self.lines[tail..] {
                l.byte = l.byte - range.len() + inserted.len();
                l.utf16 = l.utf16 - removed_units + added_units;
            }
        }
        let trailing = self.lines.len() - tail;
        self.lines
            .splice(first..tail, Self::starts(inserted, start));
        Arc::make_mut(&mut self.text).replace_range(range.clone(), inserted);
        if let Some(points) = &mut self.counts {
            Count::update(points, &self.text, range, inserted.len());
        }
        // 每个非首行的行起点，对应它前面的一个换行。撤销用原记录，新增默认沿用首行。
        let added = self.lines.len() - trailing - first;
        if (first != tail || added != 0)
            && let Some((default, rows)) = &self.mixed
        {
            let endings = restore
                .unwrap_or_default()
                .iter()
                .copied()
                .chain(std::iter::repeat(*default))
                .take(added);
            return rows.splice(first - 1..tail - 1, endings);
        }
        Vec::new()
    }

    /// 返回是否改变了正文。过期或切断字符的选区会被拒绝。
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> bool {
        self.edit(range, text, false)
    }
    pub fn replace_merged(&mut self, range: Range<usize>, text: &str) -> bool {
        self.edit(range, text, true)
    }
    /// 光标移动、结束输入法合成或一次输入停顿时由调用方划分撤销单元。
    pub fn end_edit_group(&mut self) {
        self.merging = false;
    }
    fn edit(&mut self, range: Range<usize>, text: &str, merge: bool) -> bool {
        self.edit_with_endings(range, text, merge, Vec::new())
    }

    /// 按源码顺序拼成一次替换。未改区间直接借用原文，并复制其物理行尾；
    /// 不能对十万行逐次调用 replace（会反复平移后缀并产生十万次撤销）。
    pub fn replace_parts(&mut self, parts: &[(Range<usize>, String)]) -> bool {
        let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
            return false;
        };
        let mut at = first.0.start;
        let mut text = String::new();
        let mut endings = Vec::new();
        let mixed = self
            .mixed
            .as_ref()
            .and_then(|(default, rows)| Some((*default, rows.snapshot()?)));
        for (range, value) in parts {
            let Some(gap) = self.text.get(at..range.start) else {
                return false;
            };
            if self.text.get(range.clone()).is_none() {
                return false;
            }
            text.push_str(gap);
            text.push_str(value);
            if let Some((default, rows)) = &mixed {
                endings.extend_from_slice(&rows[self.line_of(at)..self.line_of(range.start)]);
                let count = normalize(value).matches('\n').count();
                let row = self.line_of(range.start);
                let keep = count.min(self.line_of(range.end) - row);
                endings.extend_from_slice(&rows[row..row + keep]);
                endings.extend(std::iter::repeat_n(*default, count - keep));
            }
            at = range.end;
        }
        self.edit_with_endings(first.0.start..last.0.end, &text, false, endings)
    }

    fn edit_with_endings(
        &mut self,
        range: Range<usize>,
        text: &str,
        merge: bool,
        inserted_endings: Vec<LineEnding>,
    ) -> bool {
        let Some(old) = self.text.get(range.clone()) else {
            return false;
        };
        let inserted = normalize(text);
        if old == inserted {
            return false;
        }
        self.serial += 1;
        let mut edit = Edit {
            removed_endings: vec![],
            inserted_endings,
            start: range.start,
            removed: old.to_owned(),
            inserted,
            before: self.revision,
            after: self.serial,
        };
        edit.removed_endings = self.apply(range, &edit.inserted, Some(&edit.inserted_endings));
        self.revision = self.serial;
        self.redo.clear();
        if !(merge && self.merging && self.undo.last_mut().is_some_and(|prev| prev.merge(&edit))) {
            self.undo.push(edit);
        }
        self.merging = merge;
        true
    }
    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.undo.pop() else {
            return false;
        };
        self.apply(
            edit.start..edit.start + edit.inserted.len(),
            &edit.removed,
            Some(&edit.removed_endings),
        );
        self.revision = edit.before;
        self.redo.push(edit);
        self.end_edit_group();
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        self.apply(
            edit.start..edit.start + edit.removed.len(),
            &edit.inserted,
            Some(&edit.inserted_endings),
        );
        self.revision = edit.after;
        self.undo.push(edit);
        self.end_edit_group();
        true
    }

    pub fn search(&self, query: &str) -> Vec<TextMatch> {
        Self::search_text(&self.text, query)
    }

    /// 对已规范化为 LF 的正文快照搜索。后台检索只需要字节范围和行号，
    /// 不必为每次按键重建 TextBuffer 的全文副本、UTF-16 索引和撤销结构。
    pub fn search_text(text: &str, query: &str) -> Vec<TextMatch> {
        if query.is_empty() {
            return vec![];
        }
        let mut scanned = 0;
        let mut line = 0;
        let mut record = |range: Range<usize>| {
            line += text[scanned..range.start].matches('\n').count();
            scanned = range.start;
            TextMatch { range, line }
        };
        // 常见汉字和数字原样匹配。其它字符仍走下面完整的大小写映射，
        // 例如纯小写 ASCII 也可能匹配到小写后字节长度变化的字符。
        if query
            .chars()
            .all(|ch| matches!(ch, '\u{3400}'..='\u{9fff}' | '0'..='9'))
        {
            return text
                .match_indices(query)
                .map(|(i, s)| record(i..i + s.len()))
                .collect();
        }
        // 查询与正文共用逐字符映射，避免词尾 Σ 的上下文小写与逐字转换不一致。
        let fold = |ch: char| if ch == 'ς' { 'σ' } else { ch }.to_lowercase();
        let query: String = normalize(query).chars().flat_map(fold).collect();
        // İ 等字符小写后可能改变字节数。只为长度变化记录校正点，不能用小写串
        // 的下标直接切原文，也无需为几百万个等长汉字各存一条映射。
        let mut folded = String::with_capacity(text.len());
        let mut offsets = vec![(0, 0)];
        for (i, ch) in text.char_indices() {
            let from = folded.len();
            folded.extend(fold(ch));
            if folded.len() - from != ch.len_utf8() {
                offsets.push((from, i));
                offsets.push((folded.len(), i + ch.len_utf8()));
            }
        }
        let original = |pos: usize, end: bool| {
            let idx = offsets.partition_point(|&(f, _)| f <= pos) - 1;
            let (f, b) = offsets[idx];
            if idx % 2 != 0 && pos > f {
                if end { offsets[idx + 1].1 } else { b }
            } else {
                b + (pos - f)
            }
        };
        folded
            .match_indices(&query)
            .map(|(i, s)| {
                let start = original(i, false);
                record(start..original(i + s.len(), true))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalized_keeps_storage_and_utf16_offsets() {
        let raw = "一😀\r\n二\r末\n";
        let text = crate::decode(raw.as_bytes()).unwrap().text;
        let ptr = text.as_ptr();
        let buf = TextBuffer::from_normalized(text);
        let old = TextBuffer::new(raw);
        assert_eq!(ptr, buf.text().as_ptr());
        assert_eq!(buf.text(), old.text());
        for i in 0..=old.text().len() {
            assert_eq!(buf.byte_to_utf16(i), old.byte_to_utf16(i));
            assert_eq!(buf.byte_to_line_col(i), old.byte_to_line_col(i));
        }
    }
    #[test]
    fn light_search_tracks_lines_and_unicode_ranges() {
        let text = "一页📚\nİ\n一页 一页\nA\n";
        for needle in ["一页", "页", "i", "a", "页\r\nA"] {
            let buffer = TextBuffer::new(text);
            let hits = TextBuffer::search_text(text, needle);
            assert!(!hits.is_empty());
            for hit in hits {
                assert_eq!(hit.line, buffer.line_of(hit.range.start));
                assert!(text.get(hit.range).is_some());
            }
        }
    }
    #[test]
    fn ime_and_incremental_lines() {
        let mut buf = TextBuffer::new("a😀中\r\n二\n");
        assert_eq!(buf.line_count(), 3);
        assert_eq!(buf.line(2), Some(""));
        assert_eq!(buf.utf16_to_byte(2), 1);
        assert_eq!(buf.byte_to_line_col(3), (0, 1));
        assert!(!buf.replace(2..4, "x"));
        for (range, s) in [(1..8, "甲\n乙😀"), (0..4, "\r\n"), (2..2, "新\n行")] {
            buf.replace(range, s);
            for (byte, _) in buf.text().char_indices().chain([(buf.text().len(), '\0')]) {
                let prefix = &buf.text()[..byte];
                let (row, col) = buf.byte_to_line_col(byte);
                assert_eq!(row, prefix.matches('\n').count());
                assert_eq!(buf.line_col_to_byte(row, col), byte);
                let units = prefix.encode_utf16().count();
                assert_eq!(units, buf.byte_to_utf16(byte));
                assert_eq!(buf.utf16_to_byte(units), byte);
            }
        }
    }
    #[test]
    fn late_save_never_clears_later_edits() {
        let mut b = TextBuffer::default();
        b.replace_merged(0..0, "原稿");
        b.end_edit_group();
        let saved = b.revision();
        b.replace_merged(6..6, "续写");
        b.saved_snapshot(saved);
        assert!(b.is_dirty());
        assert_eq!(b.history_change(false), Some((6, 6, 0)));
        assert!(b.undo() && !b.is_dirty());
        assert!(b.redo() && b.is_dirty());
    }
    #[test]
    fn undo_merge_and_branch() {
        let mut b = TextBuffer::default();
        b.replace_merged(0..0, "n");
        b.replace_merged(0..1, "你");
        b.replace_merged(3..3, "好");
        b.mark_saved();
        b.replace_merged(6..6, "!");
        assert!(b.is_dirty() && b.undo() && !b.is_dirty());
        assert_eq!(b.text(), "你好");
        assert!(b.undo() && b.text().is_empty() && b.redo() && !b.is_dirty());
        b.undo();
        b.replace(0..0, "别的");
        assert!(b.is_dirty() && !b.redo());
    }
    #[test]
    fn search_uses_original_bytes() {
        let b = TextBuffer::new("İt🦊\n甲AB\n甲aB");
        let hits = b.search("甲ab");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, 1);
        assert_eq!(&b.text()[hits[1].range.clone()], "甲aB");
        assert_eq!(b.search("i")[0].range, 0..2);
        assert_eq!(b.search("b\n甲").len(), 1);
        assert_eq!(TextBuffer::new("ΟΣ ος").search("ΟΣ").len(), 2);
    }
}

/// 每 256 项一个绝对锚点。连续的等长匹配只存锚点，其余项用字节间距、
/// 长度和行增量编码。跳到末项也最多解一组，不需要还原整份结果。
#[derive(Default)]
pub struct MatchIndex {
    blocks: Vec<Anchor>,
    data: Vec<u8>,
    count: usize,
    last: Option<TextMatch>,
    unordered: bool,
}
const GROUP: usize = 256;
struct Anchor {
    index: usize,
    first: TextMatch,
    offset: usize,
    continuous: usize,
}
fn integer(out: &mut Vec<u8>, mut value: usize) {
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}
fn number(bytes: &mut &[u8]) -> usize {
    let mut value = 0;
    let mut shift = 0;
    loop {
        let byte = bytes[0];
        *bytes = &bytes[1..];
        value |= usize::from(byte & 127) << shift;
        if byte < 128 {
            return value;
        }
        shift += 7;
    }
}
/// 当前项及其后尚未读过的差分流。复制游标只复制坐标，不复制索引或命中数组。
#[derive(Clone)]
pub struct MatchCursor<'a> {
    index: &'a MatchIndex,
    block: usize,
    pos: usize,
    current: Option<TextMatch>,
    bytes: &'a [u8],
}
impl MatchCursor<'_> {
    pub fn ordinal(&self) -> usize {
        self.pos
    }
    pub fn peek(&self) -> Option<&TextMatch> {
        self.current.as_ref()
    }
    /// 一条视觉行只消费在本行结束的命中；跨行部分留给下一行。
    /// 起止坐标均为原文 UTF-8 字节，调用者传入的行范围须按源顺序前进。
    pub fn visit_row(&mut self, row: Range<usize>, mut paint: impl FnMut(usize, Range<usize>)) {
        if self.index.unordered {
            // 结构化投影可能重排。同一行的后面仍可能有较小偏移，不能提前停。
            for (n, m) in self.index.iter().enumerate() {
                let r = m.range.start.max(row.start)..m.range.end.min(row.end);
                if !r.is_empty() {
                    paint(n, r);
                }
            }
            return;
        }
        while let Some(m) = self.peek() {
            if m.range.start >= row.end {
                break;
            }
            let r = m.range.start.max(row.start)..m.range.end.min(row.end);
            if !r.is_empty() {
                paint(self.pos, r);
            }
            if m.range.end > row.end {
                // Unicode 折叠可能把多个结果映射到同一字符；不能只画其中第一处。
                let mut rest = self.clone();
                rest.next();
                while let Some(next) = rest.peek().filter(|h| h.range.start < row.end) {
                    paint(rest.pos, next.range.start.max(row.start)..row.end);
                    rest.next();
                }
                break;
            }
            self.next();
        }
    }
}
impl Iterator for MatchCursor<'_> {
    type Item = TextMatch;
    fn next(&mut self) -> Option<Self::Item> {
        let prev = self.current.take()?;
        self.pos += 1;
        if self.pos == self.index.count {
            return Some(prev);
        }
        if let Some(b) = self
            .index
            .blocks
            .get(self.block + 1)
            .filter(|b| b.index == self.pos)
        {
            self.block += 1;
            self.current = Some(b.first.clone());
            self.bytes = &self.index.data[b.offset..];
        } else {
            let b = &self.index.blocks[self.block];
            let mut len = prev.range.len();
            let mut line = prev.line;
            let start = if self.pos - b.index < b.continuous {
                prev.range.end
            } else {
                let delta = number(&mut self.bytes);
                if delta & 1 != 0 {
                    len = number(&mut self.bytes);
                }
                if delta & 2 != 0 {
                    line = line.wrapping_add(number(&mut self.bytes));
                }
                prev.range.start + (delta >> 2)
            };
            self.current = Some(TextMatch {
                range: start..start + len,
                line,
            });
        }
        Some(prev)
    }
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        // 即使旧调用者仍写 iter().enumerate().skip(n)，也不要从第 0 条读到第 n 条。
        if n != 0 {
            *self = self.index.iter_from(self.pos.saturating_add(n));
        }
        self.next()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.index.count - self.pos;
        (n, Some(n))
    }
}
impl ExactSizeIterator for MatchCursor<'_> {}

impl MatchIndex {
    pub fn len(&self) -> usize {
        self.count
    }
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
    pub fn capacity(&self) -> usize {
        self.blocks.capacity() * GROUP
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn push(&mut self, hit: TextMatch) {
        // PDF 文字版/结构化投影可能换序。增量必须非负且左移两位后可逆，
        // 否则重新锚定，不能在解码时再猜该块的起点。
        self.unordered |= self
            .last
            .as_ref()
            .is_some_and(|m| m.range.start > hit.range.start || m.range.end > hit.range.end);
        let within = self.blocks.last().map_or(0, |b| self.count - b.index);
        if within == 0
            || within >= GROUP
            || self.last.as_ref().is_some_and(|last| {
                hit.range
                    .start
                    .checked_sub(last.range.start)
                    .is_none_or(|d| d > usize::MAX >> 2)
            })
        {
            self.blocks.push(Anchor {
                index: self.count,
                first: hit.clone(),
                offset: self.data.len(),
                continuous: 1,
            });
        } else {
            let last = self.last.as_ref().unwrap();
            let block = self.blocks.last_mut().unwrap();
            if within == block.continuous
                && hit.range.start == last.range.end
                && last.range.len() == hit.range.len()
                && hit.line == last.line
            {
                block.continuous += 1;
            } else {
                // start 差而非 end 差：Unicode 小写展开可能映射到同一个原字符。
                let change = usize::from(hit.range.len() != last.range.len());
                let line = usize::from(hit.line != last.line);
                integer(
                    &mut self.data,
                    ((hit.range.start - last.range.start) << 2) | change | (line << 1),
                );
                if change != 0 {
                    integer(&mut self.data, hit.range.len());
                }
                if line != 0 {
                    integer(&mut self.data, hit.line.wrapping_sub(last.line));
                }
            }
        }
        self.count += 1;
        self.last = Some(hit);
    }
    pub fn get(&self, n: usize) -> Option<TextMatch> {
        self.iter_from(n).current
    }
    pub fn iter(&self) -> MatchCursor<'_> {
        self.iter_from(0)
    }
    pub fn iter_from(&self, n: usize) -> MatchCursor<'_> {
        if n >= self.count {
            return MatchCursor {
                index: self,
                block: self.blocks.len(),
                pos: self.count,
                current: None,
                bytes: &[],
            };
        }
        let last = self.blocks.len() - 1;
        let block = if self.blocks[last].index == last * GROUP {
            n / GROUP
        } else {
            self.blocks.partition_point(|b| b.index <= n) - 1
        };
        self.from_block(block, n)
    }
    fn from_block(&self, block: usize, n: usize) -> MatchCursor<'_> {
        let b = &self.blocks[block];
        // 连续前缀不占差分流，可以直接乘长度跳过；其余只解本组一次。
        let i = (n - b.index).min(b.continuous - 1);
        let len = b.first.range.len();
        let start = b.first.range.start + len * i;
        let mut cursor = MatchCursor {
            index: self,
            block,
            pos: b.index + i,
            bytes: &self.data[b.offset..],
            current: Some(TextMatch {
                range: start..start + len,
                line: b.first.line,
            }),
        };
        while cursor.pos < n {
            cursor.next();
        }
        cursor
    }
    /// 按锚点二分，定位最后一个仍符合前缀条件的组；最多顺读 255 个差分。
    /// 和切片 partition_point 一样，pred 为真的项必须构成前缀。
    fn seek(&self, pred: impl Fn(&TextMatch) -> bool) -> MatchCursor<'_> {
        let blocks = self.blocks.partition_point(|b| pred(&b.first));
        if blocks == 0 {
            return self.iter();
        }
        let b = &self.blocks[blocks - 1];
        let mut cursor = self.from_block(blocks - 1, b.index);
        while cursor.peek().is_some_and(&pred) {
            cursor.next();
        }
        cursor
    }
    pub fn partition_point(&self, pred: impl Fn(&TextMatch) -> bool) -> usize {
        self.seek(pred).ordinal()
    }
    /// 首个可能覆盖 byte 的命中，保留横跨剪裁起点的那一条及其全局序号。
    pub fn lower_bound(&self, byte: usize) -> MatchCursor<'_> {
        if self.unordered {
            self.iter()
        } else {
            self.seek(|h| h.range.end <= byte)
        }
    }

    /// 固定窗口复用与普通搜索相同的 Unicode 折叠逻辑；向后多看一个
    /// 查询的最大原文字节数。跨缝命中由左窗收下，右窗从命中末尾继续。
    pub fn search(
        text: &str,
        query: &str,
        cancel: &std::sync::atomic::AtomicBool,
        mut record: impl FnMut(&TextMatch),
    ) -> Option<Self> {
        let mut index = Self::default();
        if query.is_empty() {
            return Some(index);
        }
        let mut pos = 0;
        let mut line = 0;
        let lookahead = query.len().saturating_mul(4);
        while pos < text.len() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            let edge = text.ceil_char_boundary(pos + lookahead.max(64 << 10));
            let end = text.ceil_char_boundary(edge.saturating_add(lookahead));
            let mut next = edge;
            for mut hit in TextBuffer::search_text(&text[pos..end], query) {
                hit.range.start += pos;
                if hit.range.start >= edge {
                    break;
                }
                hit.range.end += pos;
                hit.line += line;
                next = next.max(hit.range.end);
                record(&hit);
                index.push(hit);
            }
            line += text[pos..next].matches('\n').count();
            pos = next;
        }
        Some(index)
    }
}

#[test]
fn dense_64_mib_keeps_all_results_and_releases_storage() {
    use std::sync::atomic::AtomicBool;
    let text = ("0".repeat(4095) + "\n").repeat(16384);
    let mut hits = MatchIndex::search(&text, "0", &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(hits.len(), 67_092_480);
    assert_eq!(
        hits.get(hits.len() - 1).unwrap(),
        TextMatch {
            range: text.len() - 2..text.len() - 1,
            line: 16383
        }
    );
    assert_eq!(hits.get(0).unwrap().range, 0..1);
    let bytes = hits.blocks.capacity() * size_of::<Anchor>() + hits.data.capacity();
    eprintln!("dense index: {bytes} bytes");
    assert!(bytes < 32 << 20);
    hits.clear();
    assert_eq!((hits.capacity(), hits.data.capacity()), (0, 0));
    assert!(MatchIndex::search(&text, "0", &AtomicBool::new(true), |_| {}).is_none());
}
#[test]
fn indexed_search_matches_whole_text() {
    use std::sync::atomic::AtomicBool;
    let text = format!("{}{}", "a".repeat(65535), "İσ0AaAςK\n".repeat(16000));
    for query in ["aaa", "aİ", "σ", "i", "k", "0", "K\nİ"] {
        let idx = MatchIndex::search(&text, query, &AtomicBool::new(false), |_| {}).unwrap();
        assert!(idx.iter().eq(TextBuffer::search_text(&text, query)));
    }
}

#[test]
fn find_non_monotonic_anchors_round_trip() {
    let mut index = MatchIndex::default();
    let offsets = [20, 21, 22, 1, 3, usize::MAX - 1, 0]
        .into_iter()
        .chain(1..600);
    for (i, n) in offsets.clone().enumerate() {
        index.push(TextMatch {
            range: n..n + 1,
            line: i % 3,
        });
    }
    for (i, n) in offsets.enumerate() {
        let m = index.get(i).unwrap();
        assert_eq!((m.range, m.line), (n..n + 1, i % 3));
    }
}

#[test]
fn snapshot_is_shared_until_first_edit() {
    let mut buf = TextBuffer::new("甲📚乙");
    let old = buf.snapshot();
    assert!(Arc::ptr_eq(&old, &buf.snapshot()));
    assert!(buf.replace(3..7, "丙"));
    assert_eq!(old.as_str(), "甲📚乙");
    assert_eq!(buf.text(), "甲丙乙");
    let new = buf.snapshot();
    assert!(buf.undo());
    assert_eq!(new.as_str(), "甲丙乙");
    assert_eq!(buf.text(), old.as_str());
}

#[test]
fn cursor_preserves_global_ordinals_and_cross_line_hits() {
    let mut hits = MatchIndex::default();
    let mut expected = vec![];
    for i in 0..900 {
        let start = if i < 256 { i * 3 } else { i * 8 };
        let m = TextMatch {
            range: start..start + if i < 256 { 3 } else { 7 },
            line: i / 17,
        };
        expected.push(m.clone());
        hits.push(m);
    }
    for n in [0, 1, 255, 256, 257, 511, 512, 899, 900, usize::MAX] {
        assert!(hits.iter_from(n).eq(expected.iter().skip(n).cloned()));
    }
    let mut cursor = hits.lower_bound(255 * 3 + 1);
    for row in [766..2049, 2049..2051, 2051..4098, 4098..7200] {
        let mut actual = vec![];
        cursor.visit_row(row.clone(), |i, r| actual.push((i, r)));
        let want: Vec<_> = expected
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let range = h.range.start.max(row.start)..h.range.end.min(row.end);
                (!range.is_empty()).then_some((i, range))
            })
            .collect();
        assert_eq!(actual, want);
    }
    // 折叠大小写可能产生同源命中；逆序投影也不能漏掉靠后的那一处。
    let mut a = MatchIndex::default();
    for _ in 0..2 {
        a.push(TextMatch {
            range: 0..7,
            line: 0,
        });
    }
    let mut c = a.lower_bound(0);
    for row in [0..3, 3..7] {
        let mut ids = vec![];
        c.visit_row(row, |n, _| ids.push(n));
        assert_eq!(ids, [0, 1]);
    }
    a.push(TextMatch {
        range: 1..3,
        line: 0,
    });
    let mut ids = vec![];
    a.lower_bound(2).visit_row(2..3, |n, _| ids.push(n));
    assert_eq!(ids, [0, 1, 2]);
}

#[test]
fn sparse_counts_follow_multibyte_edits_and_history() {
    let mut b = TextBuffer::new(&"好🌕a\n".repeat(3600));
    b.index_counts(true);
    let check = |b: &TextBuffer| {
        for r in [
            0..b.text().len(),
            b.text().floor_char_boundary(4097)..b.text().floor_char_boundary(16385),
        ] {
            let n = crate::statistics(&b.text()[r.clone()]);
            assert_eq!(b.counts(r), (n.chars, n.han));
        }
    };
    check(&b);
    for _ in 0..100 {
        b.replace(0..0, "日");
    }
    assert!(b.counts.as_ref().unwrap().len() < 20);
    b.replace(300..9300, "简体ABC");
    check(&b);
    b.undo();
    check(&b);
    b.redo();
    check(&b);
    b.replace(0..b.text().len(), "");
    check(&b);
    b.replace(0..0, "你好");
    check(&b);
}
