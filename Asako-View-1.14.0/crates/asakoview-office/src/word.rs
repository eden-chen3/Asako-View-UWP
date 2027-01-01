//! 用段落对齐保留未改动的段落，用字符对齐保留段落内部的运行样式。
//! 页眉、批注、图片、脚注等没有进入编辑面的内容不能因一次保存被重建。
use super::*;
use similar::{Algorithm, DiffTag, capture_diff_slices};

const PART: &str = "word/document.xml";

#[derive(Debug, Default)]
pub struct Paragraph {
    pub level: u8,
    /// UTF-8 范围，粗体、斜体；供原生阅览排版使用。
    pub runs: Vec<(Range<usize>, bool, bool)>,
}

fn paragraphs<'a>(doc: &'a Document<'a>) -> Vec<Node<'a, 'a>> {
    let ns = doc.root_element().tag_name().namespace();
    doc.descendants()
        .filter(|n| {
            tag(*n, "p")
                && n.tag_name().namespace() == ns
                && !n.ancestors().skip(1).any(|n| tag(n, "p") || tag(n, "del"))
        })
        .collect()
}

fn pieces<'a>(p: Node<'a, 'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    p.descendants().filter(move |n| {
        n.is_element()
            && n.tag_name().namespace() == p.tag_name().namespace()
            && matches!(n.tag_name().name(), "t" | "br" | "cr" | "tab")
            && n.parent().is_some_and(|r| tag(r, "r"))
            && n.ancestors().find(|v| tag(*v, "p")) == Some(p)
            && !n.ancestors().any(|v| tag(v, "del"))
    })
}

fn piece<'a>(n: Node<'a, 'a>) -> &'a str {
    match n.tag_name().name() {
        "tab" => "\t",
        "cr" | "br" => "\u{2028}",
        _ => n.text().unwrap_or(""),
    }
}

pub fn read(zip: &mut Package) -> Result<(Layout, String)> {
    let xml = xml(zip, PART)?;
    let doc = Document::parse(&xml)?;
    let mut rows = vec![];
    let mut text = String::new();
    for p in paragraphs(&doc) {
        if !rows.is_empty() {
            text.push('\n')
        }
        let start = text.len();
        let mut para = Paragraph::default();
        if let Some(pr) = p.children().find(|n| tag(*n, "pPr")) {
            for prop in pr.children().filter(Node::is_element) {
                let val = prop
                    .attributes()
                    .find(|a| a.name() == "val")
                    .map(|a| a.value())
                    .unwrap_or("");
                if tag(prop, "pStyle") {
                    let id = val.to_lowercase();
                    para.level = if id == "title" {
                        1
                    } else {
                        id.strip_prefix("heading")
                            .or_else(|| id.strip_prefix("标题"))
                            .and_then(|v| v.trim().parse::<u8>().ok())
                            .unwrap_or(0)
                            .min(6)
                    };
                } else if tag(prop, "outlineLvl")
                    && let Ok(n @ 0..=5) = val.parse::<u8>()
                {
                    para.level = n + 1;
                }
            }
        }
        for part in pieces(p) {
            let before = text.len() - start;
            text.push_str(piece(part));
            let props = part
                .parent()
                .and_then(|r| r.children().find(|n| tag(*n, "rPr")));
            let on = |name: &str| {
                props.is_some_and(|pr| {
                    pr.children().any(|n| {
                        tag(n, name)
                            && !n.attributes().any(|a| {
                                a.name() == "val" && matches!(a.value(), "false" | "0" | "off")
                            })
                    })
                })
            };
            let (bold, italic) = (on("b"), on("i"));
            if bold || italic {
                para.runs.push((before..text.len() - start, bold, italic));
            }
        }
        rows.push(para);
    }
    ensure!(!rows.is_empty(), "未找到 Word 正文段落");
    Ok((Layout::Word(rows), text))
}

fn content(text: &str) -> String {
    let escaped = escape(text)
        .replace('\t', "</w:t><w:tab/><w:t xml:space=\"preserve\">")
        .replace('\u{2028}', "</w:t><w:br/><w:t xml:space=\"preserve\">");
    format!("<w:t xml:space=\"preserve\">{escaped}</w:t>")
}

/// 对整个 run 重新分配内容会使单字加粗、超链接等漂移。相等的字仍留在原节点，
/// 新增字跟随替换处或左侧节点；原节点的 rPr、超链接和周围标记不动。
fn revise(p: Node, source: &str, new: &str, out: &mut Changes) -> Result<()> {
    let nodes = pieces(p).collect::<Vec<_>>();
    let mut owners = vec![];
    let mut old = vec![];
    for (i, n) in nodes.iter().enumerate() {
        for c in piece(*n).chars() {
            old.push(c);
            owners.push(i);
        }
    }
    if old.iter().copied().eq(new.chars()) {
        return Ok(());
    }
    ensure!(
        !p.descendants()
            .any(|n| tag(n, "fldChar") || tag(n, "fldSimple")),
        "不能直接更改 Word 域，请在 Word 中更新域"
    );
    if nodes.is_empty() {
        let r = p.range();
        let raw = &source[r.clone()];
        let run = format!("<w:r>{}</w:r>", content(new));
        if let Some(open) = raw.strip_suffix("/>") {
            out.push((r, format!("{open}>{run}</w:p>")));
        } else {
            let at = r.start + raw.rfind("</").context("无效段落")?;
            out.push((at..at, run));
        }
        return Ok(());
    }
    let mut values = vec![String::new(); nodes.len()];
    let chars = new.chars().collect::<Vec<_>>();
    for op in capture_diff_slices(Algorithm::Myers, &old, &chars) {
        let a = op.old_range();
        if op.tag() == DiffTag::Equal {
            for (i, j) in a.zip(op.new_range()) {
                values[owners[i]].push(chars[j]);
            }
        } else {
            let index = if a.is_empty() {
                a.start.saturating_sub(1)
            } else {
                a.start
            };
            let owner = owners.get(index).copied().unwrap_or(0);
            values[owner].extend(&chars[op.new_range()]);
        }
    }
    for (n, value) in nodes.into_iter().zip(values) {
        if value != piece(n) {
            out.push((n.range(), content(&value)));
        }
    }
    Ok(())
}

pub fn update(zip: &mut Package, text: &str) -> Result<Parts> {
    let source = xml(zip, PART)?;
    let doc = Document::parse(&source)?;
    ensure!(
        doc.root_element().lookup_namespace_uri(Some("w"))
            == doc.root_element().tag_name().namespace(),
        "此 Word 文件使用特殊命名空间，暂不支持回写"
    );
    let ps = paragraphs(&doc);
    let old: Vec<String> = ps.iter().map(|&p| pieces(p).map(piece).collect()).collect();
    let old: Vec<_> = old.iter().map(String::as_str).collect();
    let new: Vec<_> = text.split('\n').collect();
    let mut out = vec![];
    for op in capture_diff_slices(Algorithm::Patience, &old, &new) {
        if op.tag() == DiffTag::Equal {
            continue;
        }
        let (a, b) = (op.old_range(), op.new_range());
        let common = a.len().min(b.len());
        for (i, j) in a.clone().zip(b.clone()) {
            revise(ps[i], &source, new[j], &mut out)?;
        }
        for &p in &ps[a.start + common..a.end] {
            ensure!(
                p.parent().is_some_and(|n| tag(n, "body"))
                    && !p.descendants().any(|n| matches!(
                        n.tag_name().name(),
                        "drawing"
                            | "pict"
                            | "sectPr"
                            | "fldChar"
                            | "object"
                            | "bookmarkStart"
                            | "bookmarkEnd"
                            | "commentRangeStart"
                            | "commentRangeEnd"
                    )),
                "不能删除含表格、图片、域、书签或分节符的段落，请保留段落边界"
            );
            out.push((p.range(), String::new()));
        }
        if b.len() > common {
            let anchor = ps[a.end.min(ps.len() - 1)];
            ensure!(
                anchor.parent().is_some_and(|n| tag(n, "body")),
                "请在 Word 中调整表格的段落结构"
            );
            let at = if a.end < ps.len() {
                anchor.range().start
            } else {
                anchor.range().end
            };
            let extra = new[b.start + common..b.end]
                .iter()
                .map(|line| format!("<w:p><w:r>{}</w:r></w:p>", content(line)))
                .collect();
            out.push((at..at, extra));
        }
    }
    Ok(Parts::from([(PART.to_owned(), patch(&source, out)?)]))
}

/// 跨格式重排从打开时的只读 ZIP 取结构，差量叠加当前正文。媒体用包内键惰性读取；
/// 外链、OLE 和宏不是普通图片，不交给文件系统或网络解析器。
pub enum WordBlock {
    Paragraph(u8, String),
    List(String),
    Table(Vec<Vec<String>>),
    Picture(String),
}
impl OfficeFile {
    pub fn export_word(&self, text: &str, images: bool) -> Result<Vec<WordBlock>> {
        let mut zip = ZipArchive::new(File::open(&self.snapshot)?)?;
        let source = update(&mut zip, text)?
            .remove(PART)
            .context("缺少 Word 正文")?;
        let doc = Document::parse(&source)?;
        let mut media = BTreeMap::new();
        let rels = "word/_rels/document.xml.rels";
        if images && zip.index_for_name(rels).is_some() {
            let xml = xml(&mut zip, rels)?;
            let relationships = Document::parse(&xml)?;
            for n in relationships
                .root_element()
                .children()
                .filter(Node::is_element)
            {
                if let (Some(id), Some(target)) = (n.attribute("Id"), n.attribute("Target"))
                    && n.attribute("Type").is_some_and(|v| v.ends_with("/image"))
                    && n.attribute("TargetMode") != Some("External")
                {
                    let target = target.strip_prefix("/word/").unwrap_or(target);
                    if target.starts_with("media/")
                        && !target.contains("..")
                        && !target.contains(['\\', ':'])
                    {
                        media.insert(id.to_string(), format!("word/{target}"));
                    }
                }
            }
        }
        let mut out = vec![];
        let mut table = None;
        let mut row = None;
        let mut cell = None;
        for p in paragraphs(&doc) {
            let value = pieces(p)
                .map(piece)
                .collect::<String>()
                .replace('\u{2028}', "\n");
            if let Some(tbl) = p.ancestors().find(|n| tag(*n, "tbl")) {
                let tr = p
                    .ancestors()
                    .find(|n| tag(*n, "tr"))
                    .context("表格行缺失")?;
                let tc = p
                    .ancestors()
                    .find(|n| tag(*n, "tc"))
                    .context("表格单元格缺失")?;
                if table != Some(tbl.id()) {
                    table = Some(tbl.id());
                    out.push(WordBlock::Table(vec![]));
                }
                let Some(WordBlock::Table(rows)) = out.last_mut() else {
                    anyhow::bail!("不支持嵌套表格")
                };
                if row != Some(tr.id()) {
                    rows.push(vec![]);
                    row = Some(tr.id());
                }
                let cells = rows.last_mut().context("表格行缺失")?;
                if cell != Some(tc.id()) {
                    cells.push(value);
                    cell = Some(tc.id());
                } else if let Some(v) = cells.last_mut() {
                    v.push('\n');
                    v.push_str(&value);
                }
            } else {
                table = None;
                let list = p.descendants().any(|n| tag(n, "numPr"));
                let level = p
                    .descendants()
                    .find(|n| tag(*n, "pStyle"))
                    .and_then(|n| n.attributes().find(|a| a.name() == "val"))
                    .map_or(0, |a| {
                        let name = a.value().to_lowercase();
                        if name == "title" {
                            1
                        } else {
                            name.strip_prefix("heading")
                                .or_else(|| name.strip_prefix("标题"))
                                .and_then(|v| v.trim().parse::<u8>().ok())
                                .unwrap_or(0)
                                .min(6)
                        }
                    });
                out.push(if list {
                    WordBlock::List(value)
                } else {
                    WordBlock::Paragraph(level, value)
                });
                for a in p
                    .descendants()
                    .filter(|n| tag(*n, "blip"))
                    .flat_map(|n| n.attributes())
                    .filter(|a| a.name() == "embed")
                {
                    if let Some(part) = media.get(a.value()) {
                        out.push(WordBlock::Picture(part.clone()));
                    }
                }
            }
        }
        Ok(out)
    }
    pub fn word_image(&self, name: &str) -> Result<Vec<u8>> {
        ensure!(
            name.starts_with("word/media/") && !name.contains(".."),
            "无效图片路径"
        );
        let mut zip = ZipArchive::new(File::open(&self.snapshot)?)?;
        let file = zip.by_name(name)?;
        let mut bytes = vec![];
        file.take((64 << 20) + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 64 << 20, "图片过大");
        Ok(bytes)
    }
}
