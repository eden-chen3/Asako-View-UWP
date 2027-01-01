//! 印刷目录只读当前页已有的字框。先筛结构，再查标签和大纲，普通正文不触发标签索引。
use crate::{LinkTarget, OutlineItem, PageLink, PageText, TextRect};
use std::collections::{HashMap, HashSet};
#[cfg(test)]
mod tests;

/// 同一标签可能在分册之间重复，歧义项不强行选第一本。
pub type PageLabels = HashMap<String, Option<usize>>;

#[derive(Clone, Copy)]
struct Glyph {
    ch: char,
    r: TextRect,
    index: usize,
}
impl Glyph {
    fn right(self) -> f64 {
        self.r.x + self.r.width
    }
    fn mid(self) -> f64 {
        self.r.y + self.r.height * 0.5
    }
}
struct Entry {
    title: String,
    label: String,
    number: Option<usize>,
    digits: TextRect,
    leader: Option<TextRect>,
}

fn leader(c: char) -> bool {
    matches!(c, '.' | '·' | '…' | '•' | '—' | '-' | '_')
}
fn cover(glyphs: &[Glyph]) -> TextRect {
    let mut r = glyphs[0].r;
    for &g in &glyphs[1..] {
        let right = (r.x + r.width).max(g.right());
        let bottom = (r.y + r.height).max(g.r.y + g.r.height);
        r.x = r.x.min(g.r.x);
        r.y = r.y.min(g.r.y);
        r.width = right - r.x;
        r.height = bottom - r.y;
    }
    r
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn candidate(row: &[Glyph], text: &PageText) -> Option<Entry> {
    let last = *row.last()?;
    if !last.ch.is_alphanumeric() {
        return None;
    }
    let em = last.r.height.max(last.r.width);
    // 页码允许带前缀（A-12）或罗马数字。只有完整标签精确命中才可使用非十进制项。
    let wide = |a: Glyph, b: Glyph| {
        b.r.x - a.right() >= 1.8 * em
            || (b.index > a.index + 2
                && text.chars[a.index + 1..b.index]
                    .iter()
                    .all(|c| c.ch.is_whitespace() && !c.ch.is_control()))
    };
    let mut start = row.len() - 1;
    while start > 0 {
        let prev = row[start - 1];
        if wide(prev, row[start])
            || (!prev.ch.is_alphanumeric()
                && !(prev.ch == '-' && start > 1 && row[start - 2].ch.is_alphanumeric()))
        {
            break;
        }
        start -= 1;
    }
    if start == 0 || row.len() - start > 32 {
        return None;
    }
    // 字框分组跳过空白，但不能将「12 34」两列拼成 1234。点线之间则允许留空。
    if row[start..].windows(2).any(|pair| {
        let (a, b) = (pair[0], pair[1]);
        b.index > a.index + 1
            && text.chars[a.index + 1..b.index]
                .iter()
                .any(|c| c.ch.is_whitespace())
    }) {
        return None;
    }
    let label: String = row[start..].iter().map(|g| g.ch).collect();
    let number = label.parse::<usize>().ok();
    if number == Some(0) {
        return None;
    }
    let mut end = start;
    while end > 0 && leader(row[end - 1].ch) {
        end -= 1;
    }
    let dotted = start - end >= 3;
    if end == 0 || (!dotted && (start != end || !wide(row[start - 1], row[start]))) {
        return None;
    }
    let head = &row[..end];
    // 仅有数字的列、带运算符的等式、或标题后已经排了另一列数据，不当作章节。
    if !head.iter().any(|g| g.ch.is_alphabetic())
        || head
            .iter()
            .any(|g| matches!(g.ch, '=' | '±' | '×' | '÷' | '∑' | '∫' | '≤' | '≥' | '+'))
        || head
            .windows(2)
            .any(|w| wide(w[0], w[1]) && w[1].ch.is_numeric())
        || (!dotted
            && head
                .iter()
                .any(|g| matches!(g.ch, '。' | '！' | '？' | '；' | ';' | '，' | ',')))
    {
        return None;
    }
    let title = normalize(&head.iter().map(|g| g.ch).collect::<String>());
    // 年表也常常逐行递增、右端对齐。疑似年份须额外有章节标识，避免误点
    // 「统计年份 ... 2025」，也不能一刀切地丢掉长书的第 1800～2199 页。
    if matches!(number, Some(1800..=2199)) {
        let chapter = title.starts_with('第') && title.contains(['章', '卷', '节', '節', '部'])
            || ["chapter", "section", "appendix", "附录", "附錄", "付録"]
                .iter()
                .any(|key| title.starts_with(key));
        if !chapter {
            return None;
        }
    }
    Some(Entry {
        title,
        label,
        number,
        digits: cover(&row[start..]),
        leader: dotted.then(|| cover(row)),
    })
}

pub struct Contents(Vec<Entry>);
impl Contents {
    pub fn detect(text: &PageText) -> Self {
        // PDFium 有时将标题和右对齐数字分成两段，甚至先给整列标题再给数字。
        // 依字框中心重组视觉行；小点号依附正文行，不能拿它的高度作为整行的尺度。
        let mut glyphs: Vec<_> = text
            .chars
            .iter()
            .enumerate()
            .filter_map(|(index, c)| {
                let r = c.bounds?;
                (!c.ch.is_whitespace() && r.valid() && r.width > 0. && r.height > 0.)
                    .then_some(Glyph { ch: c.ch, r, index })
            })
            .collect();
        glyphs.sort_unstable_by(|a, b| a.mid().total_cmp(&b.mid()));
        let mut entries = Vec::new();
        let mut rest = glyphs.as_mut_slice();
        while let Some(&first) = rest.first() {
            let len = rest
                .iter()
                .take_while(|g| g.mid() - first.mid() <= 0.72 * first.r.height.max(g.r.height))
                .count();
            let (row, next) = rest.split_at_mut(len);
            row.sort_unstable_by(|a, b| a.r.x.total_cmp(&b.r.x));
            if let Some(e) = candidate(row, text) {
                entries.push(e);
            }
            rest = next;
        }
        // 无引导符时，三条独立、右端近似共线且页码有递进的记录才能提供上下文。
        // 引导符本身是独立证据，不因同页存在另一列或前言编号重置而失效。
        let numeric: Vec<_> = entries.iter().filter(|e| e.number.is_some()).collect();
        let aligned = numeric.len() >= 3
            && numeric
                .windows(2)
                .all(|pair| pair[0].number <= pair[1].number)
            && numeric.first().unwrap().number != numeric.last().unwrap().number
            && numeric.iter().all(|e| {
                let a = numeric[0].digits;
                let b = e.digits;
                (a.x + a.width - b.x - b.width).abs() <= 1.25 * a.height.max(b.height)
            });
        entries.retain(|e| e.leader.is_some() || (aligned && e.number.is_some()));
        Self(entries)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn offset(&self, outline: &[OutlineItem]) -> Option<usize> {
        if self.0.len() < 2 || outline.is_empty() {
            return None;
        }
        // 构建标题到物理页的唯一映射；同名章节、同页重复行均不能产生第二票。
        let mut titles = HashMap::new();
        for item in outline {
            if let Some(page) = item.page {
                titles
                    .entry(normalize(&item.title))
                    .and_modify(|old| {
                        if *old != Some(page) {
                            *old = None;
                        }
                    })
                    .or_insert(Some(page));
            }
        }
        let mut offset = None;
        let mut votes = HashSet::new();
        for e in &self.0 {
            let (Some(n), Some(&Some(page))) = (e.number, titles.get(&e.title)) else {
                continue;
            };
            let delta = (page + 1).checked_sub(n)?;
            if delta == 0 || offset.is_some_and(|v| v != delta) {
                return None;
            }
            offset = Some(delta);
            votes.insert(page);
        }
        offset.filter(|_| votes.len() >= 2)
    }

    /// 页码优先按原生标签解释，再用同页大纲证据补偿封面。最后才使用普通 1-based 页码。
    pub fn links(
        &self,
        current: usize,
        count: usize,
        labels: &PageLabels,
        outline: &[OutlineItem],
    ) -> Vec<PageLink> {
        // 标签足以解释整页时，哪怕书签树有上万项也不需要遍历它。
        let mut offset = None;
        self.0
            .iter()
            .filter_map(|e| {
                let page = labels.get(&e.label).copied().flatten().or_else(|| {
                    let raw = e.number?.checked_sub(1)?;
                    let delta =
                        *offset.get_or_insert_with(|| self.offset(outline).unwrap_or_default());
                    raw.checked_add(delta).filter(|&i| i < count).or(Some(raw))
                })?;
                (page < count && page != current).then(|| PageLink {
                    rects: vec![e.leader.unwrap_or(e.digits)],
                    target: LinkTarget::Page { page, top: None },
                })
            })
            .collect()
    }
}
