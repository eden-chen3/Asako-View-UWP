//! 逐行扫描，不分配 token 正文；所有范围均相对于本行。前端只需缓存每行
//! 的输入状态，编辑后重算至下一行状态不再改变即可。颜色完全由主题决定。
use asakoview_core::DocumentKind;
use std::{ops::Range, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyntaxLang {
    Markdown,
    Json,
    Rust,
    Python,
    Js,
    Ts,
    Html,
    Css,
    Toml,
    Yaml,
    C,
    Java,
    Go,
    Sql,
    Shell,
    #[default]
    Plain,
}
impl SyntaxLang {
    pub fn from_path(path: &Path) -> Self {
        if DocumentKind::from_path(path) == Some(DocumentKind::Markdown) {
            return Self::Markdown;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "json" | "jsonc" | "json5" | "jsonl" | "ndjson" | "geojson" | "jsonld" | "har"
            | "ipynb" | "webmanifest" => Self::Json,
            "rs" | "rhai" => Self::Rust,
            "py" | "pyi" | "pyw" => Self::Python,
            "js" | "jsx" | "mjs" | "cjs" => Self::Js,
            "ts" | "tsx" | "mts" | "cts" => Self::Ts,
            "html" | "htm" | "xml" | "svg" | "xhtml" | "vue" | "svelte" | "shtml" | "shtm"
            | "xsl" | "xslt" | "xsd" | "rss" | "atom" | "gpx" | "kml" | "xaml" | "csproj"
            | "vcxproj" | "resx" | "ui" => Self::Html,
            "css" | "scss" | "sass" | "less" => Self::Css,
            "toml" | "ini" | "cfg" => Self::Toml,
            "yaml" | "yml" => Self::Yaml,
            "c" | "h" | "cc" | "hh" | "cpp" | "cxx" | "hxx" | "hpp" | "cs" | "m" | "mm" => Self::C,
            "java" | "kt" | "kts" | "scala" => Self::Java,
            "go" => Self::Go,
            "sql" | "psql" | "pgsql" | "hql" => Self::Sql,
            "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" | "env" | "bashrc" | "zshrc"
            | "dockerfile" | "makefile" => Self::Shell,
            _ if name.eq_ignore_ascii_case("Cargo.lock") => Self::Toml,
            _ => Self::Plain,
        }
    }
    /// 扩展名优先。只对未识别的文本检查开头 4 KiB，用高辨识度特征避免把普通文章染成代码。
    pub fn detect(path: &Path, text: &str) -> Self {
        let declared = Self::from_path(path);
        if declared != Self::Plain {
            return declared;
        }
        let sample = text[..text.floor_char_boundary(text.len().min(4096))].trim_start();
        let first = sample.lines().next().unwrap_or_default();
        if first.starts_with("#!") {
            if first.contains("python") {
                return Self::Python;
            }
            if first.contains("node") || first.contains("deno") {
                return Self::Js;
            }
            if first.contains("sh") {
                return Self::Shell;
            }
        }
        if (sample.starts_with('{') && sample[1..].trim_start().starts_with('"'))
            || sample.starts_with("[{")
        {
            return Self::Json;
        }
        let lower = first.to_ascii_lowercase();
        if lower.starts_with("<!doctype html")
            || lower.starts_with("<html")
            || lower.starts_with("<?xml")
            || lower.starts_with("<svg")
        {
            return Self::Html;
        }
        if ["select ", "create table ", "insert into ", "update "]
            .iter()
            .any(|s| lower.starts_with(s))
        {
            return Self::Sql;
        }
        for line in sample.lines().take(20).map(str::trim) {
            if line.starts_with("#include ") {
                return Self::C;
            }
            if line.starts_with("package main") {
                return Self::Go;
            }
            if line.starts_with("fn ")
                || line.starts_with("pub fn ")
                || line.starts_with("use std::")
            {
                return Self::Rust;
            }
            if (line.starts_with("def ") || line.starts_with("class ")) && line.ends_with(':')
                || line.starts_with("from ") && line.contains(" import ")
            {
                return Self::Python;
            }
            if line.starts_with("interface ") || line.starts_with("export type ") {
                return Self::Ts;
            }
            if line.starts_with("function ")
                || line.starts_with("const ") && line.contains(" = ")
                || line.starts_with("console.log(")
            {
                return Self::Js;
            }
            if line.starts_with("public class ") {
                return Self::Java;
            }
        }
        Self::Plain
    }
    pub fn from_label(label: &str) -> Self {
        match label.to_ascii_lowercase().as_str() {
            "rust" => Self::Rust,
            "python" => Self::Python,
            "javascript" => Self::Js,
            "typescript" => Self::Ts,
            "shell" | "powershell" => Self::Shell,
            "c++" | "csharp" => Self::C,
            _ => Self::from_path(Path::new(&format!("x.{label}"))),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
    Operator,
    Punctuation,
    Key,
    Constant,
    Tag,
    Heading,
    Markup,
    Code,
    Link,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightState {
    until: Option<&'static str>,
    fence: Option<char>,
    fence_len: u32,
}

/// 区分 Rust 的字符字面量（`'a'`、`'\n'`、`'\x7f'`、`'\u{...}'`）与生命周期标注（`'a`、`'_`），
/// 避免同行出现多个生命周期（如 `fn f<'a, 'b>`）时把中间片段误判为字符串。
fn is_rust_char_literal(s: &str) -> bool {
    let mut chars = s.chars();
    if chars.next() != Some('\'') {
        return false;
    }
    match chars.next() {
        Some('\\') => match chars.next() {
            Some('x') => {
                chars.next().is_some() && chars.next().is_some() && chars.next() == Some('\'')
            }
            Some('u') => {
                if chars.next() != Some('{') {
                    return false;
                }
                for (hex, c) in chars.by_ref().enumerate() {
                    if c == '}' {
                        return hex > 0 && chars.next() == Some('\'');
                    }
                    if !c.is_ascii_hexdigit() || hex >= 6 {
                        return false;
                    }
                }
                false
            }
            Some(_) => chars.next() == Some('\''),
            None => false,
        },
        Some(c) if c != '\'' && c != '\n' && c != '\r' => chars.next() == Some('\''),
        _ => false,
    }
}

pub fn highlight_line(lang: SyntaxLang, line: &str) -> Vec<Token> {
    HighlightState::default().line(lang, line)
}

impl HighlightState {
    pub fn line(&mut self, lang: SyntaxLang, line: &str) -> Vec<Token> {
        use SyntaxLang::*;
        use TokenKind as K;
        if lang == Markdown {
            return self.markdown(line);
        }
        let mut tokens: Vec<Token> = vec![];
        let mut pos = 0;
        while pos < line.len() {
            let s = &line[pos..];
            let ch = s.chars().next().unwrap();
            let (kind, n) = if lang == Plain {
                (K::Plain, s.len())
            } else if let Some(end) = self.until {
                let n = if let Some(i) = s.find(end) {
                    self.until = None;
                    i + end.len()
                } else {
                    s.len()
                };
                (K::Comment, n)
            } else if ch.is_whitespace() {
                (K::Plain, s.len() - s.trim_start().len())
            } else if (matches!(lang, Python | Toml | Yaml | Shell) && ch == '#')
                || (lang == Sql && s.starts_with("--"))
                || (matches!(lang, Rust | Js | Ts | C | Java | Go | Json) && s.starts_with("//"))
            {
                (K::Comment, s.len())
            } else if (lang == Html && s.starts_with("<!--"))
                || (matches!(lang, Rust | Js | Ts | C | Java | Go | Json | Css | Sql)
                    && s.starts_with("/*"))
            {
                let (skip, end) = if lang == Html { (4, "-->") } else { (2, "*/") };
                self.until = Some(end);
                (K::Comment, skip)
            } else if matches!(ch, '"' | '\'' | '`')
                && !(lang == Rust && ch == '\'' && !is_rust_char_literal(s))
            {
                let len = quoted_len(s, ch);
                (
                    if is_key(lang, &s[len..]) {
                        K::Key
                    } else {
                        K::String
                    },
                    len,
                )
            } else if ch.is_ascii_digit()
                || (ch == '-' && s.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
            {
                (K::Number, number_len(s))
            } else if ch.is_alphabetic() || ch == '_' || ch == '$' {
                let n = s
                    .find(|c: char| {
                        !(c.is_alphanumeric()
                            || matches!(c, '_' | '$')
                            || c == '-' && matches!(lang, Css | Yaml | Toml | Html))
                    })
                    .unwrap_or(s.len());
                let (word, tail) = s.split_at(n);
                let kind = if lang == Html && line[..pos].ends_with(['<', '/']) {
                    K::Tag
                } else if is_key(lang, tail) {
                    K::Key
                } else if matches!(
                    word,
                    "true" | "false" | "null" | "nil" | "True" | "False" | "None" | "undefined"
                ) {
                    K::Constant
                } else if keyword(lang, word) {
                    K::Keyword
                } else if tail.trim_start().starts_with('(') {
                    K::Function
                } else if matches!(lang, Java | C | Rust | Go | Ts | Python)
                    && (ch.is_uppercase()
                        || matches!(
                            word,
                            "int"
                                | "char"
                                | "float"
                                | "bool"
                                | "void"
                                | "string"
                                | "str"
                                | "usize"
                                | "u8"
                                | "i32"
                                | "u32"
                                | "f32"
                                | "f64"
                        ))
                {
                    K::Type
                } else {
                    K::Plain
                };
                (kind, n)
            } else if lang == Css && ch == '#' {
                (
                    K::Constant,
                    1 + s[1..].bytes().take_while(u8::is_ascii_hexdigit).count(),
                )
            } else if "(){}[];,:.".contains(ch) {
                (K::Punctuation, 1)
            } else if "=+-/*%!<>|&?^~@#".contains(ch) {
                (K::Operator, 1)
            } else {
                (K::Plain, ch.len_utf8())
            };
            if let Some(last) = tokens.last_mut()
                && last.kind == kind
                && matches!(kind, K::Plain | K::Comment)
            {
                last.range.end += n;
            } else {
                tokens.push(Token {
                    range: pos..pos + n,
                    kind,
                });
            }
            pos += n;
        }
        tokens
    }

    /// 保留原文的字节坐标。行首只读一次容器前缀；链接和代码定界符与内容
    /// 分开出色，不改变行高，也不需要为源码行构造第二棵 Markdown 树。
    fn markdown(&mut self, line: &str) -> Vec<Token> {
        use TokenKind::*;
        let mut out: Vec<Token> = Vec::new();
        let mut start = 0;
        let mut emit = |kind, end| {
            if end > start {
                if let Some(last) = out.last_mut().filter(|t| t.kind == kind) {
                    last.range.end = end;
                } else {
                    out.push(Token {
                        range: start..end,
                        kind,
                    });
                }
                start = end;
            }
        };
        let mut text = line.trim_start();
        while let Some(inner) = text.strip_prefix('>') {
            text = inner.trim_start();
        }
        let at = |tail: &str| line.len() - tail.len();
        if let Some(mark @ ('`' | '~')) = text.chars().next() {
            let rest = text.trim_start_matches(mark);
            let n = (text.len() - rest.len()) as u32;
            if n >= 3
                && (self.fence.is_none()
                    || self.fence == Some(mark) && n >= self.fence_len && rest.trim().is_empty())
            {
                if self.fence.is_some() {
                    self.fence = None;
                    self.fence_len = 0;
                } else {
                    self.fence = Some(mark);
                    self.fence_len = n;
                }
                emit(Markup, line.len());
                return out;
            }
        }
        if self.fence.is_some() {
            emit(Code, line.len());
            return out;
        }
        // 分隔线先于列表匹配，避免把 “- - -” 识别成项目。
        if let Some(mark @ ('-' | '*' | '_')) = text.chars().next()
            && text.chars().all(|c| c == mark || c.is_whitespace())
            && text.matches(mark).count() >= 3
        {
            emit(Markup, line.len());
            return out;
        }
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        let after = if (1..=9).contains(&digits) {
            text[digits..].strip_prefix(['.', ')'])
        } else {
            text.strip_prefix(['-', '*', '+'])
        };
        if let Some(rest) = after.filter(|s| s.is_empty() || s.starts_with([' ', '\t'])) {
            text = rest.trim_start();
            if ["[ ]", "[x]", "[X]"].iter().any(|m| text.starts_with(m))
                && (text.len() == 3 || text[3..].starts_with([' ', '\t']))
            {
                text = text[3..].trim_start();
            }
        }
        let body = text.trim_start_matches('#');
        let heading = (1..=6).contains(&(text.len() - body.len()))
            && (body.is_empty() || body.starts_with([' ', '\t']));
        if heading {
            text = body.trim_start();
        }
        let ordinary = if heading { Heading } else { Plain };
        emit(Markup, at(text));
        while !text.is_empty() {
            let pos = at(text);
            if text.starts_with('`') {
                let inner = text.trim_start_matches('`');
                let n = text.len() - inner.len();
                emit(Markup, pos + n);
                if let Some(i) = inner.find(&text[..n]) {
                    emit(Code, pos + n + i);
                    emit(Markup, pos + 2 * n + i);
                    text = &inner[i + n..];
                } else {
                    text = inner;
                }
            } else if let Some(label) = text.strip_prefix('[')
                && let Some(i) = label.find(['[', ']'])
                && let Some(url) = label[i..].strip_prefix("](")
                && let Some(j) = url.find(['[', ')'])
                && url.as_bytes()[j] == b')'
            {
                emit(Markup, pos + 1);
                emit(Link, pos + 1 + i);
                emit(Markup, pos + 4 + i + j);
                text = &url[j + 1..];
            } else {
                let n = text
                    .find(['*', '_', '~', '=', '[', ']', '!', '`'])
                    .unwrap_or(text.len());
                emit(if n == 0 { Markup } else { ordinary }, pos + n.max(1));
                text = &text[n.max(1)..];
            }
        }
        out
    }
}

#[test]
fn markdown_runs_cover_source_and_respect_long_fences() {
    use TokenKind::*;
    let mut state = HighlightState::default();
    for (s, kinds) in [
        ("## 章", vec![Markup, Heading]),
        ("> - [x] 已读", vec![Markup, Plain]),
        ("42. 中文", vec![Markup, Plain]),
        ("[阅读](url)", vec![Markup, Link, Markup]),
        ("`行内`", vec![Markup, Code, Markup]),
        ("- - -", vec![Markup]),
        ("````rs", vec![Markup]),
        ("```", vec![Code]),
        ("# 字面", vec![Code]),
        ("````", vec![Markup]),
    ] {
        let tokens = state.line(SyntaxLang::Markdown, s);
        assert_eq!(tokens.iter().map(|t| t.kind).collect::<Vec<_>>(), kinds);
        assert_eq!(
            tokens
                .iter()
                .map(|t| &s[t.range.clone()])
                .collect::<std::string::String>(),
            s
        );
    }
    assert_eq!(state, HighlightState::default());
}

fn is_key(lang: SyntaxLang, tail: &str) -> bool {
    use SyntaxLang::*;
    match lang {
        Json | Yaml | Js | Ts | Css => tail.trim_start().starts_with(':'),
        Toml | Html => tail.trim_start().starts_with('='),
        _ => false,
    }
}
fn keyword(lang: SyntaxLang, word: &str) -> bool {
    use SyntaxLang::*;
    // 静态表按 ASCII 升序排列；不为每个标识符构造小写字符串，也不把其他语言的关键字误着色。
    let words: &[&str] = match lang {
        Rust => &[
            "Self", "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
            "enum", "extern", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
            "move", "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait",
            "type", "unsafe", "use", "where", "while", "yield",
        ],
        Python => &[
            "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def",
            "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
            "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return",
            "try", "while", "with", "yield",
        ],
        Js | Ts => &[
            "as",
            "async",
            "await",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "debugger",
            "default",
            "delete",
            "do",
            "else",
            "enum",
            "export",
            "extends",
            "finally",
            "for",
            "from",
            "function",
            "if",
            "implements",
            "import",
            "in",
            "instanceof",
            "interface",
            "let",
            "new",
            "of",
            "private",
            "protected",
            "public",
            "readonly",
            "return",
            "static",
            "super",
            "switch",
            "this",
            "throw",
            "try",
            "type",
            "typeof",
            "var",
            "void",
            "while",
            "with",
            "yield",
        ],
        C => &[
            "alignas",
            "auto",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "constexpr",
            "continue",
            "default",
            "delete",
            "do",
            "else",
            "enum",
            "explicit",
            "extern",
            "for",
            "friend",
            "if",
            "include",
            "inline",
            "namespace",
            "new",
            "operator",
            "override",
            "private",
            "protected",
            "public",
            "return",
            "signed",
            "sizeof",
            "static",
            "struct",
            "switch",
            "template",
            "this",
            "throw",
            "try",
            "typedef",
            "typename",
            "union",
            "unsigned",
            "using",
            "virtual",
            "volatile",
            "while",
        ],
        Java => &[
            "abstract",
            "assert",
            "break",
            "case",
            "catch",
            "class",
            "continue",
            "default",
            "do",
            "else",
            "enum",
            "extends",
            "final",
            "finally",
            "for",
            "if",
            "implements",
            "import",
            "instanceof",
            "interface",
            "native",
            "new",
            "package",
            "private",
            "protected",
            "public",
            "return",
            "static",
            "super",
            "switch",
            "synchronized",
            "this",
            "throw",
            "throws",
            "transient",
            "try",
            "volatile",
            "while",
        ],
        Go => &[
            "break",
            "case",
            "chan",
            "const",
            "continue",
            "default",
            "defer",
            "else",
            "fallthrough",
            "for",
            "func",
            "go",
            "goto",
            "if",
            "import",
            "interface",
            "map",
            "package",
            "range",
            "return",
            "select",
            "struct",
            "switch",
            "type",
            "var",
        ],
        Sql => &[
            "alter", "and", "as", "asc", "by", "case", "create", "delete", "desc", "distinct",
            "else", "end", "from", "group", "having", "in", "index", "inner", "insert", "into",
            "is", "join", "left", "like", "limit", "not", "null", "offset", "on", "or", "order",
            "outer", "right", "select", "set", "table", "then", "union", "update", "values",
            "when", "where",
        ],
        Shell => &[
            "break", "case", "continue", "do", "done", "echo", "elif", "else", "esac", "exit",
            "export", "fi", "for", "function", "if", "in", "local", "return", "source", "then",
            "until", "while",
        ],
        _ => return false,
    };
    if lang == Sql {
        words.iter().any(|k| k.eq_ignore_ascii_case(word))
    } else {
        words.binary_search(&word).is_ok()
    }
}

fn quoted_len(s: &str, quote: char) -> usize {
    let mut chars = s.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == quote {
            return i + 1;
        }
    }
    s.len()
}
fn number_len(s: &str) -> usize {
    let num = s.strip_prefix('-').unwrap_or(s);
    let mut i = s.len() - num.len();
    if num.starts_with("0x") || num.starts_with("0X") {
        return i
            + 2
            + num[2..]
                .bytes()
                .take_while(|c| c.is_ascii_hexdigit() || *c == b'_')
                .count();
    }
    let digits = |s: &str| {
        s.bytes()
            .take_while(|c| c.is_ascii_digit() || *c == b'_')
            .count()
    };
    i += digits(&s[i..]);
    if s[i..].starts_with('.') && s.as_bytes().get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        i += digits(&s[i..]);
    }
    if s[i..].starts_with(['e', 'E']) {
        let from = i + 1 + usize::from(s[i + 1..].starts_with(['+', '-']));
        let n = digits(&s[from..]);
        if n > 0 {
            i = from + n;
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn semantic_ranges_and_multiline_state() {
        use TokenKind::*;
        let line = r#"{"汉\"字": -1.2e+3, "ok":true}"#;
        let tokens = highlight_line(SyntaxLang::Json, line);
        let find = |kind| {
            &line[tokens
                .iter()
                .find(|t| t.kind == kind)
                .unwrap()
                .range
                .clone()]
        };
        assert_eq!(find(Key), r#""汉\"字""#);
        assert_eq!(find(Number), "-1.2e+3");
        assert_eq!(find(Constant), "true");
        let mut state = HighlightState::default();
        let src = "pub fn 计算() { /* a";
        let rust = state.line(SyntaxLang::Rust, src);
        assert_eq!(rust[0].kind, Keyword);
        assert!(
            rust.iter()
                .any(|t| t.kind == Function && &src[t.range.clone()] == "计算")
        );
        assert_eq!(state.line(SyntaxLang::Rust, "b */ }")[0].kind, Comment);
        assert_eq!(state, HighlightState::default());
        for (lang, s) in [
            (SyntaxLang::Js, "const x = 3;"),
            (SyntaxLang::Python, "def hello():"),
            (SyntaxLang::Sql, "SELECT * FROM 书"),
        ] {
            assert_eq!(highlight_line(lang, s)[0].kind, Keyword);
        }
    }
}

#[test]
fn language_detection_keeps_explicit_language_and_plain_prose() {
    for (name, source, lang) in [
        ("file.abc", "#!/usr/bin/env python3", SyntaxLang::Python),
        ("file.sh", "#!/usr/bin/env python3", SyntaxLang::Shell),
        ("note", "{\"msg\": \"你好\"}", SyntaxLang::Json),
        ("text.txt", "普通的笔记", SyntaxLang::Plain),
        ("main", "fn main() {}", SyntaxLang::Rust),
    ] {
        assert_eq!(SyntaxLang::detect(Path::new(name), source), lang);
    }
}
