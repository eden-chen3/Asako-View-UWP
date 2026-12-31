//! 阅读标注的几何和编辑历史。存原页坐标，不存屏幕像素，缩放或换窗口都无需重算。
use crate::TextRect;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Color {
    Amber,
    Sage,
    Sky,
    Rose,
    /// 新笔迹记录落笔时的实际颜色，绝不存用户可以修改的色板下标。
    /// 旧版 TOML 中的四种色名继续按原值解释，换色和还原预设都不影响历史标注。
    Custom([u8; 3]),
}
impl Color {
    pub const PRESETS: [Self; 4] = [Self::Amber, Self::Sage, Self::Sky, Self::Rose];

    pub fn rgb(self) -> u32 {
        let ([r, g, b], _) = self.rgba();
        u32::from_be_bytes([0, r, g, b])
    }

    pub fn from_rgb(value: u32) -> Self {
        let [_, r, g, b] = value.to_be_bytes();
        // 沿用原生色名与高亮透明度（琥珀金略有不同），默认笔记仍与旧格式完全相同。
        Self::PRESETS
            .into_iter()
            .find(|c| c.rgba().0 == [r, g, b])
            .unwrap_or(Self::Custom([r, g, b]))
    }

    /// 标注使用设计系统的 sRGB 顺序；与 PDF 光栅输出的 BGRA 不同。
    pub fn rgba(self) -> ([u8; 3], f32) {
        match self {
            Self::Amber => ([245, 200, 76], 0.36),
            Self::Sage => ([116, 198, 138], 0.34),
            Self::Sky => ([104, 178, 232], 0.34),
            Self::Rose => ([235, 134, 146], 0.34),
            Self::Custom(rgb) => (rgb, 0.34),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Mark {
    Highlight(Vec<TextRect>),
    Underline(Vec<TextRect>),
    Strikeout(Vec<TextRect>),
    /// 采样点为未应用用户旋转的显示页比例 [0,1]²；笔宽使用原页点值。
    Ink {
        strokes: Vec<Vec<(f64, f64)>>,
        width: f64,
    },
    Note {
        position: (f64, f64),
        text: String,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: u64,
    pub page: usize,
    pub color: Color,
    pub mark: Mark,
}

/// 标注与原文件解耦。摘录仅为侧栏预览；标注坐标永远以 PDF 原始页为准。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalMark {
    pub annotation: Annotation,
    pub excerpt: String,
}
#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notebook {
    /// 旧版只有 books：没有同步记录的非空标注均视为待写回。
    #[serde(default)]
    pub layers: std::collections::BTreeMap<PathBuf, NativeLayer>,
    pub books: std::collections::BTreeMap<PathBuf, Vec<LocalMark>>,
}
/// 归属按本地笔记本区分。另存的 PDF 在没有本地笔记的设备上仍显示原生对象，
/// 在副本上继续批注也不会误删上一个笔记本写入的标注。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NativeLayer {
    pub key: String,
    pub pages: std::collections::BTreeSet<usize>,
    pub dirty: bool,
}
impl Default for NativeLayer {
    fn default() -> Self {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            key: format!("{:x}-{:x}", time.as_nanos(), std::process::id()),
            pages: Default::default(),
            dirty: true,
        }
    }
}
impl NativeLayer {
    pub fn prefix(&self) -> String {
        format!("AsakoView:{}:", self.key)
    }
}
impl Notebook {
    /// 原件改名不是一笔擦除加一笔绘制。整组迁移以保留标注 ID、原生归属和脏状态；
    /// 目标名可能留有旧书的批注，不允许覆盖它。UI 与单写者镜像共用此操作。
    pub fn move_book(&mut self, old: &Path, new: &Path) -> anyhow::Result<()> {
        if old == new {
            return Ok(());
        }
        anyhow::ensure!(
            !self.books.contains_key(new) && !self.layers.contains_key(new),
            MergeConflict
        );
        if let Some(marks) = self.books.remove(old) {
            self.books.insert(new.to_owned(), marks);
        }
        if let Some(layer) = self.layers.remove(old) {
            self.layers.insert(new.to_owned(), layer);
        }
        Ok(())
    }

    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(toml::from_str(&text)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    /// base 始终是上次成功提交的**本地**视图，不是合并结果。否则下一次
    /// 仅因本窗口没见过另一副本新增的笔迹，就会把那些笔迹当成删除。
    pub fn merge_save(&self, base: &Self, path: &Path) -> anyhow::Result<()> {
        let _guard = crate::storage::lock_data(path.parent().unwrap_or(Path::new(".")))?;
        let mut disk = Self::load(path)?;
        let books = self
            .books
            .keys()
            .chain(self.layers.keys())
            .chain(base.books.keys())
            .chain(base.layers.keys())
            .collect::<std::collections::BTreeSet<_>>();
        for book in books {
            let before = base.books.get(book).map(Vec::as_slice).unwrap_or_default();
            let after = self.books.get(book).map(Vec::as_slice).unwrap_or_default();
            let layer = self.layers.get(book);
            if before == after && base.layers.get(book) == layer {
                continue;
            }
            let marks = disk.books.entry(book.clone()).or_default();
            let mut latest: std::collections::BTreeMap<_, _> =
                marks.drain(..).map(|m| (m.annotation.id, m)).collect();
            let index = |items: &[LocalMark]| {
                items
                    .iter()
                    .enumerate()
                    .map(|(i, m)| (m.annotation.id, i))
                    .collect::<std::collections::BTreeMap<_, _>>()
            };
            let (old, new) = (index(before), index(after));
            for id in old
                .keys()
                .chain(new.keys().filter(|id| !old.contains_key(id)))
            {
                let prev = old.get(id).map(|&i| &before[i]);
                let next = new.get(id).map(|&i| &after[i]);
                if prev == next {
                    continue;
                }
                // 同一笔的改写与删除不能用提交顺序猜测用户意图，交回 UI 导出或重试。
                anyhow::ensure!(
                    latest.get(id) == prev || latest.get(id) == next,
                    MergeConflict
                );
                if let Some(m) = next {
                    latest.insert(*id, m.clone());
                } else {
                    latest.remove(id);
                }
            }
            marks.extend(latest.into_values());
            marks.sort_by_key(|m| (m.annotation.page, m.annotation.id));
            if let Some(next) = layer {
                let mut merged = next.clone();
                if let Some(other) = disk.layers.get(book)
                    && (Some(other) != base.layers.get(book) || marks != after)
                {
                    // 同一本从空白开始标注时沿用先落盘的归属。不同步清除另一份
                    // 文档写回留下的页集合，也不能把合并后尚未写回的内容标为干净。
                    if other.key != next.key && !next.dirty {
                        return Err(MergeConflict.into());
                    }
                    merged.key.clone_from(&other.key);
                    merged.pages.extend(&other.pages);
                    merged.dirty |= marks != after;
                }
                merged.pages.extend(marks.iter().map(|m| m.annotation.page));
                disk.layers.insert(book.clone(), merged);
            } else if base.layers.contains_key(book) && marks.is_empty() {
                anyhow::ensure!(
                    !disk.layers.contains_key(book)
                        || disk.layers.get(book) == base.layers.get(book),
                    MergeConflict
                );
                disk.layers.remove(book);
            }
            // 整本移除也按条目做三方合并；别的进程刚加的笔画不能跟着被删。
            if !self.books.contains_key(book) && marks.is_empty() {
                disk.books.remove(book);
            }
        }
        disk.save(path)
    }
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        crate::config::atomic_toml(self, path)
    }
}

#[derive(Debug)]
pub struct MergeConflict;
impl std::fmt::Display for MergeConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("annotation merge conflict")
    }
}
impl std::error::Error for MergeConflict {}

/// 只记录本次操作改变的对象。默认是单条标注（新增前或删除后为 None）；
/// 阅读器以 Vec<LocalMark> 同时保留摘录，并让一次“高亮 + 批注”成为一个撤销单位。
#[derive(Clone, Debug, PartialEq)]
pub struct Edit<T = Option<Annotation>> {
    pub before: T,
    pub after: T,
}

impl Edit<Vec<LocalMark>> {
    /// 界面和本地写者使用完全相同的增量。先移除旧对象，再按页码和 ID
    /// 插入新对象；即使是修改同一条备注，也不在每次提交时重排整本书。
    pub fn apply(&self, items: &mut Vec<LocalMark>) {
        for old in &self.before {
            if let Some(i) = items
                .iter()
                .position(|m| m.annotation.id == old.annotation.id)
            {
                items.remove(i);
            }
        }
        let key = |m: &LocalMark| (m.annotation.page, m.annotation.id);
        for new in &self.after {
            let at = items.partition_point(|m| key(m) < key(new));
            items.insert(at, new.clone());
        }
    }
}

/// 每个文档一个历史栈。undo/redo 返回要应用的编辑，调用方按 id 覆盖或删除，
/// 避免拖动画笔时每一步都复制整本书。
#[derive(Debug)]
pub struct UndoRedoStack<T = Option<Annotation>> {
    past: Vec<Edit<T>>,
    future: Vec<Edit<T>>,
}
// 空栈不创建 T，页面操作等没有“默认编辑”的类型也能复用。
impl<T> Default for UndoRedoStack<T> {
    fn default() -> Self {
        Self {
            past: Vec::new(),
            future: Vec::new(),
        }
    }
}
impl<T: PartialEq + Clone> UndoRedoStack<T> {
    /// 文件改名需同时更新已撤销和可重做的导入源，不能用重建历史来替代。
    pub fn edits_mut(&mut self) -> impl Iterator<Item = &mut Edit<T>> {
        self.past.iter_mut().chain(&mut self.future)
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
    pub fn record(&mut self, edit: Edit<T>) {
        if edit.before == edit.after {
            return;
        }
        self.past.push(edit);
        self.future.clear();
    }
    pub fn undo(&mut self) -> Option<Edit<T>> {
        let edit = self.past.pop()?;
        let reverse = Edit {
            before: edit.after.clone(),
            after: edit.before.clone(),
        };
        self.future.push(edit);
        Some(reverse)
    }
    pub fn redo(&mut self) -> Option<Edit<T>> {
        let edit = self.future.pop()?;
        self.past.push(edit.clone());
        Some(edit)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_marks_round_trip() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("annotations.toml");
        let mut notes = Notebook::default();
        let b = TextRect {
            x: 2.,
            y: 3.,
            width: 4.,
            height: 5.,
        };
        for (id, mark) in [
            Mark::Highlight(vec![b]),
            Mark::Underline(vec![b]),
            Mark::Ink {
                strokes: vec![vec![(0.2, 0.3), (0.5, 0.65)]],
                width: 2.,
            },
            Mark::Note {
                position: (3., 5.),
                text: "备注".into(),
            },
        ]
        .into_iter()
        .enumerate()
        {
            notes
                .books
                .entry(PathBuf::from(r"E:\学习\书.pdf"))
                .or_default()
                .push(LocalMark {
                    annotation: Annotation {
                        id: id as u64,
                        page: 2,
                        color: if matches!(mark, Mark::Ink { .. }) {
                            Color::from_rgb(0x276eac)
                        } else {
                            Color::Amber
                        },
                        mark,
                    },
                    excerpt: "戏剧".into(),
                });
        }
        notes.save(&path)?;
        assert_eq!(notes, Notebook::load(&path)?);
        Ok(())
    }
    #[test]
    fn new_branch_invalidates_redo() {
        let a = Annotation {
            id: 1,
            page: 0,
            color: Color::Sky,
            mark: Mark::Note {
                position: (2., 3.),
                text: "页边".into(),
            },
        };
        let add = Edit {
            before: None,
            after: Some(a.clone()),
        };
        let delete = Edit {
            before: Some(a),
            after: None,
        };
        let mut s = UndoRedoStack::default();
        assert_eq!(s.undo(), None);
        s.record(add.clone());
        assert_eq!(s.undo(), Some(delete.clone()));
        assert_eq!(s.redo(), Some(add.clone()));
        s.record(delete);
        assert_eq!(s.undo(), Some(add));
        s.record(Edit {
            before: None,
            after: Some(Annotation {
                id: 2,
                page: 0,
                color: Color::Amber,
                mark: Mark::Underline(vec![]),
            }),
        });
        assert_eq!(s.redo(), None);
    }
}
