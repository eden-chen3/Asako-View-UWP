//! 只读演示文稿。仅沿容器内的关系访问部件，不展开到磁盘、不解释 VBA、OLE 或外链。
//! 页面元数据与 PDF 分开返回，后端只看静态画面；讲稿不会进入搜索、导出或插件上下文。
mod draw;
mod legacy;
mod package;
mod pdf;
pub use pdf::{Paper, PaperError, Typesetter};
mod render;
mod text;
use anyhow::{Context, Result, bail, ensure};
use draw::*;
use package::*;
use pdf::*;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs::File, io::Read, path::Path};
use text::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Xml,
    Legacy,
    Protected,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    Protected,
    Empty,
    Limit,
    Font,
    Invalid,
}
impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Issue {}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeckInfo {
    pub legacy: bool,
    pub width: f32,
    pub height: f32,
    pub slides: Vec<SlideInfo>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Warning {
    Image,
    Object,
    Damaged,
    Glyph,
    Limit,
}
/// 图片的外链目标原样交给应用；静态 PDF 只使用包内缓存图，不访问网络。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedImage {
    pub relationship_id: String,
    pub target: String,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SlideInfo {
    pub id: u32,
    pub number: usize,
    pub title: String,
    pub section: String,
    pub hidden: bool,
    pub notes: String,
    pub warnings: Vec<Warning>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_images: Vec<LinkedImage>,
}
const CFB: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
const MIB: usize = 1024 * 1024;
const MAX_SLIDES: usize = 4096;

pub fn probe(path: &Path) -> Option<Format> {
    let mut file = File::open(path).ok()?;
    let mut head = [0; 8];
    file.read_exact(&mut head).ok()?;
    if head == CFB {
        legacy::identify(file).ok().map(|(_, f)| f)
    } else if head.starts_with(b"PK\x03\x04") {
        Package::open(file).ok().map(|_| Format::Xml)
    } else {
        None
    }
}
/// 两类文档共享同一字体、图片和矢量输出器；不创建未完成的磁盘副本。
pub fn paginate(path: &Path) -> Result<(DeckInfo, Vec<u8>)> {
    let mut file = File::open(path)?;
    let mut head = [0; 8];
    file.read_exact(&mut head)?;
    let mut pdf = Pdf::default();
    let info = if head == CFB {
        legacy::read(file, &mut pdf)?
    } else {
        render::read(Package::open(file)?, &mut pdf)?
    };
    ensure!(!info.slides.is_empty(), Issue::Empty);
    let bytes = pdf.finish(info.width, info.height)?;
    Ok((info, bytes))
}
