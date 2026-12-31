//! 分隔文本只索引逻辑记录；字节坐标与 TextBuffer 一致。窄表没有逐列开销，
//! 宽表每 32 格放一个相对锚点，平移整行时不需要修改锚点。
use std::{borrow::Cow, ops::Range};

pub const SEPARATORS: [u8; 4] = *b",\t;|";
const STRIDE: usize = 32;
pub type Parts = Vec<(Range<usize>, String)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    Quote,
    Width,
}
#[derive(Clone, Debug)]
pub struct Record {
    pub span: Range<usize>,
    pub columns: usize,
    /// 一基物理行号，带引号的换行不切断记录。
    pub line: usize,
    pub bad_quote: Option<usize>,
    anchors: Vec<usize>,
}
#[derive(Clone, Debug)]
pub struct Table {
    pub sep: u8,
    pub rows: Vec<Record>,
    pub columns: usize,
    pub warning: Option<(usize, Issue)>,
}

fn newline(b: &[u8], at: usize) -> usize {
    if b.get(at) == Some(&b'\r') && b.get(at + 1) == Some(&b'\n') {
        2
    } else {
        1
    }
}
/// 唯一的字段扫描器，探测、建索引、按需取格共用。仅字段首字符可开引号；
/// 闭合后出现杂字也读到下个分隔符并标错，绝不擅自丢掉后半截。
fn field(b: &[u8], start: usize, sep: u8, line: &mut usize, bad: &mut Option<usize>) -> usize {
    let mut i = start;
    if b.get(i) == Some(&b'"') {
        let opening = *line;
        i += 1;
        loop {
            match b.get(i) {
                None => {
                    bad.get_or_insert(opening);
                    return i;
                }
                Some(b'"') if b.get(i + 1) == Some(&b'"') => i += 2,
                Some(b'"') => {
                    i += 1;
                    break;
                }
                Some(b'\r' | b'\n') => {
                    *line += 1;
                    i += newline(b, i)
                }
                _ => i += 1,
            }
        }
        if b.get(i)
            .is_some_and(|&c| c != sep && c != b'\n' && c != b'\r')
        {
            bad.get_or_insert(*line);
        }
    }
    while i < b.len() && b[i] != sep && !matches!(b[i], b'\n' | b'\r') {
        if b[i] == b'"' {
            bad.get_or_insert(*line);
        }
        i += 1
    }
    i
}
fn record(b: &[u8], start: usize, sep: u8, line: &mut usize, index: bool) -> Record {
    let mut r = Record {
        span: start..start,
        columns: 0,
        line: *line,
        bad_quote: None,
        anchors: vec![],
    };
    let mut i = start;
    loop {
        if index && r.columns > 0 && r.columns.is_multiple_of(STRIDE) {
            r.anchors.push(i - start);
        }
        i = field(b, i, sep, line, &mut r.bad_quote);
        r.columns += 1;
        if b.get(i) != Some(&sep) {
            r.span.end = i;
            return r;
        }
        i += 1;
    }
}
/// 先按多列众数的一致度，再按后缀、众数宽度打破平局；单列文件保留后缀先验。
pub fn detect(text: &str, preferred: u8) -> u8 {
    let b = text.as_bytes();
    *SEPARATORS
        .iter()
        .max_by_key(|&&sep| {
            let (mut i, mut line) = (0, 1);
            let mut sample = vec![];
            while i < b.len() && sample.len() < 48 {
                let r = record(b, i, sep, &mut line, false);
                if !r.span.is_empty() {
                    sample.push((r.columns, r.bad_quote.is_none()));
                }
                i = r.span.end + newline(b, r.span.end);
            }
            let (votes, width) = sample
                .iter()
                .filter(|&&(n, ok)| n > 1 && ok)
                .map(|&(n, _)| (sample.iter().filter(|&&(m, ok)| m == n && ok).count(), n))
                .max()
                .unwrap_or_default();
            (
                votes * 100 / sample.len().max(1),
                votes,
                sep == preferred,
                width,
            )
        })
        .unwrap()
}

impl Table {
    pub fn parse(text: &str, sep: u8) -> Self {
        let b = text.as_bytes();
        let (mut at, mut line) = (0, 1);
        let mut rows = Vec::<Record>::new();
        let mut columns = 1;
        let mut warning = None;
        // 空文件保留可输入的 A1，文件尾单个记录终止符不虚构空行。
        while at < b.len() || rows.is_empty() {
            let r = record(b, at, sep, &mut line, true);
            if let Some(l) = r.bad_quote {
                if !matches!(warning, Some((_, Issue::Quote))) {
                    warning = Some((l, Issue::Quote));
                }
            } else if warning.is_none() && rows.first().is_some_and(|a| a.columns != r.columns) {
                warning = Some((r.line, Issue::Width));
            }
            columns = columns.max(r.columns);
            at = r.span.end + newline(b, r.span.end);
            line += 1;
            rows.push(r);
        }
        Self {
            sep,
            rows,
            columns,
            warning,
        }
    }
    /// 按解转义后的格值匹配，避免跨越字段边界。返回逻辑行（导航轨）和字段起点
    /// （绘制高亮），中文检索直接按字节比较，无需为每格分配小写串。
    pub fn search(
        &self,
        text: &str,
        query: &str,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Option<(crate::buffer::MatchIndex, Vec<usize>, Vec<usize>)> {
        let mut hits = crate::buffer::MatchIndex::default();
        let (mut lines, mut starts) = (vec![], vec![]);
        let q = query.to_lowercase();
        let fold = q.chars().any(char::is_lowercase);
        for (i, row) in self.rows.iter().enumerate() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            let mut line = row.line - 1;
            for span in self.fields(text, i, 0) {
                let raw = &text[span.clone()];
                let value = Self::value(raw);
                if value.contains(&q) || fold && value.to_lowercase().contains(&q) {
                    let item = i;
                    if lines.last() != Some(&item) {
                        lines.push(item);
                    }
                    starts.push(span.start);
                    hits.push(crate::TextMatch { range: span, line });
                }
                line += raw.matches('\n').count();
            }
        }
        Some((hits, lines, starts))
    }
    /// 一屏列只扫一次，复杂度与距表头的距离无关。
    pub fn fields<'a>(
        &'a self,
        text: &'a str,
        row: usize,
        first: usize,
    ) -> impl Iterator<Item = Range<usize>> + 'a {
        let r = &self.rows[row];
        let block = first.min(r.columns - 1) / STRIDE;
        let mut i = r.span.start + if block == 0 { 0 } else { r.anchors[block - 1] };
        (block * STRIDE..r.columns)
            .map(move |_| {
                let start = i;
                let end = field(text.as_bytes(), i, self.sep, &mut 1, &mut None);
                i = end + 1;
                start..end
            })
            .skip(first - block * STRIDE)
    }
    pub fn cell(&self, text: &str, row: usize, col: usize) -> Range<usize> {
        let end = self.rows[row].span.end;
        self.fields(text, row, col).next().unwrap_or(end..end)
    }
    pub fn position(&self, text: &str, at: usize) -> (usize, usize) {
        let row = self
            .rows
            .partition_point(|r| r.span.start <= at)
            .saturating_sub(1);
        let r = &self.rows[row];
        let first = r.anchors.partition_point(|&p| r.span.start + p <= at) * STRIDE;
        let skipped = self
            .fields(text, row, first)
            .take_while(|v| v.end < at)
            .count();
        (row, (first + skipped).min(r.columns - 1))
    }
    /// 无效引号保持肉眼可见；只在遇到双引号转义时分配新串。
    pub fn value(raw: &str) -> Cow<'_, str> {
        if let Some(v) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            if !v.contains('"') {
                return Cow::Borrowed(v);
            }
            let unescaped = v.replace("\"\"", "\"");
            if unescaped.replace('"', "\"\"") == v {
                return Cow::Owned(unescaped);
            }
        }
        Cow::Borrowed(raw)
    }
    fn escaped(&self, old: &str, value: &str) -> String {
        if value == Self::value(old) {
            return old.into();
        }
        if old.starts_with('"') || value.contains([self.sep as char, '"', '\r', '\n']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.into()
        }
    }
    fn blanks(&self, n: usize) -> String {
        (self.sep as char).to_string().repeat(n)
    }
    pub fn edit(&self, text: &str, row: usize, col: usize, value: &str) -> (Range<usize>, String) {
        let span = self.cell(text, row, col);
        let mut s = self.blanks((col + 1).saturating_sub(self.rows[row].columns));
        s.push_str(&self.escaped(&text[span.clone()], value));
        // 清空无终止符的最后一条单列记录时，保留逻辑记录本身。
        if s.is_empty() && col == 0 && span.start != 0 && span.end == text.len() {
            s.push_str("\"\"");
        }
        (span, s)
    }

    /// 矩形来自剪贴板的 TSV 或当前分隔格式。每行只替换命中区，
    /// 补齐超出表宽的列；不触碰两侧的数字、公式样文本或非规范引号。
    pub fn paste(&self, text: &str, row: usize, col: usize, clip: &str) -> Parts {
        self.paste_visible(text, row, col, clip, None)
    }
    /// 筛选态下跳过未命中的行。可见行耗尽时追加到文件末尾，不覆盖隐藏记录。
    pub fn paste_visible(
        &self,
        text: &str,
        row: usize,
        col: usize,
        clip: &str,
        visible: Option<&[usize]>,
    ) -> Parts {
        let clip = crate::encoding::normalize(clip);
        let source = Self::parse(&clip, if clip.contains('\t') { b'\t' } else { self.sep });
        let end = col + source.columns;
        // 对异常宽窄混合的输入，限制矩形补空的规模，整笔拒绝而不是部分写入。
        let rows = if end > self.columns && visible.is_none() {
            self.rows.len().max(source.rows.len())
        } else {
            source.rows.len()
        };
        let width = if end > self.columns {
            end
        } else {
            source.columns
        };
        if rows.saturating_mul(width) > 16_000_000 {
            return vec![];
        }
        let mut out = vec![];
        let mut append = String::new();
        let terminated = text.ends_with(['\r', '\n']);
        let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut selected = visible
            .unwrap_or_default()
            .iter()
            .copied()
            .filter(|&r| r > row);
        let mut target = row;
        let mut k = 0;
        let mut appended = 0;
        let first = if end > self.columns { 0 } else { row };
        for i in first..self.rows.len() + source.rows.len() {
            if k == source.rows.len() && (end <= self.columns || i >= self.rows.len()) {
                break;
            }
            let existing = self.rows.get(i);
            let count = existing.map_or(0, |r| r.columns);
            if i != target || k == source.rows.len() {
                if end > self.columns
                    && visible.is_none()
                    && let Some(r) = existing
                {
                    out.push((r.span.end..r.span.end, self.blanks(end - count)));
                }
                continue;
            }
            let mut tail = if existing.is_some() {
                self.blanks((col + 1).saturating_sub(count))
            } else {
                self.blanks(col)
            };
            let mut old = existing.map(|_| self.fields(text, i, col));
            let mut incoming = source.fields(&clip, k, 0);
            k += 1;
            target = if visible.is_some() && i < self.rows.len() {
                selected.next().unwrap_or(self.rows.len())
            } else {
                i + 1
            };
            let mut range = existing.map_or(text.len()..text.len(), |r| r.span.end..r.span.end);
            for j in 0..source.columns {
                if j > 0 {
                    tail.push(self.sep as char);
                }
                let before = old.as_mut().and_then(|it| it.next()).map_or("", |field| {
                    if j == 0 {
                        range.start = field.start;
                    }
                    range.end = field.end;
                    &text[field]
                });
                let new = incoming
                    .next()
                    .map_or(Cow::Borrowed(""), |r| Self::value(&clip[r]));
                tail.push_str(&self.escaped(before, &new));
            }
            if tail.is_empty()
                && col == 0
                && self.columns == 1
                && !terminated
                && k == source.rows.len()
                && i + 1 >= self.rows.len()
            {
                tail.push_str("\"\"");
            }
            if existing.is_some() {
                out.push((range, tail));
            } else {
                if !terminated || appended != 0 {
                    append.push_str(nl);
                }
                appended += 1;
                append.push_str(&tail);
                append.push_str(&self.blanks(self.columns.saturating_sub(end)));
            }
        }
        if appended != 0 {
            if terminated {
                append.push_str(nl);
            }
            out.push((text.len()..text.len(), append));
        }
        out
    }

    /// pos 为插入前的边界或要删除的行/列下标。无末尾换行时删末行要连同前一个换行一起删。
    pub fn row_change(&self, text: &str, pos: usize, delete: bool) -> Parts {
        let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let last = self.rows.last().unwrap();
        if delete {
            let r = &self.rows[pos];
            let end = self.rows.get(pos + 1).map_or(text.len(), |r| r.span.start);
            let start = if pos > 0 && r.span.end == text.len() {
                self.rows[pos - 1].span.end
            } else {
                r.span.start
            };
            vec![(start..end, String::new())]
        } else {
            let at = self.rows.get(pos).map_or(text.len(), |r| r.span.start);
            let mut blank = self.blanks(self.columns - 1);
            if pos == self.rows.len() && last.span.end == text.len() {
                if blank.is_empty() {
                    blank.push_str("\"\"");
                }
                blank.insert_str(0, nl);
            } else {
                blank.push_str(nl);
            }
            vec![(at..at, blank)]
        }
    }
    pub fn col_change(&self, text: &str, pos: usize, delete: bool) -> Parts {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let mut range = self.cell(text, i, pos);
                if delete {
                    if pos >= r.columns {
                        return None;
                    }
                    if pos + 1 < r.columns {
                        range.end += 1
                    } else if pos > 0 {
                        range.start -= 1
                    }
                    Some((range, String::new()))
                } else {
                    Some((
                        range.start..range.start,
                        self.blanks(1 + pos.saturating_sub(r.columns)),
                    ))
                }
            })
            .collect()
    }
    /// 已转义的单格替换不会影响其他记录的引号状态，只更新该行检查点和后缀偏移。
    pub fn edited(&mut self, text: &str, i: usize, removed: usize, added: usize) {
        if self.warning.is_some() {
            *self = Self::parse(text, self.sep);
            return;
        }
        let r = &self.rows[i];
        let mut line = r.line;
        let new = record(text.as_bytes(), r.span.start, self.sep, &mut line, true);
        if new.columns != r.columns || new.span.end != r.span.end - removed + added {
            *self = Self::parse(text, self.sep);
            return;
        }
        self.rows[i] = new;
        if let Some(next) = self.rows.get(i + 1) {
            let dy = (line + 1) as isize - next.line as isize;
            if removed != added || dy != 0 {
                for r in &mut self.rows[i + 1..] {
                    r.span.start = r.span.start - removed + added;
                    r.span.end = r.span.end - removed + added;
                    r.line = r.line.saturating_add_signed(dy);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TextBuffer, TextEncoding, decode_with, encode};
    #[test]
    fn logical_lines_and_invalid_quotes() {
        let text = "id,\"name,extra\",x,\r\n1,\"a\r\nb\"\"c\",,\r\n\n3,\"end";
        let t = Table::parse(text, b',');
        assert_eq!(t.rows.len(), 4);
        assert_eq!(t.rows[0].columns, 4);
        assert_eq!(t.rows[2].columns, 1);
        assert_eq!(Table::value(&text[t.cell(text, 1, 1)]), "a\r\nb\"c");
        assert_eq!(t.warning, Some((5, Issue::Quote)));
        assert_eq!(
            Table::parse("a,b\n1\n", b',').warning,
            Some((2, Issue::Width))
        );
        for sep in SEPARATORS {
            let sample = "1#\"a,b\"#c\n3#\"4\n5\"#6".replace('#', &(sep as char).to_string());
            assert_eq!(detect(&sample, b','), sep);
        }
        assert_eq!(detect("a\nb", b'\t'), b'\t');
    }
    #[test]
    fn single_and_rectangle() {
        let raw = "001,\"甲\",=text\n2,3,4";
        let mut b = TextBuffer::new(raw);
        let t = Table::parse(raw, b',');
        let (r, v) = t.edit(raw, 0, 1, "中,\n\"文");
        assert!(b.replace(r, &v));
        assert_eq!(b.text(), "001,\"中,\n\"\"文\",=text\n2,3,4");
        assert!(b.undo());
        for (parts, after) in [
            (
                t.paste(raw, 0, 1, "中\t1\n乙\t2\n3\t4"),
                "001,\"中\",1\n2,乙,2\n,3,4",
            ),
            (t.paste(raw, 1, 2, "x\ty"), "001,\"甲\",=text,\n2,3,x,y"),
            (t.row_change(raw, 2, false), "001,\"甲\",=text\n2,3,4\n,,"),
            (t.row_change(raw, 1, true), "001,\"甲\",=text"),
            (t.col_change(raw, 1, false), "001,,\"甲\",=text\n2,,3,4"),
            (t.col_change(raw, 1, true), "001,=text\n2,4"),
        ] {
            assert!(b.replace_parts(&parts));
            assert_eq!(b.text(), after);
            assert!(b.undo());
            assert_eq!(b.text(), raw);
        }
    }
    #[test]
    fn preserve_encoding_and_mixed_endings() {
        for encoding in [
            TextEncoding::Gb18030,
            TextEncoding::Utf8Bom,
            TextEncoding::Utf16Le,
            TextEncoding::ShiftJis,
        ] {
            let fmt = crate::FileFormat {
                encoding,
                ..Default::default()
            };
            let original = "01,日\r\n2,\"本\n文\"\n3,4\r\n";
            let physical = |s: &str| {
                let mut f = fmt.clone();
                use crate::LineEnding::*;
                f.mixed_endings = vec![CrLf, Lf, Lf, CrLf].into();
                encode(&s.replace("\r\n", "\n"), &f).unwrap()
            };
            let raw = physical(original);
            let (mut b, format) = decode_with(&raw, encoding).unwrap().into_buffer();
            let table = Table::parse(b.text(), b',');
            let changes = table.col_change(b.text(), 0, false);
            assert!(b.replace_parts(&changes));
            let expected = physical(",01,日\r\n,2,\"本\n文\"\n,3,4\r\n");
            assert_eq!(encode(b.text(), &format).unwrap(), expected);
            assert!(b.undo());
            assert_eq!(encode(b.text(), &format).unwrap(), raw);
            assert!(b.redo());
            assert_eq!(encode(b.text(), &format).unwrap(), expected);
        }
    }
    #[test]
    fn filtered_paste_skips_hidden_records() {
        let raw = "1,red\n2,blue\n3,red\n4,green\n";
        let t = Table::parse(raw, b',');
        let (hits, rows, _) = t
            .search(raw, "RED", &std::sync::atomic::AtomicBool::new(false))
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(rows, [0, 2]);
        let mut b = TextBuffer::new(raw);
        let parts = t.paste_visible(raw, 0, 1, "甲\n乙\n丙", Some(&rows));
        assert!(b.replace_parts(&parts));
        assert_eq!(b.text(), "1,甲\n2,blue\n3,乙\n4,green\n,丙\n");
        assert!(b.undo());
        assert_eq!(b.text(), raw);
    }
    #[test]
    fn sparse_index() {
        let raw = "001,foo,\"a,b\",=text,1234567890123456789\n".repeat(100_000);
        let now = std::time::Instant::now();
        let t = Table::parse(&raw, b',');
        assert_eq!(t.rows.len(), 100000);
        let storage = t.rows.capacity() * std::mem::size_of::<Record>();
        eprintln!(
            "100k records: {:?}, {} bytes reserved",
            now.elapsed(),
            storage
        );
        assert!(t.rows.iter().all(|r| r.anchors.is_empty()));
        let wide = "a,".repeat(20000);
        let t = Table::parse(&wide, b',');
        assert_eq!(t.position(&wide, 39998), (0, 19999));
        assert_eq!(t.cell(&wide, 0, 19999), 39998..39999);
    }
}
