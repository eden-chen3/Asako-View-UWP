//! 迭代式 JSON 文法。栈顶只保存还没闭合的对象/数组，数字从不进入浮点转换。
use super::*;

pub(super) fn string(raw: &str) -> Cow<'_, str> {
    if raw.contains('\\') {
        Cow::Owned(serde_json::from_str(raw).unwrap_or_else(|_| raw.into()))
    } else {
        Cow::Borrowed(raw.get(1..raw.len().saturating_sub(1)).unwrap_or(raw))
    }
}
struct Cursor<'a> {
    text: &'a str,
    i: usize,
}
impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }
    fn error(&self, msg: &'static str) -> Problem {
        problem(self.text, self.i, msg)
    }
    /// 只委托单个转义串的 Unicode 代理对校验，不使用 Value 或递归反序列化。
    fn quoted(&mut self) -> Result<Range<usize>> {
        let at = self.i;
        if !self.eat(b'"') {
            return Err(self.error("需要带双引号的键"));
        }
        let mut escaped = false;
        loop {
            match self.peek() {
                None | Some(0..=31) => return Err(self.error("字符串未闭合或转义无效")),
                Some(b'"') => {
                    self.i += 1;
                    if escaped
                        && let Err(e) =
                            serde_json::from_str::<std::string::String>(&self.text[at..self.i])
                    {
                        return Err(problem(
                            self.text,
                            at + e.column().saturating_sub(1),
                            "字符串未闭合或转义无效",
                        ));
                    }
                    return Ok(at..self.i);
                }
                Some(b'\\') => {
                    escaped = true;
                    self.i += 1;
                    if self.peek().is_some() {
                        self.i += 1;
                    }
                }
                _ => self.i += 1,
            }
        }
    }
    fn digits(&mut self) -> Result<()> {
        let start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
        }
        if self.i == start {
            return Err(self.error("数字格式错误"));
        }
        Ok(())
    }
    fn number(&mut self) -> Result<()> {
        self.eat(b'-');
        if !self.eat(b'0') {
            self.digits()?
        }
        if self.eat(b'.') {
            self.digits()?
        }
        if self.eat(b'e') || self.eat(b'E') {
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            self.digits()?;
        }
        Ok(())
    }
    fn literal(&mut self, value: &str) -> Result<()> {
        for c in value.bytes() {
            if !self.eat(c) {
                return Err(self.error("需要 JSON 值"));
            }
        }
        Ok(())
    }
}
pub(super) fn parse(text: &str) -> Result<TreeDoc> {
    let mut doc = TreeDoc::default();
    let mut c = Cursor { text, i: 0 };
    let mut stack = Vec::<Frame>::new();
    loop {
        c.ws();
        let mut name = 0..0;
        if let Some(top) = stack.last() {
            let n = &doc.nodes[top.id];
            let object = n.kind == Object;
            if c.eat(if object { b'}' } else { b']' }) {
                doc.close(top.id, c.i, c.i);
                stack.pop();
                continue;
            }
            if n.child_count != 0 && !c.eat(b',') {
                return Err(c.error("需要逗号或结束括号"));
            }
            c.ws();
            if object {
                name = c.quoted()?;
                c.ws();
                if !c.eat(b':') {
                    return Err(c.error("键后需要冒号"));
                }
                c.ws();
            }
        } else if !doc.nodes.is_empty() {
            if c.peek().is_some() {
                return Err(c.error("根节点后有多余内容"));
            }
            return Ok(doc);
        }
        let at = c.i;
        let kind = match c.peek() {
            Some(b'{') => {
                c.i += 1;
                Object
            }
            Some(b'[') => {
                c.i += 1;
                Array
            }
            Some(b'"') => {
                c.quoted()?;
                String
            }
            Some(b'-' | b'0'..=b'9') => {
                c.number()?;
                Number
            }
            Some(b't') => {
                c.literal("true")?;
                Bool
            }
            Some(b'f') => {
                c.literal("false")?;
                Bool
            }
            Some(b'n') => {
                c.literal("null")?;
                Null
            }
            _ => return Err(c.error("需要 JSON 值")),
        };
        let start = if name.is_empty() { at } else { name.start };
        let id = doc.push(text, &mut stack, kind, name, at..c.i, start..c.i)?;
        if matches!(kind, Object | Array) {
            stack.push(Frame::new(id));
        }
    }
}

/// 利用节点范围直接复制键和标量。写完最后一个子项后逐级闭合，避免另建词法流。
pub(super) fn format(doc: &TreeDoc, out: &mut Output, pretty: bool) -> Result<()> {
    let text = out.text;
    for (id, n) in doc.nodes.iter().enumerate() {
        let at = n.source_span.start;
        if n.index != 0 {
            out.put(",", at)?
        }
        if pretty && id != 0 {
            out.indent(n.depth, at)?
        }
        if !n.name_span.is_empty() {
            out.put(&text[n.name_span.clone()], at)?;
            out.put(if pretty { ": " } else { ":" }, at)?;
        }
        if n.child_count > 0 {
            out.put(&text[n.value_span.start..n.value_span.start + 1], at)?;
            continue;
        }
        out.put(&text[n.value_span.clone()], at)?;
        let mut child = n;
        while child.next_sibling.is_none()
            && let Some(p) = child.parent
        {
            child = &doc.nodes[p];
            if pretty {
                out.indent(child.depth, at)?
            }
            out.put(if child.kind == Array { "]" } else { "}" }, at)?;
        }
    }
    Ok(())
}
