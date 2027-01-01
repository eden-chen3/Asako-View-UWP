//! 坐标来自 pulldown 的 Text 事件，而不是用“首行偏移 + 正文长度”猜下一行。
use super::*;
use crate::SyntaxLang;
use pulldown_cmark::CodeBlockKind;

#[derive(Debug)]
pub struct Fence {
    /// 开栏含 info，不含引用前缀和换行；闭栏只含围栏本身。None 即未闭合。
    pub opening: Range<usize>,
    pub info: String,
    pub title: Option<String>,
    pub closing: Option<Range<usize>>,
}
#[derive(Debug)]
pub struct CodeMetadata {
    /// 缩进式代码块没有围栏。
    pub fence: Option<Fence>,
    pub mermaid: bool,
    pub lines: Vec<CodeLine>,
}
#[derive(Debug)]
pub struct CodeLine {
    /// 去掉容器前缀后的原文，不含 LF；空行也有光标锚点。
    pub raw: Range<usize>,
    /// code 中对应的绝对字节范围，不含 LF。
    pub code: Range<usize>,
    pub pieces: Vec<MapPiece>,
}
#[derive(Debug)]
pub struct MapPiece {
    pub code: Range<usize>,
    /// 部分 Tab 被展开为空格时，生成片段映到同一个源插入点。
    pub raw: Range<usize>,
}

impl CodeMetadata {
    pub(super) fn shift(&mut self, shift: impl Fn(&mut Range<usize>)) {
        if let Some(f) = &mut self.fence {
            shift(&mut f.opening);
            if let Some(r) = &mut f.closing {
                shift(r);
            }
        }
        for line in &mut self.lines {
            shift(&mut line.raw);
            for p in &mut line.pieces {
                shift(&mut p.raw);
            }
        }
    }
}

/// 只猜完全无标签的代码；`text` 等显式纯文本永远优先。detect 自身只抽样前 4 KiB。
pub fn code_language(label: &str, code: &str) -> SyntaxLang {
    if label.is_empty() {
        SyntaxLang::detect(std::path::Path::new(""), code)
    } else {
        SyntaxLang::from_label(label)
    }
}

pub(super) fn block(
    src: &str,
    r: &Range<usize>,
    kind: CodeBlockKind<'_>,
    spans: Inlines,
) -> BlockKind {
    let mut code = String::new();
    let mut lines = Vec::new();
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut raw_start = None;
    let mut tail = r.start;
    for s in spans {
        let mut raw = s.source_range.start;
        tail = s.source_range.end;
        for part in s.text.split_inclusive('\n') {
            raw_start.get_or_insert(raw);
            let content = part.trim_end_matches('\n');
            let end = (raw + content.len()).min(tail);
            if !content.is_empty() {
                pieces.push(MapPiece {
                    code: code.len()..code.len() + content.len(),
                    raw: raw..end,
                });
            }
            code.push_str(part);
            if part.ends_with('\n') {
                lines.push(CodeLine {
                    raw: raw_start.take().unwrap()..end,
                    code: start..code.len() - 1,
                    pieces: mem::take(&mut pieces),
                });
                start = code.len();
            }
            raw = end + 1;
        }
    }
    if let Some(raw) = raw_start {
        lines.push(CodeLine {
            raw: raw..tail,
            code: start..code.len(),
            pieces,
        });
    }
    let mut language = String::new();
    let fence = if let CodeBlockKind::Fenced(label) = kind {
        language = label
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let line = src[r.clone()].split('\n').next().unwrap_or_default();
        let mark = src.as_bytes()[r.start] as char;
        let info = line.trim_start_matches(mark);
        let width = line.len() - info.len();
        let title = info.match_indices("title=").find_map(|(at, _)| {
            if at > 0 && !info[..at].ends_with(char::is_whitespace) {
                return None;
            }
            let val = &info[at + 6..];
            let q = val.chars().next()?;
            if !matches!(q, '"' | '\'') {
                return None;
            }
            Some(val[1..].split_once(q)?.0.to_owned())
        });
        let open_end = r.start + line.len();
        let suffix = &src[tail.max(open_end)..r.end];
        let count = suffix
            .bytes()
            .rev()
            .take_while(|b| *b == mark as u8)
            .count();
        let closing = (count >= width && width >= 3).then_some(r.end - count..r.end);
        Some(Fence {
            opening: r.start..open_end,
            info: info.into(),
            title,
            closing,
        })
    } else {
        None
    };
    let meta = Box::new(CodeMetadata {
        mermaid: language == "mermaid",
        fence,
        lines,
    });
    BlockKind::CodeBlock {
        language,
        code,
        meta,
    }
}
