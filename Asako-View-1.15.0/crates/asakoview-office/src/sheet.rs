//! 工作簿与缓冲的映射：每个可见工作表占一段连续的行，用 Tab 分列。
//! 索引存的是真实行列号，不用非空单元格序号，稀疏表不会悄悄错列。
use super::*;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug)]
pub struct Sheet {
    pub name: String,
    pub start: usize,
    pub rows: Vec<usize>,
    pub cols: Vec<usize>,
    part: String,
    protected: bool,
}
impl Sheet {
    pub fn protected(&self) -> bool {
        self.protected
    }
}
pub fn column(mut n: usize) -> String {
    let mut label = String::new();
    while n > 0 {
        n -= 1;
        label.insert(0, (b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    label
}
fn coord(s: &str) -> Result<(usize, usize)> {
    let i = s.bytes().take_while(u8::is_ascii_uppercase).count();
    ensure!((1..=3).contains(&i), "不支持的单元格地址 {s}");
    let col = s[..i]
        .bytes()
        .fold(0, |acc, c| acc * 26 + usize::from(c - b'A') + 1);
    let row = s[i..].parse::<usize>()?;
    ensure!(
        (1..=1048576).contains(&row) && col <= 16384,
        "单元格超出工作表范围"
    );
    Ok((row, col))
}
fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    n.children().find(|n| tag(*n, name))
}
fn rich(n: Node) -> String {
    n.descendants()
        .filter(|n| tag(*n, "t") && !n.ancestors().any(|a| tag(a, "rPh")))
        .filter_map(|n| n.text())
        .collect()
}

fn strings(zip: &mut Package) -> Result<Vec<String>> {
    if zip.index_for_name("xl/sharedStrings.xml").is_none() {
        return Ok(vec![]);
    }
    let source = xml(zip, "xl/sharedStrings.xml")?;
    let doc = Document::parse(&source)?;
    Ok(doc
        .root_element()
        .children()
        .filter(|n| tag(*n, "si"))
        .map(rich)
        .collect())
}
fn raw_value(n: Node, shared: &[String]) -> Result<String> {
    let raw = child(n, "v").and_then(|n| n.text()).unwrap_or("");
    let v = if let Some(f) = child(n, "f") {
        f.text().map_or_else(|| raw.to_owned(), |s| format!("={s}"))
    } else {
        match n.attribute("t").unwrap_or("n") {
            "s" => shared
                .get(raw.parse::<usize>()?)
                .context("无效共享字符串索引")?
                .clone(),
            "inlineStr" => child(n, "is").map_or_else(String::new, rich),
            "b" => if raw == "1" { "TRUE" } else { "FALSE" }.to_owned(),
            _ => raw.to_owned(),
        }
    };
    Ok(v)
}
fn value(n: Node, shared: &[String]) -> Result<String> {
    let v = raw_value(n, shared)?;
    // 工作表中的换行和制表符不能直接变成缓冲的分隔符。
    Ok(v.replace('\n', "⏎").replace('\t', "⇥").replace('\r', ""))
}

/// 规范化 OOXML 关系表中的相对或绝对 Target 路径，兼容 `/xl/...`、`xl/...` 与 `../`。
fn resolve_rel(base: &str, target: &str) -> String {
    let raw = if let Some(abs) = target.strip_prefix('/') {
        abs.to_owned()
    } else if target.starts_with("xl/") {
        target.to_owned()
    } else {
        format!("{base}/{target}")
    };
    let mut parts = Vec::new();
    for seg in raw.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

pub fn read(zip: &mut Package) -> Result<(Layout, String)> {
    let raw = xml(zip, "xl/workbook.xml")?;
    let book = Document::parse(&raw)?;
    let rel = xml(zip, "xl/_rels/workbook.xml.rels")?;
    let rel = Document::parse(&rel)?;
    let mut paths = HashMap::new();
    for n in rel.descendants().filter(|n| tag(*n, "Relationship")) {
        if n.attribute("Type")
            .is_some_and(|t| t.ends_with("/worksheet"))
            && n.attribute("TargetMode") != Some("External")
        {
            let t = n.attribute("Target").context("工作表链接不完整")?;
            paths.insert(
                n.attribute("Id").context("缺少工作表标识")?,
                resolve_rel("xl", t),
            );
        }
    }
    let shared = strings(zip)?;
    let mut sheets = vec![];
    let mut text = String::new();
    let mut line_count = 0;
    for n in book.descendants().filter(|n| {
        tag(*n, "sheet") && !matches!(n.attribute("state"), Some("hidden" | "veryHidden"))
    }) {
        let id = n
            .attributes()
            .find(|a| a.name() == "id")
            .context("缺少工作表关系")?
            .value();
        let Some(part) = paths.get(id) else { continue };
        let raw = xml(zip, part)?;
        let doc = Document::parse(&raw)?;
        let root = doc.root_element();
        let data = child(root, "sheetData").context("工作表缺少 sheetData")?;
        // 单表预留 A–Z 和 256 行连续录入区；多表保持紧凑，避免每次换表滚过大量空白。
        let single = paths.len() == 1;
        let mut cols = BTreeSet::from_iter(1..=if single { 26 } else { 6 });
        let mut rows = BTreeSet::from_iter(1..=if single { 256 } else { 24 });
        let mut cells = HashMap::new();
        // ECMA-376 允许 <row> 与 <c> 省略可选的 r 属性（pandas/openpyxl 等库常省略），
        // 省略时按前一有效行号/列号递增推导。
        let mut prev_row = 0usize;
        for row_node in data.children().filter(|n| tag(*n, "row")) {
            let r = match row_node.attribute("r") {
                Some(s) => s.parse::<usize>()?,
                None => prev_row + 1,
            };
            ensure!((1..=1048576).contains(&r), "工作表行号超出范围");
            prev_row = r;
            let mut prev_col = 0usize;
            for c_node in row_node.children().filter(|n| tag(*n, "c")) {
                let (cr, c) = match c_node.attribute("r") {
                    Some(s) => coord(s)?,
                    None => (r, prev_col + 1),
                };
                ensure!(c <= 16384, "单元格超出工作表范围");
                prev_col = c;
                let v = value(c_node, &shared)?;
                cols.insert(c);
                rows.insert(cr);
                if !v.is_empty() {
                    cells.insert((cr, c), v);
                }
            }
        }
        // 小范围补齐空行列；绝不为孤立的 XFD1048576 分配整张物理表。
        if *cols.last().unwrap() <= 64 {
            cols.extend(1..=*cols.last().unwrap());
        }
        if *rows.last().unwrap() <= 4096 {
            rows.extend(1..=*rows.last().unwrap());
        }
        ensure!(
            cols.len().saturating_mul(rows.len()) <= 8_000_000,
            "工作表过大，请按工作表拆分后打开"
        );
        let sheet = Sheet {
            name: n.attribute("name").unwrap_or("工作表").into(),
            part: part.clone(),
            start: line_count,
            rows: rows.into_iter().collect(),
            cols: cols.into_iter().collect(),
            protected: child(root, "sheetProtection").is_some(),
        };
        // 每行需要 列数 - 1 个 Tab，行间（含跨表）恰好一个 LF。直接写入最终缓冲，
        // 不再为每行保留一份 String 再 join。行索引用逻辑行数，不能用 UTF-8 字节数。
        let separators = sheet.rows.len() * sheet.cols.len() - usize::from(line_count == 0);
        text.reserve(separators + cells.values().map(String::len).sum::<usize>());
        for &row in &sheet.rows {
            if line_count != 0 {
                text.push('\n');
            }
            for (i, &col) in sheet.cols.iter().enumerate() {
                if i != 0 {
                    text.push('\t');
                }
                if let Some(value) = cells.remove(&(row, col)) {
                    text.push_str(&value);
                }
            }
            line_count += 1;
        }
        sheets.push(sheet);
    }
    ensure!(!sheets.is_empty(), "没有可显示的工作表");
    Ok((Layout::Workbook(sheets), text))
}

/// 只为确实发生变化的单元格重建值节点；字符串写成 inlineStr，不修改其他单元格
/// 可能共用的 sharedStrings。保留单元格样式编号，不把带前导零的编号自动变成数值。
fn cell(at: &str, v: &str, node: Option<Node>) -> Result<String> {
    if let Some(n) = node {
        ensure!(
            child(n, "f").is_none_or(|f| f.attribute("t").is_none_or(|t| t == "normal")),
            "{at} 属于数组或共享公式，请在 Excel 中修改"
        );
        ensure!(
            !n.children()
                .filter(Node::is_element)
                .any(|n| !matches!(n.tag_name().name(), "f" | "is" | "v")),
            "{at} 带有扩展数据，暂不能安全改写"
        );
    }
    let mut attrs = format!("r=\"{at}\"");
    if let Some(n) = node {
        for a in n.attributes().filter(|a| !matches!(a.name(), "r" | "t")) {
            ensure!(a.namespace().is_none(), "不能更改带扩展属性的单元格 {at}");
            attrs.push_str(&format!(
                " {}=\"{}\"",
                a.name(),
                escape(a.value()).replace('"', "&quot;")
            ));
        }
    }
    if v.is_empty() {
        return Ok(format!("<c {attrs}/>"));
    }
    let is_text = node
        .and_then(|n| n.attribute("t"))
        .is_some_and(|v| matches!(v, "s" | "inlineStr" | "str"))
        && node.is_none_or(|n| child(n, "f").is_none());
    let body = if !is_text && v.starts_with('=') && v.len() > 1 {
        format!("<f>{}</f>", escape(&v[1..]))
    } else if !is_text && matches!(v, "TRUE" | "FALSE") {
        attrs.push_str(" t=\"b\"");
        format!("<v>{}</v>", u8::from(v == "TRUE"))
    } else if !is_text
        && v.parse::<f64>().is_ok_and(f64::is_finite)
        && (!v.starts_with('0') || v == "0" || v.starts_with("0."))
        && v.bytes().filter(u8::is_ascii_digit).count() <= 15
    {
        format!("<v>{v}</v>")
    } else {
        attrs.push_str(" t=\"inlineStr\"");
        format!(
            "<is><t xml:space=\"preserve\">{}</t></is>",
            escape(v).replace('⏎', "&#10;").replace('⇥', "&#9;")
        )
    };
    Ok(format!("<c {attrs}>{body}</c>"))
}

/// 既要处理 A1、C1 间新增 B1，也要处理整行不存在和 <row .../> 的情况。
fn insert_children(
    raw: &str,
    parent: Node,
    children: Vec<(Option<usize>, String)>,
    edits: &mut Changes,
) -> Result<()> {
    if children.is_empty() {
        return Ok(());
    }
    let r = parent.range();
    let part = &raw[r.clone()];
    if let Some(head) = part.strip_suffix("/>") {
        let body: String = children.into_iter().map(|(_, s)| s).collect();
        edits.push((r, format!("{head}>{body}</{}>", parent.tag_name().name())));
    } else {
        let end = r.start + part.rfind("</").context("缺少 XML 结束标记")?;
        for (at, s) in children {
            let i = at.unwrap_or(end);
            edits.push((i..i, s));
        }
    }
    Ok(())
}

pub fn update(zip: &mut Package, sheets: &[Sheet], text: &str) -> Result<Parts> {
    let shared = strings(zip)?;
    let mut lines = text.split('\n');
    let mut parts = Parts::new();
    for sheet in sheets {
        let raw = xml(zip, &sheet.part)?;
        let doc = Document::parse(&raw)?;
        let root = doc.root_element();
        ensure!(
            root.default_namespace() == root.tag_name().namespace(),
            "此表使用特殊命名空间，暂不能回写"
        );
        let data = child(root, "sheetData").context("缺少工作表数据")?;
        let mut rows = BTreeMap::new();
        let mut prev_row = 0usize;
        for row in data.children().filter(|n| tag(*n, "row")) {
            let r = match row.attribute("r") {
                Some(s) => s.parse::<usize>()?,
                None => prev_row + 1,
            };
            prev_row = r;
            rows.insert(r, row);
        }
        let mut edits = vec![];
        let mut new_rows = vec![];
        for &r in &sheet.rows {
            let row = rows.get(&r).copied();
            let mut cells = BTreeMap::new();
            if let Some(row) = row {
                let mut prev_col = 0usize;
                for n in row.children().filter(|n| tag(*n, "c")) {
                    let (nr, c) = match n.attribute("r") {
                        Some(s) => coord(s)?,
                        None => (r, prev_col + 1),
                    };
                    prev_col = c;
                    ensure!(nr == r, "单元格行号不一致");
                    cells.insert(c, n);
                }
            }
            let mut fields = lines.next().context("不可删除工作表行")?.split('\t');
            let mut added = vec![];
            for &c in &sheet.cols {
                let v = fields.next().context("不可删除分列符")?;
                let node = cells.get(&c).copied();
                let old = node
                    .map(|n| value(n, &shared))
                    .transpose()?
                    .unwrap_or_default();
                if v == old {
                    continue;
                }
                ensure!(!sheet.protected, "工作表已保护，无法编辑");
                let at = format!("{}{r}", column(c));
                let content = cell(&at, v, node)?;
                if let Some(n) = node {
                    edits.push((n.range(), content));
                } else {
                    let next = cells.range(c..).next().map(|(_, n)| n.range().start);
                    added.push((next, content));
                }
            }
            ensure!(fields.next().is_none(), "不可插入额外分列符");
            if let Some(row) = row {
                insert_children(&raw, row, added, &mut edits)?;
            } else if !added.is_empty() {
                let body: String = added.into_iter().map(|(_, s)| s).collect();
                new_rows.push((
                    rows.range(r..).next().map(|(_, n)| n.range().start),
                    format!("<row r=\"{r}\">{body}</row>"),
                ));
            }
        }
        insert_children(&raw, data, new_rows, &mut edits)?;
        if !edits.is_empty() {
            // 旧的 used-range 可能盖住新填入的空行列；该可选字段由 Office 重算。
            if let Some(dim) = child(root, "dimension") {
                edits.push((dim.range(), String::new()));
            }
            parts.insert(sheet.part.clone(), patch(&raw, edits)?);
        }
    }
    ensure!(lines.next().is_none(), "不可增加工作表行");
    Ok(parts)
}

impl OfficeFile {
    /// 坐标从 1 开始。跳过编辑预留的空格；原值中真实的换行与字面「⏎」不能相互替换。
    pub fn export_cells(
        &self,
        sheet: &Sheet,
        text: &str,
    ) -> Result<BTreeMap<(usize, usize), String>> {
        let mut zip = ZipArchive::new(File::open(&self.snapshot)?)?;
        let shared = strings(&mut zip)?;
        let raw = xml(&mut zip, &sheet.part)?;
        let doc = Document::parse(&raw)?;
        let mut special = HashMap::new();
        let mut row = 0;
        for r in doc.descendants().filter(|n| tag(*n, "row")) {
            row = r
                .attribute("r")
                .map(str::parse)
                .transpose()?
                .unwrap_or(row + 1);
            let mut col = 0;
            for c in r.children().filter(|n| tag(*n, "c")) {
                let key = c
                    .attribute("r")
                    .map(coord)
                    .transpose()?
                    .unwrap_or((row, col + 1));
                col = key.1;
                let v = raw_value(c, &shared)?;
                if v.contains(['\n', '\r', '\t']) {
                    special.insert(key, v);
                }
            }
        }
        let mut cells = BTreeMap::new();
        for (&r, line) in sheet.rows.iter().zip(text.split('\n').skip(sheet.start)) {
            for (&c, v) in sheet.cols.iter().zip(line.split('\t')) {
                if v.is_empty() {
                    continue;
                }
                let original = special
                    .remove(&(r, c))
                    .filter(|s| s.replace('\n', "⏎").replace('\t', "⇥").replace('\r', "") == v);
                cells.insert((r, c), original.unwrap_or_else(|| v.to_owned()));
            }
        }
        Ok(cells)
    }
}
