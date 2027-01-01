//! 结构视图的唯一坐标是源码 UTF-8 字节。解析器只压入节点下标，既不递归
//! 构造 DOM，也不会因销毁深树溢出栈。展开、搜索和路径是会话私有投影。
use crate::{TextMatch, buffer::MatchIndex};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};
mod json;
#[cfg(test)]
mod tests;
mod xml;

// 限制索引占用和排版输出，不限制阅读/编辑源码。缩进在写入前计费，防止深树平方膨胀。
const DEPTH: usize = 512;
const NODES: usize = 1_000_000;
const OUTPUT: usize = 64 * 1024 * 1024;
pub const GROUP: usize = 100;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub byte: usize,
    pub line: usize,
    pub column: usize,
    pub message: &'static str,
}
fn problem(text: &str, at: usize, message: &'static str) -> Problem {
    let byte = text.floor_char_boundary(at);
    let before = &text[..byte];
    Problem {
        byte,
        line: 1 + before.matches('\n').count(),
        column: 1 + before.rsplit('\n').next().unwrap().chars().count(),
        message,
    }
}
type Result<T> = std::result::Result<T, Problem>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Object,
    Array,
    String,
    Number,
    Bool,
    Null,
    Document,
    Element,
    Attribute,
    Text,
    CData,
    Comment,
    Pi,
    Declaration,
}
use Kind::*;
#[derive(Debug)]
pub struct Node {
    pub kind: Kind,
    pub parent: Option<usize>,
    pub first_child: Option<usize>,
    pub next_sibling: Option<usize>,
    pub subtree_end: usize,
    pub child_count: usize,
    pub depth: usize,
    pub name_span: Range<usize>,
    pub value_span: Range<usize>,
    pub source_span: Range<usize>,
    /// 在所有子项中的位置（从零起）以及在同名项中的序号（从一起）。
    pub index: usize,
    pub occurrence: usize,
    preserve: bool,
    mixed: bool,
}
#[derive(Debug, Default)]
pub struct TreeDoc {
    pub nodes: Vec<Node>,
    /// 每一百项的首节点；为折叠组直接跳到下一组，零散节点不留组表。
    groups: HashMap<usize, Vec<usize>>,
}

/// 只在容器未闭合期间持有名字计数表。普通键借用切片，转义键按解码值比较。
struct Frame<'a> {
    id: usize,
    last: Option<usize>,
    names: HashMap<Cow<'a, str>, usize>,
}
impl Frame<'_> {
    fn new(id: usize) -> Self {
        Self {
            id,
            last: None,
            names: HashMap::new(),
        }
    }
}
impl TreeDoc {
    pub fn json(text: &str) -> Result<Self> {
        json::parse(text)
    }
    pub fn xml(text: &str) -> Result<Self> {
        xml::parse(text)
    }
    pub fn is_xml(&self) -> bool {
        self.nodes[0].kind == Document
    }

    fn push<'a>(
        &mut self,
        text: &'a str,
        stack: &mut [Frame<'a>],
        kind: Kind,
        name: Range<usize>,
        value: Range<usize>,
        source: Range<usize>,
    ) -> Result<usize> {
        let id = self.nodes.len();
        if stack.len() > DEPTH || id >= NODES {
            return Err(problem(text, source.start, "结构过深或节点过多"));
        }
        let mut node = Node {
            kind,
            parent: None,
            first_child: None,
            next_sibling: None,
            subtree_end: id + 1,
            child_count: 0,
            depth: stack.len(),
            name_span: name,
            value_span: value,
            source_span: source,
            index: 0,
            occurrence: 1,
            preserve: false,
            mixed: false,
        };
        if let Some(top) = stack.last_mut() {
            let p = top.id;
            node.parent = Some(p);
            if let Some(last) = top.last.replace(id) {
                self.nodes[last].next_sibling = Some(id)
            }
            let parent = &mut self.nodes[p];
            node.index = parent.child_count;
            parent.child_count += 1;
            parent.first_child.get_or_insert(id);
            if node.index.is_multiple_of(GROUP) && node.index != 0 {
                self.groups.entry(p).or_insert_with(|| vec![p + 1]).push(id);
            }
            node.preserve = parent.preserve;
            if parent.kind != Array {
                let raw = &text[node.name_span.clone()];
                let key = match kind {
                    Attribute => None,
                    Element => Some(Cow::Borrowed(raw)),
                    Text | CData => Some(Cow::Borrowed("#text")),
                    Comment => Some(Cow::Borrowed("#comment")),
                    Pi | Declaration => Some(Cow::Borrowed("#pi")),
                    _ => Some(json::string(raw)),
                };
                if let Some(key) = key {
                    let n = top.names.entry(key).or_default();
                    *n += 1;
                    node.occurrence = *n;
                }
            }
        }
        self.nodes.push(node);
        Ok(id)
    }
    fn close(&mut self, id: usize, end: usize, value_end: usize) {
        let count = self.nodes.len();
        let n = &mut self.nodes[id];
        n.subtree_end = count;
        n.source_span.end = end;
        n.value_span.end = value_end;
    }
    pub fn children(&self, id: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.nodes[id].first_child, |&i| self.nodes[i].next_sibling)
    }
    /// 前序下标按起点有序；逗号、结束标签等空隙属于最近的外层容器。
    pub fn at(&self, byte: usize) -> usize {
        let mut id = self
            .nodes
            .partition_point(|n| n.source_span.start <= byte)
            .saturating_sub(1);
        while let Some(p) = self.nodes[id].parent {
            if self.nodes[id].source_span.contains(&byte) {
                break;
            }
            id = p;
        }
        id
    }
    pub fn name<'a>(&self, text: &'a str, id: usize) -> Cow<'a, str> {
        let n = &self.nodes[id];
        let raw = &text[n.name_span.clone()];
        if !self.is_xml() && !raw.is_empty() {
            json::string(raw)
        } else {
            Cow::Borrowed(raw)
        }
    }
    pub fn value<'a>(&self, text: &'a str, id: usize) -> Cow<'a, str> {
        let n = &self.nodes[id];
        let raw = &text[n.value_span.clone()];
        match n.kind {
            String => json::string(raw),
            Attribute | Text => xml::decode(raw).unwrap_or(Cow::Borrowed(raw)),
            _ => Cow::Borrowed(raw),
        }
    }
    pub fn ancestors(&self, id: usize) -> Vec<usize> {
        let mut ids: Vec<_> = std::iter::successors(Some(id), |&i| self.nodes[i].parent).collect();
        ids.reverse();
        ids
    }
    /// RFC 6901 先转义波浪号，再转义斜杠。重复键序号仅作 UI 标记，不能混入 Pointer。
    pub fn segment(&self, text: &str, id: usize) -> std::string::String {
        let n = &self.nodes[id];
        let Some(p) = n.parent else {
            return Default::default();
        };
        let k = self.name(text, id);
        let i = n.occurrence;
        match n.kind {
            Element => format!("{k}[{i}]"),
            Attribute => format!("@{k}"),
            Text | CData => format!("text()[{i}]"),
            Comment => format!("comment()[{i}]"),
            Pi | Declaration => format!("processing-instruction()[{i}]"),
            _ if self.nodes[p].kind == Array => n.index.to_string(),
            _ => k.replace('~', "~0").replace('/', "~1"),
        }
    }
    pub fn path(&self, text: &str, id: usize) -> std::string::String {
        if id == 0 && self.is_xml() {
            return "/".into();
        }
        let mut path = std::string::String::new();
        for i in self.ancestors(id).into_iter().skip(1) {
            path.push('/');
            path.push_str(&self.segment(text, i));
        }
        path
    }
    /// 与通用查找共用紧凑命中索引。路径检索只保留当前祖先串，不为每项复制整条路径。
    pub fn search(
        &self,
        text: &str,
        query: &str,
        exact: bool,
        cancel: &AtomicBool,
    ) -> Option<(MatchIndex, Vec<usize>)> {
        let mut hits = MatchIndex::default();
        let mut ids = vec![];
        let q = query.to_lowercase();
        let matches_query = |s: &str| if exact { s == q } else { s.contains(&q) };
        let by_path = q.contains('/') || q.starts_with('@') || q.contains('[');
        let mut path = std::string::String::new();
        let mut ends = vec![];
        let mut line = 0;
        let mut prev = 0;
        for (id, n) in self.nodes.iter().enumerate() {
            if id % 256 == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            // 旧快照或损坏的跨度不能进入 name/value 的字符串切片。
            let start = n.source_span.start;
            if start < prev
                || start > text.len()
                || !text.is_char_boundary(start)
                || text.get(n.name_span.clone()).is_none()
                || text.get(n.value_span.clone()).is_none()
            {
                continue;
            }
            if by_path {
                ends.truncate(n.depth);
                path.truncate(*ends.last().unwrap_or(&0));
                if id != 0 {
                    path.push('/');
                    path.push_str(&self.segment(text, id).to_lowercase());
                }
                ends.push(path.len());
            }
            // @name 既可以是完整 XPath 的末段，也能单独作为精确属性名查询。
            let matches = (by_path && matches_query(&path))
                || n.kind == Attribute && matches_query(&self.segment(text, id).to_lowercase())
                || matches_query(&self.name(text, id).to_lowercase())
                || !matches!(n.kind, Array | Object | Document | Element)
                    && matches_query(&self.value(text, id).to_lowercase());
            if matches {
                let end = if n.name_span.is_empty() {
                    n.value_span.end.min(start + 1)
                } else {
                    n.name_span.end
                };
                if end < start {
                    continue;
                }
                line += text[prev..start].matches('\n').count();
                prev = start;
                hits.push(TextMatch {
                    line,
                    range: start..text.ceil_char_boundary(end),
                });
                ids.push(id);
            }
        }
        Some((hits, ids))
    }
    /// 显式操作才产生排版结果。输入必须是构造索引的不可变快照。
    pub fn format(&self, text: &str, pretty: bool) -> Result<std::string::String> {
        let mut out = Output {
            text,
            value: Default::default(),
        };
        if self.is_xml() {
            xml::format(self, &mut out, pretty)?
        } else {
            json::format(self, &mut out, pretty)?
        }
        Ok(out.value)
    }
}
struct Output<'a> {
    text: &'a str,
    value: std::string::String,
}
impl Output<'_> {
    fn reserve(&self, count: usize, at: usize) -> Result<()> {
        if count > OUTPUT - self.value.len() {
            return Err(problem(self.text, at, "排版结果过大"));
        }
        Ok(())
    }
    fn put(&mut self, s: &str, at: usize) -> Result<()> {
        self.reserve(s.len(), at)?;
        self.value.push_str(s);
        Ok(())
    }
    fn indent(&mut self, depth: usize, at: usize) -> Result<()> {
        self.reserve(1 + depth * 2, at)?;
        self.value.push('\n');
        self.value.extend(std::iter::repeat_n(' ', 2 * depth));
        Ok(())
    }
}

/// 组是显示行而非语法节点，不改变路径、源码范围或数组计数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    Node(usize),
    Group(usize, usize),
}
#[derive(Debug)]
pub struct Projection {
    pub rows: Vec<Row>,
    levels: usize,
    exceptions: HashSet<Row>,
}
impl Default for Projection {
    fn default() -> Self {
        Self {
            rows: vec![],
            levels: 2,
            exceptions: HashSet::new(),
        }
    }
}
impl Projection {
    pub fn open(&self, doc: &TreeDoc, row: Row) -> bool {
        let base = match row {
            Row::Node(i) => doc.nodes[i].depth < self.levels,
            Row::Group(..) => self.levels == usize::MAX,
        };
        base ^ self.exceptions.contains(&row)
    }
    pub fn level(&mut self, doc: &TreeDoc, levels: usize) {
        self.levels = levels;
        self.exceptions.clear();
        self.refresh(doc);
    }
    pub fn toggle(&mut self, doc: &TreeDoc, row: Row) {
        if !self.exceptions.remove(&row) {
            self.exceptions.insert(row);
        }
        self.refresh(doc);
    }
    /// 同一批搜索结果只投影一次。若父级已访问过，它的祖先也已展开。
    pub fn reveal(&mut self, doc: &TreeDoc, ids: &[usize]) {
        let mut visited = HashSet::new();
        let mut changed = self.rows.is_empty();
        for &id in ids {
            let mut child = id;
            while let Some(p) = doc.nodes[child].parent {
                let group = Row::Group(p, doc.nodes[child].index / GROUP);
                if doc.groups.contains_key(&p) && !self.open(doc, group) {
                    if !self.exceptions.remove(&group) {
                        self.exceptions.insert(group);
                    }
                    changed = true;
                }
                if !visited.insert(p) {
                    break;
                }
                let row = Row::Node(p);
                if !self.open(doc, row) {
                    // 默认展开的节点若被手动收起，例外位表示“关闭”，此时要移除它。
                    if !self.exceptions.remove(&row) {
                        self.exceptions.insert(row);
                    }
                    changed = true;
                }
                child = p;
            }
        }
        if changed {
            self.refresh(doc);
        }
    }
    /// 组行对应组内首项，折叠状态下也可定位到该组的源码。
    pub fn node_at(&self, doc: &TreeDoc, row: usize) -> Option<usize> {
        match *self.rows.get(row)? {
            Row::Node(i) => Some(i),
            Row::Group(parent, group) => doc.groups.get(&parent)?.get(group).copied(),
        }
    }
    pub fn index(&self, doc: &TreeDoc, id: usize) -> usize {
        self.rows
            .partition_point(|&row| match row {
                Row::Node(i) => i <= id,
                Row::Group(p, j) => doc.groups[&p][j] <= id,
            })
            .saturating_sub(1)
    }
    pub fn refresh(&mut self, doc: &TreeDoc) {
        self.rows.clear();
        let mut i = 0;
        while i < doc.nodes.len() {
            let n = &doc.nodes[i];
            if let Some(p) = n.parent
                && n.index.is_multiple_of(GROUP)
                && let Some(groups) = doc.groups.get(&p)
            {
                let j = n.index / GROUP;
                let group = Row::Group(p, j);
                self.rows.push(group);
                if !self.open(doc, group) {
                    i = groups
                        .get(j + 1)
                        .copied()
                        .unwrap_or(doc.nodes[p].subtree_end);
                    continue;
                }
            }
            let row = Row::Node(i);
            self.rows.push(row);
            i = if self.open(doc, row) {
                i + 1
            } else {
                n.subtree_end
            };
        }
    }
}
