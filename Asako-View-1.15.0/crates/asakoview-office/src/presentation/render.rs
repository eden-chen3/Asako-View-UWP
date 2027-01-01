use super::*;

pub(super) fn read(mut pkg: Package, pdf: &mut Pdf) -> Result<DeckInfo> {
    let main = std::mem::take(&mut pkg.main);
    let doc = parse(&main.xml)?;
    let root = doc.root_element();
    let size = root.child("sldSz");
    let (w, h) = size.map_or((720., 540.), |s| (s.pt("cx"), s.pt("cy")));
    ensure!(
        (1.0..=14400.).contains(&w) && (1.0..=14400.).contains(&h),
        Issue::Invalid
    );
    let mut deck = DeckInfo {
        width: w,
        height: h,
        legacy: false,
        slides: Vec::new(),
    };
    let mut sections = HashMap::new();
    for section in root.descendants().filter(|n| n.tag() == "section") {
        for id in section
            .child("sldIdLst")
            .into_iter()
            .flat_map(|l| l.children().filter(|n| n.tag() == "sldId"))
        {
            sections.insert(id.attr("id"), section.attr("name"));
        }
    }
    let defaults = root.child("defaultTextStyle");
    let list = root.child("sldIdLst").context(Issue::Empty)?;
    let count = list.children().filter(|n| n.tag() == "sldId").count();
    ensure!(count <= MAX_SLIDES, Issue::Limit);
    let mut good = 0;
    for n in list.children().filter(|n| n.tag() == "sldId") {
        let mut info = SlideInfo {
            id: n.attr("id").parse()?,
            number: deck.slides.len() + 1,
            section: sections
                .get(n.attr("id"))
                .copied()
                .unwrap_or("")
                .chars()
                .take(256)
                .collect(),
            ..Default::default()
        };
        let mut page = Canvas::default();
        let bounds = Rect::local(w, h);
        // 页损坏时保留页号，避免后面的书签、讲稿和隐藏标记错位。整本无法解析则拒绝发布。
        match slide(
            &mut pkg,
            main.rel.get(rid(n, "id")),
            defaults,
            bounds,
            &mut info,
            &mut page,
            pdf,
        ) {
            Ok(()) => good += 1,
            Err(e) if e.downcast_ref::<Issue>() == Some(&Issue::Font) => return Err(e),
            Err(e) if e.downcast_ref::<Issue>() == Some(&Issue::Limit) => {
                // 单页文字或对象过多时不影响邻页；整本超限仍交给上层给出专门提示。
                if count == 1 {
                    return Err(e);
                }
                page = Canvas::default();
                placeholder(&mut page, bounds, Warning::Limit);
            }
            Err(_) => {
                page = Canvas::default();
                placeholder(&mut page, bounds, Warning::Damaged)
            }
        }
        pdf.page(&page, h)?;
        info.warnings = page.warnings;
        deck.slides.push(info);
    }
    ensure!(count == 0 || good > 0, Issue::Invalid);
    Ok(deck)
}
fn ph<'a>(n: N<'a>) -> Option<N<'a>> {
    n.children()
        .find(|e| e.tag().starts_with("nv"))?
        .child("nvPr")?
        .child("ph")
}
fn tree<'a>(root: N<'a>) -> Option<N<'a>> {
    root.child("cSld")?.child("spTree")
}
fn plain_body(body: N) -> String {
    body.children()
        .filter(|p| p.tag() == "p")
        .map(|p| {
            p.descendants()
                .filter(|t| matches!(t.tag(), "t" | "br"))
                .map(|t| {
                    if t.tag() == "br" {
                        "\n"
                    } else {
                        t.text().unwrap_or("")
                    }
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .into()
}
fn speaker(part: Part) -> Result<String> {
    let doc = parse(&part.xml)?;
    let mut notes = Vec::new();
    for n in doc.descendants().filter(|n| n.tag() == "sp") {
        if ph(n).is_some_and(|p| p.attr("type") != "body") {
            continue;
        }
        if let Some(b) = n.child("txBody") {
            let s = plain_body(b);
            if !matches!(
                s.trim(),
                "" | "单击此处添加备注"
                    | "Click to add notes"
                    | "Click to edit Master text styles"
                    | "单击此处编辑母版文本样式"
            ) {
                notes.push(s)
            }
        }
    }
    Ok(notes.join("\n"))
}
fn slide(
    pkg: &mut Package,
    name: &str,
    defaults: Option<N>,
    bounds: Rect,
    info: &mut SlideInfo,
    c: &mut Canvas,
    pdf: &mut Pdf,
) -> Result<()> {
    let part = pkg.part(name)?;
    let src = parse(&part.xml)?;
    let slide = src.root_element();
    ensure!(
        slide.tag() == "sld" && tree(slide).is_some(),
        Issue::Invalid
    );
    info.hidden = !slide.flag("show", true);
    // 即使缺少几何信息或只有 r:link，也保留原始关系，便于后续读取。
    info.linked_images.extend(
        slide
            .descendants()
            .filter(|n| n.tag() == "blip")
            .filter_map(|n| part.rel.linked_image(n)),
    );
    let notes = part.rel.kind("notesSlide");
    if !notes.is_empty() {
        match pkg.part(notes).and_then(speaker) {
            Ok(s) => info.notes = s,
            Err(_) => c.warn(Warning::Damaged),
        }
    }
    let mut optional = |name: &str| {
        if name.is_empty() {
            return Part::default();
        }
        pkg.part(name).unwrap_or_else(|_| {
            c.warn(Warning::Damaged);
            Part::default()
        })
    };
    let l = optional(part.rel.kind("slideLayout"));
    let m = optional(l.rel.kind("slideMaster"));
    let theme = optional(m.rel.kind("theme"));
    let layout = parse(&l.xml).ok();
    let master = parse(&m.xml).ok();
    let th = parse(&theme.xml).ok();
    let layout = layout.as_ref().map(|x| x.root_element());
    let master = master.as_ref().map(|x| x.root_element());
    let map = [Some(slide), layout]
        .into_iter()
        .flatten()
        .find_map(|n| n.child("clrMapOvr")?.child("overrideClrMapping"))
        .or_else(|| master?.child("clrMap"));
    let mut ctx = Scene {
        pkg,
        pdf,
        c,
        theme: Theme::new(th.as_ref().map(|x| x.root_element()), map),
        theme_rel: &theme.rel,
        layout,
        master,
        defaults,
        info,
        objects: 0,
    };
    for (root, rel) in [(Some(slide), &part.rel), (layout, &l.rel), (master, &m.rel)] {
        if let Some(bg) = root.and_then(|r| r.child("cSld")?.child("bg")) {
            let fill = bg
                .child("bgPr")
                .and_then(fill_node)
                .or_else(|| bg.child("bgRef"));
            if let Some(f) = fill {
                ctx.fill(f, rel, bounds, &bounds.path())
            }
            break;
        }
    }
    if slide.flag("showMasterSp", true)
        && layout.is_none_or(|l| l.flag("showMasterSp", true))
        && let Some(sp) = master.and_then(tree)
    {
        ctx.tree(sp, &m.rel, true, 0)?
    }
    if let Some(sp) = layout.and_then(tree) {
        ctx.tree(sp, &l.rel, true, 0)?
    }
    ctx.tree(tree(slide).unwrap(), &part.rel, false, 0)?;
    Ok(())
}
fn fill_node<'a>(pr: N<'a>) -> Option<N<'a>> {
    pr.children().find(|f| {
        matches!(
            f.tag(),
            "solidFill" | "noFill" | "blipFill" | "gradFill" | "pattFill"
        )
    })
}
fn title(kind: &str) -> bool {
    matches!(kind, "ctrTitle" | "title")
}
fn lookup<'a>(root: Option<N<'a>>, key: N, master: bool) -> Option<N<'a>> {
    let mut shapes = tree(root?)?
        .children()
        .filter_map(|n| ph(n).map(|p| (n, p)));
    let kind = key.attr("type");
    let index = key.num("idx", 0.);
    // 版式以 idx 为主键；母版上居中标题和正文类占位符按类型族匹配。
    if !master
        && let Some((n, _)) = shapes.clone().find(|(_, p)| {
            p.num("idx", 0.) == index && (key.has_attribute("idx") || p.attr("type") == kind)
        })
    {
        return Some(n);
    }
    shapes
        .find(|(_, p)| {
            let k = p.attr("type");
            k == kind
                || title(k) && title(kind)
                || master
                    && k == "body"
                    && matches!(kind, "" | "obj" | "subTitle" | "pic" | "chart" | "tbl")
        })
        .map(|(n, _)| n)
}
struct Scene<'a, 'b> {
    pkg: &'b mut Package,
    pdf: &'b mut Pdf,
    c: &'b mut Canvas,
    theme: Theme<'a>,
    theme_rel: &'a Relations,
    layout: Option<N<'a>>,
    master: Option<N<'a>>,
    defaults: Option<N<'a>>,
    info: &'b mut SlideInfo,
    objects: usize,
}
impl Scene<'_, '_> {
    fn picture(&mut self, fill: N, rel: &Relations, r: Rect, path: &str) {
        // 同一图片可以既有 r:link 又有 r:embed，显示优先用内嵌缓存。
        let name = fill
            .find_tag("blip")
            .map_or("", |n| rel.get(rid(n, "embed")));
        if name.is_empty() {
            placeholder(self.c, r, Warning::Image);
            return;
        }
        match self.pdf.image(name, || self.pkg.bytes(name, 32 * MIB)) {
            Ok((id, _, _)) => blit(self.c, id, r, fill.child("srcRect"), path),
            Err(_) => placeholder(self.c, r, Warning::Image),
        }
    }
    fn fill(&mut self, f: N, rel: &Relations, r: Rect, path: &str) {
        let col = self.theme.color(f, 0xffffff);
        let reference = matches!(f.tag(), "bgRef" | "fillRef");
        if reference && f.num("idx", 0.) == 0. {
            return;
        }
        let node = if reference {
            self.theme
                .style(f.num("idx", 0.) as usize, false)
                .unwrap_or(f)
        } else {
            f
        };
        match node.tag() {
            "noFill" => return,
            "blipFill" => {
                self.picture(node, if reference { self.theme_rel } else { rel }, r, path);
                return;
            }
            "gradFill" => {
                if let Some(spec) = gradient(node, &self.theme, col, r) {
                    let id = self.pdf.gradient(spec);
                    op!(self.c.ops, "q {path} W n /S{id} sh Q");
                    return;
                }
            }
            _ => {}
        }
        let value = self.theme.color(node, col);
        op!(self.c.ops, "q");
        if let Some(a) = node.find_tag("alpha") {
            let id = self.pdf.opacity((a.num("val", 100000.) * 0.00255) as u8);
            op!(self.c.ops, "/A{id} gs")
        }
        op!(self.c.ops, "{} rg {path} f Q", rgb(value))
    }
    fn tree(&mut self, tree: N, rel: &Relations, template: bool, depth: usize) -> Result<()> {
        if depth > 20 {
            self.c.warn(Warning::Limit);
            return Ok(());
        }
        // 静态画面取动画结束状态，避免“问题/答案”在同一位置叠印。
        let exits: HashMap<_, _> = tree
            .document()
            .root_element()
            .child("timing")
            .into_iter()
            .flat_map(|n| n.descendants())
            .filter(|n| n.tag() == "animEffect")
            .filter_map(|n| {
                Some((
                    n.find_tag("spTgt")?.attr("spid"),
                    n.attr("transition") == "out",
                ))
            })
            .collect();
        for n in tree.children().filter(N::is_element) {
            self.objects += 1;
            ensure!(
                self.objects < 12000 && self.c.ops.len() < 12 * MIB,
                Issue::Limit
            );
            if n.tag() == "AlternateContent" {
                // 选择一种表示；优先可直接绘制的分支，不能同时画 Choice 和 Fallback。
                let branch = n
                    .children()
                    .find(|s| {
                        s.tag() == "Choice"
                            && s.attr("Requires")
                                .split_whitespace()
                                .all(|v| matches!(v, "p14" | "a14" | "p15"))
                            && s.find_tag("oMath").is_none()
                    })
                    .or_else(|| n.child("Fallback"))
                    .or_else(|| n.child("Choice"));
                if let Some(b) = branch {
                    self.tree(b, rel, template, depth + 1)?
                }
                continue;
            }
            if !matches!(
                n.tag(),
                "sp" | "pic" | "cxnSp" | "grpSp" | "graphicFrame" | "contentPart"
            ) {
                continue;
            }
            let ph0 = ph(n);
            if template && ph0.is_some()
                || n.children()
                    .find_map(|v| v.child("cNvPr"))
                    .is_some_and(|v| {
                        v.flag("hidden", false) || exits.get(v.attr("id")) == Some(&true)
                    })
            {
                continue;
            }
            let layout = ph0.and_then(|p| lookup(self.layout, p, false));
            let inherited = layout.and_then(ph).or(ph0);
            let master = inherited.and_then(|p| lookup(self.master, p, true));
            let parents: Vec<_> = [master, layout].into_iter().flatten().collect();
            let kind = ph0
                .filter(|p| !p.attr("type").is_empty())
                .or(inherited)
                .map_or("", |p| p.attr("type"));
            let body = n.child("txBody");
            if !template && let Some(b) = body {
                let s = plain_body(b);
                if !s.is_empty() && (title(kind) || self.info.title.is_empty()) {
                    self.info.title = s.lines().next().unwrap_or("").chars().take(140).collect()
                }
            }
            let pr = n.child("spPr").or_else(|| n.child("grpSpPr"));
            let xf = std::iter::once(n)
                .chain(parents.iter().rev().copied())
                .find_map(|s| {
                    s.child("xfrm")
                        .or_else(|| s.child("spPr")?.child("xfrm"))
                        .or_else(|| s.child("grpSpPr")?.child("xfrm"))
                        .filter(|x| x.child("ext").is_some())
                });
            let Some(x) = xf else {
                if body.is_some_and(|b| b.find_tag("t").is_some()) || n.tag() == "graphicFrame" {
                    self.c.warn(Warning::Damaged)
                }
                continue;
            };
            let off = x.child("off").unwrap_or(x);
            let ext = x.child("ext").unwrap();
            let (w, h) = (ext.pt("cx"), ext.pt("cy"));
            let group = n.tag() == "grpSp";
            let r = Rect::local(w, h);
            Rect::new(off.pt("x"), off.pt("y"), w, h).enter(self.c, xf, group);
            if group {
                self.tree(n, rel, template, depth + 1)?
            } else if let Some(tbl) = n.find_tag("tbl") {
                self.table(tbl, rel, r)?
            } else if matches!(n.tag(), "graphicFrame" | "contentPart")
                || n.find_tag("oMath").is_some()
            {
                if let Some(fill) = n.find_tag("blipFill") {
                    self.picture(fill, rel, r, &r.path())
                } else if !self.preview(n, rel, r) && (depth > 1 || !self.diagram(n, rel, depth)?) {
                    placeholder(self.c, r, Warning::Object)
                }
            } else {
                let line = n.tag() == "cxnSp";
                let path = geometry(pr, w, h, line);
                let style = n.child("style");
                if let Some(f) = n
                    .child("blipFill")
                    .or_else(|| pr.and_then(fill_node))
                    .or_else(|| style?.child("fillRef"))
                    .or_else(|| {
                        parents
                            .iter()
                            .rev()
                            .find_map(|p| fill_node(p.child("spPr")?))
                            .filter(|f| f.tag() != "blipFill")
                    })
                {
                    self.fill(f, rel, r, &path)
                }
                let ln = pr.and_then(|p| p.child("ln"));
                let reference = style
                    .and_then(|s| s.child("lnRef"))
                    .filter(|l| l.num("idx", 0.) > 0.);
                if (ln.is_some() || reference.is_some() || line)
                    && ln.is_none_or(|l| l.child("noFill").is_none())
                {
                    let col = reference.map_or(0, |l| self.theme.color(l, 0));
                    let color = ln
                        .and_then(fill_node)
                        .map_or(col, |f| self.theme.color(f, col));
                    stroke(
                        self.c,
                        ln.or_else(|| self.theme.style(reference?.num("idx", 0.) as usize, true)),
                        color,
                        &path,
                        r,
                    )
                }
                if let Some(body) = body {
                    // SmartArt 的文字框独立于形状几何。txXfrm 还可抵消形状本身的旋转。
                    let r = if let Some(tx) = n.child("txXfrm")
                        && let Some(off) = tx.child("off")
                        && let Some(ext) = tx.child("ext")
                    {
                        op!(self.c.ops, "Q");
                        let r = Rect::new(off.pt("x"), off.pt("y"), ext.pt("cx"), ext.pt("cy"));
                        r.enter(self.c, None, false);
                        Rect::local(r.w, r.h)
                    } else {
                        r
                    };
                    let key = if title(kind) {
                        "titleStyle"
                    } else if ph0.is_some() && kind != "subTitle" {
                        "bodyStyle"
                    } else {
                        "otherStyle"
                    };
                    let defaults = [
                        self.defaults,
                        self.master.and_then(|m| m.child("txStyles")?.child(key)),
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    let mut color = self.theme.scheme("tx1", 0);
                    if let Some(f) = style.and_then(|s| s.child("fontRef")) {
                        color = self.theme.color(f, color)
                    }
                    TextBox {
                        body,
                        parents,
                        defaults,
                        title: title(kind),
                        cell: None,
                        color,
                    }
                    .draw(self.c, self.pdf, &self.theme, r)?
                }
            }
            op!(self.c.ops, "Q")
        }
        Ok(())
    }
    // 有些图表将静态预览存在图表自己的关系表。不要把无关的系列填充图片当成整张图表。
    fn preview(&mut self, n: N, rel: &Relations, r: Rect) -> bool {
        let Some(obj) = n
            .descendants()
            .find(|v| matches!(v.tag(), "chart" | "oleObj"))
        else {
            return false;
        };
        let Ok(part) = self.pkg.part(rel.get(rid(obj, "id"))) else {
            return false;
        };
        for kind in ["thumbnail", "preview"] {
            let name = part.rel.kind(kind);
            if !name.is_empty()
                && let Ok((id, _, _)) = self.pdf.image(name, || self.pkg.bytes(name, 32 * MIB))
            {
                blit(self.c, id, r, None, &r.path());
                return true;
            }
        }
        false
    }
    fn diagram(&mut self, n: N, rel: &Relations, depth: usize) -> Result<bool> {
        let Some(ids) = n.find_tag("relIds") else {
            return Ok(false);
        };
        let Ok(data) = self.pkg.part(rel.get(rid(ids, "dm"))) else {
            return Ok(false);
        };
        let id = parse(&data.xml)
            .ok()
            .and_then(|doc| {
                doc.root_element()
                    .find_tag("dataModelExt")
                    .map(|n| n.attr("relId").to_owned())
            })
            .unwrap_or_default();
        let drawing = if !data.rel.get(&id).is_empty() {
            data.rel.get(&id)
        } else if id.is_empty() {
            rel.kind("diagramDrawing")
        } else {
            rel.get(&id)
        };
        let Ok(part) = self.pkg.part(drawing) else {
            return Ok(false);
        };
        let Ok(doc) = parse(&part.xml) else {
            return Ok(false);
        };
        let Some(sp) = doc.root_element().child("spTree") else {
            return Ok(false);
        };
        self.tree(sp, &part.rel, false, depth + 1)?;
        Ok(true)
    }
    fn table(&mut self, tbl: N, rel: &Relations, r: Rect) -> Result<()> {
        let mut cols = vec![0.];
        let mut rows = vec![0.];
        if let Some(grid) = tbl.child("tblGrid") {
            for n in grid.children().filter(|n| n.tag() == "gridCol") {
                cols.push(cols.last().unwrap() + n.pt("w"))
            }
        }
        for n in tbl.children().filter(|n| n.tag() == "tr") {
            // 自动行高在旧模板里常为 0；按等分权重分配剩余高度，仍遵守非零行高。
            let height = n.pt("h");
            rows.push(rows.last().unwrap() + if height > 0. { height } else { 18. })
        }
        for (v, l) in [(&mut cols, r.w), (&mut rows, r.h)] {
            let total = *v.last().unwrap();
            if total <= 0. {
                placeholder(self.c, r, Warning::Damaged);
                return Ok(());
            }
            for x in v {
                *x *= l / total
            }
        }
        let first = tbl
            .child("tblPr")
            .is_some_and(|n| n.flag("firstRow", false));
        for (i, row) in tbl.children().filter(|n| n.tag() == "tr").enumerate() {
            for (j, cell) in row
                .children()
                .filter(|n| n.tag() == "tc")
                .take(cols.len() - 1)
                .enumerate()
            {
                if cell.flag("hMerge", false) || cell.flag("vMerge", false) {
                    continue;
                }
                let span = |k| cell.num(k, 1.).max(1.) as usize;
                let (x, y) = (cols[j], rows[i]);
                let (u, v) = (
                    cols[(j + span("gridSpan")).min(cols.len() - 1)],
                    rows[(i + span("rowSpan")).min(rows.len() - 1)],
                );
                let rect = Rect::new(x, y, u - x, v - y);
                let pr = cell.child("tcPr");
                let header = first && i == 0;
                let mut color = self.theme.scheme("tx1", 0);
                if let Some(fill) = pr.and_then(fill_node) {
                    self.fill(fill, rel, rect, &rect.path())
                } else {
                    let bg = if header {
                        color = 0xffffff;
                        self.theme.scheme("accent1", 0x345988)
                    } else if i % 2 == 1 {
                        0xeaf0f7
                    } else {
                        0xf7f9fb
                    };
                    op!(self.c.ops, "{} rg {} f", rgb(bg), rect.path())
                }
                for (k, a, b, d, e) in [
                    ("lnL", x, y, x, v),
                    ("lnR", u, y, u, v),
                    ("lnT", x, y, u, y),
                    ("lnB", x, v, u, v),
                ] {
                    let line = pr.and_then(|p| p.child(k));
                    if line.is_some_and(|l| l.child("noFill").is_some()) {
                        continue;
                    }
                    let col = line
                        .and_then(fill_node)
                        .map_or(0xffffff, |f| self.theme.color(f, 0));
                    stroke(self.c, line, col, &format!("{a} {b} m {d} {e} l"), rect)
                }
                if let Some(body) = cell.child("txBody") {
                    TextBox {
                        body,
                        parents: vec![],
                        defaults: vec![],
                        title: false,
                        cell: pr,
                        color,
                    }
                    .draw(self.c, self.pdf, &self.theme, rect)?
                }
            }
        }
        Ok(())
    }
}
