//! 大纲只保存锚点，不保留第二份文档。所有锚点都可以直接用于 TextBuffer。
use crate::{
    MarkdownDoc, SyntaxLang,
    highlight::{HighlightState, TokenKind},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextOutlineItem {
    pub title: String,
    /// 标题层级从 1 开始；行号从 0 开始。
    pub level: u8,
    pub line: usize,
    pub byte_offset: usize,
}

pub fn extract_outline(text: &str, lang: SyntaxLang) -> Vec<TextOutlineItem> {
    if lang == SyntaxLang::Markdown {
        return MarkdownDoc::parse(text).outline;
    }
    let mut items = vec![];
    let mut offset = 0;
    let mut depth = 0usize;
    let mut state = HighlightState::default();
    for (line, raw) in text.split_inclusive('\n').enumerate() {
        let s = raw.trim();
        let mut push = |title: String, at: usize| {
            items.push(TextOutlineItem {
                title,
                level: 1,
                line,
                byte_offset: offset + at,
            })
        };
        if lang == SyntaxLang::Json {
            // 使用词法范围跳过字符串内的括号和引号，保留源顺序、转义键及同行多个键。
            for t in state.line(lang, raw) {
                let value = &raw[t.range.clone()];
                match t.kind {
                    TokenKind::Punctuation if matches!(value, "{" | "[") => depth += 1,
                    TokenKind::Punctuation if matches!(value, "}" | "]") => {
                        depth = depth.saturating_sub(1)
                    }
                    TokenKind::Key if depth == 1 => push(
                        serde_json::from_str(value).unwrap_or_else(|_| value.into()),
                        t.range.start,
                    ),
                    _ => {}
                }
            }
        } else if !s.is_empty() {
            let at = raw.len() - raw.trim_start().len();
            if lang == SyntaxLang::Plain {
                if let Some(rest) = s.strip_prefix('第') {
                    let suffix = rest.trim_start_matches(|c: char| {
                        c.is_numeric()
                            || "零〇一二三四五六七八九十百千万两廿卅壹贰叁肆伍陆柒捌玖拾"
                                .contains(c)
                    });
                    if suffix.len() < rest.len()
                        && suffix.starts_with(['章', '节', '卷', '部', '回', '篇'])
                    {
                        push(s.chars().take(120).collect(), at);
                    }
                }
            } else if lang == SyntaxLang::Toml && s.starts_with('[') && s.ends_with(']') {
                push(s.trim_matches(['[', ']']).into(), at);
            } else if let Some(symbol) = symbol(s, lang) {
                push(symbol.to_owned(), at);
            }
        }
        offset += raw.len();
    }
    items
}

fn symbol(s: &str, lang: SyntaxLang) -> Option<&str> {
    use SyntaxLang::*;
    let mut parts = s.split_whitespace();
    let mut word = parts.next()?;
    while matches!(
        word,
        "pub"
            | "pub(crate)"
            | "pub(super)"
            | "export"
            | "default"
            | "async"
            | "public"
            | "static"
            | "private"
            | "protected"
            | "abstract"
            | "final"
            | "unsafe"
    ) {
        word = parts.next()?;
    }
    let candidate = match word {
        "fn" | "def" | "class" | "struct" | "enum" | "impl" | "trait" | "mod" | "interface"
        | "function" | "function*" | "type" | "namespace" => parts.next()?,
        "func" => {
            let next = parts.next()?;
            if next.starts_with('(') {
                s.split_once(')')?.1.trim_start()
            } else {
                next
            }
        }
        "const" | "let" | "var" if s.contains("=>") || s.contains("= function") => parts.next()?,
        _ if matches!(lang, C | Java | Shell | Js | Ts)
            && s.contains('(')
            && s.contains(')')
            && !s.ends_with(';')
            && !s.starts_with(['/', '*', '#'])
            && !matches!(word, "if" | "for" | "while" | "switch" | "return") =>
        {
            let head = s.split_once('(')?.0;
            if head.contains(['.', '=']) {
                return None;
            }
            head.split_whitespace()
                .next_back()?
                .trim_start_matches(['*', '&'])
        }
        _ => return None,
    };
    let name = candidate
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
        .next()?;
    (!name.is_empty()).then_some(name)
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct TextStats {
    pub chars: usize,
    pub non_blank: usize,
    pub han: usize,
    /// 中文按单字、其他语言按连续的字母/数字计，标点不计。
    pub words: usize,
}
pub(crate) fn is_han(ch: char) -> bool {
    matches!(ch,'\u{3400}'..='\u{4dbf}'|'\u{4e00}'..='\u{9fff}'|'\u{f900}'..='\u{faff}'|'\u{20000}'..='\u{2fa1f}'|'\u{30000}'..='\u{3347f}')
}
pub fn statistics(text: &str) -> TextStats {
    let mut stats = TextStats::default();
    let mut word = false;
    for ch in text.chars() {
        stats.chars += 1;
        stats.non_blank += usize::from(!ch.is_whitespace());
        let han = is_han(ch);
        stats.han += usize::from(han);
        let current = !han && ch.is_alphanumeric();
        stats.words += usize::from(han || current && !word);
        word = current;
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn top_level_keys_symbols_chapters() {
        let json = r#"{"乙":{"忽略":"}"},"a\"b": [0]}"#;
        let items = extract_outline(json, SyntaxLang::Json);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].title, "a\"b");
        assert!(json[items[1].byte_offset..].starts_with("\"a"));
        assert_eq!(
            extract_outline("pub async fn 读书() {}", SyntaxLang::Rust)[0].title,
            "读书"
        );
        assert_eq!(
            extract_outline("正文\n  第十二章 春\n第1回", SyntaxLang::Plain).len(),
            2
        );
        assert_eq!(statistics("甲乙 ABC!").words, 3);
        assert_eq!(statistics("甲乙 ABC!").han, 2);
    }
}
