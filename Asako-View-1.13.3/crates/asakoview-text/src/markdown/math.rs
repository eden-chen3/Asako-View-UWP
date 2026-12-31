//! 先用未开数学的 CommonMark 事件定位不可解释区。第二遍只在等长副本上工作：
//! 合法公式变成 $zz$ / $$zz$$，每个占位字节仍对应原文件的同一字节。
//! 公式内的竖线、强调、实体、换行及 TeX 双反斜杠不会进入 Markdown 行内解析。
use super::*;
use crate::render_svg::MAX_TEX_BYTES;
use std::borrow::Cow;

fn protected(src: &str, opts: Options) -> Vec<Range<usize>> {
    let parser = Parser::new_ext(src, opts);
    let mut ranges: Vec<_> = parser
        .reference_definitions()
        .iter()
        .map(|(_, d)| d.span.clone())
        .collect();
    for (event, r) in parser.into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock)
            | Event::Code(_)
            | Event::InlineHtml(_) => ranges.push(r),
            Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) => {
                use pulldown_cmark::LinkType;
                if matches!(link_type, LinkType::Autolink | LinkType::Email) {
                    ranges.push(r);
                } else if let Some(i) = src[r.clone()]
                    .rfind("](")
                    .or_else(|| src[r.clone()].rfind("]["))
                {
                    ranges.push(r.start + i..r.end);
                }
            }
            _ => {}
        }
    }
    ranges.sort_unstable_by_key(|r| r.start);
    ranges
}

fn escaped(bytes: &[u8], at: usize) -> bool {
    bytes[..at]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        == 1
}

pub(super) fn mask(src: &str, opts: Options) -> Cow<'_, str> {
    if !src.contains("![[") && !src.contains('$') && !src.contains(r"\(") && !src.contains(r"\[") {
        return Cow::Borrowed(src);
    }
    let mut out = src.as_bytes().to_vec();
    let mut start = 0;
    for r in protected(src, opts) {
        if r.start > start {
            scan(src, &mut out, start, r.start);
        }
        start = start.max(r.end);
    }
    scan(src, &mut out, start, src.len());
    // 替换只发生于 ASCII 定界符或一整段完整 UTF-8 之间。
    Cow::Owned(String::from_utf8(out).expect("公式保护范围必须落在字节边界"))
}

fn scan(src: &str, out: &mut [u8], mut i: usize, end: usize) {
    let b = src.as_bytes();
    let mut no_close = [0; 4];
    while i < end {
        // 等长伪装成普通 ![](z...)，让 CommonMark 继续负责外层链接和嵌套。
        // 不吃掉 ![[alt]](url) 或引用式图片，代码、HTML 与公式由同一遍扫描隔离。
        if b[i..end].starts_with(b"![[")
            && !escaped(b, i)
            && let Some(n) = src[i + 3..end].find(['[', ']', '\r', '\n'])
            && b[i + 3 + n..end].starts_with(b"]]")
            && !matches!(b.get(i + 5 + n), Some(b'(' | b'['))
            && !src[i + 3..i + 3 + n]
                .split('|')
                .next()
                .unwrap()
                .trim()
                .is_empty()
        {
            let to = i + 5 + n;
            out[i..i + 4].copy_from_slice(b"![](");
            out[i + 4..to - 1].fill(b'z');
            out[to - 1] = b')';
            i = to;
            continue;
        }
        // 对长串斜杠只在可能是定界符时回看一次，避免二次复杂度。
        if !(b[i] == b'$' || b[i] == b'\\' && matches!(b.get(i + 1), Some(b'(' | b'[')))
            || escaped(b, i)
        {
            i += 1;
            continue;
        }
        let (kind, close): (usize, &[u8]) = match &b[i..end] {
            [b'$', b'$', ..] => (0, b"$$"),
            [b'$', ..] => (1, b"$"),
            [b'\\', b'(', ..] => (2, br"\)"),
            [b'\\', b'[', ..] => (3, br"\]"),
            _ => {
                i += 1;
                continue;
            }
        };
        let from = i + close.len();
        // 不把普通货币、孤立开符交给数学解析器。其余文本事件从原文取回。
        out[i..from].fill(b'z');
        if from >= end || i < no_close[kind] || (kind == 1 && b[from].is_ascii_whitespace()) {
            i = from;
            continue;
        }
        let mut j = from;
        let boundary =
            |at: usize| b[at] == b'\n' && (matches!(kind, 1 | 2) || b.get(at + 1) == Some(&b'\n'));
        while j < end && !boundary(j) {
            if b[j..end].starts_with(close) && !escaped(b, j) {
                break;
            }
            j += 1;
        }
        if j == end || boundary(j) {
            no_close[kind] = j;
            i = from;
            continue;
        }
        let to = j + close.len();
        if j == from
            || kind == 1
                && (b[j - 1].is_ascii_whitespace()
                    || b.get(to).is_some_and(u8::is_ascii_digit)
                    || b[from].is_ascii_digit()
                        && src[from..j].contains(char::is_whitespace)
                        && !src[from..j].contains(['+', '-', '=', '*', '/', '^', '_', '\\']))
        {
            i = from;
            continue;
        }
        if j - from > MAX_TEX_BYTES {
            out[j..to].fill(b'z');
            i = to;
            continue;
        }
        out[i..to].fill(b'z');
        let n = if matches!(kind, 0 | 3) { 2 } else { 1 };
        out[i..i + n].fill(b'$');
        out[to - n..to].fill(b'$');
        i = to;
    }
}

/// 多行显示式仅去掉容器自身的引用前缀与列表缩进，保留公式内部的空白。
pub(super) fn formula(src: &str, raw: Range<usize>, display: bool) -> Math {
    let s = &src[raw.clone()];
    let n = if display || s.starts_with('\\') { 2 } else { 1 };
    let content = &s[n..s.len() - n];
    if !content.contains('\n') {
        return Math {
            raw,
            body: content.into(),
            display,
        };
    }
    let mut body = String::with_capacity(content.len());
    let line = src[..raw.start].rsplit('\n').next().unwrap_or("");
    let quotes = line.bytes().filter(|&b| b == b'>').count();
    let prefix = line.rsplit('>').next().unwrap_or("");
    let prefix = if quotes > 0 {
        prefix.strip_prefix(' ').unwrap_or(prefix)
    } else {
        prefix
    };
    let indent = if prefix.trim().is_empty()
        || prefix
            .trim()
            .trim_end_matches(['.', ')'])
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | '*' | '+'))
    {
        prefix.len()
    } else {
        0
    };
    for (idx, mut part) in content.split_inclusive('\n').enumerate() {
        if idx > 0 {
            for _ in 0..quotes {
                if let Some(rest) = part.trim_start_matches([' ', '\t']).strip_prefix('>') {
                    part = rest.strip_prefix(' ').unwrap_or(rest);
                }
            }
            let pad = part
                .bytes()
                .take(indent)
                .take_while(|b| matches!(b, b' ' | b'\t'))
                .count();
            part = &part[pad..];
        }
        body.push_str(part);
    }
    Math { raw, body, display }
}
