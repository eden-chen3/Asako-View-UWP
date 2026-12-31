//! 只存源码字节范围和扁平索引。不重新序列化 CSS，调色时只改所选引用。
//! 声明解析失败交还 cssparser 恢复；从不对选择器、字符串或 URL 作颜色猜测。
use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, Token,
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
};
mod color;
pub type Rgba = [u8; 4];
pub type Span = Range<usize>;
#[derive(Debug)]
pub struct Hit {
    pub span: Span,
    pub declaration: usize,
}
#[derive(Debug)]
pub struct Swatch {
    pub rgba: Rgba,
    pub hits: Vec<Hit>,
}
#[derive(Debug)]
pub struct Rule {
    pub parent: Option<usize>,
    pub header: Span,
    pub span: Span,
    pub depth: usize,
    /// 子树的开区间终点。折叠时直接跳过整段。
    pub end: usize,
    pub property: Option<String>,
    pub declarations: Vec<usize>,
}
#[derive(Debug)]
pub struct Declaration {
    pub rule: usize,
    pub name: String,
    pub span: Span,
    pub value: Span,
    pub important: bool,
    pub colors: Vec<usize>,
    pub refs: Vec<Reference>,
}
#[derive(Debug)]
pub struct Reference {
    pub span: Span,
    pub name: String,
    pub fallback: Option<Span>,
}
#[derive(Debug)]
pub struct Variable {
    pub name: String,
    pub definition: usize,
    pub resolved: String,
    pub cycle: bool,
    pub missing: Vec<String>,
    pub color: Option<Rgba>,
}
#[derive(Debug, Default)]
pub struct CssDoc {
    pub rules: Vec<Rule>,
    pub declarations: Vec<Declaration>,
    pub palette: Vec<Swatch>,
    /// currentColor、var 和 color-mix 依赖 DOM，不能归到常量色。
    pub expressions: Vec<Hit>,
    pub variables: Vec<Variable>,
    pub errors: Vec<Span>,
}
impl CssDoc {
    pub fn parse(text: &str) -> Self {
        let mut p = Parser::new(text);
        let mut b = Builder {
            text,
            doc: Self::default(),
            colors: HashMap::new(),
            parent: None,
        };
        let mut parser = StyleSheetParser::new(&mut p, &mut b);
        while let Some(result) = parser.next() {
            if let Err((_, bad, _)) = result {
                parser.parser.error(bad);
            }
        }
        b.doc.resolve(text);
        b.doc
    }
    /// 搜索保留命中路径，不永久改变用户自己的折叠集合。
    pub fn visible(&self, text: &str, closed: &HashSet<usize>, query: &str) -> Vec<usize> {
        let mut rows = vec![];
        if query.is_empty() {
            let mut i = 0;
            while i < self.rules.len() {
                rows.push(i);
                i = if closed.contains(&i) {
                    self.rules[i].end
                } else {
                    i + 1
                };
            }
        } else {
            let q = query.to_lowercase();
            let mut matched = vec![false; self.rules.len()];
            for (i, r) in self.rules.iter().enumerate().rev() {
                if matched[i]
                    || text[r.header.clone()].to_lowercase().contains(&q)
                    || r.declarations.iter().any(|&j| {
                        text[self.declarations[j].span.clone()]
                            .to_lowercase()
                            .contains(&q)
                    })
                {
                    rows.push(i);
                    if let Some(parent) = r.parent {
                        matched[parent] = true;
                    }
                }
            }
            rows.reverse();
        }
        rows
    }
}
struct Builder<'a> {
    text: &'a str,
    doc: CssDoc,
    colors: HashMap<Rgba, usize>,
    parent: Option<usize>,
}
fn trim(text: &str, r: Span) -> Span {
    let raw = &text[r.clone()];
    let start = r.end - raw.trim_start().len();
    start..start + raw.trim().len()
}
fn consume(p: &mut Parser) -> usize {
    while p.next_including_whitespace_and_comments().is_ok() {}
    p.position().byte_index()
}
impl Builder<'_> {
    fn error(&mut self, bad: &str) {
        let start = bad.as_ptr() as usize - self.text.as_ptr() as usize;
        self.doc.errors.push(start..start + bad.len());
    }
    fn begin(&mut self, start: &ParserState, end: usize, property: Option<String>) -> usize {
        let id = self.doc.rules.len();
        let header = trim(self.text, start.position().byte_index()..end);
        let depth = self.parent.map_or(0, |i| self.doc.rules[i].depth + 1);
        self.doc.rules.push(Rule {
            parent: self.parent,
            span: header.clone(),
            header,
            depth,
            end: id + 1,
            property,
            declarations: vec![],
        });
        id
    }
    fn block(&mut self, start: &ParserState, end: usize, property: Option<String>, p: &mut Parser) {
        let id = self.begin(start, end, property);
        let old = self.parent.replace(id);
        let mut body = RuleBodyParser::new(p, self);
        while let Some(result) = body.next() {
            if let Err((_, bad, _)) = result {
                body.parser.error(bad);
            }
        }
        self.parent = old;
        let pos = p.position().byte_index();
        self.doc.rules[id].span.end = pos + usize::from(self.text[pos..].starts_with('}'));
        self.doc.rules[id].end = self.doc.rules.len();
    }
}
impl<'i> RuleBodyItemParser<'i, (), ()> for Builder<'_> {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        true
    }
}
impl<'i> QualifiedRuleParser<'i> for Builder<'_> {
    type Prelude = usize;
    type QualifiedRule = ();
    type Error = ();
    fn parse_prelude(&mut self, p: &mut Parser<'i>) -> Result<usize, ParseError<()>> {
        Ok(consume(p))
    }
    fn parse_block(
        &mut self,
        end: usize,
        start: &ParserState,
        p: &mut Parser<'i>,
    ) -> Result<(), ParseError<()>> {
        self.block(start, end, None, p);
        Ok(())
    }
}
impl<'i> AtRuleParser<'i> for Builder<'_> {
    type Prelude = (usize, Option<String>);
    type AtRule = ();
    type Error = ();
    fn parse_prelude(
        &mut self,
        name: CowRcStr<'i>,
        p: &mut Parser<'i>,
    ) -> Result<Self::Prelude, ParseError<()>> {
        let reg = if name.eq_ignore_ascii_case("property") {
            p.expect_ident().ok().map(ToString::to_string)
        } else {
            None
        };
        Ok((consume(p), reg))
    }
    fn parse_block(
        &mut self,
        (end, reg): Self::Prelude,
        start: &ParserState,
        p: &mut Parser<'i>,
    ) -> Result<(), ParseError<()>> {
        self.block(start, end, reg, p);
        Ok(())
    }
    fn rule_without_block(
        &mut self,
        (end, reg): Self::Prelude,
        start: &ParserState,
    ) -> Result<(), ()> {
        self.begin(start, end, reg);
        Ok(())
    }
}
#[derive(Default)]
struct Values {
    colors: Vec<(Rgba, Span)>,
    dynamic: Vec<Span>,
    refs: Vec<Reference>,
    important: Option<usize>,
}
impl Values {
    fn scan(&mut self, p: &mut Parser, top: bool, custom: bool) -> Result<(), ParseError<()>> {
        loop {
            p.skip_whitespace();
            let at = p.position().byte_index();
            let Ok(token) = p.next().cloned() else { break };
            let after = p.position().byte_index();
            match token {
                Token::CurlyBracketBlock if top && !custom => {
                    return Err(ParseError::unexpected_token());
                }
                Token::Delim('!') if top => {
                    if p.try_parse(|p| {
                        p.expect_ident_matching("important")?;
                        p.expect_exhausted()
                    })
                    .is_ok()
                    {
                        self.important = Some(at);
                    }
                }
                Token::Hash(v) | Token::IDHash(v) => {
                    if let Ok((r, g, b, a)) = cssparser::color::parse_hash_color(v.as_bytes()) {
                        self.colors
                            .push(([r, g, b, color::byte(a.into())], at..after));
                    }
                }
                Token::Ident(v) => {
                    if v.eq_ignore_ascii_case("currentcolor") {
                        self.dynamic.push(at..after);
                    } else if v.eq_ignore_ascii_case("transparent") {
                        self.colors.push(([0; 4], at..after));
                    } else if let Ok((r, g, b)) = cssparser::color::parse_named_color(&v) {
                        self.colors.push(([r, g, b, 255], at..after));
                    }
                }
                Token::Function(_)
                | Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock => {
                    let name = if let Token::Function(n) = token {
                        n.to_ascii_lowercase()
                    } else {
                        String::new()
                    };
                    let mut reference = None;
                    let mut rgba = None;
                    p.parse_nested_block(|inner| {
                        if name == "url" {
                            consume(inner);
                            return Ok(());
                        }
                        let saved = inner.state();
                        rgba = color::function(&name, inner);
                        if rgba.is_some() {
                            return Ok(());
                        }
                        inner.reset(&saved);
                        if name == "var"
                            && let Ok(var) = inner.expect_ident_cloned()
                        {
                            let fallback = inner
                                .try_parse(|p| p.expect_comma())
                                .is_ok()
                                .then(|| inner.position().byte_index());
                            self.scan(inner, false, custom)?;
                            reference = Some((
                                var.to_string(),
                                fallback.map(|i| i..inner.position().byte_index()),
                            ));
                        } else {
                            self.scan(inner, false, custom)?;
                        }
                        Ok(())
                    })?;
                    let span = at..p.position().byte_index();
                    if let Some(rgba) = rgba {
                        self.colors.push((rgba, span));
                    } else if matches!(name.as_str(), "var" | "color-mix" | "light-dark") {
                        self.dynamic.push(span.clone());
                        if let Some((name, fallback)) = reference {
                            self.refs.push(Reference {
                                span,
                                name,
                                fallback,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
impl<'i> DeclarationParser<'i> for Builder<'_> {
    type Declaration = ();
    type Error = ();
    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        p: &mut Parser<'i>,
        start: &ParserState,
    ) -> Result<(), ParseError<()>> {
        let rule = self.parent.unwrap();
        let declaration = self.doc.declarations.len();
        let begin = p.position().byte_index();
        // 暂存本条声明，遇到 div:hover{...} 时整体回退交给嵌套规则解析，避免污染调色板。
        let mut values = Values::default();
        values.scan(p, true, name.starts_with("--"))?;
        let end = p.position().byte_index();
        let mut colors = vec![];
        for (rgba, span) in values.colors {
            let id = *self.colors.entry(rgba).or_insert_with(|| {
                let id = self.doc.palette.len();
                self.doc.palette.push(Swatch { rgba, hits: vec![] });
                id
            });
            self.doc.palette[id].hits.push(Hit { declaration, span });
            colors.push(id);
        }
        self.doc.expressions.extend(
            values
                .dynamic
                .into_iter()
                .map(|span| Hit { span, declaration }),
        );
        values.refs.sort_by_key(|r| r.span.start);
        self.doc.rules[rule].declarations.push(declaration);
        self.doc.declarations.push(Declaration {
            rule,
            name: name.to_string(),
            span: start.position().byte_index()..end,
            value: trim(self.text, begin..values.important.unwrap_or(end)),
            important: values.important.is_some(),
            colors,
            refs: values.refs,
        });
        Ok(())
    }
}
#[cfg(test)]
mod tests;
mod variables;
