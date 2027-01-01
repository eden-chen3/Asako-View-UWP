//! PDF 编辑协议。所有页码从 0 开始；仅在提交、导出或预览时冻结为 Arc<EditSnapshot>。
//! 文字坐标是源页显示 pt（含原 /Rotate、CropBox，左上原点），不含临时视图旋转
//! 或本轮 turn。这样旋转后撤销、复制和改字始终使用同一套锚点。
use crate::{
    DocumentId, DocumentMetadata, PageMetrics, TextRect,
    annotation::{LocalMark, Mark, NativeLayer},
    storage::Version,
    viewport::Rotation,
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, ops::RangeInclusive, path::PathBuf};

mod header;
pub use header::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PageId(pub u64);

#[derive(Debug, Clone, PartialEq)]
pub enum PageSource {
    Original {
        index: usize,
    },
    Blank {
        width_pt: f64,
        height_pt: f64,
    },
    ImportedPdf {
        path: PathBuf,
        source_stamp: Version,
        page_index: usize,
    },
    ImportedImage {
        path: PathBuf,
        source_stamp: Version,
    },
    ClonedFrom {
        source_page_id: PageId,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageSlot {
    pub id: PageId,
    pub source: PageSource,
    pub base_size: PageMetrics,
    pub turn: Rotation,
    pub content_rev: u64,
}
impl PageSlot {
    pub fn size(&self) -> PageMetrics {
        self.turn.size(self.base_size)
    }
    /// 可直接传当前页 size()。
    pub fn blank(id: PageId, size: PageMetrics) -> Self {
        Self {
            id,
            source: PageSource::Blank {
                width_pt: size.width,
                height_pt: size.height,
            },
            base_size: size,
            turn: Rotation::R0,
            content_rev: 0,
        }
    }
    pub fn a4(id: PageId, landscape: bool) -> Self {
        let size = PageMetrics {
            width: 210. * 72. / 25.4,
            height: 297. * 72. / 25.4,
        };
        Self::blank(
            id,
            if landscape {
                Rotation::R90.size(size)
            } else {
                size
            },
        )
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PdfTextAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfTextStyle {
    pub family: String,
    pub size_pt: f32,
    pub bold: bool,
    pub rgba: [u8; 4],
    pub align: PdfTextAlign,
}
impl Default for PdfTextStyle {
    fn default() -> Self {
        Self {
            family: "Microsoft YaHei".into(),
            size_pt: 12.,
            bold: false,
            rgba: [0, 0, 0, 255],
            align: PdfTextAlign::Left,
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct PdfTextBox {
    pub box_id: u64,
    pub page_id: PageId,
    pub rect: TextRect,
    pub text: String,
    pub style: PdfTextStyle,
}

/// 原对象索引只在源页内有效；重放还要比对原文、矩阵、字体和位置。
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectAnchor {
    pub page_id: PageId,
    pub object_indices: Vec<usize>,
    pub rect: TextRect,
    pub original: String,
    pub style: PdfTextStyle,
    pub matrix: [f32; 6],
    pub box_id: Option<u64>,
}
impl ObjectAnchor {
    /// 扫描件、矢量字等没有文本对象的位置，只可显式覆盖。
    pub fn area(page_id: PageId, rect: TextRect) -> Self {
        Self {
            page_id,
            object_indices: vec![],
            rect,
            original: String::new(),
            style: Default::default(),
            matrix: [1., 0., 0., 1., 0., 0.],
            box_id: None,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PdfReplaceMode {
    #[default]
    AutoSmart,
    /// 视觉遮挡，不是脱敏；底层原文仍可能被搜索。
    OverlayCover { fill_rgba: [u8; 4] },
}
#[derive(Debug, Clone, PartialEq)]
pub struct PdfTextReplace {
    pub anchor: ObjectAnchor,
    pub text: String,
    pub style: PdfTextStyle,
    pub mode: PdfReplaceMode,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageChanges {
    /// 同页已有 BoxID 时替换整个框，包括所有行；否则新增。
    pub boxes: Vec<PdfTextBox>,
    pub replacements: Vec<PdfTextReplace>,
    pub deletions: Vec<ObjectAnchor>,
    pub deleted_boxes: Vec<u64>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ProbedTextLine {
    pub anchor: ObjectAnchor,
    /// true 仅说明可以尝试原位真改；最终仍以独立回读为准。
    pub editable: bool,
    pub vertical: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct PdfEditProbe {
    pub page_id: PageId,
    pub lines: Vec<ProbedTextLine>,
    pub boxes: Vec<PdfTextBox>,
    pub images: Vec<TextRect>,
    pub overlay_recommended: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditSnapshot {
    pub header_footer: HeaderFooter,
    pub document: DocumentId,
    pub source_stamp: Version,
    pub pages: Vec<PageSlot>,
    pub changes: BTreeMap<PageId, PageChanges>,
    /// 复制时固定来源，不依赖被复制页之后是否还存在；外部资产仅存路径和版本，不持有文件内容。
    pub clone_sources: BTreeMap<PageId, PageSource>,
    pub original_layer: NativeLayer,
    /// 已映射到最终页序和 turn 的标注，不能再旋转一次。
    pub marks: Vec<LocalMark>,
}
impl EditSnapshot {
    pub fn new(doc: &DocumentMetadata, source_stamp: Version) -> Self {
        Self {
            header_footer: HeaderFooter::Keep,
            document: doc.id,
            source_stamp,
            pages: doc
                .pages
                .iter()
                .enumerate()
                .map(|(index, &base_size)| PageSlot {
                    id: PageId(index as u64 + 1),
                    source: PageSource::Original { index },
                    base_size,
                    turn: Rotation::R0,
                    content_rev: 0,
                })
                .collect(),
            changes: Default::default(),
            clone_sources: Default::default(),
            original_layer: Default::default(),
            marks: vec![],
        }
    }
    pub fn source<'a>(&'a self, slot: &'a PageSlot) -> Result<&'a PageSource> {
        match &slot.source {
            PageSource::ClonedFrom { source_page_id } => self
                .clone_sources
                .get(&slot.id)
                .or_else(|| {
                    self.pages
                        .iter()
                        .find(|p| p.id == *source_page_id)
                        .map(|p| &p.source)
                })
                .filter(|s| !matches!(s, PageSource::ClonedFrom { .. }))
                .context("复制页缺少冻结来源"),
            s => Ok(s),
        }
    }
    /// gap 在删除前的页表上计数，源页前后两个间隙都代表原位。仅旋转受影响切片。
    pub fn move_to_gap(&mut self, from: usize, gap: usize) -> Option<usize> {
        if from >= self.pages.len() || gap > self.pages.len() {
            return None;
        }
        let to = gap - usize::from(from < gap);
        match to.cmp(&from) {
            std::cmp::Ordering::Equal => return None,
            std::cmp::Ordering::Less => self.pages[to..=from].rotate_right(1),
            std::cmp::Ordering::Greater => self.pages[from..=to].rotate_left(1),
        }
        Some(to)
    }
    /// 复制的是此刻的草稿，不是动态引用；随后改动原页不影响副本。
    pub fn duplicate(&mut self, index: usize, id: PageId) -> Result<()> {
        ensure!(!self.pages.iter().any(|p| p.id == id), "页面 ID 重复");
        let mut slot = self.pages.get(index).context("复制页码越界")?.clone();
        let source_page_id = slot.id;
        self.clone_sources.insert(id, self.source(&slot)?.clone());
        slot.id = id;
        slot.source = PageSource::ClonedFrom { source_page_id };
        if let Some(mut copy) = self.changes.get(&source_page_id).cloned() {
            for b in &mut copy.boxes {
                b.page_id = id;
            }
            for r in &mut copy.replacements {
                r.anchor.page_id = id;
            }
            for a in &mut copy.deletions {
                a.page_id = id;
            }
            self.changes.insert(id, copy);
        }
        self.pages.insert(index + 1, slot);
        Ok(())
    }
    /// 页表定稿后从原笔记一次性投影；复制页生成新标注 ID，避免侧车合并误删原笔迹。
    pub fn remap_marks(&mut self, original: &[LocalMark]) -> Result<()> {
        let mut by_page = BTreeMap::new();
        let mut next = 0;
        for m in original {
            next = next.max(m.annotation.id);
            by_page
                .entry(m.annotation.page)
                .or_insert_with(Vec::new)
                .push(m);
        }
        let mut mapped = vec![];
        for (page, slot) in self.pages.iter().enumerate() {
            let PageSource::Original { index } = self.source(slot)? else {
                continue;
            };
            for &m in by_page.get(index).into_iter().flatten() {
                let mut m = m.clone();
                if matches!(slot.source, PageSource::ClonedFrom { .. }) {
                    next = next.checked_add(1).context("标注 ID 已用尽")?;
                    m.annotation.id = next;
                }
                m.annotation.page = page;
                let rotate = |r| slot.turn.rect(r, slot.base_size);
                match &mut m.annotation.mark {
                    Mark::Highlight(rows) | Mark::Underline(rows) | Mark::Strikeout(rows) => {
                        for r in rows {
                            *r = rotate(*r)
                        }
                    }
                    Mark::Note {
                        position: (x, y), ..
                    } => {
                        let r = rotate(TextRect {
                            x: *x,
                            y: *y,
                            width: 18.,
                            height: 18.,
                        });
                        (*x, *y) = (r.x, r.y);
                    }
                    Mark::Ink { strokes, .. } => {
                        for (x, y) in strokes.iter_mut().flatten() {
                            (*x, *y) = match slot.turn {
                                Rotation::R0 => (*x, *y),
                                Rotation::R90 => (1. - *y, *x),
                                Rotation::R180 => (1. - *x, 1. - *y),
                                Rotation::R270 => (*y, 1. - *x),
                            };
                        }
                    }
                }
                mapped.push(m);
            }
        }
        self.marks = mapped;
        Ok(())
    }
    pub fn committed_layer(&self) -> NativeLayer {
        NativeLayer {
            key: self.original_layer.key.clone(),
            pages: self.marks.iter().map(|m| m.annotation.page).collect(),
            dirty: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfExportFormat {
    Pdf,
    Png,
    Jpeg,
    Webp,
    Txt,
    Markdown,
    Docx,
}
#[derive(Clone, Debug)]
pub struct PdfExportOptions {
    /// 默认保留文档中的页码；显式重编时才以输出顺序计数。
    pub renumber: bool,
    pub format: PdfExportFormat,
    /// 0 起闭区间，空列表表示全部；保留调用方顺序，拒绝重复。
    pub ranges: Vec<RangeInclusive<usize>>,
    pub dpi: u32,
    pub quality: u8,
    pub include_annotations: bool,
    pub include_images: bool,
    /// 单文件路径；多页图片为新目录。导出不覆盖已有文件。
    pub output: PathBuf,
}
impl PdfExportOptions {
    pub fn new(format: PdfExportFormat, output: PathBuf) -> Self {
        Self {
            renumber: false,
            format,
            ranges: vec![],
            dpi: 150,
            quality: 90,
            include_annotations: true,
            include_images: true,
            output,
        }
    }
}

#[derive(Debug)]
pub enum CommitReceipt {
    /// 原件沿用现有 DocumentId，副本 metadata 仅描述文件，不改变当前阅读会话。
    Committed {
        metadata: DocumentMetadata,
        stamp: Version,
    },
    NotCommitted {
        error: anyhow::Error,
    },
    /// 原子替换已经完成，只需恢复阅读句柄，禁止重播编辑。
    CommittedNeedsRecovery {
        path: PathBuf,
        stamp: Version,
        error: anyhow::Error,
    },
}
