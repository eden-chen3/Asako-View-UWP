//! UTF-8 切片读取器直接给出原文边界。拒绝 DTD，只接受 XML 五个内建实体
//! 和数字引用；即使其他 crate 打开 escape-html，也不启用 HTML 实体表。
use super::*;
use quick_xml::{
    NsReader,
    escape::{resolve_xml_entity, unescape_with},
    events::Event,
    name::ResolveResult,
};
pub(super) fn decode(s: &str) -> Option<Cow<'_, str>> {
    unescape_with(s, resolve_xml_entity).ok()
}

pub(super) fn parse(text: &str) -> Result<TreeDoc> {
    let mut reader = NsReader::from_str(text);
    reader.config_mut().check_comments = true;
    let mut doc = TreeDoc::default();
    let root = doc.push(text, &mut [], Document, 0..0, 0..text.len(), 0..text.len())?;
    let mut stack = vec![Frame::new(root)];
    let mut seen = false;
    loop {
        let at = reader.buffer_position() as usize;
        let event = reader
            .read_event()
            .map_err(|_| problem(text, reader.error_position() as usize, "XML 标签或属性无效"))?;
        let end = reader.buffer_position() as usize;
        let parent = stack.last().unwrap().id;
        let bad = || problem(text, at, "XML 标签或属性无效");
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::DocType(_) => return Err(problem(text, at, "不允许 DTD 或外部实体")),
            Event::Eof => {
                if !seen || stack.len() != 1 {
                    return Err(bad());
                }
                doc.close(root, end, end);
                return Ok(doc);
            }
            Event::Start(e) | Event::Empty(e) => {
                if parent == root {
                    if seen {
                        return Err(bad());
                    }
                    seen = true;
                }
                if matches!(
                    reader.resolver().resolve_element(e.name()).0,
                    ResolveResult::Unknown(_)
                ) {
                    return Err(bad());
                }
                let name = at + 1..at + 1 + e.name().as_ref().len();
                let mut cursor = name.end;
                let id = doc.push(text, &mut stack, Element, name, end..end, at..end)?;
                stack.push(Frame::new(id));
                for attr in e.attributes() {
                    let a = attr.map_err(|_| problem(text, cursor, "XML 标签或属性无效"))?;
                    if matches!(
                        reader.resolver().resolve_attribute(a.key).0,
                        ResolveResult::Unknown(_)
                    ) {
                        return Err(bad());
                    }
                    // 只沿当前标签向前走，支持单双引号、重复的值和等号两侧任意空白。
                    let key = text[cursor..end].trim_start_matches([' ', '\n', '\t', '\r']);
                    let start = end - key.len();
                    let name = start..start + a.key.as_ref().len();
                    let value =
                        name.end + text[name.end..end].find(['\'', '"']).ok_or_else(bad)? + 1;
                    cursor = value + a.value.len() + 1;
                    let raw = &text[value..cursor - 1];
                    if raw.contains('<') || decode(raw).is_none() {
                        return Err(problem(text, value, "XML 标签或属性无效"));
                    }
                    if &text[name.clone()] == "xml:space" {
                        doc.nodes[id].preserve = raw != "default";
                    }
                    doc.push(
                        text,
                        &mut stack,
                        Attribute,
                        name,
                        value..cursor - 1,
                        start..cursor,
                    )?;
                }
                if empty {
                    stack.pop();
                    doc.close(id, end, end);
                }
            }
            Event::End(_) => {
                if parent == root {
                    return Err(bad());
                }
                stack.pop();
                doc.close(parent, end, at);
            }
            Event::Text(_) | Event::GeneralRef(_) => {
                let raw = &text[at..end];
                if decode(raw).is_none() || raw.contains("]]>") {
                    return Err(problem(text, at, "无效的 XML 实体或文本"));
                }
                let space = raw
                    .bytes()
                    .all(|c| matches!(c, b' ' | b'\n' | b'\r' | b'\t'));
                if parent == root && !space {
                    return Err(bad());
                }
                if !space || !raw.contains(['\r', '\n']) {
                    doc.nodes[parent].mixed = true;
                }
                // Reader 将 &amp; 拆成单独事件；在同一文本节点里合并，保持 XPath 连贯。
                if let Some(prev) = stack.last().unwrap().last
                    && doc.nodes[prev].kind == Text
                {
                    doc.close(prev, end, end);
                } else {
                    doc.push(text, &mut stack, Text, 0..0, at..end, at..end)?;
                }
            }
            Event::CData(_) => {
                if parent == root {
                    return Err(bad());
                }
                doc.nodes[parent].mixed = true;
                doc.push(text, &mut stack, CData, 0..0, at + 9..end - 3, at..end)?;
            }
            Event::Comment(_) => {
                doc.push(text, &mut stack, Comment, 0..0, at + 4..end - 3, at..end)?;
            }
            Event::Decl(_) | Event::PI(_) => {
                let kind = if matches!(event, Event::Decl(_)) {
                    Declaration
                } else {
                    Pi
                };
                if kind == Declaration && at != 0 {
                    return Err(bad());
                }
                let target = text[at + 2..end - 2]
                    .split_ascii_whitespace()
                    .next()
                    .ok_or_else(bad)?;
                doc.push(
                    text,
                    &mut stack,
                    kind,
                    at + 2..at + 2 + target.len(),
                    at + 2..end - 2,
                    at..end,
                )?;
            }
        }
    }
}

/// 只排版纯元素内容的标签间缩进。混合内容、仅文本节点、CDATA 和
/// xml:space 的整个区间按原文拷贝，包括标签内引号和属性空格。
pub(super) fn format(doc: &TreeDoc, out: &mut Output, pretty: bool) -> Result<()> {
    let text = out.text;
    let mut at = 0;
    let mut i = 0;
    while i < doc.nodes.len() {
        let n = &doc.nodes[i];
        if n.kind == Attribute {
            i += 1;
            continue;
        }
        if n.kind == Text {
            i += 1;
            continue;
        }
        if !out.value.is_empty() && pretty {
            out.indent(n.depth - 1, n.source_span.start)?
        }
        let expand = matches!(n.kind, Document | Element)
            && !n.preserve
            && !n.mixed
            && doc
                .children(i)
                .any(|j| !matches!(doc.nodes[j].kind, Attribute | Text));
        if expand {
            out.put(
                &text[n.source_span.start..n.value_span.start],
                n.source_span.start,
            )?;
            i += 1;
            continue;
        }
        out.put(&text[n.source_span.clone()], n.source_span.start)?;
        at = n.source_span.end;
        i = n.subtree_end;
        let mut p = n.parent;
        // 跳过原缩进后检查是否需要连续闭合外层；无需递归。
        while let Some(id) = p {
            let parent = &doc.nodes[id];
            while i < parent.subtree_end && doc.nodes[i].kind == Text {
                i += 1;
            }
            if i < parent.subtree_end {
                break;
            }
            if id != 0 {
                if pretty {
                    out.indent(parent.depth - 1, at)?
                }
                out.put(&text[parent.value_span.end..parent.source_span.end], at)?;
                at = parent.source_span.end;
            }
            p = parent.parent;
        }
    }
    if at < text.len() && text[at..].trim().is_empty() && pretty {
        out.put(&text[at..], at)?
    }
    Ok(())
}
