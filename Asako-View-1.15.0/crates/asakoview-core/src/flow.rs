//! 原生书只保存投影上的字节锚点。与 PDF 的 Notebook / NativeLayer 没有共同的写入路径。
use crate::storage::{lock_data, metadata};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
};

pub const DIR: &str = "flow-notes";
const FORMAT: u32 = 1;
const PROJECTION: u32 = 1;
const EDGE: usize = 48;
const CONTEXT: usize = 24;
const RADIUS: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Highlight,
    Underline,
    Strikeout,
    Note,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub id: u64,
    pub kind: Kind,
    pub rgb: u32,
    pub start: usize,
    pub end: usize,
    pub head: String,
    pub tail: String,
    pub before: String,
    pub after: String,
    pub note: Option<String>,
    #[serde(default)]
    pub detached: bool,
}

fn prefix(s: &str, n: usize) -> &str {
    &s[..s.char_indices().nth(n).map_or(s.len(), |p| p.0)]
}
fn suffix(s: &str, n: usize) -> &str {
    &s[s.char_indices().rev().nth(n - 1).map_or(0, |p| p.0)..]
}

impl Mark {
    pub fn capture(text: &str, range: Range<usize>, id: u64, kind: Kind, rgb: u32) -> Option<Self> {
        let s = text.get(range.clone())?;
        // 原生书的图片投影为 ![alt](<url>)。过滤连续占位，不为大选区分配临时副本。
        let mut rest = s.trim_start();
        while let Some(image) = rest.strip_prefix("![") {
            let Some((_, url)) = image.split_once("](<") else {
                break;
            };
            let Some((_, next)) = url.split_once(">)") else {
                break;
            };
            rest = next.trim_start();
        }
        if rest.is_empty() || id == 0 || rgb > 0xffffff {
            return None;
        }
        let head = prefix(s, 2 * EDGE);
        let (head, tail) = if head.len() == s.len() {
            (head, "")
        } else {
            (prefix(s, EDGE), suffix(s, EDGE))
        };
        Some(Self {
            id,
            kind,
            rgb,
            start: range.start,
            end: range.end,
            head: head.into(),
            tail: tail.into(),
            before: suffix(&text[..range.start], CONTEXT).into(),
            after: prefix(&text[range.end..], CONTEXT).into(),
            note: None,
            detached: false,
        })
    }
    pub fn excerpt(&self) -> String {
        if self.tail.is_empty() {
            self.head.clone()
        } else {
            format!("{}…{}", self.head, self.tail)
        }
    }
    fn matches(&self, text: &str, start: usize) -> bool {
        let Some(end) = start.checked_add(self.end - self.start) else {
            return false;
        };
        text.get(start..end)
            .is_some_and(|s| s.starts_with(&self.head) && s.ends_with(&self.tail))
            && text[..start].ends_with(&self.before)
            && text[end..].starts_with(&self.after)
    }
    fn resolve(&mut self, text: &str) {
        if self.matches(text, self.start) {
            self.detached = false;
            return;
        }
        self.detached = true;
        let low = text.ceil_char_boundary(self.start.saturating_sub(RADIUS));
        let high = text.floor_char_boundary(self.start.saturating_add(RADIUS + self.head.len()));
        let mut found = None;
        // 逐个首字符而不是 match_indices(head)，以免漏掉 aaa 内两个重叠的 aa。
        for (i, _) in text[low..high].match_indices(self.head.chars().next().unwrap()) {
            if self.matches(text, low + i) && found.replace(low + i).is_some() {
                return;
            }
        }
        if let Some(start) = found {
            self.end = start + (self.end - self.start);
            self.start = start;
            self.detached = false;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Book {
    pub file_key: PathBuf,
    pub format_version: u32,
    pub projection_version: u32,
    pub source_size: u64,
    pub modified_ns: u64,
    pub marks: Vec<Mark>,
}

/// 文件名仅用于定位，碰撞或文件被调换时必须再核对文件头。固定 FNV-1a 不依赖 Rust 版本。
pub fn filename(key: &Path) -> String {
    let h = key
        .to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325u64, |n, b| {
            (n ^ u64::from(b)).wrapping_mul(0x100000001b3)
        });
    format!("{h:016x}.toml")
}
impl Book {
    pub fn empty(key: &Path, source: (u64, u64)) -> Self {
        Self {
            file_key: key.into(),
            format_version: FORMAT,
            projection_version: PROJECTION,
            source_size: source.0,
            modified_ns: source.1,
            marks: vec![],
        }
    }
    pub fn resolve(&mut self, text: &str, source: (u64, u64)) {
        for mark in &mut self.marks {
            mark.resolve(text);
        }
        self.marks.sort_by_key(|m| (m.start, m.id));
        self.projection_version = PROJECTION;
        (self.source_size, self.modified_ns) = source;
    }
    pub(crate) fn parse(leaf: &str, s: &str) -> Result<Self> {
        let book: Book = toml::from_str(s)?;
        ensure!(
            book.format_version == FORMAT
                && book.projection_version <= PROJECTION
                && book.file_key.is_absolute()
                && leaf == filename(&book.file_key),
            "Invalid flow notes header"
        );
        let mut ids = HashSet::new();
        for m in &book.marks {
            ensure!(
                m.id != 0
                    && ids.insert(m.id)
                    && m.rgb <= 0xffffff
                    && m.start < m.end
                    && !m.head.is_empty()
                    && m.head.chars().count() <= 2 * EDGE
                    && m.tail.chars().count() <= EDGE
                    && m.before.chars().count() <= CONTEXT
                    && m.after.chars().count() <= CONTEXT
                    && if m.tail.is_empty() {
                        m.head.len() == m.end - m.start
                    } else {
                        m.head.len() + m.tail.len() < m.end - m.start
                    },
                "Invalid flow anchor"
            );
        }
        Ok(book)
    }
    pub fn load(root: &Path, key: &Path) -> Result<Option<Self>> {
        let dir = root.join(DIR);
        if metadata(&dir)?.is_none() {
            return Ok(None);
        }
        let leaf = filename(key);
        let path = dir.join(&leaf);
        if metadata(&path)?.is_none() {
            return Ok(None);
        }
        let book = Self::parse(&leaf, &fs::read_to_string(path)?)?;
        ensure!(book.file_key == key, "Flow notes belong to another book");
        Ok(Some(book))
    }
    fn publish(&self, dir: &Path, replace: bool) -> Result<()> {
        fs::create_dir_all(dir)?;
        let path = dir.join(filename(&self.file_key));
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(toml::to_string(self)?.as_bytes())?;
        tmp.as_file().sync_all()?;
        if replace {
            tmp.persist(path)?;
        } else {
            tmp.persist_noclobber(path)?;
        }
        Ok(())
    }
    /// 锁内按 ID 三方合并。仅提交相对上次本地快照的变化；同一条并发编辑时报错保留两端。
    pub fn save(&self, root: &Path, base: &Self) -> Result<()> {
        ensure!(self.file_key == base.file_key);
        let _guard = lock_data(root)?;
        let disk = Self::load(root, &self.file_key)?;
        // 单进程常规路径：直接发布不可变快照，不再克隆所有摘录或建三张表。
        if disk.as_ref() == Some(base) || (disk.is_none() && base.marks.is_empty()) {
            if disk.is_none() && self.marks.is_empty() {
                return Ok(());
            }
            return self.publish(&root.join(DIR), true);
        }
        let mut merged = disk.unwrap_or_else(|| Self::empty(&self.file_key, (0, 0)));
        let index = |book: &Self| {
            book.marks
                .iter()
                .enumerate()
                .map(|(i, m)| (m.id, i))
                .collect::<HashMap<_, _>>()
        };
        let old = index(base);
        let local = index(self);
        let remote = index(&merged);
        let mut changes = HashSet::new();
        for &id in old.keys().chain(local.keys()) {
            let before = old.get(&id).map(|&i| &base.marks[i]);
            let next = local.get(&id).map(|&i| &self.marks[i]);
            if before == next {
                continue;
            }
            let current = remote.get(&id).map(|&i| &merged.marks[i]);
            ensure!(
                current == before || current == next,
                "Concurrent edit of flow annotation {id}"
            );
            changes.insert(id);
        }
        merged.marks.retain(|m| !changes.contains(&m.id));
        merged.marks.extend(
            self.marks
                .iter()
                .filter(|m| changes.contains(&m.id))
                .cloned(),
        );
        merged.marks.sort_by_key(|m| (m.start, m.id));
        merged.source_size = self.source_size;
        merged.modified_ns = self.modified_ns;
        merged.projection_version = self.projection_version;
        merged.publish(&root.join(DIR), true)
    }
}

/// 与 F2 原件事务共用数据锁。新文件先无覆盖发布，原件移动失败则撤回新副本。
pub fn rename(
    root: &Path,
    old: &Path,
    new: &Path,
    commit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if old == new {
        return commit();
    }
    let _guard = lock_data(root)?;
    let dir = root.join(DIR);
    metadata(&dir)?;
    let target = dir.join(filename(new));
    if metadata(&target)?.is_some() {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
    }
    let Some(mut book) = Book::load(root, old)? else {
        return commit();
    };
    let source = dir.join(filename(old));
    let previous = tempfile::NamedTempFile::new_in(root)?.into_temp_path();
    book.file_key = new.into();
    book.publish(&dir, false)?;
    if let Err(e) = fs::rename(&source, &previous) {
        fs::remove_file(target)?;
        return Err(e.into());
    }
    if let Err(e) = commit() {
        fs::rename(&previous, source)?;
        fs::remove_file(target)?;
        return Err(e);
    }
    Ok(())
}

/// 中心区间树：跨中心的记录分别按起点升序、终点降序排列，每条只归属一个节点。
/// 单侧查询遇到第一个不相交项即停；双侧分支至少报告一项，查询 O(log M + K)。
#[derive(Default)]
pub struct Index(Option<Box<Node>>);
struct Node {
    mid: usize,
    starts: Vec<usize>,
    ends: Vec<usize>,
    left: Index,
    right: Index,
}
impl Index {
    /// 输入按正文起点有序；失锚项仅保留在侧栏。
    pub fn build(marks: &[Mark]) -> Self {
        Self::split(
            marks,
            (0..marks.len()).filter(|&i| !marks[i].detached).collect(),
        )
    }
    fn split(marks: &[Mark], ids: Vec<usize>) -> Self {
        if ids.is_empty() {
            return Self(None);
        }
        let mid = marks[ids[ids.len() / 2]].start;
        let (mut left, mut right, mut starts) = (vec![], vec![], vec![]);
        for i in ids {
            let m = &marks[i];
            if m.end <= mid {
                left.push(i)
            } else if m.start > mid {
                right.push(i)
            } else {
                starts.push(i)
            }
        }
        let mut ends = starts.clone();
        ends.sort_unstable_by_key(|&i| std::cmp::Reverse(marks[i].end));
        Self(Some(Box::new(Node {
            mid,
            starts,
            ends,
            left: Self::split(marks, left),
            right: Self::split(marks, right),
        })))
    }
    pub fn visit<'a>(&self, marks: &'a [Mark], r: Range<usize>, f: &mut impl FnMut(&'a Mark)) {
        let Some(n) = &self.0 else { return };
        if r.is_empty() {
            return;
        }
        for &i in if r.start > n.mid { &n.ends } else { &n.starts } {
            let m = &marks[i];
            if m.end <= r.start || m.start >= r.end {
                break;
            }
            f(m);
        }
        if r.start < n.mid {
            n.left.visit(marks, r.clone(), f)
        }
        if r.end > n.mid {
            n.right.visit(marks, r, f)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn mark(text: &str, r: Range<usize>, id: u64) -> Mark {
        Mark::capture(text, r, id, Kind::Highlight, 0xff8800).unwrap()
    }
    #[test]
    fn anchors_reject_ambiguity_and_bound_long_excerpts() {
        let s = format!("前{}后", "中🦀英".repeat(100000));
        let mut m = mark(&s, 3..s.len() - 3, 1);
        assert_eq!(m.head.chars().count(), EDGE);
        assert_eq!(m.tail.chars().count(), EDGE);
        m.resolve(&s);
        assert!(!m.detached);
        m.resolve(&format!("新增{s}"));
        assert_eq!(m.start, 9);
        m.resolve("内容删除");
        assert!(m.detached);
        let mut short = mark("前词后", 3..6, 2);
        short.resolve("移前词后前词后");
        assert!(short.detached);
        short.resolve("前词错");
        assert!(short.detached);
        assert!(Mark::capture(&s, 1..9, 1, Kind::Note, 0).is_none());
        assert!(Mark::capture("![图](<a>)", 0.."![图](<a>)".len(), 1, Kind::Note, 0).is_none());
    }
    #[test]
    fn nested_sparse_matches_linear() {
        let text = "x".repeat(6000);
        let mut marks = vec![mark(&text, 0..100, 1), mark(&text, 20..30, 2)];
        for i in 0..2000 {
            marks.push(mark(
                &text,
                i * 2..i * 2 + if i % 4 == 0 { 1500 } else { 1 },
                3 + i as u64,
            ))
        }
        marks[101].detached = true;
        marks.sort_by_key(|m| m.start);
        let index = Index::build(&marks);
        for i in (0..6000).step_by(7) {
            let mut got = vec![];
            index.visit(&marks, i..i + 3, &mut |m| got.push(m.id));
            let mut expected = marks
                .iter()
                .filter(|m| !m.detached && m.start < i + 3 && m.end > i)
                .map(|m| m.id)
                .collect::<Vec<_>>();
            got.sort();
            expected.sort();
            assert_eq!(got, expected)
        }
    }
    #[test]
    fn independent_atomic_merge_collision_and_rename() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let p = root.join("书.epub");
        let q = root.join("新.epub");
        assert_eq!(Book::load(root, &p)?, None);
        assert!(!root.join(DIR).exists());
        let empty = Book::empty(&p, (3, 4));
        let mut a = empty.clone();
        let mut b = empty.clone();
        a.marks.push(mark("abc", 0..2, 1));
        b.marks.push(mark("abc", 1..3, 2));
        a.save(root, &empty)?;
        b.save(root, &empty)?;
        let base = Book::load(root, &p)?.unwrap();
        assert_eq!(base.marks.len(), 2);
        let mut c = base.clone();
        c.marks[0].note = Some("note".into());
        c.save(root, &base)?;
        b.marks.clear();
        assert!(b.save(root, &base).is_err());
        assert!(rename(root, &p, &q, || anyhow::bail!("busy")).is_err());
        assert_eq!(Book::load(root, &p)?, Some(c));
        rename(root, &p, &q, || Ok(()))?;
        assert!(Book::load(root, &p)?.is_none());
        assert_eq!(
            Book::load(root, &q)?.unwrap().marks[0].note.as_deref(),
            Some("note")
        );
        fs::copy(
            root.join(DIR).join(filename(&q)),
            root.join(DIR).join(filename(&p)),
        )?;
        assert!(Book::load(root, &p).is_err());
        assert!(rename(root, &q, &p, || Ok(())).is_err());
        assert!(!root.join("annotations.toml").exists());
        Ok(())
    }
}
