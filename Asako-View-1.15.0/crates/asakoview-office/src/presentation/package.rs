use super::*;
use roxmltree::{Document, ParsingOptions};
use zip::ZipArchive;
pub(super) type N<'a> = roxmltree::Node<'a, 'a>;
pub(super) trait Xml<'a>: Copy {
    fn tag(self) -> &'a str;
    fn attr(self, name: &str) -> &'a str;
    fn child(self, name: &str) -> Option<N<'a>>;
    fn find_tag(self, name: &str) -> Option<N<'a>>;
    fn num(self, name: &str, default: f32) -> f32 {
        self.attr(name)
            .parse::<i64>()
            .map(|n| n.clamp(-1000000000, 1000000000) as f32)
            .unwrap_or(default)
    }
    fn flag(self, name: &str, default: bool) -> bool {
        match self.attr(name) {
            "0" | "false" | "off" => false,
            "1" | "true" | "on" => true,
            _ => default,
        }
    }
    fn pt(self, name: &str) -> f32 {
        self.num(name, 0.) / 12700.
    }
}
impl<'a> Xml<'a> for N<'a> {
    fn tag(self) -> &'a str {
        self.tag_name().name()
    }
    fn attr(self, name: &str) -> &'a str {
        self.attribute(name).unwrap_or_default()
    }
    fn child(self, name: &str) -> Option<Self> {
        self.children().find(|c| c.tag() == name)
    }
    fn find_tag(self, name: &str) -> Option<Self> {
        self.descendants().find(|c| c.tag() == name)
    }
}
pub(super) fn parse(s: &str) -> Result<Document<'_>> {
    Ok(Document::parse_with_options(
        s,
        ParsingOptions {
            nodes_limit: 180000,
            ..Default::default()
        },
    )?)
}
pub(super) fn rid<'a>(n: N<'a>, key: &str) -> &'a str {
    n.attributes()
        .find(|a| {
            a.name() == key
                && a.namespace()
                    .is_some_and(|ns| ns.ends_with("/relationships"))
        })
        .map(|a| a.value())
        .unwrap_or("")
}
// 关系目标相对「拥有关系的部件」，不是相对 .rels 所在目录。只允许包内路径。
fn resolve(owner: &str, target: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(target)
        .decode_utf8()
        .ok()?;
    if decoded.contains([':', '\\', '\0', '#', '?']) || decoded.starts_with("//") {
        return None;
    }
    let mut parts = Vec::new();
    if !decoded.starts_with('/')
        && let Some((dir, _)) = owner.rsplit_once('/')
    {
        parts.extend(dir.split('/'))
    }
    for p in decoded.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(p),
        }
    }
    Some(parts.join("/"))
}
#[derive(Default)]
pub(super) struct Relations {
    ids: HashMap<String, String>,
    // 外链不参与包内路径解析，不能把 URI 当作待解压的 ZIP 条目。
    external: HashMap<String, String>,
    kinds: HashMap<String, String>,
}
impl Relations {
    pub fn get(&self, id: &str) -> &str {
        self.ids.get(id).map_or("", String::as_str)
    }
    pub fn linked_image(&self, blip: N) -> Option<LinkedImage> {
        let id = rid(blip, "link");
        let id = if id.is_empty() {
            rid(blip, "embed")
        } else {
            id
        };
        let target = self.external.get(id)?;
        Some(LinkedImage {
            relationship_id: id.into(),
            target: target.clone(),
        })
    }
    pub fn kind(&self, kind: &str) -> &str {
        self.kinds.get(kind).map_or("", String::as_str)
    }
}
#[derive(Default)]
pub(super) struct Part {
    pub xml: String,
    pub rel: Relations,
}
pub(super) struct Package {
    zip: ZipArchive<File>,
    pub main: Part,
    budget: usize,
}
impl Package {
    pub fn open(file: File) -> Result<Self> {
        ensure!(file.metadata()?.len() <= 512 * MIB as u64, Issue::Limit);
        let zip = ZipArchive::new(file)?;
        ensure!(zip.len() <= 32768, Issue::Limit);
        let mut pkg = Self {
            zip,
            main: Part::default(),
            budget: 384 * MIB,
        };
        let root = pkg.relations("")?;
        let name = root.kind("officeDocument");
        let types = pkg.xml("[Content_Types].xml", 2 * MIB)?;
        let doc = parse(&types)?;
        // 只检查指向主部件的 Override；嵌入演示文稿的 Word/Excel 仍归原阅读器。
        let declared = doc
            .root_element()
            .children()
            .filter(|n| n.tag() == "Override" && n.attr("PartName").trim_start_matches('/') == name)
            .any(|n| {
                let ty = n.attr("ContentType").to_ascii_lowercase();
                ["presentation", "slideshow", "template"].iter().any(|k| {
                    ty == format!(
                        "application/vnd.openxmlformats-officedocument.presentationml.{k}.main+xml"
                    ) || ty == format!("application/vnd.ms-powerpoint.{k}.macroenabled.main+xml")
                })
            });
        ensure!(!name.is_empty() && declared, Issue::Invalid);
        let xml = pkg.xml(name, 4 * MIB)?;
        let doc = parse(&xml)?;
        let main = doc.root_element();
        ensure!(
            main.tag() == "presentation"
                && matches!(
                    main.tag_name().namespace(),
                    Some(
                        "http://schemas.openxmlformats.org/presentationml/2006/main"
                            | "http://purl.oclc.org/ooxml/presentationml/main"
                    )
                ),
            Issue::Invalid
        );
        pkg.main = Part {
            rel: pkg.relations(name)?,
            xml,
        };
        Ok(pkg)
    }
    pub fn bytes(&mut self, name: &str, limit: usize) -> Result<Vec<u8>> {
        let f = self.zip.by_name(name)?;
        let limit = limit.min(self.budget);
        ensure!(f.size() <= limit as u64, Issue::Limit);
        let mut v = Vec::new();
        let result = f.take(limit as u64 + 1).read_to_end(&mut v);
        self.budget = self.budget.saturating_sub(v.len());
        result?;
        ensure!(v.len() <= limit, Issue::Limit);
        Ok(v)
    }
    fn xml(&mut self, name: &str, limit: usize) -> Result<String> {
        Ok(String::from_utf8(self.bytes(name, limit)?)?)
    }
    fn relations(&mut self, name: &str) -> Result<Relations> {
        let (dir, file) = name
            .rsplit_once('/')
            .map(|(d, f)| (format!("{d}/"), f))
            .unwrap_or((String::new(), name));
        let rel = format!("{dir}_rels/{file}.rels");
        let mut out = Relations::default();
        if self.zip.index_for_name(&rel).is_none() {
            return Ok(out);
        }
        let s = self.xml(&rel, 2 * MIB)?;
        for r in parse(&s)?
            .root_element()
            .children()
            .filter(|n| n.tag() == "Relationship")
        {
            if r.attr("TargetMode").eq_ignore_ascii_case("External") {
                out.external
                    .insert(r.attr("Id").into(), r.attr("Target").into());
            } else if let Some(target) = resolve(name, r.attr("Target")) {
                let kind = r.attr("Type").rsplit('/').next().unwrap_or("");
                out.kinds.insert(kind.into(), target.clone());
                ensure!(
                    out.ids.insert(r.attr("Id").into(), target).is_none(),
                    Issue::Invalid
                );
            }
        }
        Ok(out)
    }
    pub fn part(&mut self, name: &str) -> Result<Part> {
        Ok(Part {
            xml: self.xml(name, 8 * MIB)?,
            rel: self.relations(name)?,
        })
    }
}
