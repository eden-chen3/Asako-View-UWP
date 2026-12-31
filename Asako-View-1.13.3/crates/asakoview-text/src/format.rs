//! Markdown 快捷键只产生一次替换，不直接改 buffer、剪贴板或 IME。
//! anchor/head 是替换完成后的全文 UTF-8 字节坐标，反选不翻转方向。
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Bold,
    Italic,
    Strike,
    Highlight,
    InlineCode,
    Heading(u8),
    Quote,
    Bullet,
    Ordered,
    Task,
    Link,
    CodeBlock,
    InlineMath,
    DisplayMath,
    Footnote,
    /// rows 包括表头，不包括分隔线。
    Table {
        rows: usize,
        columns: usize,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct EditPlan {
    pub range: Range<usize>,
    pub replacement: String,
    pub anchor: usize,
    pub head: usize,
}

/// 非法字节边界、过大的表格、装不下选区的表格一律不修改。
pub fn plan(source: &str, anchor: usize, head: usize, format: Format) -> Option<EditPlan> {
    let r = anchor.min(head)..anchor.max(head);
    let selected = source.get(r.clone())?;
    let mut edit = match format {
        Format::Heading(1..=6)
        | Format::Quote
        | Format::Bullet
        | Format::Ordered
        | Format::Task => lines(source, r, format),
        Format::Heading(_) => return None,
        Format::Table { rows, columns } => table(source, r, rows, columns)?,
        _ => {
            let tick = || {
                selected
                    .split(|c| c != '`')
                    .map(str::len)
                    .max()
                    .unwrap_or(0)
            };
            let mut left = String::new();
            let mut right = String::new();
            let (prefix, suffix) = match format {
                Format::Bold => ("**", "**"),
                Format::Italic => ("*", "*"),
                Format::Strike => ("~~", "~~"),
                Format::Highlight => ("==", "=="),
                Format::InlineMath => ("$", "$"),
                Format::Footnote => ("[^", "]"),
                Format::Link => ("[", "]()"),
                Format::DisplayMath => ("$$\n", "\n$$"),
                Format::CodeBlock => {
                    let fence = "`".repeat((tick() + 1).max(3));
                    left.push_str(&fence);
                    left.push('\n');
                    if !selected.ends_with('\n') {
                        right.push('\n');
                    }
                    right.push_str(&fence);
                    (left.as_str(), right.as_str())
                }
                Format::InlineCode => {
                    left = "`".repeat(tick() + 1);
                    right.clone_from(&left);
                    if selected.starts_with('`') || selected.ends_with('`') {
                        left.push(' ');
                        right.insert(0, ' ');
                    }
                    (left.as_str(), right.as_str())
                }
                _ => unreachable!(),
            };
            let block = matches!(format, Format::DisplayMath | Format::CodeBlock);
            let before = &source[..r.start];
            let after = &source[r.end..];
            let wrapped = before.ends_with(prefix)
                && after.starts_with(suffix)
                && !(format == Format::Italic && before.ends_with("**") && after.starts_with("**"));
            if wrapped {
                let start = r.start - prefix.len();
                EditPlan {
                    range: start..r.end + suffix.len(),
                    replacement: selected.to_owned(),
                    anchor: start,
                    head: start + selected.len(),
                }
            } else if let Some(inner) = unwrap(selected, prefix, suffix, format) {
                EditPlan {
                    range: r.clone(),
                    replacement: inner.into(),
                    anchor: r.start,
                    head: r.start + inner.len(),
                }
            } else {
                let mut replacement = String::new();
                if block && !before.is_empty() && !before.ends_with('\n') {
                    replacement.push('\n');
                }
                replacement.push_str(prefix);
                let anchor = r.start + replacement.len();
                replacement.push_str(selected);
                let head = r.start + replacement.len();
                replacement.push_str(suffix);
                if block && !after.is_empty() && !after.starts_with('\n') {
                    replacement.push('\n');
                }
                EditPlan {
                    range: r,
                    replacement,
                    anchor,
                    head,
                }
            }
        }
    };
    if anchor > head {
        std::mem::swap(&mut edit.anchor, &mut edit.head);
    }
    Some(edit)
}

fn unwrap<'a>(s: &'a str, prefix: &str, suffix: &str, format: Format) -> Option<&'a str> {
    match format {
        Format::Link => {
            let (label, url) = s.strip_prefix('[')?.strip_suffix(')')?.split_once("](")?;
            (!url.contains(['\n', ']'])).then_some(label)
        }
        Format::Italic if s.starts_with("**") && s.ends_with("**") => None,
        Format::InlineCode | Format::CodeBlock => {
            let n = s.len() - s.trim_start_matches('`').len();
            if n == 0 || format == Format::CodeBlock && n < 3 {
                return None;
            }
            let inner = s[n..].strip_suffix(&s[..n])?;
            if format == Format::CodeBlock {
                return inner.strip_prefix('\n')?.strip_suffix('\n');
            }
            Some(
                inner
                    .strip_prefix(' ')
                    .and_then(|v| v.strip_suffix(' '))
                    .unwrap_or(inner),
            )
        }
        _ => s.strip_prefix(prefix)?.strip_suffix(suffix),
    }
}

/// 返回行首同类标记的字节数；避免把普通数字、减号、四舍五入符号当作列表。
fn marker(line: &str, kind: Format) -> Option<usize> {
    let n = match kind {
        Format::Heading(level) => {
            return line
                .strip_prefix(&format!("{} ", "#".repeat(level as usize)))
                .map(|t| line.len() - t.len());
        }
        Format::Quote if line.starts_with("> ") => 2,
        Format::Task
            if ["- [ ] ", "- [x] ", "- [X] "]
                .iter()
                .any(|s| line.starts_with(*s)) =>
        {
            6
        }
        Format::Bullet if ["- ", "+ ", "* "].iter().any(|s| line.starts_with(*s)) => 2,
        Format::Ordered => {
            let n = line.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 || !line[n..].starts_with(". ") {
                return None;
            }
            n + 2
        }
        _ => return None,
    };
    Some(n)
}

fn lines(source: &str, r: Range<usize>, kind: Format) -> EditPlan {
    let start = source[..r.start].rfind('\n').map_or(0, |n| n + 1);
    let last = if !r.is_empty() && source[..r.end].ends_with('\n') {
        r.end - 1
    } else {
        r.end
    };
    let end = source[last..].find('\n').map_or(source.len(), |n| last + n);
    let lines = source[start..end].split('\n');
    let remove = lines
        .clone()
        .all(|line| marker(line.trim_start(), kind).is_some());
    let mut replacement = String::new();
    let mut at = start;
    let mut anchor = r.start;
    let mut head = r.end;
    for (i, line) in lines.enumerate() {
        if i != 0 {
            replacement.push('\n');
        }
        let body = line.trim_start();
        let indent = line.len() - body.len();
        let prefix = if remove {
            String::new()
        } else {
            match kind {
                Format::Heading(n) => format!("{} ", "#".repeat(n as usize)),
                Format::Quote => "> ".into(),
                Format::Bullet => "- ".into(),
                Format::Task => "- [ ] ".into(),
                Format::Ordered => format!("{}. ", i + 1),
                _ => unreachable!(),
            }
        };
        let cut = if remove {
            marker(body, kind).unwrap()
        } else if matches!(kind, Format::Heading(_)) {
            (1..=6)
                .find_map(|n| marker(body, Format::Heading(n)))
                .unwrap_or(0)
        } else {
            0
        };
        // 逐行重映射选区端点，在被移除的标记内部落笔时吸附至正文首字。
        for (old, new) in [(r.start, &mut anchor), (r.end, &mut head)] {
            if old >= at + indent {
                *new = (*new).saturating_sub(cut.min(old - at - indent)) + prefix.len();
            }
        }
        replacement.push_str(&line[..indent]);
        replacement.push_str(&prefix);
        replacement.push_str(&body[cut..]);
        at += line.len() + 1;
    }
    EditPlan {
        range: start..end,
        replacement,
        anchor,
        head,
    }
}

fn table(source: &str, r: Range<usize>, rows: usize, columns: usize) -> Option<EditPlan> {
    if !(1..=100).contains(&rows) || !(1..=32).contains(&columns) {
        return None;
    }
    let selected = &source[r.clone()];
    let values: Vec<_> = selected.split('\n').take(rows + 1).collect();
    if values.len() > rows || values.iter().any(|line| line.split('\t').count() > columns) {
        return None;
    }
    let mut out = String::new();
    if r.start > 0 && !source[..r.start].ends_with('\n') {
        out.push('\n');
    }
    let caret = r.start + out.len() + 2;
    for i in 0..rows {
        if i > 0 {
            out.push('\n');
        }
        let mut fields = values.get(i).copied().unwrap_or_default().split('\t');
        out.push('|');
        for _ in 0..columns {
            out.push(' ');
            if let Some(value) = fields.next() {
                out.push_str(&value.replace('\\', "\\\\").replace('|', "\\|"));
            }
            out.push_str(" |");
        }
        if i == 0 {
            out.push_str("\n|");
            out.push_str(&" --- |".repeat(columns));
        }
    }
    if r.end < source.len() && !source[r.end..].starts_with('\n') {
        out.push('\n');
    }
    Some(EditPlan {
        range: r,
        replacement: out,
        anchor: caret,
        head: caret,
    })
}
