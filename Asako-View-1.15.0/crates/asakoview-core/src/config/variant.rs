//! Prefab 的读路径只有一次工作区查找。写路径才拆解叶子，保持旧版
//! &mut WindowPrefs 写法可用，并明确区分“未设置”和“显式设置为与母版相同”。
use super::*;
use anyhow::{bail, ensure};
use serde::{Deserializer, Serializer, de::Error as _, ser::Error as _};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::{Deref, DerefMut},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub type ExtensionBarPolicy = ExtensionBar;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockSide {
    Left,
    #[default]
    Right,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabAxis {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabPrefs {
    pub axis: TabAxis,
    pub pinned: bool,
    pub width: u16,
    pub hover_expand: bool,
}
impl Default for TabPrefs {
    fn default() -> Self {
        Self {
            axis: TabAxis::Horizontal,
            pinned: true,
            width: 240,
            hover_expand: true,
        }
    }
}
impl TabPrefs {
    pub fn normalize(&mut self) {
        self.width = self.width.clamp(180, 360);
    }
}

type Leaves = BTreeMap<String, Value>;

// 1.13.1 的普通窗口和旧式全量工作区保存嵌套表，差量工作区保存点路径。
// 只在读入时提升旧键；同时存在时以新的通用偏好为准。
impl Serialize for WindowPrefs {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, s)
    }
}
impl<'de> Deserialize<'de> for WindowPrefs {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(d)?;
        if let Some(obj) = value.as_object_mut()
            && let Some(old) = obj
                .get_mut("pictures")
                .and_then(Value::as_object_mut)
                .and_then(|p| p.remove("escape_action"))
        {
            obj.entry("escape_action").or_insert(old);
        }
        Self::deserialize(value).map_err(D::Error::custom)
    }
}

/// 点路径与宿主 set_config 一致。滚轮键、语法色等数组按下标区分；
/// TOML 无 null，显式清空可选主题回退点用空数组，缺失键仍表示继承。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPatch {
    #[serde(flatten)]
    pub fields: Leaves,
    #[serde(skip_serializing_if = "LayoutPatch::is_empty")]
    pub workbench: LayoutPatch,
}
impl WindowPatch {
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty() && self.workbench.is_empty()
    }
    pub fn len(&self) -> usize {
        self.fields.len() + self.workbench.len()
    }
    pub fn resolve(&self, ordinary: &WindowPrefs, session: SessionRecord) -> Result<WindowPrefs> {
        let mut values = preference_json(ordinary)?;
        for (path, v) in &self.fields {
            assign(&mut values, path, v.clone())?;
        }
        let mut view: WindowPrefs = serde_json::from_value(values)?;
        view.workbench.clone_from(&ordinary.workbench);
        view.workbench.overlay(&self.workbench);
        view.state.session = session;
        view.normalize();
        Ok(view)
    }
}

/// 保留旧宿主结构体字面量。所有工作区元数据都随对象移动，不能按名称另建旁表，
/// 否则直接改名或排序会丢失关联。state 在普通窗口只有独立会话，绝不参与继承。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    #[serde(flatten)]
    pub session: SessionRecord,
    #[serde(skip)]
    pub id: String,
    #[serde(skip)]
    pub overrides: WindowPatch,
    // 只比较上一次已解析的值，避免母版修改被错误地当成工作区自己做的修改。
    #[serde(skip)]
    baseline: Option<Arc<Snapshot>>,
    #[serde(skip)]
    legacy: bool,
    #[serde(skip)]
    legacy_missing_paper: bool,
    #[serde(skip)]
    legacy_has_escape: bool,
    #[serde(skip)]
    legacy_missing_auto_hud: bool,
    /// 仅用于旧接口：返回 &mut 之前无法知道调用者会写什么，首次读取时才
    /// 物化最新视图。只读缓存随配置快照共享，下一次写入即失效。
    #[serde(skip)]
    pending: Option<OnceLock<Arc<WindowPrefs>>>,
    #[serde(skip)]
    legacy_template: bool,
}
impl PartialEq for WorkspaceState {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.session == other.session && self.overrides == other.overrides
    }
}
impl Deref for Workspace {
    type Target = WorkspaceState;
    fn deref(&self) -> &Self::Target {
        &self.prefs.state
    }
}
impl DerefMut for Workspace {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.prefs.state
    }
}
impl Deref for WindowPrefs {
    type Target = SessionRecord;
    fn deref(&self) -> &Self::Target {
        &self.state.session
    }
}
impl DerefMut for WindowPrefs {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state.session
    }
}

fn new_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "w{now:x}-{:x}-{:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// 与工作区共用跨进程唯一的本地 ID 生成器。改名、导入副本都不靠显示名对齐。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomTheme {
    pub id: String,
    pub name: String,
    pub light: [u32; 9],
    pub dark: [u32; 9],
}
impl CustomTheme {
    pub fn new(name: String, light: [u32; 9], dark: [u32; 9]) -> Self {
        Self {
            id: format!("custom:{}", new_id()),
            name,
            light,
            dark,
        }
    }
    pub fn valid(&self) -> bool {
        self.id.strip_prefix("custom:").is_some_and(|key| {
            !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        }) && !self.name.trim().is_empty()
            && self.light.iter().chain(&self.dark).all(|&v| v <= 0xffffff)
    }
}

/// 旧主题仅有一面。未知 ID 必须等插件目录就绪，不能提前猜成浅色。
fn original_dark(id: &str) -> Option<bool> {
    match id {
        "obsidian" | "midnight" => Some(true),
        "paper" | "sepia" => Some(false),
        _ => None,
    }
}

fn preference_json(prefs: &WindowPrefs) -> Result<Value> {
    let mut values = serde_json::to_value(prefs)?;
    let obj = values.as_object_mut().unwrap();
    for field in ["last_session", "resume_on_start", "workbench"] {
        obj.remove(field);
    }
    obj.entry("theme_before_mod").or_insert(Value::Null);
    obj.entry("syntax_colors")
        .or_insert_with(|| Value::Object(Default::default()));
    Ok(values)
}

fn assign(values: &mut Value, path: &str, value: Value) -> Result<()> {
    let invalid = || anyhow::anyhow!("无效的窗口偏好字段：{path}");
    if let Some(rest) = path.strip_prefix("syntax_colors.") {
        let (theme, index) = rest.rsplit_once('.').ok_or_else(invalid)?;
        if index == "*" && value.as_array().is_some_and(Vec::is_empty) {
            values["syntax_colors"]
                .as_object_mut()
                .unwrap()
                .remove(theme);
            return Ok(());
        }
        let i = index
            .parse::<usize>()
            .ok()
            .filter(|i| *i < 8)
            .ok_or_else(invalid)?;
        ensure!(!theme.is_empty(), invalid());
        let colors = &mut values["syntax_colors"][theme];
        if colors.is_null() {
            *colors = serde_json::json!([0, 0, 0, 0, 0, 0, 0, 0]);
        }
        colors[i] = value;
    } else if let Some(index) = path.strip_prefix("pictures.keys.") {
        let i = index
            .parse::<usize>()
            .ok()
            .filter(|i| *i < 4)
            .ok_or_else(invalid)?;
        values["pictures"]["keys"][i] = value;
    } else if let Some((section, field)) = path.split_once('.') {
        ensure!(
            matches!(section, "pictures" | "fonts" | "tabs") && field != "keys",
            invalid()
        );
        *values[section].get_mut(field).ok_or_else(invalid)? = value;
    } else {
        ensure!(
            !matches!(path, "pictures" | "fonts" | "tabs" | "syntax_colors"),
            invalid()
        );
        *values.get_mut(path).ok_or_else(invalid)? =
            if matches!(path, "theme_before_mod" | "dark_mode")
                && value.as_array().is_some_and(Vec::is_empty)
            {
                Value::Null
            } else {
                value
            };
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    fields: Leaves,
    workbench: WorkbenchLayout,
}
impl Snapshot {
    fn read(prefs: &WindowPrefs) -> Result<Self> {
        let mut fields = Leaves::new();
        for (path, v) in preference_json(prefs)?.as_object().unwrap() {
            if matches!(
                path.as_str(),
                "pictures" | "fonts" | "tabs" | "syntax_colors"
            ) {
                for (key, value) in v.as_object().unwrap() {
                    let name = format!("{path}.{key}");
                    if path == "syntax_colors" || name == "pictures.keys" {
                        for (i, item) in value.as_array().unwrap().iter().enumerate() {
                            fields.insert(format!("{name}.{i}"), item.clone());
                        }
                    } else {
                        fields.insert(name, value.clone());
                    }
                }
            } else {
                fields.insert(
                    path.clone(),
                    if v.is_null() {
                        Value::Array(vec![])
                    } else {
                        v.clone()
                    },
                );
            }
        }
        Ok(Self {
            fields,
            workbench: prefs.workbench.clone(),
        })
    }
    fn record_changes(&self, old: &Self, patch: &mut WindowPatch) {
        for (k, v) in &self.fields {
            if old.fields.get(k) != Some(v) {
                patch.fields.insert(k.clone(), v.clone());
            }
        }
        for k in old.fields.keys().filter(|k| !self.fields.contains_key(*k)) {
            // 没有这一主题的配色表与“恰好全为零”也分开，迁移可精确回读。
            if let Some((name, _)) = k.rsplit_once('.') {
                patch.fields.remove(k);
                patch
                    .fields
                    .insert(format!("{name}.*"), Value::Array(vec![]));
            }
        }
        for (&surface, s) in &self.workbench.surfaces {
            for (id, d) in &s.nodes {
                let before = old
                    .workbench
                    .surfaces
                    .get(&surface)
                    .and_then(|s| s.nodes.get(id));
                patch.workbench.set_node_delta(
                    surface,
                    id,
                    d.changed(before.unwrap_or(&NodeDelta::default())),
                );
            }
        }
    }
}

impl WindowPrefs {
    pub fn normalize(&mut self) {
        self.tabs.normalize();
        self.tree_width = self.tree_width.clamp(TREE_WIDTH_MIN, TREE_WIDTH_MAX);
        self.reading_margin_pct = self.reading_margin_pct.min(35);
        if self.keep_open_files {
            self.last_session.normalize();
        } else {
            self.last_session = LastSession::default();
        }
    }
    pub(super) fn init_variant(&mut self) {
        self.state.id = new_id();
        self.state.baseline = Some(Arc::new(
            Snapshot::read(self).expect("内置窗口偏好可序列化"),
        ));
    }
    pub(super) fn mark_template(&mut self) {
        self.state.legacy_template = true;
        self.state.pending = Some(OnceLock::new());
    }
}

#[derive(Serialize, Deserialize)]
struct WorkspaceData {
    // 新版即使单独导出工作区，也要区分“仅选家族、明暗继承”和旧版单面主题。
    #[serde(default)]
    independent_appearance: bool,
    name: String,
    paths: Vec<PathBuf>,
    #[serde(default)]
    id: String,
    #[serde(default)]
    session: Option<SessionRecord>,
    #[serde(default)]
    overrides: Option<WindowPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prefs: Option<Value>,
}

impl Serialize for Workspace {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        WorkspaceData {
            independent_appearance: true,
            name: self.name.clone(),
            paths: self.paths.clone(),
            id: self.id.clone(),
            session: Some(self.session.clone()),
            overrides: Some(self.overrides.clone()),
            prefs: None,
        }
        .serialize(s)
    }
}
impl<'de> Deserialize<'de> for Workspace {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut data = WorkspaceData::deserialize(d)?;
        let legacy = data.id.is_empty() && data.session.is_none() && data.overrides.is_none();
        if !legacy && (data.prefs.is_some() || data.id.trim().is_empty()) {
            return Err(D::Error::custom("工作区格式混用或缺少 ID"));
        }
        if let Some(patch) = &mut data.overrides
            && let Some(old) = patch.fields.remove("pictures.escape_action")
        {
            patch.fields.entry("escape_action".into()).or_insert(old);
        }
        if let Some(patch) = &mut data.overrides
            && let Some(old) = patch.fields.remove("dark_invert")
            && !patch.fields.contains_key("paper_preset")
        {
            let old = old
                .as_bool()
                .ok_or_else(|| D::Error::custom("纸面开关应为布尔值"))?;
            patch.fields.insert(
                "paper_preset".into(),
                Value::String(PaperChoice::from(old).into()),
            );
        }
        if !data.independent_appearance
            && let Some(patch) = &mut data.overrides
            && let Some(id) = patch.fields.get("theme_id").and_then(Value::as_str)
            && !patch.fields.contains_key("dark_mode")
        {
            let mode = original_dark(id)
                .map(Value::Bool)
                .unwrap_or_else(|| Value::Array(vec![]));
            patch.fields.insert("dark_mode".into(), mode);
        }
        // v1 缺字段要继承实际导入目标，不能在尚未知道母版时固定成 Original。
        let legacy_missing_paper = legacy
            && data
                .prefs
                .as_ref()
                .is_none_or(|p| p.get("paper_preset").is_none() && p.get("dark_invert").is_none());
        let legacy_has_escape = data.prefs.as_ref().is_some_and(|p| {
            p.get("escape_action").is_some() || p.pointer("/pictures/escape_action").is_some()
        });
        let legacy_missing_auto_hud = legacy
            && data
                .prefs
                .as_ref()
                .is_none_or(|p| p.get("show_hud_on_page_change").is_none());
        let mut prefs = if legacy {
            data.prefs
                .map(serde_json::from_value)
                .transpose()
                .map_err(D::Error::custom)?
                .unwrap_or_else(WindowPrefs::workspace)
        } else {
            WindowPrefs::default()
        };
        prefs.state = WorkspaceState {
            id: if legacy { new_id() } else { data.id },
            session: data.session.unwrap_or_else(|| {
                if legacy {
                    std::mem::take(&mut prefs.state.session)
                } else {
                    SessionRecord {
                        resume_on_start: false,
                        ..Default::default()
                    }
                }
            }),
            overrides: data.overrides.unwrap_or_default(),
            baseline: None,
            legacy,
            legacy_missing_paper,
            legacy_has_escape,
            legacy_missing_auto_hud,
            ..Default::default()
        };
        Ok(Self {
            name: data.name,
            paths: data.paths,
            prefs,
        })
    }
}

impl Workspace {
    pub fn new(name: impl Into<String>, paths: Vec<PathBuf>, ordinary: &WindowPrefs) -> Self {
        let mut prefs = ordinary.clone();
        prefs.state = WorkspaceState::default();
        prefs.resume_on_start = false;
        prefs.init_variant();
        Self {
            name: name.into(),
            paths,
            prefs,
        }
    }
    pub(super) fn is_legacy(&self) -> bool {
        self.legacy
    }
    pub(super) fn invalidate(&mut self) {
        self.pending = Some(OnceLock::new());
    }
    pub(super) fn effective<'a>(&'a self, ordinary: &WindowPrefs) -> &'a WindowPrefs {
        let Some(cache) = &self.pending else {
            return &self.prefs;
        };
        cache.get_or_init(|| {
            let mut w = self.clone();
            w.pending = None;
            // 公开的旧字段可能暂时包含还不能写入 TOML 的路径。此时保留当前
            // 视图，交给有 Result 的 normalize/save 报告原始错误，不能在绘制时崩溃。
            if w.capture(ordinary).is_ok() && w.refresh(ordinary).is_ok() {
                Arc::new(w.prefs)
            } else {
                Arc::new(self.prefs.clone())
            }
        })
    }
    pub(super) fn effective_mut(&mut self, ordinary: &WindowPrefs) -> &mut WindowPrefs {
        if self.pending.is_some() {
            self.prefs = self.effective(ordinary).clone();
        }
        self.invalidate();
        &mut self.prefs
    }
    // 兼容 1.4 的直接可变借用；刷新前只收割相对旧视图真正改动的叶子。
    fn capture(&mut self, ordinary: &WindowPrefs) -> Result<()> {
        if self.legacy || self.id.is_empty() {
            if self.id.is_empty() {
                // 旧收藏升级会直接复制 ordinary，没有走 Workspace::new。写线程
                // 只持有克隆，须让 base、local 两次序列化都得到相同的初始身份。
                self.id = format!("legacy:{}", self.name);
            }
            if self.prefs.dark_mode.is_none() {
                self.prefs.dark_mode = original_dark(&self.prefs.theme_id);
            }
            self.prefs.normalize();
            // 1.4 中扩展栏为全局项，其余新增项也不应凭空固定到出厂值。
            self.prefs.extension_bar = ordinary.extension_bar;
            self.prefs.extension_bar_side = ordinary.extension_bar_side;
            self.prefs.tabs = ordinary.tabs;
            // 旧全量工作区没有树宽。差分前回填母版，避免把缺键补出的 268 固化成覆盖。
            self.prefs.tree_width = ordinary.tree_width;
            self.prefs.fullscreen_bottom_bar_hover = ordinary.fullscreen_bottom_bar_hover;
            // 新字段不存在于旧全量格式；翻页开关则仅在确实缺键时跟随母版。
            self.prefs.pdf_hud_pinned = ordinary.pdf_hud_pinned;
            self.prefs.ebook_hud_pinned = ordinary.ebook_hud_pinned;
            self.prefs.show_toolbar_page_counter = ordinary.show_toolbar_page_counter;
            // 旧全量工作区没有按钮与面板记忆。先继承母版再差分，不能把缺键当成显式选择。
            self.prefs.show_toolbar_collapse_button = ordinary.show_toolbar_collapse_button;
            self.prefs.show_hud_collapse_button = ordinary.show_hud_collapse_button;
            self.prefs.markdown_format_folded = ordinary.markdown_format_folded;
            self.prefs.toolbar_folded = ordinary.toolbar_folded;
            self.prefs.pdf_hud_folded = ordinary.pdf_hud_folded;
            self.prefs.ebook_hud_folded = ordinary.ebook_hud_folded;
            self.prefs.sidebar_open = ordinary.sidebar_open;
            self.prefs.sidebar_panel = ordinary.sidebar_panel;
            self.prefs.presentation_notes_open = ordinary.presentation_notes_open;
            self.prefs.pictures.classic_bar_folded = ordinary.pictures.classic_bar_folded;
            self.prefs.pictures.filmstrip_open = ordinary.pictures.filmstrip_open;
            self.prefs.pictures.layers_open = ordinary.pictures.layers_open;
            self.prefs.pictures.editor_sidebar_folded = ordinary.pictures.editor_sidebar_folded;
            self.prefs.pictures.batch_sidebar_folded = ordinary.pictures.batch_sidebar_folded;
            if self.legacy_missing_auto_hud {
                self.prefs.show_hud_on_page_change = ordinary.show_hud_on_page_change;
            }
            if !self.legacy_has_escape {
                self.prefs.escape_action = ordinary.escape_action;
            }
            self.prefs.pictures.fit_margin = ordinary.pictures.fit_margin;
            self.prefs.pictures.double_click_return = ordinary.pictures.double_click_return;
            self.prefs.pictures.show_boundary_hint = ordinary.pictures.show_boundary_hint;
            self.prefs.show_scrollbar_outline_ticks = ordinary.show_scrollbar_outline_ticks;
            // 旧工作区从未选择过这些模式。不能把反序列化补齐的出厂值当作显式覆盖。
            self.prefs.pictures.default_zoom_mode = ordinary.pictures.default_zoom_mode;
            self.prefs.pictures.zoom_mode_scope = ordinary.pictures.zoom_mode_scope;
            self.prefs.pictures.remember_file_zoom = ordinary.pictures.remember_file_zoom;
            self.prefs.markdown_limit_images = ordinary.markdown_limit_images;
            self.prefs.ebook_engine = ordinary.ebook_engine;
            if self.legacy_missing_paper {
                self.prefs.paper_preset = ordinary.paper_preset;
            }
            self.prefs.workbench.clone_from(&ordinary.workbench);
            let old = Snapshot::read(&self.prefs)?;
            let parent = Snapshot::read(ordinary)?;
            self.overrides = WindowPatch::default();
            old.record_changes(&parent, &mut self.overrides);
            // 两个窗口虽都处于手动模式，独立选定的旧主题仍必须继续手动生效。
            if !self.prefs.follow_system_theme && self.prefs.theme_id != ordinary.theme_id {
                self.overrides
                    .fields
                    .insert("follow_system_theme".into(), Value::Bool(false));
                self.overrides
                    .fields
                    .insert("dark_mode".into(), old.fields["dark_mode"].clone());
            }
            let check = self.overrides.resolve(ordinary, self.session.clone())?;
            let resolved = Snapshot::read(&check)?;
            ensure!(
                resolved == old && check.state.session == self.session,
                "旧工作区迁移校验失败"
            );
            self.legacy = false;
        } else if let Some(old) = self.baseline.clone() {
            let current = Snapshot::read(&self.prefs)?;
            current.record_changes(&old, &mut self.overrides);
            // 旧版可能在尚未挂接母版时就写入了工作区会话。只保护确实有文件
            // 的旧对象；空白新工作区绝不因 factory 的 keep_open_files=true 固定覆盖。
            if self.legacy_template
                && self.prefs.keep_open_files
                && !self.session.last_session.files.is_empty()
                && !ordinary.keep_open_files
            {
                self.overrides
                    .fields
                    .insert("keep_open_files".into(), Value::Bool(true));
            }
        }
        Ok(())
    }
    fn refresh(&mut self, ordinary: &WindowPrefs) -> Result<()> {
        let mut view = self.overrides.resolve(ordinary, self.session.clone())?;
        view.state.id.clone_from(&self.id);
        view.state.overrides.clone_from(&self.overrides);
        view.state.baseline = Some(Arc::new(Snapshot::read(&view)?));
        self.prefs = view;
        Ok(())
    }
    pub(super) fn prepare_export(&mut self) -> Result<()> {
        self.capture(&WindowPrefs::default())?;
        self.prefs.normalize();
        Ok(())
    }
    pub(super) fn prepare_import(&mut self) -> Result<()> {
        if !self.legacy {
            // 单独打开文件时尚不知道目标母版，不得因临时默认值清空文件自带会话。
            let parent = WindowPrefs {
                keep_open_files: !self.session.last_session.files.is_empty(),
                ..Default::default()
            };
            self.refresh(&parent)?;
        }
        self.invalidate();
        Ok(())
    }
}

impl Serialize for AppConfig {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut config = self.clone();
        config.normalize().map_err(S::Error::custom)?;
        Self::serialize(&config, s)
    }
}
impl<'de> Deserialize<'de> for AppConfig {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut config = Self::deserialize(d)?;
        config.normalize().map_err(D::Error::custom)?;
        Ok(config)
    }
}

impl AppConfig {
    /// 旧宿主直接修改公开字段后调用；显式写入接口自动同步。读帧不做序列化或克隆。
    pub fn normalize(&mut self) -> Result<()> {
        ensure!(self.workspace_schema <= 2, "不支持的工作区版本");
        // 备份和手工编辑的 TOML 也经过这里；同一路径只保留最近的一条。
        let mut keys = BTreeSet::new();
        self.picture_zoom_modes.retain_mut(|m| {
            m.manual.retain(|slot, z| slot.valid(*z));
            keys.len() < ZOOM_MEMORY_LIMIT
                && (m.mode.is_some() || !m.manual.is_empty())
                && !m.path.as_os_str().is_empty()
                && keys.insert(m.path.clone())
        });
        if self.last_window_bounds.is_some_and(|b| {
            ![b.x, b.y, b.width, b.height]
                .into_iter()
                .all(f32::is_finite)
                || b.width <= 0.
                || b.height <= 0.
        }) {
            self.last_window_bounds = None;
        }
        self.validate_papers()?;
        let mut families = BTreeSet::new();
        for family in &self.custom_themes {
            ensure!(
                family.valid() && families.insert(&family.id),
                "自定义主题无效或 ID 重复"
            );
        }
        if self.ordinary.dark_mode.is_none() {
            self.ordinary.dark_mode = original_dark(&self.ordinary.theme_id);
        }
        self.ordinary.normalize();
        let mut ids = BTreeSet::new();
        for w in &mut self.workspaces {
            w.capture(&self.ordinary)?;
            if !ids.insert(w.id.clone()) {
                // 兼容旧宿主直接 push 同一个导入文件的副本；多次保存不能反复生成 ID。
                let original = w.id.clone();
                let mut n = 2;
                loop {
                    let id = format!("{original}-copy-{n}");
                    if ids.insert(id.clone()) {
                        w.id = id;
                        break;
                    }
                    n += 1;
                }
            }
            w.refresh(&self.ordinary)?;
        }
        self.workspace_schema = 2;
        Ok(())
    }
    pub fn add_workspace(
        &mut self,
        name: impl Into<String>,
        paths: Vec<PathBuf>,
    ) -> &mut Workspace {
        self.workspaces
            .push(Workspace::new(name, paths, &self.ordinary));
        self.workspaces.last_mut().unwrap()
    }
    /// v1 以目标母版差分，v2 保留显式覆盖（即便恰好与母版相同）；重复导入分配新 ID。
    pub fn import_workspace(&mut self, path: &Path) -> Result<&mut Workspace> {
        let mut w = Workspace::load(path)?;
        w.capture(&self.ordinary)?;
        w.refresh(&self.ordinary)?;
        if self.workspaces.iter().any(|x| x.id == w.id) {
            w.id = new_id();
        }
        let name = w.name.clone();
        let mut index = 2;
        while self.workspaces.iter().any(|x| x.name == w.name) {
            let suffix = format!(" ({index})");
            w.name = name.chars().take(40 - suffix.len()).collect::<String>() + &suffix;
            index += 1;
        }
        self.workspaces.push(w);
        Ok(self.workspaces.last_mut().unwrap())
    }
    fn variant(&self, scope: Option<&str>) -> Option<&Workspace> {
        let name = scope?;
        self.workspaces.iter().find(|w| w.name == name)
    }
    pub fn is_overridden(&self, scope: Option<&str>, field: &str) -> bool {
        self.variant(scope).is_some_and(|w| {
            w.effective(&self.ordinary)
                .state
                .overrides
                .fields
                .contains_key(field)
        })
    }
    pub fn override_count(&self, scope: Option<&str>, section: &str) -> usize {
        let Some(w) = self.variant(scope) else {
            return 0;
        };
        let patch = &w.effective(&self.ordinary).state.overrides;
        patch
            .fields
            .keys()
            .filter(|k| in_section(k, section))
            .count()
            + if matches!(section, "" | "workbench") {
                patch.workbench.len()
            } else {
                0
            }
    }
    fn edit_patch(&mut self, scope: Option<&str>, f: impl FnOnce(&mut WindowPatch)) -> Result<()> {
        let Some(name) = scope else {
            bail!("普通窗口没有工作区覆盖")
        };
        let w = self
            .workspaces
            .iter_mut()
            .find(|w| w.name == name)
            .context("工作区不存在")?;
        w.capture(&self.ordinary)?;
        let mut patch = w.overrides.clone();
        f(&mut patch);
        let mut view = patch.resolve(&self.ordinary, w.session.clone())?;
        view.state.id.clone_from(&w.id);
        view.state.overrides = patch;
        view.state.baseline = Some(Arc::new(Snapshot::read(&view)?));
        w.prefs = view;
        Ok(())
    }
    /// 显式设置即固定，哪怕与普通窗口当前值相同。无效路径或类型不修改原值。
    pub fn set_leaf(
        &mut self,
        scope: Option<&str>,
        field: &str,
        value: impl Serialize,
    ) -> Result<()> {
        let value = serde_json::to_value(value)?;
        let mut values = preference_json(self.prefs(scope))?;
        assign(&mut values, field, value)?;
        let mut next: WindowPrefs = serde_json::from_value(values)?;
        next.state.clone_from(&self.prefs(scope).state);
        next.workbench.clone_from(&self.prefs(scope).workbench);
        next.normalize();
        if scope.is_none() {
            self.ordinary = next;
            return self.normalize();
        }
        let v = Snapshot::read(&next)?
            .fields
            .remove(field)
            .context("无效的窗口偏好字段")?;
        self.edit_patch(scope, |p| {
            p.fields.insert(field.into(), v);
        })
    }
    pub fn clear_override(&mut self, scope: Option<&str>, field: &str) -> Result<()> {
        self.edit_patch(scope, |p| {
            p.fields.remove(field);
        })
    }
    /// 不改变通用前缀恢复的契约，保留三个文档级叶子的继承/显式覆盖状态。
    pub fn reset_picture_only(&mut self, scope: Option<&str>) -> Result<()> {
        if scope.is_some() {
            return self.edit_patch(scope, |p| p.fields.retain(|k, _| !picture_only(k)));
        }
        let p = &mut self.ordinary.pictures;
        *p = PicturePrefs {
            default_zoom_mode: p.default_zoom_mode,
            zoom_mode_scope: p.zoom_mode_scope,
            remember_file_zoom: p.remember_file_zoom,
            ..Default::default()
        };
        self.normalize()
    }
    pub fn revert_section(&mut self, scope: Option<&str>, section: &str) -> Result<()> {
        self.edit_patch(scope, |p| {
            p.fields.retain(|k, _| !in_section(k, section));
            if matches!(section, "workbench" | "") {
                p.workbench.revert_workbench();
            }
        })
    }
    pub fn revert_all_overrides(&mut self, scope: Option<&str>) -> Result<()> {
        self.edit_patch(scope, |p| *p = WindowPatch::default())
    }
    pub fn revert_workspace(&mut self, name: &str) -> Result<()> {
        self.revert_all_overrides(Some(name))
    }
    fn edit_layout(&mut self, scope: Option<&str>, f: impl FnOnce(&mut LayoutPatch)) -> Result<()> {
        if scope.is_none() {
            f(&mut self.ordinary.workbench);
            self.normalize()
        } else {
            self.edit_patch(scope, |p| f(&mut p.workbench))
        }
    }
    pub fn set_node_delta(
        &mut self,
        scope: Option<&str>,
        surface: Surface,
        id: &str,
        delta: NodeDelta,
    ) -> Result<()> {
        self.edit_layout(scope, |l| l.set_node_delta(surface, id, delta))
    }
    /// 编辑器可据此标出具体被固定的属性，不必对比整份解析后的布局。
    pub fn node_delta(
        &self,
        scope: Option<&str>,
        surface: Surface,
        id: &str,
    ) -> Option<&NodeDelta> {
        let layout = match scope {
            Some(_) => {
                &self
                    .variant(scope)?
                    .effective(&self.ordinary)
                    .state
                    .overrides
                    .workbench
            }
            None => &self.ordinary.workbench,
        };
        layout.surfaces.get(&surface)?.nodes.get(id)
    }
    pub fn resolve_surface(
        &self,
        scope: Option<&str>,
        surface: Surface,
    ) -> Vec<workbench::LayoutNode> {
        resolve_surface(
            &self.prefs(scope).workbench,
            &LayoutPatch::default(),
            surface,
        )
    }
    pub fn revert_node(&mut self, scope: Option<&str>, surface: Surface, id: &str) -> Result<()> {
        self.edit_layout(scope, |l| l.revert_node(surface, id))
    }
    pub fn revert_surface(&mut self, scope: Option<&str>, surface: Surface) -> Result<()> {
        self.edit_layout(scope, |l| l.revert_surface(surface))
    }
    pub fn revert_workbench(&mut self, scope: Option<&str>) -> Result<()> {
        self.edit_layout(scope, LayoutPatch::revert_workbench)
    }
}

fn in_section(key: &str, section: &str) -> bool {
    section.is_empty()
        || key == section
        || key
            .strip_prefix(section)
            .is_some_and(|s| s.starts_with('.'))
}
