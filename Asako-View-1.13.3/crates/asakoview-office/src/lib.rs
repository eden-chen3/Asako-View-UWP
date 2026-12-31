//! 只编辑 OOXML 中明确映射到正文的节点。没有将整本书导入再从零导出：
//! 未触及的 ZIP 条目（图片、图表、样式等）直接复制压缩数据，未改动的 XML 保留原字节。
pub mod presentation;
mod sheet;
mod template;
mod word;
use anyhow::{Context, Result, ensure};
use roxmltree::{Document, Node};
pub use sheet::{Sheet, column};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    ops::Range,
    path::Path,
    time::SystemTime,
};
pub use word::{Paragraph, WordBlock};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

type Package = ZipArchive<File>;
type Parts = BTreeMap<String, String>;
type Changes = Vec<(Range<usize>, String)>;

#[derive(Debug)]
pub enum Layout {
    Word(Vec<Paragraph>),
    Workbook(Vec<Sheet>),
}
pub struct OfficeFile {
    pub layout: Layout,
    signed: bool,
    source: std::sync::RwLock<std::path::PathBuf>,
    // 独立的压缩包快照。外部覆盖时仍可以从打开时的版本“另存为”，
    // 不将新磁盘文件中的表格、图片和用户正在编辑的旧正文混合。
    snapshot: tempfile::TempPath,
    stamp: (u64, SystemTime),
}

fn target_version(path: &Path) -> Result<Option<(u64, SystemTime)>> {
    match fs::metadata(path) {
        Ok(m) => Ok(Some((m.len(), m.modified()?))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
/// Office 读写库独立于界面，保留底层替换失败的系统错误供诊断。
#[derive(Debug)]
pub enum WriteIssue {
    ReadOnly,
    InUse,
}
impl std::fmt::Display for WriteIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Office {self:?}")
    }
}
impl std::error::Error for WriteIssue {}

#[derive(Debug)]
pub struct Changed(pub std::path::PathBuf);
impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "文件已在外部修改。请按 Ctrl+Shift+S 另存为，保留两份内容：{}",
            self.0.display()
        )
    }
}
impl std::error::Error for Changed {}

fn stamp(path: &Path) -> Result<(u64, SystemTime)> {
    let meta = fs::metadata(path)?;
    Ok((meta.len(), meta.modified()?))
}

/// 禁止外部实体和 DTD，限制解压到内存的单个 XML；二进制附件从不解包到文件系统。
fn xml(package: &mut Package, name: &str) -> Result<String> {
    let file = package
        .by_name(name)
        .with_context(|| format!("缺少文档部件 {name}"))?;
    const LIMIT: u64 = 128 * 1024 * 1024;
    ensure!(
        file.size() <= LIMIT,
        "{name} 解压后超过 128 MiB，请用 Office 打开"
    );
    let mut s = String::new();
    file.take(LIMIT + 1).read_to_string(&mut s)?;
    ensure!(s.len() <= LIMIT as usize, "文档部件过大");
    Ok(s)
}
fn tag(node: Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
/// 区间相对于只读旧 XML；按原顺序一次拼接，避免逐次 replace_range 搬动大文件。
fn patch(source: &str, mut changes: Changes) -> Result<String> {
    changes.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0;
    for (r, replacement) in changes {
        out.push_str(
            source
                .get(cursor..r.start)
                .context("文档结构重叠，已取消保存")?,
        );
        out.push_str(&replacement);
        cursor = r.end;
    }
    out.push_str(&source[cursor..]);
    Document::parse(&out).context("生成的 XML 无效，未写入原文件")?;
    Ok(out)
}

fn signature_part(name: &str) -> bool {
    name.trim_start_matches('/')
        .split_once('/')
        .is_some_and(|(dir, _)| dir.eq_ignore_ascii_case("_xmlsignatures"))
}

/// 另存时旧签名不再覆盖新正文。仅删除签名目录、根关系与对应的类型声明。
fn unsigned_copy(package: &mut Package, parts: &mut Parts) -> Result<()> {
    for name in ["_rels/.rels", "[Content_Types].xml"] {
        if package.index_for_name(name).is_none() {
            continue;
        }
        let source = xml(package, name)?;
        let doc = Document::parse(&source)?;
        let changes: Changes = doc
            .root_element()
            .children()
            .filter(|n| match n.tag_name().name() {
                "Relationship" => {
                    n.attribute("Target").is_some_and(signature_part)
                        || n.attribute("Type")
                            .is_some_and(|s| s.ends_with("/digital-signature/origin"))
                }
                "Default" | "Override" => {
                    n.attribute("PartName").is_some_and(signature_part)
                        || n.attribute("ContentType").is_some_and(|s| {
                            s.starts_with(
                                "application/vnd.openxmlformats-package.digital-signature-",
                            )
                        })
                }
                _ => false,
            })
            .map(|n| (n.range(), String::new()))
            .collect();
        if !changes.is_empty() {
            parts.insert(name.into(), patch(&source, changes)?);
        }
    }
    Ok(())
}

impl OfficeFile {
    pub fn load(path: &Path) -> Result<(Self, String)> {
        if Self::legacy(path) {
            #[cfg(windows)]
            return Self::import(path);
            #[cfg(not(windows))]
            anyhow::bail!("请先将旧版文档另存为 .docx 或 .xlsx");
        }
        let original = stamp(path)?;
        let mut snapshot = tempfile::NamedTempFile::new()?;
        std::io::copy(&mut File::open(path)?, snapshot.as_file_mut())?;
        ensure!(stamp(path)? == original, "打开期间文档已更改，请重新打开");
        let mut zip = ZipArchive::new(snapshot.reopen()?)
            .context("无法读取 Office 文件，请确认文件完整且未加密")?;
        let signed = zip
            .file_names()
            .any(|name| name.is_ok_and(|s| signature_part(&s)));
        let (layout, text) = if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("docx"))
        {
            word::read(&mut zip)?
        } else {
            sheet::read(&mut zip)?
        };
        Ok((
            Self {
                layout,
                signed,
                stamp: original,
                source: std::sync::RwLock::new(path.into()),
                snapshot: snapshot.into_temp_path(),
            },
            text,
        ))
    }
    /// 文件系统已经完成同目录改名。只改原件比较路径，不重读包、不刷新版本戳，
    /// 因此签名、打开时的快照及外部修改检测均保持原样。多个视图共享同一 Arc。
    pub fn rebind_source(&self, old: &Path, new: &Path) {
        let mut path = self.source.write().unwrap();
        if path.as_path() == old {
            *path = new.to_owned();
        }
    }

    /// 包含数字签名部件的原件只读；此标志不表示证书已经过验证。
    pub fn is_signed(&self) -> bool {
        self.signed
    }
    pub fn sheets(&self) -> &[Sheet] {
        match &self.layout {
            Layout::Workbook(s) => s,
            _ => &[],
        }
    }
    pub fn sheet(&self, row: usize) -> Option<&Sheet> {
        let sheets = self.sheets();
        let i = sheets.partition_point(|s| s.start <= row);
        i.checked_sub(1)
            .and_then(|i| sheets.get(i))
            .filter(|s| row < s.start + s.rows.len())
    }

    /// 每次以最近保存的版本为底稿，支持保存后再修改、撤销和另存为。
    /// 写完先用同一个读取器重新建立坐标并核对正文，再在同目录原子替换。
    pub fn save(&self, target: &Path, text: &str) -> Result<Self> {
        self.save_version(target, text, target_version(target)?)
    }
    pub fn save_version(
        &self,
        target: &Path,
        text: &str,
        expected: Option<(u64, SystemTime)>,
    ) -> Result<Self> {
        let source = self.source.read().unwrap();
        let same = target == *source
            || target
                .canonicalize()
                .is_ok_and(|p| source.canonicalize().is_ok_and(|s| s == p));
        ensure!(
            !(same && self.signed),
            "原件受数字签名保护，不能覆盖。请按 Ctrl+Shift+S 另存为不含签名的副本"
        );
        let expected = if same { Some(self.stamp) } else { expected };
        ensure!(
            !text.chars().any(|c| c < ' ' && !matches!(c, '\n' | '\t')),
            "正文中包含 Office 不支持的控制字符"
        );
        if let Ok(meta) = fs::metadata(target) {
            ensure!(!meta.permissions().readonly(), WriteIssue::ReadOnly);
        }
        let mut package = ZipArchive::new(File::open(&self.snapshot)?)?;
        let (suffix, mut parts) = match &self.layout {
            Layout::Word(_) => (".docx", word::update(&mut package, text)?),
            Layout::Workbook(sheets) => (".xlsx", sheet::update(&mut package, sheets, text)?),
        };
        ensure!(
            target
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(&suffix[1..])),
            "请保存为 {suffix} 文件"
        );
        if self.signed {
            unsigned_copy(&mut package, &mut parts)?;
        }
        let parent = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::Builder::new()
            .prefix(".asakoview-")
            .suffix(suffix)
            .tempfile_in(parent)?;
        let mut writer = ZipWriter::new(temp.as_file_mut());
        for i in 0..package.len() {
            let part = package.by_index(i)?;
            if self.signed && signature_part(part.name()?.as_ref()) {
                continue;
            }
            if let Some(s) = parts.get(part.name()?.as_ref()) {
                writer.start_file(
                    part.name()?,
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )?;
                writer.write_all(s.as_bytes())?;
            } else {
                writer.raw_copy_file(part)?;
            }
        }
        writer.finish()?.sync_all()?;
        drop(package);
        let (mut saved, readback) = Self::load(temp.path())?;
        ensure!(text == readback, "保存后正文与输入不一致，原文件未改动");
        let mut temp = temp.into_temp_path();
        // 关闭写句柄后时间戳才稳定；提交后不能再读取可能被外部重写的目标戳。
        saved.stamp = stamp(&temp)?;
        for attempt in 1..=5 {
            if !target_version(target).is_ok_and(|v| v == expected) {
                return Err(Changed(temp.keep()?).into());
            }
            let result = if expected.is_none() {
                temp.persist_noclobber(target)
            } else {
                temp.persist(target)
            };
            match result {
                Ok(()) => break,
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                    return Err(Changed(e.path.keep()?).into());
                }
                Err(e) if attempt < 5 && matches!(e.error.raw_os_error(), Some(5 | 32 | 33)) => {
                    temp = e.path;
                    std::thread::sleep(std::time::Duration::from_millis(40 * attempt));
                }
                Err(e) => return Err(e).context(WriteIssue::InUse),
            }
        }
        *saved.source.get_mut().unwrap() = target.into();
        Ok(saved)
    }
}

/// 供桌面前端区分“缺少可选组件”和“文档内容有误”，避免根据本地化文本猜测错误种类。
#[derive(Debug)]
pub struct MissingConverter;
impl std::fmt::Display for MissingConverter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("未找到 Microsoft Office 旧格式转换器，请先将文件另存为 .docx 或 .xlsx")
    }
}
impl std::error::Error for MissingConverter {}

#[test]
fn rebind_keeps_snapshot_stamp_and_signature_guard() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for sheet in [false, true] {
        let ext = if sheet { "xlsx" } else { "docx" };
        let old = dir.path().join(format!("原件.{ext}"));
        let new = dir.path().join(format!("新名称.{ext}"));
        let (source, text) = OfficeFile::blank(sheet)?;
        let mut book = source.save(&old, &text)?;
        let snapshot = book.snapshot.to_path_buf();
        fs::rename(&old, &new)?;
        book.rebind_source(&old, &new);
        assert_eq!(book.source.read().unwrap().as_path(), new);
        assert_eq!(book.snapshot.to_path_buf(), snapshot);
        assert_eq!(book.stamp, stamp(&new)?);
        book.signed = true;
        assert!(book.save(&new, &text).is_err());
        book.signed = false;
        book.save(&new, &text)?;
    }
    Ok(())
}

#[test]
fn saved_stamp_from_stage_and_changed_destination_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let target = dir.path().join("new.docx");
    let (book, text) = OfficeFile::blank(false)?;
    let saved = book.save(&target, &text)?;
    assert_eq!(saved.stamp, stamp(&target)?);
    let other = dir.path().join("copy.docx");
    fs::write(&other, b"new user content")?;
    let err = saved.save_version(&other, &text, None).err().unwrap();
    assert_eq!(fs::read(&other)?, b"new user content");
    let recovered = &err.downcast_ref::<Changed>().unwrap().0;
    assert_eq!(OfficeFile::load(recovered)?.1, text);
    Ok(())
}
