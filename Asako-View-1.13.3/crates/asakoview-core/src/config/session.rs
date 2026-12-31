//! 会话只记录过滤后的文件下标。段、组、活动项一律用全局零基下标，
//! 不用路径作键：同一个文件可以在两个窗口内各出现一次。
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionRecord {
    pub last_session: LastSession,
    pub resume_on_start: bool,
}
impl Default for SessionRecord {
    fn default() -> Self {
        Self {
            last_session: LastSession::default(),
            resume_on_start: true,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabGroupColor {
    #[default]
    Blue,
    Teal,
    Green,
    Yellow,
    Orange,
    Red,
    Pink,
    Purple,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabGroupOrigin {
    #[default]
    Manual,
    FileType,
    Smart,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRun {
    pub first: usize,
    pub len: usize,
    pub title: String,
    pub color: TabGroupColor,
    pub collapsed: bool,
    #[serde(default)]
    pub origin: TabGroupOrigin,
    pub semantic_key: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSegment {
    pub first: usize,
    pub len: usize,
    pub active: Option<usize>,
    #[serde(default)]
    pub focused: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct LastSession {
    pub files: Vec<PathBuf>,
    pub active: usize,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "records"
    )]
    pub groups: Vec<SavedRun>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "records"
    )]
    pub windows: Vec<SavedSegment>,
}

// 逐条解码，未来版本的未知颜色或损坏的单个下标不会吞掉其余标签。
fn records<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    Ok(Vec::<serde_json::Value>::deserialize(d)?
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect())
}
impl Serialize for LastSession {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, s)
    }
}
impl<'de> Deserialize<'de> for LastSession {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut result = Self::deserialize(d)?;
        result.normalize();
        Ok(result)
    }
}

impl LastSession {
    /// 先校验段，再做一次有序扫描。拒绝跨段组，不把坏组裁到相邻窗口里。
    pub fn normalize(&mut self) {
        let n = self.files.len();
        self.active = self.active.min(n.saturating_sub(1));
        let mut end = 0;
        let mut focused = false;
        self.windows.sort_by_key(|w| w.first);
        self.windows.retain_mut(|w| {
            let Some(next) = w.first.checked_add(w.len) else {
                return false;
            };
            if w.len == 0 || w.first < end || next > n {
                return false;
            }
            end = next;
            w.active = w.active.filter(|a| (w.first..end).contains(a));
            w.focused &= !focused;
            focused |= w.focused;
            true
        });
        end = 0;
        let mut windows = self.windows.iter().peekable();
        self.groups.sort_by_key(|g| g.first);
        self.groups.retain(|g| {
            let Some(next) = g.first.checked_add(g.len) else {
                return false;
            };
            if g.len == 0 || g.first < end || next > n {
                return false;
            }
            if !self.windows.is_empty() {
                while windows.next_if(|w| w.first + w.len <= g.first).is_some() {}
                if windows
                    .peek()
                    .is_none_or(|w| w.first > g.first || w.first + w.len < next)
                {
                    return false;
                }
            }
            end = next;
            true
        });
    }

    /// 传入保留的旧下标（可乱序、重复）。保持文件原顺序；活动项删除时优先
    /// 选同一段的下一项，否则上一项。即使过滤后同名组相邻也不合并。
    pub fn project_indices(&self, indices: &[usize]) -> Self {
        let mut out = self.clone();
        out.normalize();
        let mut prefix = vec![0usize; self.files.len() + 1];
        for &i in indices {
            if i < self.files.len() {
                prefix[i + 1] = 1;
            }
        }
        for i in 0..self.files.len() {
            prefix[i + 1] += prefix[i];
        }
        out.files = self
            .files
            .iter()
            .enumerate()
            .filter(|(i, _)| prefix[*i] != prefix[*i + 1])
            .map(|(_, p)| p.clone())
            .collect();
        let mut active = prefix[out.active].min(out.files.len().saturating_sub(1));
        out.windows.retain_mut(|w| {
            let end = w.first + w.len;
            let after = prefix[end];
            if after == prefix[w.first] {
                return false;
            }
            if (w.first..end).contains(&out.active) {
                active = prefix[out.active].min(after - 1);
            }
            w.active = w.active.map(|i| prefix[i].min(after - 1));
            w.first = prefix[w.first];
            w.len = after - w.first;
            true
        });
        out.active = active;
        out.groups.retain_mut(|g| {
            g.len = prefix[g.first + g.len] - prefix[g.first];
            g.first = prefix[g.first];
            g.len != 0
        });
        out
    }
}
