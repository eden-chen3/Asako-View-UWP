//! 只把白名单标签翻译成原生样式和静态对象。属性不传给浏览器，不解析 CSS、事件或脚本。
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HtmlAlign {
    Left,
    Center,
    Right,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptPosition {
    Super,
    Sub,
}

struct TagInfo<'a> {
    name: String,
    closing: bool,
    attrs: &'a str,
}
impl<'a> TagInfo<'a> {
    fn parse(raw: &'a str) -> Self {
        let inner = raw.trim_start_matches('<').trim_end_matches('>').trim();
        let closing = inner.starts_with('/');
        let inner = inner.trim_start_matches('/');
        let end = inner.find([' ', '\t', '\n', '/']).unwrap_or(inner.len());
        Self {
            name: inner[..end].to_ascii_lowercase(),
            closing,
            attrs: &inner[end..],
        }
    }
    /// 独立扫描属性名，避免把 data-src、title 中的 href 等误作资源。
    fn attr(&self, key: &str) -> Option<String> {
        let mut rest = self.attrs.trim();
        while !rest.is_empty() {
            let end = rest.find(['=', ' ', '\t', '\n']).unwrap_or(rest.len());
            let name = &rest[..end];
            rest = rest[end..].trim_start();
            let mut value = "";
            if let Some(v) = rest.strip_prefix('=') {
                let v = v.trim_start();
                if v.starts_with(['\'', '"']) {
                    let end = v[1..].find(v.as_bytes()[0] as char)? + 1;
                    value = &v[1..end];
                    rest = v[end + 1..].trim_start();
                } else {
                    let end = v.find(char::is_whitespace).unwrap_or(v.len());
                    value = &v[..end];
                    rest = v[end..].trim_start();
                }
            }
            if name.eq_ignore_ascii_case(key) {
                return Some(entities(value));
            }
        }
        None
    }
    fn align(&self) -> Option<HtmlAlign> {
        match self.attr("align")?.to_ascii_lowercase().as_str() {
            "center" => Some(HtmlAlign::Center),
            "left" => Some(HtmlAlign::Left),
            "right" => Some(HtmlAlign::Right),
            _ => None,
        }
    }
    fn extent(&self, key: &str) -> Option<u32> {
        self.attr(key)?
            .trim_end_matches("px")
            .parse()
            .ok()
            .filter(|n| *n > 0)
    }
}

fn entities(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}
// 解析层只保留目标；是否允许读取、联网或跳转由应用决定。
pub(super) fn valid_url(url: &str) -> bool {
    !url.contains('\0')
}

#[derive(Default)]
pub(super) struct InlineTags(Vec<(String, InlineStyle)>);
impl InlineTags {
    /// 原始 HTML 的内部文本不走公式解释器；文章其余部分仍可独立识别。
    pub(super) fn is_active(&self) -> bool {
        !self.0.is_empty()
    }

    pub(super) fn apply(&self, style: &mut InlineStyle) {
        if let Some((_, s)) = self.0.last() {
            style.bold |= s.bold;
            style.italic |= s.italic;
            style.strike |= s.strike;
            style.code |= s.code;
            style.kbd |= s.kbd;
            style.highlight |= s.highlight;
            style.underline |= s.underline;
            style.script = s.script;
            style.align = s.align;
            style.hidden |= s.hidden;
            if s.link.is_some() {
                style.link.clone_from(&s.link);
                style.link_title.clone_from(&s.link_title);
            }
        }
    }
    pub(super) fn token(
        &mut self,
        raw: &str,
        r: Range<usize>,
        mut style: InlineStyle,
        out: &mut Inlines,
    ) {
        let tag = TagInfo::parse(raw);
        self.apply(&mut style);
        let name = tag.name.as_str();
        if tag.closing {
            if let Some(i) = self.0.iter().rposition(|(n, _)| n == name) {
                self.0.truncate(i);
            }
            return;
        }
        let text = match name {
            "br" => {
                style.line_break = Some(LineBreak::Hard);
                "\n".into()
            }
            "img" => {
                let url = tag.attr("src").filter(|s| valid_url(s)).unwrap_or_default();
                let alt = tag.attr("alt").unwrap_or_default();
                style.image = Some(Box::new(Image {
                    url,
                    alt: alt.clone(),
                    title: tag.attr("title").unwrap_or_default(),
                    width: tag.extent("width"),
                    height: tag.extent("height"),
                    align: tag.align().or(style.align),
                    link: style.link.clone(),
                }));
                alt
            }
            _ if raw.starts_with("<!--") => {
                style.hidden = true;
                String::new()
            }
            _ => {
                let mut nested = InlineStyle::default();
                self.apply(&mut nested);
                match name {
                    "kbd" => nested.kbd = true,
                    "sup" => nested.script = Some(ScriptPosition::Super),
                    "sub" => nested.script = Some(ScriptPosition::Sub),
                    "mark" => nested.highlight = true,
                    "u" => nested.underline = true,
                    "strong" | "b" => nested.bold = true,
                    "i" | "em" => nested.italic = true,
                    "del" | "s" => nested.strike = true,
                    "code" => nested.code = true,
                    "a" => {
                        nested.link = tag.attr("href").filter(|s| valid_url(s));
                        nested.link_title = tag.attr("title");
                    }
                    "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        nested.align = tag.align().or(nested.align)
                    }
                    "script" | "style" | "iframe" | "object" => nested.hidden = true,
                    _ => return,
                }
                if self.0.len() < 64 && !raw.trim_end().ends_with("/>") {
                    self.0.push((tag.name, nested));
                }
                return;
            }
        };
        out.push(Inline {
            text,
            source_range: r,
            style,
        });
    }
}

/// 找到引号外的 >。畸形标签按普通文本保留，绝不跳过当前行之后的内容。
fn tag_len(s: &str) -> Option<usize> {
    if s.starts_with("<!--") {
        return Some(s.find("-->")? + 3);
    }
    if !s
        .as_bytes()
        .get(1)
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'/')
    {
        return None;
    }
    let mut q = None;
    for (i, b) in s.bytes().enumerate().skip(1) {
        match b {
            b'\'' | b'"' if q.is_none() => q = Some(b),
            _ if q == Some(b) => q = None,
            b'>' if q.is_none() => return Some(i + 1),
            b'<' if q.is_none() => return None,
            _ => {}
        }
    }
    None
}

#[derive(Default)]
struct Fragment {
    tags: InlineTags,
    content: Inlines,
    level: Option<u8>,
    summary: bool,
}
impl Fragment {
    fn flush(&mut self, blocks: &mut Vec<Block>) {
        let mut content = mem::take(&mut self.content);
        while content
            .last()
            .is_some_and(|s| s.style.line_break == Some(LineBreak::Soft))
        {
            content.pop();
        }
        let (Some(first), Some(last)) = (content.first(), content.last()) else {
            return;
        };
        if self.summary
            && let Some(Block {
                kind: BlockKind::Details { summary, .. },
                source_range,
            }) = blocks.last_mut()
        {
            source_range.end = last.source_range.end;
            summary.extend(content);
            return;
        }
        let source_range = first.source_range.start..last.source_range.end;
        let kind = if let Some(level) = self.level {
            BlockKind::Heading { level, content }
        } else {
            paragraph(content)
        };
        blocks.push(Block { source_range, kind });
    }
    fn tag(&mut self, s: &str, r: Range<usize>, blocks: &mut Vec<Block>) {
        let tag = TagInfo::parse(s);
        match tag.name.as_str() {
            "details" => {
                self.flush(blocks);
                self.summary = false;
                let kind = if tag.closing {
                    BlockKind::HtmlBlock("</details>".into())
                } else {
                    BlockKind::Details {
                        open: tag.attr("open").is_some(),
                        summary: vec![],
                        blocks: vec![],
                    }
                };
                blocks.push(Block {
                    kind,
                    source_range: r,
                });
                return;
            }
            "summary" => {
                self.flush(blocks);
                self.summary = !tag.closing;
                return;
            }
            "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush(blocks);
                self.level = if tag.closing {
                    None
                } else {
                    tag.name.strip_prefix('h').and_then(|s| s.parse().ok())
                };
            }
            _ => {}
        }
        self.tags
            .token(s, r, InlineStyle::default(), &mut self.content);
    }
}

pub(super) fn expand(source: &str, range: Range<usize>, parts: Inlines, blocks: &mut Vec<Block>) {
    let raw = &source[range.clone()];
    let trimmed = raw.trim();
    if trimmed.starts_with("<!--") && trimmed.find("-->") == Some(trimmed.len().saturating_sub(3)) {
        blocks.push(Block {
            source_range: range,
            kind: BlockKind::HiddenComment,
        });
        return;
    }
    // 保留旧的无属性、纯文字 div 块契约，不把未知 HTML 交给外部执行器。
    if let Some(body) = trimmed
        .strip_prefix("<div>")
        .and_then(|s| s.strip_suffix("</div>"))
        && !body.contains('<')
    {
        blocks.push(Block {
            source_range: range,
            kind: BlockKind::HtmlBlock(entities(body)),
        });
        return;
    }
    let mut fragment = Fragment::default();
    let start = blocks.len();
    let mut comment = false;
    for part in parts {
        let mut pos = part.source_range.start;
        let end = part.source_range.end;
        while pos < end {
            let s = &source[pos..end];
            if comment {
                let Some(stop) = s.find("-->") else {
                    break;
                };
                pos += stop + 3;
                comment = false;
                continue;
            }
            if s.starts_with('<') {
                if let Some(n) = tag_len(s) {
                    fragment.tag(&s[..n], pos..pos + n, blocks);
                    pos += n;
                    continue;
                }
                if s.starts_with("<!--") {
                    comment = true;
                    break;
                }
            }
            let first = s.chars().next().unwrap().len_utf8();
            let n = s[first..].find('<').map_or(s.len(), |i| i + first);
            let text = &s[..n];
            let body = text.trim_end_matches('\n');
            let mut style = InlineStyle::default();
            fragment.tags.apply(&mut style);
            if !body.trim().is_empty() || !body.is_empty() && !fragment.content.is_empty() {
                fragment.content.push(Inline {
                    text: if style.hidden {
                        String::new()
                    } else {
                        entities(body)
                    },
                    style,
                    source_range: pos..pos + body.len(),
                });
            }
            if text.ends_with('\n') && !fragment.content.is_empty() {
                fragment.content.push(Inline {
                    text: "\n".into(),
                    style: InlineStyle {
                        line_break: Some(LineBreak::Soft),
                        ..Default::default()
                    },
                    source_range: pos + n - 1..pos + n,
                });
            }
            pos += n;
        }
    }
    fragment.flush(blocks);
    if start == blocks.len() {
        blocks.push(Block {
            source_range: range,
            kind: BlockKind::HiddenComment,
        });
    } else {
        blocks[start].source_range.start = range.start;
        blocks.last_mut().unwrap().source_range.end = range.end;
    }
}

/// 用同级块栈配对，跨空行的 Markdown 子树保持原样。未闭合时不把后文塞入折叠区。
pub(super) fn group_details(blocks: &mut Vec<Block>) {
    if !blocks
        .iter()
        .any(|b| matches!(b.kind, BlockKind::Details { .. } | BlockKind::HtmlBlock(_)))
    {
        return;
    }
    let mut stack = vec![];
    for mut b in mem::take(blocks) {
        if matches!(b.kind, BlockKind::Details { .. }) && stack.len() < 64 {
            stack.push(blocks.len());
        }
        if matches!(&b.kind,BlockKind::HtmlBlock(s) if s=="</details>") {
            if let Some(i) = stack.pop() {
                let children = blocks.split_off(i + 1);
                if let BlockKind::Details { blocks: body, .. } = &mut blocks[i].kind {
                    *body = children;
                }
                blocks[i].source_range.end = b.source_range.end;
                continue;
            }
            b.kind = BlockKind::HiddenComment;
        }
        blocks.push(b);
    }
}
