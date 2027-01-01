//! 部分配置从旧版本升级时按字段补默认值；格式错误要反馈给用户，而不是覆盖原文件。
use crate::viewport::{ContinuousLayout, Rotation, ViewportState};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
mod paper;
pub use paper::*;
mod session;
mod variant;
#[cfg(test)]
mod variant_tests;
pub mod workbench;
pub use session::*;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
pub use variant::*;
pub use workbench::{
    LayoutPatch, NodeDelta, Surface, SurfacePatch, WorkbenchLayout, resolve_surface,
};

/// 每行的页数。开启首页独立时，双页模式会将第 1 页单独成行（封面），从第 2 页起两两配对。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageLayoutMode {
    #[default]
    Single,
    Double,
}

/// 只交换物理槽位；页码、搜索结果和标注仍使用原书顺序。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpreadOrder {
    #[default]
    LeftToRight,
    RightToLeft,
}

/// 传统切页限制在一行内平移；连续模式使用整本书的行程。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollMode {
    #[default]
    Continuous,
    Paged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EbookEngine {
    /// 流式书优先原生；已有分页批注的书保留固定版面。
    #[default]
    Auto,
    /// 只用内置流式阅读器，不依赖外部组件。
    Native,
    /// 优先 Calibre 固定版面，支持手绘和高亮标注。
    Calibre,
}

use self::yes as default_true;
fn yes() -> bool {
    true
}

/// 两条工具栏分别记录策略，而非把一次 F11 临时隐藏存成下次启动的状态。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarPolicy {
    #[default]
    Default,
    Hidden,
    Shown,
}
impl BarPolicy {
    pub fn visible(self, immersive: bool) -> bool {
        match self {
            Self::Default => !immersive,
            Self::Hidden => false,
            Self::Shown => true,
        }
    }
    /// 右键切换第二次即恢复跟随 F11，固定显示/隐藏可在设置中独立选择。
    pub fn toggle(self, immersive: bool) -> Self {
        if self.visible(immersive) == immersive {
            Self::Default
        } else if immersive {
            Self::Shown
        } else {
            Self::Hidden
        }
    }
}

/// 仅记录用户亲自调整过的本地文件。看图没有 PDF 页码、缩放书签，单独按路径合并。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpreadBookmark {
    pub path: PathBuf,
    pub mode: PageLayoutMode,
    pub order: SpreadOrder,
    pub cover: bool,
}

/// 与 recent_files 分开保存，旧版仅含路径的历史记录仍能直接打开。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub path: PathBuf,
    /// 与后端一致，从零计数；只在 HUD 和欢迎页显示时加一。
    pub page: usize,
    /// 捕获时的总页数。旧记录为 0；主页不为补齐进度去后台打开整座书架。
    #[serde(default)]
    pub page_count: usize,
    pub zoom: f64,
    #[serde(default)]
    pub rotation: Rotation,
    /// 已旋转、已缩放的逻辑像素；允许负数（页边留白、同屏多页）。
    /// 旧书签缺少两项时，沿用原来的居中跳页。
    #[serde(default)]
    pub page_offset_x: Option<f64>,
    #[serde(default)]
    pub page_offset_y: Option<f64>,
}
impl Bookmark {
    pub fn capture(
        path: &Path,
        page: usize,
        layout: &ContinuousLayout,
        view: &ViewportState,
    ) -> Self {
        let zoom = view.zoom();
        let rect = layout.page_rect(page, zoom);
        Self {
            path: path.to_owned(),
            page,
            page_count: layout.len(),
            zoom,
            rotation: layout.rotation(page),
            page_offset_x: Some(view.scroll_x - rect.x),
            page_offset_y: Some(view.scroll_y - rect.y),
        }
    }
    /// 先恢复版面，再定位。页间距或前面各页的尺寸可能变化，不能直接存全书绝对坐标。
    pub fn restore(&self, layout: &mut ContinuousLayout, view: &mut ViewportState) -> bool {
        if layout.len() > 0 && self.rotation != layout.rotation(0) {
            layout.rotate_all(self.rotation);
        }
        view.zoom_at(layout, (0., 0.), self.zoom);
        if let (Some(x), Some(y)) = (self.page_offset_x, self.page_offset_y)
            && x.is_finite()
            && y.is_finite()
            && self.page < layout.len()
        {
            let rect = layout.page_rect(self.page, view.zoom());
            view.scroll_x = rect.x + x;
            view.scroll_y = rect.y + y;
            return true;
        }
        false
    }
}

/// 文件夹内以修改时间从早到晚为默认顺序；并列项按自然文件名决胜。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureSort {
    #[default]
    Modified,
    Name,
    Size,
    Type,
}

/// 棋盘格用于辨认透明像素；只改变画布，不参与图片合成和导出。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum PictureGround {
    White,
    Black,
    Theme,
    #[default]
    Transparent,
    DarkTransparent,
    Paper(PaperId),
}

/// 只保存离散的文档缩放模式。为兼容已有 TOML 和插件沿用 Picture 命名。滚轮倍率和拖动中心属于临时相机状态，不写入配置。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureZoomMode {
    #[default]
    FitWindow,
    FitWidth,
    ActualSize,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureZoomScope {
    #[default]
    Global,
    /// 历史 TOML 名 per_image，同时适用于书籍、文本、表格和文件型扩展。
    PerImage,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureZoomMemory {
    /// 使用宿主与 F2 重命名共用的规范路径键，不保存文件句柄或图片内容。
    #[serde(default)]
    pub path: PathBuf,
    #[serde(default)]
    pub mode: Option<PictureZoomMode>,
    // 手动倍率与模式独立。没有 mode 的记录继续跟随默认值，不能伪造一次“适窗”选择。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub manual: std::collections::BTreeMap<ZoomSlot, u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomSlot {
    Page,
    Reading,
    Source,
    Picture,
}

impl ZoomSlot {
    fn valid(self, z: u32) -> bool {
        match self {
            Self::Page => (1000..=640000).contains(&z),
            Self::Picture => (10..=640000).contains(&z),
            Self::Reading | Self::Source => (2500..=50000).contains(&z),
        }
    }
}

const ZOOM_MEMORY_LIMIT: usize = 512;
pub fn picture_only(key: &str) -> bool {
    key.starts_with("pictures.")
        && !matches!(
            key,
            "pictures.default_zoom_mode"
                | "pictures.zoom_mode_scope"
                | "pictures.remember_file_zoom"
        )
}

/// GPUI 逻辑像素。即使关闭时已最大化，矩形也始终是取消最大化后的普通窗口。
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedWindowBounds {
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

/// 普通看图窗口的拖动分工。右键始终保留菜单，避免设置后丢失入口。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowGrip {
    #[default]
    Middle,
    Left,
    Off,
}

/// 仅控制看图显示，不写进图片、不参与导出。自定义 ICC 在后台读取。
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorTarget {
    #[default]
    Original,
    Srgb,
    DisplayP3,
    AdobeRgb,
    Profile(PathBuf),
}

/// 图像显示采样，与文件解码、编辑导出分开。Auto 沿用宿主的原有缩放策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PictureSamplingMode {
    #[default]
    Auto,
    Nearest,
    Bilinear,
    CatmullRom,
    Mitchell,
    Lanczos3,
}

/// 双击实际大小时仅切换当前视图，不修改文档缩放策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoubleClickReturn {
    #[default]
    FitWindow,
    Previous,
    FitWidth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscapeAction {
    #[default]
    CloseTabOrWindow,
    CloseWindow,
}

/// 看图的按键和排版独立于书籍。四个键依次是前一张、后一张及它们的备用键。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PicturePrefs {
    #[serde(default)]
    /// 前三项是所有文档共用的策略，不属于“恢复看图默认值”。
    pub default_zoom_mode: PictureZoomMode,
    #[serde(default)]
    pub zoom_mode_scope: PictureZoomScope,
    #[serde(default = "yes")]
    pub remember_file_zoom: bool,
    /// 默认贴边；开启时由布局器在适应窗口/宽度时保留 8px。
    pub fit_margin: bool,
    #[serde(default)]
    pub double_click_return: DoubleClickReturn,
    #[serde(default = "yes")]
    pub show_boundary_hint: bool,
    pub ground: PictureGround,
    pub confined: bool,
    pub classic_bar: bool,
    /// 新看图会话和编辑器的初值；临时遮挡、手势唤起均不改变它们。
    pub classic_bar_folded: bool,
    pub filmstrip_open: bool,
    pub layers_open: bool,
    pub editor_sidebar_folded: bool,
    pub batch_sidebar_folded: bool,
    pub window_grip: WindowGrip,
    pub keep_rotation_zoom: bool,
    pub keep_file_zoom: bool,
    pub color_target: ColorTarget,
    pub pinned_bar: bool,
    pub sort: PictureSort,
    pub descending: bool,
    pub layout: PageLayoutMode,
    pub order: SpreadOrder,
    #[serde(default = "yes")]
    pub cover_page: bool,
    pub minimap: bool,
    /// 进度条悬停时显示缩略图，不影响胶片条是否展开。
    #[serde(default = "yes")]
    pub hover_thumbnail: bool,
    #[serde(default = "PictureSamplingMode::default")]
    pub sampling: PictureSamplingMode,
    /// 仅在用户明确授权后可联网获取地图和地名；旧配置一律从关闭开始。
    #[serde(default = "bool::default")]
    pub map_online_enabled: bool,
    pub keys: [String; 4],
    pub wheel: String,
    pub zoom_wheel: String,
}
impl Default for PicturePrefs {
    fn default() -> Self {
        Self {
            default_zoom_mode: PictureZoomMode::default(),
            remember_file_zoom: true,
            zoom_mode_scope: PictureZoomScope::default(),
            fit_margin: false,
            double_click_return: DoubleClickReturn::default(),
            show_boundary_hint: true,
            ground: PictureGround::default(),
            confined: false,
            classic_bar: true,
            classic_bar_folded: false,
            filmstrip_open: false,
            layers_open: false,
            editor_sidebar_folded: false,
            batch_sidebar_folded: false,
            window_grip: WindowGrip::default(),
            keep_rotation_zoom: true,
            keep_file_zoom: false,
            color_target: ColorTarget::default(),
            pinned_bar: false,
            sort: PictureSort::Modified,
            descending: false,
            layout: PageLayoutMode::Single,
            order: SpreadOrder::LeftToRight,
            cover_page: true,
            minimap: true,
            hover_thumbnail: true,
            sampling: PictureSamplingMode::Auto,
            map_online_enabled: false,
            keys: ["left", "right", "up", "down"].map(String::from),
            wheel: "ctrl+wheel".into(),
            zoom_wheel: "wheel".into(),
        }
    }
}

/// 空字体名跟随应用默认字体，避免换电脑后强行依赖原机的字体。
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontConfig {
    pub ui_font: String,
    pub reading_font: String,
    pub heading_font: String,
    pub mono_font: String,
}

/// 保留 1.4 宿主的三字段构造形式。id、session、overrides 由 WorkspaceState
/// 提供，prefs 只是有效值视图；磁盘协议见 variant::WorkspaceData。
#[derive(Debug, Clone, PartialEq)]
pub struct Workspace {
    pub name: String,
    pub paths: Vec<PathBuf>,
    pub prefs: WindowPrefs,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FavoriteId {
    Builtin,
    User,
    #[default]
    Legacy,
}

// 旧版总把初始组放在第一位，之后只允许追加。仅迁移旧首组的默认名，
// 不在后续同名组、曾转为工作区的组或已显式标为 User 的组上猜测。
fn favorite_groups<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<FavoriteGroup>, D::Error> {
    let mut groups = Vec::<FavoriteGroup>::deserialize(d)?;
    for (i, group) in groups.iter_mut().enumerate() {
        if group.id == FavoriteId::Legacy {
            group.id = if i == 0 && !group.workspace && group.name == "我的收藏" {
                FavoriteId::Builtin
            } else {
                FavoriteId::User
            };
        }
    }
    Ok(groups)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FavoriteGroup {
    /// 只决定标题是否使用内置译文。用户重命名后永久改为 User，即使改回同名也不再翻译。
    #[serde(default)]
    pub id: FavoriteId,
    /// 旧收藏不会因升级自动接管外部打开请求。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub workspace: bool,
    pub name: String,
    pub paths: Vec<PathBuf>,
}

/// 程序路径是本机选择，不随工作区文件分发。清除程序时也一并撤回快捷键委托。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalImageEditor {
    pub executable: PathBuf,
    #[serde(default)]
    pub ctrl_e: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionBar {
    Always,
    Hidden,
    Hover,
    #[default]
    WhenAvailable,
}

/// 全部窗口共用，三个场景的最后一格分别记住各自的自定义色。
/// 使用 0xRRGGBB，黑白也是正常色值；笔触、填色和高亮的透明度仍由各工具决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrushColors {
    pub annotation_colors: [u32; 5],
    pub picture_colors: [u32; 8],
    pub pdf_colors: [u32; 8],
}
impl Default for BrushColors {
    fn default() -> Self {
        use crate::annotation::Color;
        let [amber, sage, sky, rose] = Color::PRESETS.map(Color::rgb);
        Self {
            annotation_colors: [amber, sage, sky, rose, 0x9263dc],
            picture_colors: [
                0xda4855, 0xf09b31, 0xd9bc38, 0x429571, 0x357fc1, 0x212533, 0xffffff, 0x9263dc,
            ],
            pdf_colors: [
                0x181818, 0xffffff, 0xeeeeee, 0xfff8e1, 0x165cd2, 0xd1303b, 0x1a8759, 0x9263dc,
            ],
        }
    }
}

/// 新用户、旧默认升级和缺失主题兜底使用同一家族；主题目录顺序不代表默认值。
pub const DEFAULT_THEME_ID: &str = "obsidian";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct AppConfig {
    /// 仅属于整份设置。字段缺席是旧配置（false），与新建配置的工厂值不同。
    #[serde(default)]
    pub obsidian_default_migrated: bool,
    /// 与托盘设置一样全局共享，不参与工作区覆盖或导出工作区。
    #[serde(default)]
    pub remember_window_bounds: bool,
    #[serde(default)]
    pub last_window_bounds: Option<SavedWindowBounds>,
    /// 按关窗时间而非后台写者拿到锁的顺序决定新旧；再次关闭在原位置也算新快照。
    #[serde(default)]
    pub last_window_bounds_at: i64,
    /// 最近访问在前。仅在按文件记忆模式读写，切回全局不丢弃个人记录。
    #[serde(default)]
    pub picture_zoom_modes: Vec<PictureZoomMemory>,
    pub brushes: BrushColors,
    /// 全部窗口共用命令键。只存用户改动的稳定命令 ID，空串表示解除绑定；
    /// 看图翻页的四个旧槽位仍在 PicturePrefs 中，保留各工作区的继承关系。
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shortcuts: std::collections::BTreeMap<String, String>,
    /// 家族目录全局共享；工作区只覆盖稳定 ID，继承者无须复制两份调色板。
    pub custom_themes: Vec<CustomTheme>,
    /// 全局只存用户创建的纸面，内置颜色不依赖配置文件。
    pub paper_presets: Vec<PaperPreset>,
    #[serde(default)]
    pub workspace_schema: u32,
    // 保留普通窗口原来的顶层 TOML 键，升级不改用户已经明确保存的偏好。
    #[serde(flatten)]
    pub ordinary: WindowPrefs,
    #[serde(deserialize_with = "favorite_groups")]
    pub favorites: Vec<FavoriteGroup>,
    pub workspaces: Vec<Workspace>,
    pub focused_workspace: Option<String>,
    pub route_workspaces: bool,
    pub external_image_editor: Option<ExternalImageEditor>,
    pub language: Language,
    pub check_updates: bool,
    /// 所有工作区共用插件目录，进入市场时的自动发现和更新检查也共用开关。
    #[serde(default = "yes")]
    pub market_auto_refresh: bool,
    pub update_source: UpdateSource,
    pub text_bookmarks: Vec<crate::TextBookmark>,
    pub minimize_to_tray: bool,
    pub close_to_tray: bool,
    pub autostart: bool,
    pub autostart_minimized: bool,
    pub cache_limit_mb: usize,
    pub recent_files: Vec<PathBuf>,
    pub bookmarks: Vec<Bookmark>,
    pub spread_bookmarks: Vec<SpreadBookmark>,
    pub disabled_plugins: Vec<String>,
    /// v2 需要显式启用。许可绑定清单版本与权限，不能靠覆盖清单静默新增本机能力。
    pub extension_grants: Vec<String>,
    /// 仅保存用户亲自选定的插件/视图，不改变原生首页的任何偏好。
    pub extension_home: Option<String>,
    /// 只有用户主动设置时，扩展才优先于 PDF/图片等内置格式或另一个同后缀扩展。
    pub extension_overrides: std::collections::BTreeMap<String, String>,
}

/// 只保存用户主动选择的面板，不依赖 UI 中按钮的排列或某个文件的可用项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarPanel {
    #[default]
    Outline,
    Thumbnails,
    Annotations,
    Files,
}

/// 文件树的逻辑像素标尺。磁盘和拖动共用；窄窗临时压缩由视图处理，不回写。
pub const TREE_WIDTH_DEFAULT: u16 = 268;
pub const TREE_WIDTH_MIN: u16 = 200;
pub const TREE_WIDTH_MAX: u16 = 480;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, remote = "Self")]
pub struct WindowPrefs {
    pub double_click_close: bool,
    pub escape_action: EscapeAction,
    #[serde(flatten)]
    pub state: WorkspaceState,
    pub tabs: TabPrefs,
    /// 仅文件树（含文件夹主页），其它阅读抽屉不参与此偏好。
    pub tree_width: u16,
    pub extension_bar: ExtensionBarPolicy,
    pub extension_bar_side: DockSide,
    #[serde(skip_serializing_if = "WorkbenchLayout::is_empty")]
    pub workbench: WorkbenchLayout,
    pub pictures: PicturePrefs,
    pub fonts: FontConfig,
    pub ui_font_scale: f32,
    pub content_font_size: f32,
    /// 按主题保存八类语法色，0 表示沿用主题，非零值为 RGB + 1（纯黑也是合法自选色）。
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub syntax_colors: std::collections::BTreeMap<String, [u32; 8]>,
    pub source_word_wrap: bool,
    pub reading_line_numbers: bool,
    #[serde(default)]
    pub ebook_engine: EbookEngine,
    /// Markdown 阅读时限制插图默认最大高度（避免大图占满整屏）；关闭后按原比例展示。
    #[serde(default = "yes")]
    pub markdown_limit_images: bool,
    /// 每侧占流式视口的百分比；实际排版还要保护最小正文宽度。
    #[serde(deserialize_with = "read_margin")]
    pub reading_margin_pct: u8,
    #[serde(default = "default_true")]
    pub fullscreen_bottom_bar_hover: bool,
    pub bars_collapsed: bool,
    pub open_in_new_window: bool,
    /// 只控制看图器里编辑当前图片的入口。资源管理器编辑与批量编辑总是另开窗口。
    pub edit_image_in_new_window: bool,
    pub show_recent_on_home: bool,
    pub keep_open_files: bool,
    pub restore_last_session: bool,
    pub restore_reading_position: bool,
    pub swap_wheel_zoom: bool,
    pub free_zoom_anchor: bool,
    pub minimap_rail: bool,
    #[serde(default)]
    pub show_scrollbar_outline_ticks: bool,
    pub show_selection_bar: bool,
    /// 仅控制翻页唤醒，不改变常显/隐藏策略与手动呼出。
    #[serde(default)]
    pub show_hud_on_page_change: bool,
    /// 仅普通窗共用锁定策略。两种电子书引擎共用一把锁，手动收起与锁定互相独立。
    #[serde(default)]
    pub pdf_hud_pinned: bool,
    #[serde(default)]
    pub ebook_hud_pinned: bool,
    /// 两个开关只管收起按钮，不改变栏的显示策略、展开入口和手动记忆。
    #[serde(default = "yes")]
    pub show_toolbar_collapse_button: bool,
    #[serde(default = "yes")]
    pub show_hud_collapse_button: bool,
    /// 仅用作新窗口/新标签的初值，已打开的分栏各自维护实时状态。
    pub markdown_format_folded: bool,
    pub toolbar_folded: bool,
    pub pdf_hud_folded: bool,
    pub ebook_hud_folded: bool,
    pub sidebar_open: bool,
    pub sidebar_panel: SidebarPanel,
    pub presentation_notes_open: bool,
    /// 页码组固定跟在左工具组后，不属于工作台命令树。
    #[serde(default = "yes")]
    pub show_toolbar_page_counter: bool,
    #[serde(default)]
    pub page_layout: PageLayoutMode,
    /// 双页模式下是否将首页（封面）单独作为第一行显示，使后续跨页左右对齐。
    #[serde(default = "yes")]
    pub double_cover_page: bool,
    #[serde(default)]
    pub spread_order: SpreadOrder,
    #[serde(default)]
    pub scroll_mode: ScrollMode,
    pub page_gap: f64,
    /// 只保存手动选择。系统变色时不改这里，关掉跟随后还能恢复原来的主题。
    pub theme_id: String,
    /// 兼容旧设置中的扩展回退点。仅借用家族 ID；历史开关不能覆盖当前策略。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_before_mod: Option<(String, bool)>,
    /// 全新配置用 Default 的 true；旧 TOML 缺少此字段时按 bool::default() 读取，
    /// 保留升级前普通窗口、各工作区分别选定的内置或扩展主题。
    #[serde(default)]
    pub follow_system_theme: bool,
    /// 新配置总是写入布尔值。仅旧版插件在尚未完成异步发现时为 None，
    /// 与显式浅色区分，避免启动时一次无关保存永久盖掉插件原本的深色。
    #[serde(default)]
    pub dark_mode: Option<bool>,
    #[serde(flatten, with = "paper::wire")]
    pub paper_preset: PaperChoice,
    /// 仅控制界面过渡；不改变纸面滚动、捏合的输入语义。
    pub reduce_motion: bool,
    pub window_shadow: bool,
    pub toolbar: BarPolicy,
    pub hud: BarPolicy,
}
fn read_margin<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    Ok(i64::deserialize(d)?.clamp(0, 35) as u8)
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            workspace_schema: 2,
            obsidian_default_migrated: true,
            remember_window_bounds: false,
            last_window_bounds: None,
            last_window_bounds_at: 0,
            picture_zoom_modes: vec![],
            brushes: BrushColors::default(),
            custom_themes: vec![],
            paper_presets: vec![],
            ordinary: WindowPrefs::default(),
            focused_workspace: None,
            check_updates: true,
            market_auto_refresh: true,
            route_workspaces: true,
            external_image_editor: None,
            language: Language::System,
            update_source: UpdateSource::Auto,
            text_bookmarks: vec![],
            minimize_to_tray: false,
            close_to_tray: false,
            autostart: false,
            autostart_minimized: false,
            workspaces: vec![],
            favorites: vec![FavoriteGroup {
                id: FavoriteId::Builtin,
                workspace: false,
                name: "我的收藏".into(),
                paths: vec![],
            }],
            cache_limit_mb: 256,
            recent_files: vec![],
            bookmarks: vec![],
            spread_bookmarks: vec![],
            disabled_plugins: vec![],
            extension_grants: vec![],
            extension_home: None,
            extension_overrides: Default::default(),
            shortcuts: Default::default(),
        }
    }
}

impl std::ops::Deref for AppConfig {
    type Target = WindowPrefs;
    fn deref(&self) -> &WindowPrefs {
        &self.ordinary
    }
}
impl std::ops::DerefMut for AppConfig {
    fn deref_mut(&mut self) -> &mut WindowPrefs {
        for w in &mut self.workspaces {
            w.invalidate();
        }
        &mut self.ordinary
    }
}

impl Default for WindowPrefs {
    fn default() -> Self {
        Self {
            escape_action: EscapeAction::default(),
            double_click_close: true,
            state: Default::default(),
            tabs: Default::default(),
            tree_width: TREE_WIDTH_DEFAULT,
            extension_bar: Default::default(),
            extension_bar_side: Default::default(),
            workbench: Default::default(),
            fonts: FontConfig::default(),
            pictures: Default::default(),
            ui_font_scale: 1.,
            content_font_size: 16.,
            syntax_colors: Default::default(),
            source_word_wrap: true,
            reading_line_numbers: false,
            ebook_engine: EbookEngine::Auto,
            markdown_limit_images: true,
            reading_margin_pct: 14,
            fullscreen_bottom_bar_hover: true,
            bars_collapsed: false,
            open_in_new_window: false,
            edit_image_in_new_window: false,
            show_recent_on_home: true,
            keep_open_files: false,
            restore_last_session: true,
            restore_reading_position: true,
            swap_wheel_zoom: false,
            free_zoom_anchor: false,
            minimap_rail: false,
            show_scrollbar_outline_ticks: false,
            show_selection_bar: true,
            show_hud_on_page_change: false,
            pdf_hud_pinned: false,
            ebook_hud_pinned: false,
            show_toolbar_collapse_button: true,
            show_hud_collapse_button: true,
            markdown_format_folded: false,
            toolbar_folded: false,
            pdf_hud_folded: false,
            ebook_hud_folded: false,
            sidebar_open: false,
            sidebar_panel: Default::default(),
            presentation_notes_open: false,
            show_toolbar_page_counter: true,
            page_layout: Default::default(),
            double_cover_page: true,
            spread_order: Default::default(),
            scroll_mode: Default::default(),
            // 旧配置以 0 表示无缝拼接（没有独立开关），不能把已存的 0 当作缺省值迁移。
            page_gap: 12.,
            theme_id: DEFAULT_THEME_ID.into(),
            theme_before_mod: None,
            follow_system_theme: true,
            dark_mode: Some(false),
            paper_preset: PaperChoice::Original,
            reduce_motion: false,
            window_shadow: true,
            toolbar: BarPolicy::Default,
            hud: BarPolicy::Default,
        }
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    System,
    ZhHans,
    ZhHant,
    En,
    Ja,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateSource {
    #[default]
    Auto,
    Mirror,
    GitHub,
}

#[derive(Serialize, Deserialize)]
struct WorkspaceFile {
    asakoview_workspace: u32,
    workspace: Workspace,
}
impl Workspace {
    pub fn save_as(&self, path: &Path) -> Result<()> {
        anyhow::ensure!(
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("asakoworkspace")),
            crate::FileIssue::WorkspaceExtension
        );
        let mut workspace = self.clone();
        workspace.prepare_export()?;
        workspace.prefs.resume_on_start = false;
        atomic_toml(
            &WorkspaceFile {
                asakoview_workspace: 2,
                workspace,
            },
            path,
        )
    }
    pub fn load(path: &Path) -> Result<Self> {
        anyhow::ensure!(
            fs::metadata(path)?.len() <= 8 * 1024 * 1024,
            crate::FileIssue::WorkspaceSize
        );
        let raw = fs::read(path)?;
        let text = std::str::from_utf8(&raw).context(crate::FileIssue::WorkspaceFormat)?;
        let mut file: WorkspaceFile =
            toml::from_str(text).context(crate::FileIssue::WorkspaceFormat)?;
        let g = &mut file.workspace;
        g.name = g.name.trim().to_owned();
        anyhow::ensure!(
            matches!(file.asakoview_workspace, 1 | 2)
                && g.is_legacy() == (file.asakoview_workspace == 1)
                && !g.name.is_empty()
                && g.name.chars().count() <= 40
                && !g.name.chars().any(char::is_control)
                && g.paths
                    .iter()
                    .chain(&g.prefs.last_session.files)
                    .all(|p| p.is_absolute()),
            crate::FileIssue::WorkspaceFormat
        );
        g.prepare_import()
            .context(crate::FileIssue::WorkspaceFormat)?;
        g.prefs.resume_on_start = false;
        Ok(file.workspace)
    }
}
impl WindowPrefs {
    pub fn workspace() -> Self {
        let mut prefs = Self {
            keep_open_files: true,
            ..Self::default()
        };
        prefs.resume_on_start = false;
        prefs.init_variant();
        prefs.mark_template();
        prefs
    }
    pub fn reset(&mut self, workspace: bool) {
        let mut defaults = if workspace {
            Self::workspace()
        } else {
            Self::default()
        };
        if defaults.keep_open_files {
            defaults.last_session = std::mem::take(&mut self.last_session);
            defaults.resume_on_start = self.resume_on_start;
            defaults.state.id.clone_from(&self.state.id);
        }
        *self = defaults;
    }
    pub fn store_session(&mut self, files: Vec<PathBuf>, active: usize) {
        self.store_snapshot(LastSession {
            files,
            active,
            ..Default::default()
        });
    }
    pub fn store_snapshot(&mut self, mut snapshot: LastSession) {
        self.last_session = if self.keep_open_files {
            snapshot.normalize();
            snapshot
        } else {
            LastSession::default()
        };
    }
    /// 显式传入的文档优先。路径有效性在后台逐份检查，不阻塞首帧。
    pub fn startup(&self, files: Vec<PathBuf>) -> LastSession {
        if files.is_empty() && self.keep_open_files && self.restore_last_session {
            return self.last_session.clone();
        }
        LastSession {
            active: files.len().saturating_sub(1),
            files,
            ..Default::default()
        }
    }
}
impl AppConfig {
    pub fn remember_bounds(&mut self, bounds: SavedWindowBounds) {
        if self.remember_window_bounds {
            self.last_window_bounds = Some(bounds);
            self.last_window_bounds_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as i64;
        }
    }

    pub fn picture_zoom(&self, key: &Path) -> Option<PictureZoomMode> {
        self.picture_zoom_modes
            .iter()
            .find(|m| m.path == key)
            .and_then(|m| m.mode)
    }

    /// 只在打开或切图时提升命中的记录；未指定模式的图片不占名额，也不冻结默认值。
    pub fn touch_picture_zoom(&mut self, key: &Path) -> bool {
        let Some(i) = self.picture_zoom_modes.iter().position(|m| m.path == key) else {
            return false;
        };
        self.picture_zoom_modes[..=i].rotate_right(1);
        i != 0
    }

    pub fn remember_picture_zoom(&mut self, path: PathBuf, mode: PictureZoomMode) {
        self.zoom_record(path).mode = Some(mode);
    }

    fn zoom_record(&mut self, path: PathBuf) -> &mut PictureZoomMemory {
        self.touch_picture_zoom(&path);
        if self
            .picture_zoom_modes
            .first()
            .is_none_or(|m| m.path != path)
        {
            self.picture_zoom_modes.insert(
                0,
                PictureZoomMemory {
                    path,
                    ..Default::default()
                },
            );
            self.picture_zoom_modes.truncate(ZOOM_MEMORY_LIMIT);
        }
        &mut self.picture_zoom_modes[0]
    }

    pub fn file_zoom(&self, key: &Path, slot: ZoomSlot) -> Option<f64> {
        let z = *self
            .picture_zoom_modes
            .iter()
            .find(|m| m.path == key)?
            .manual
            .get(&slot)?;
        slot.valid(z).then_some(z as f64 / 10000.)
    }
    pub fn set_file_zoom(&mut self, path: PathBuf, slot: ZoomSlot, z: Option<f64>) {
        if let Some(z) = z {
            let ticks = (z * 10000.).round() as u32;
            if slot.valid(ticks) {
                self.zoom_record(path).manual.insert(slot, ticks);
            }
        } else if let Some(m) = self.picture_zoom_modes.iter_mut().find(|m| m.path == path) {
            m.manual.remove(&slot);
            if m.mode.is_none() && m.manual.is_empty() {
                self.picture_zoom_modes.retain(|m| m.path != path);
            }
        }
    }

    /// 只重放本进程实际动过的字段。serde 表示与持久化字段一致，包括
    /// flatten 下的窗口偏好；新增偏好无需再维护一张手写合并清单。
    pub fn merge_save(&self, base: &Self, path: &Path) -> Result<()> {
        let _guard = crate::storage::lock_data(path.parent().unwrap_or(Path::new(".")))?;
        let disk = Self::load_locked(path)?;
        if self == base && path.try_exists()? {
            return Ok(());
        }
        if disk == *base {
            return self.save(path);
        }
        // 位置、尺寸与最大化标志属于同一次观察，不能把两个进程各改的轴拼起来。
        let local_bounds = (self.last_window_bounds, self.last_window_bounds_at);
        let use_local = local_bounds != (base.last_window_bounds, base.last_window_bounds_at)
            && self.last_window_bounds_at >= disk.last_window_bounds_at;
        let mut merged = serde_json::to_value(&disk)?;
        merge_settings(
            "",
            &serde_json::to_value(base)?,
            &serde_json::to_value(self)?,
            &mut merged,
        );
        let mut result: Self = serde_json::from_value(merged)?;
        // 外部进程删除后，本地旧窗口可能刚选中该 ID。只清理确定删除的引用，
        // 不能清除从独立工作区导入、尚未装入本机目录的引用。
        for old in &base.paper_presets {
            if result.paper(old.id).is_none() {
                result.clear_paper_references(old.id)?;
            }
        }
        (result.last_window_bounds, result.last_window_bounds_at) = if use_local {
            local_bounds
        } else {
            (disk.last_window_bounds, disk.last_window_bounds_at)
        };
        result.recent_files.truncate(100);
        result.save(path)
    }

    pub fn prefs(&self, name: Option<&str>) -> &WindowPrefs {
        name.and_then(|n| self.workspaces.iter().find(|g| g.name == n))
            .map(|g| g.effective(&self.ordinary))
            .unwrap_or(&self.ordinary)
    }
    pub fn prefs_mut(&mut self, name: Option<&str>) -> &mut WindowPrefs {
        if let Some(name) = name
            && let Some(i) = self.workspaces.iter().position(|w| w.name == name)
        {
            return self.workspaces[i].effective_mut(&self.ordinary);
        }
        std::ops::DerefMut::deref_mut(self)
    }
    /// 只在确需升级时取写锁；等待其他实例后重新读取，绝不拿过期快照覆盖新设置。
    pub fn load(path: &Path) -> Result<Self> {
        Self::read_settings(path, false)
    }
    /// 升级无法提交时供宿主只读展示；仍严格校验语法与版本，不能用它作为写线程的基线。
    pub fn read_only(path: &Path) -> Result<Self> {
        Ok(toml::from_str(&fs::read_to_string(path)?)?)
    }
    pub(crate) fn load_locked(path: &Path) -> Result<Self> {
        Self::read_settings(path, true)
    }
    fn read_settings(path: &Path, locked: bool) -> Result<Self> {
        let source = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        // remote 派生的原始读取保留旧版本号；正常 v2 启动只解析一次 TOML。
        let mut config = Self::deserialize(toml::de::Deserializer::parse(&source)?)
            .with_context(|| format!("无法解析 {}", path.display()))?;
        let upgrade_ws = config.workspace_schema < 2;
        let upgrade_theme = !config.obsidian_default_migrated;
        let upgrade = upgrade_ws || upgrade_theme;
        if upgrade && !locked {
            let _guard = crate::storage::lock_data(
                path.parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new(".")),
            )?;
            return Self::load_locked(path);
        }
        config.normalize()?;
        if upgrade {
            let mut table: toml::Table = toml::from_str(&source)?;
            // normalize 已按旧家族推断明暗，并把旧全量工作区转为差量。只改真实存在的叶子，
            // 否则会把继承写死；第二次解析也不能让曜石的原生深色覆盖宣纸推断出的浅色。
            if upgrade_theme {
                table.insert("obsidian_default_migrated".into(), true.into());
                config.obsidian_default_migrated = true;
                if config.ordinary.theme_id == "paper" {
                    config.ordinary.theme_id = DEFAULT_THEME_ID.into();
                    table.insert("theme_id".into(), DEFAULT_THEME_ID.into());
                    if let Some(dark) = config.ordinary.dark_mode {
                        table.insert("dark_mode".into(), dark.into());
                    }
                }
                for (i, w) in config.workspaces.iter_mut().enumerate() {
                    let fields = &mut w.overrides.fields;
                    if fields.get("theme_id").and_then(|v| v.as_str()) != Some("paper") {
                        continue;
                    }
                    fields.insert("theme_id".into(), DEFAULT_THEME_ID.into());
                    if !upgrade_ws {
                        let patch = table
                            .get_mut("workspaces")
                            .and_then(|v| v.get_mut(i))
                            .and_then(|v| v.get_mut("overrides"))
                            .and_then(|v| v.as_table_mut())
                            .context("工作区缺少主题覆盖")?;
                        patch.insert("theme_id".into(), DEFAULT_THEME_ID.into());
                        if let Some(dark) = fields.get("dark_mode").and_then(|v| v.as_bool()) {
                            patch.insert("dark_mode".into(), dark.into());
                        }
                    }
                }
                config.normalize()?;
            }
            if upgrade_ws {
                table.insert("workspace_schema".into(), 2.into());
                table.insert(
                    "workspaces".into(),
                    toml::Value::try_from(&config.workspaces)?,
                );
            }
            let check: Self = toml::from_str(&toml::to_string(&table)?)?;
            anyhow::ensure!(check == config, "配置升级回读校验失败");
            crate::storage::backup_settings(path, &source, upgrade_ws)?;
            atomic_toml(&table, path)?;
        }
        Ok(config)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        atomic_toml(self, path)
    }
}
/// 会话的 active 下标与文件列表必须成组替换。书签按路径，工作区和
/// 收藏夹分别按稳定 ID 和名称对齐；集合先应用本地删除，再保留外部新增项。
fn merge_settings(
    field: &str,
    base: &serde_json::Value,
    local: &serde_json::Value,
    disk: &mut serde_json::Value,
) {
    use serde_json::Value;
    if base == local {
        return;
    }
    if !matches!(
        field,
        "last_session" | "external_image_editor" | "color_target"
    ) && let Value::Object(l) = local
    {
        // 两个进程第一次改同一空分区时，base 没有这个对象。仍须递归到叶子。
        let empty = serde_json::Map::new();
        let b = base.as_object().unwrap_or(&empty);
        if !disk.is_object() {
            *disk = Value::Object(Default::default());
        }
        let d = disk.as_object_mut().unwrap();
        for key in b.keys().filter(|k| !l.contains_key(*k)) {
            if let Some(existing) = d.get_mut(key)
                && existing.is_object()
                && b[key].is_object()
                && *existing != b[key]
            {
                merge_settings(key, &b[key], &Value::Object(Default::default()), existing);
                if existing.as_object().is_some_and(|v| !v.is_empty()) {
                    continue;
                }
            }
            d.remove(key);
        }
        for (key, value) in l {
            let old = b.get(key).unwrap_or(&Value::Null);
            if value != old {
                // 颜色表按主题分区，每个语法角色是一片叶子。两个进程都第一次
                // 为同一主题选色时，缺省的 0 不能覆盖对方已填的非零值。
                if field == "syntax_colors"
                    && let Some(slots) = value.as_array()
                {
                    let empty = vec![Value::from(0); 8];
                    let before = old.as_array().unwrap_or(&empty);
                    let now = d.entry(key).or_insert_with(|| Value::Array(empty.clone()));
                    if let Some(colors) = now.as_array_mut() {
                        for (i, v) in slots.iter().enumerate() {
                            if *v != before[i] {
                                colors[i] = v.clone();
                            }
                        }
                        continue;
                    }
                }
                merge_settings(key, old, value, d.entry(key).or_insert(Value::Null));
            }
        }
        return;
    }
    if let (Value::Array(b), Value::Array(l), Value::Array(d)) = (base, local, &mut *disk) {
        if matches!(field, "recent_files" | "picture_zoom_modes") {
            // 只把本地这次前移的前缀放到最前，保留磁盘的相对新旧次序。
            // 否则在已满 100 条的列表末尾追加另一副本的新记录，会立即截掉新记录。
            let mut start = l.len();
            let mut old = b.len();
            while start > 0 {
                let Some(index) = b[..old].iter().rposition(|item| item == &l[start - 1]) else {
                    break;
                };
                old = index;
                start -= 1;
            }
            let mut recent = l[..start].to_vec();
            if field == "picture_zoom_modes" {
                // 路径只决定 LRU 顺序；同一文件按模式和视图槽做三方合并，
                // 不能用本地未改动的倍率覆盖另一窗口刚写入的值。
                recent.retain_mut(|item| {
                    let old = b.iter().find(|m| m["path"] == item["path"]);
                    let current = d.iter().find(|m| m["path"] == item["path"]);
                    if let Some(now) = current {
                        let mut merged = now.clone();
                        merge_settings("", old.unwrap_or(&Value::Null), item, &mut merged);
                        *item = merged;
                    } else if let Some(before) = old {
                        if before == item {
                            return false;
                        }
                        // 另一进程已删掉最后一槽。只补本次实际写入的槽，不复活旧倍率。
                        let mut merged = serde_json::json!({"path": item["path"]});
                        merge_settings("", before, item, &mut merged);
                        *item = merged;
                    }
                    true
                });
                // 本地清除了最后一槽，但另一进程可能新增了别的槽。
                for now in d.iter_mut() {
                    if let Some(old) = b.iter().find(|v| v["path"] == now["path"])
                        && !l.iter().any(|v| v["path"] == now["path"])
                        && now != old
                        && old["mode"].is_null()
                    {
                        let mut cleared = old.clone();
                        cleared.as_object_mut().unwrap().remove("manual");
                        merge_settings("", old, &cleared, now);
                    }
                }
                for item in d.drain(..) {
                    let same = |m: &Value| m["path"] == item["path"];
                    if !recent.iter().any(same) && (!b.contains(&item) || l.iter().any(same)) {
                        recent.push(item);
                    }
                }
                *d = recent;
                return;
            }
            recent.extend(
                d.drain(..)
                    .filter(|v| !l[..start].contains(v) && (!b.contains(v) || l.contains(v))),
            );
            *d = recent;
            return;
        }
        let key = match field {
            "bookmarks" | "text_bookmarks" | "spread_bookmarks" => Some("path"),
            "workspaces" | "custom_themes" | "paper_presets" => Some("id"),
            "favorites" => Some("name"),
            "keys" | "light" | "dark" | "annotation_colors" | "picture_colors" | "pdf_colors"
                if b.len() == l.len() && l.len() == d.len() =>
            {
                for (i, v) in l.iter().enumerate() {
                    merge_settings("", &b[i], v, &mut d[i]);
                }
                return;
            }
            "paths" | "disabled_plugins" | "extension_grants" => None,
            _ => {
                *d = l.clone();
                return;
            }
        };
        let same = |a: &Value, b: &Value| key.map_or(a == b, |k| a[k] == b[k]);
        let mut out = Vec::new();
        for item in l {
            let old = b.iter().find(|i| same(i, item));
            let mut now = d
                .iter()
                .find(|i| same(i, item))
                .cloned()
                .unwrap_or(Value::Null);
            if old.is_some()
                && now.is_null()
                && matches!(field, "workspaces" | "custom_themes" | "paper_presets")
            {
                continue;
            }
            if old != Some(item) {
                merge_settings("", old.unwrap_or(&Value::Null), item, &mut now);
            }
            if !now.is_null() {
                out.push(now);
            }
        }
        out.extend(
            d.drain(..)
                .filter(|i| !l.iter().chain(b).any(|x| same(i, x))),
        );
        *d = out;
        return;
    }
    disk.clone_from(local);
}

pub(crate) fn atomic_toml(value: &impl Serialize, path: &Path) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    // 同目录暂存后再替换，避免写到一半退出造成下次启动无法读取。
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(toml::to_string_pretty(value)?.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn brush_colors_preserve_legacy_ink_and_merge_per_slot() -> anyhow::Result<()> {
        use crate::annotation::Color;
        let base: AppConfig = toml::from_str("")?;
        let original = base.brushes;
        assert_eq!(
            original.annotation_colors[..4],
            Color::PRESETS.map(Color::rgb)
        );
        for named in Color::PRESETS {
            assert_eq!(Color::from_rgb(named.rgb()), named);
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        base.save(&path)?;
        let mut first = base.clone();
        first.brushes.picture_colors[0] = 0;
        first.brushes.annotation_colors[4] = 0x456abc;
        let ink = Color::from_rgb(first.brushes.annotation_colors[4]);
        first.merge_save(&base, &path)?;
        let mut other = base.clone();
        other.brushes.annotation_colors[0] = 0xffffff;
        other.brushes.pdf_colors[1] = 0x554433;
        other.merge_save(&base, &path)?;
        let mut saved = AppConfig::load(&path)?;
        assert_eq!(saved.brushes.picture_colors[0], 0);
        assert_eq!(saved.brushes.annotation_colors[0], 0xffffff);
        assert_eq!(saved.brushes.pdf_colors[1], 0x554433);
        assert_eq!(saved.brushes.annotation_colors[4], ink.rgb());
        saved.brushes = original;
        assert_ne!(saved.brushes.annotation_colors[4], ink.rgb());
        assert_eq!(ink.rgba().0, [0x45, 0x6a, 0xbc]);
        Ok(())
    }

    #[test]
    fn default_page_gap_preserves_explicit_seamless() -> anyhow::Result<()> {
        assert_eq!(WindowPrefs::default().page_gap, 12.);
        assert_eq!(WindowPrefs::workspace().page_gap, 12.);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        for (settings, gap) in [("", 12.), ("page_gap = 0.0", 0.), ("page_gap = 7.5", 7.5)] {
            std::fs::write(&path, settings)?;
            assert_eq!(AppConfig::load(&path)?.page_gap, gap);
        }
        Ok(())
    }

    #[test]
    fn system_theme_defaults_only_for_new_profiles() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        assert!(AppConfig::load(&path)?.follow_system_theme);
        assert_eq!(AppConfig::load(&path)?.theme_id, "obsidian");
        assert!(WindowPrefs::workspace().follow_system_theme);
        std::fs::write(
            &path,
            "theme_id='paper'\n[[workspaces]]\nname='W'\npaths=[]\n[workspaces.prefs]\ntheme_id='matcha-paper'",
        )?;
        let mut c = AppConfig::load(&path)?;
        assert_eq!(c.theme_id, DEFAULT_THEME_ID);
        assert_eq!(c.dark_mode, Some(false));
        assert!(!c.follow_system_theme);
        assert!(!c.prefs(Some("W")).follow_system_theme);
        c.follow_system_theme = true;
        c.save(&path)?;
        let restored = AppConfig::load(&path)?;
        assert!(restored.follow_system_theme);
        let other = restored.prefs(Some("W"));
        assert!(!other.follow_system_theme);
        assert_eq!(other.theme_id, "matcha-paper");
        Ok(())
    }

    #[test]
    fn workspace_export_roundtrip_keeps_only_one_profile() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut c = AppConfig::default();
        let mut g = Workspace {
            name: "读书".to_owned(),
            paths: vec![dir.path().join("a.pdf")],
            prefs: WindowPrefs::workspace(),
        };
        assert!(!c.keep_open_files && g.prefs.keep_open_files && c.double_click_close);
        g.prefs.store_session(g.paths.clone(), 0);
        g.prefs.theme_id = "night".into();
        g.prefs.resume_on_start = true;
        c.workspaces.push(g.clone());
        let file = dir.path().join("读书.asakoworkspace");
        g.save_as(&file)?;
        let stored = Workspace::load(&file)?;
        assert!(!stored.prefs.resume_on_start);
        g.prefs.resume_on_start = false;
        // 旧可变借用只改了视图；v2 成品还应记录同一项显式覆盖。
        g.overrides.fields.insert("theme_id".into(), "night".into());
        g.overrides
            .fields
            .insert("keep_open_files".into(), true.into());
        assert_eq!(stored, g);
        let text = fs::read_to_string(&file)?;
        assert!(!text.contains("favorites") && !text.contains("autostart"));
        fs::write(
            &file,
            text.replace("asakoview_workspace = 2", "asakoview_workspace = 3"),
        )?;
        assert!(Workspace::load(&file).is_err());
        c.content_font_size = 22.;
        c.prefs_mut(Some("读书")).reset(true);
        assert_eq!(c.content_font_size, 22.);
        assert_eq!(c.workspaces[0].prefs.theme_id, "obsidian");
        assert_eq!(c.workspaces[0].prefs.last_session.files, g.paths);
        c.ordinary.reset(false);
        assert!(!c.keep_open_files);
        assert!(c.workspaces[0].prefs.keep_open_files);
        Ok(())
    }
    #[test]
    fn old_settings_and_motion_roundtrip() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "dark_invert = true")?;
        let mut config = AppConfig::load(&path)?;
        assert!(config.paper_preset == PaperChoice::Preset(PaperId::Dark) && !config.reduce_motion);
        assert!(config.source_word_wrap && !config.bars_collapsed);
        assert_eq!((config.ui_font_scale, config.content_font_size), (1., 16.));
        assert!(!config.reading_line_numbers);
        assert_eq!(config.reading_margin_pct, 14);
        assert_eq!(
            toml::from_str::<AppConfig>("reading_margin_pct = 99")?.reading_margin_pct,
            35
        );
        assert_eq!(
            toml::from_str::<AppConfig>("reading_margin_pct = -1")?.reading_margin_pct,
            0
        );
        config.reading_line_numbers = true;
        config.reading_margin_pct = 8;
        assert_eq!(config.fonts, FontConfig::default());
        config.fonts.reading_font = "宋体".into();
        config.text_bookmarks.push(crate::TextBookmark {
            path: "笔记.md".into(),
            byte_offset: 42,
            scroll_ratio: 0.35,
            view_mode: crate::ViewMode::Source,
        });
        assert!(!config.show_hud_on_page_change);
        assert_eq!(config.page_layout, PageLayoutMode::Single);
        assert_eq!(config.spread_order, SpreadOrder::LeftToRight);
        assert_eq!(config.scroll_mode, ScrollMode::Continuous);
        config.show_hud_on_page_change = true;
        config.page_layout = PageLayoutMode::Double;
        config.spread_order = SpreadOrder::RightToLeft;
        config.scroll_mode = ScrollMode::Paged;
        config.reduce_motion = true;
        config.save(&path)?;
        assert_eq!(config, AppConfig::load(&path)?);
        Ok(())
    }

    use super::*;
    #[test]
    fn legacy_settings_and_restore_policy() -> Result<()> {
        let mut c: AppConfig = toml::from_str("[[bookmarks]]\npath='旧书.pdf'\npage=3\nzoom=2.25")?;
        assert!(
            c.show_recent_on_home
                && !c.keep_open_files
                && c.restore_last_session
                && c.restore_reading_position
        );
        assert!(
            !c.open_in_new_window
                && !c.autostart
                && !c.autostart_minimized
                && !c.minimize_to_tray
                && !c.close_to_tray
        );
        let b = &c.bookmarks[0];
        assert_eq!(b.page_count, 0);
        assert_eq!(
            (b.rotation, b.page_offset_x, b.page_offset_y),
            (Rotation::R0, None, None)
        );
        c.keep_open_files = true;
        let files = vec!["乙".into(), "甲".into(), "乙".into()];
        c.store_session(files.clone(), 1);
        assert_eq!(
            c.startup(vec![]),
            LastSession {
                files: files.clone(),
                active: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            c.startup(vec!["新".into()]).files,
            vec![PathBuf::from("新")]
        );
        c.restore_last_session = false;
        assert!(c.startup(vec![]).files.is_empty());
        assert_eq!(c.last_session.files, files);
        c.restore_last_session = true;
        c.keep_open_files = false;
        assert!(c.startup(vec![]).files.is_empty());
        c.store_session(files, 2);
        assert_eq!(c.last_session, LastSession::default());
        Ok(())
    }
    #[test]
    fn exact_logical_offsets_survive_rotation_and_gap_change() {
        use crate::PageMetrics;
        let pages = [
            PageMetrics {
                width: 612.,
                height: 800.,
            },
            PageMetrics {
                width: 590.,
                height: 680.,
            },
        ];
        for rotation in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
            let mut l = ContinuousLayout::new(&pages, 14.);
            l.rotate_all(rotation);
            let mut v = ViewportState::default();
            v.zoom_at(&l, (0., 0.), 5.375);
            v.scroll_x = -4.625;
            v.scroll_y = l.page_rect(1, v.zoom()).y + 811.125;
            let b = Bookmark::capture(Path::new("书"), 1, &l, &v);
            v.scroll_y += 0.125;
            assert_ne!(b, Bookmark::capture(Path::new("书"), 1, &l, &v));
            let mut layout = ContinuousLayout::new(&pages, 0.);
            let mut view = ViewportState::default();
            assert!(b.restore(&mut layout, &mut view));
            assert_eq!(layout.rotation(1), rotation);
            assert_eq!(view.scroll_y, v.scroll_y - 14.125);
            assert_eq!(b, Bookmark::capture(Path::new("书"), 1, &layout, &view));
            assert!(!b.restore(&mut ContinuousLayout::new(&pages[..1], 0.), &mut view));
        }
    }
    #[test]
    fn bar_policies_and_context_menu() {
        use BarPolicy::*;
        for immersive in [true, false] {
            assert_eq!(BarPolicy::Default.visible(immersive), !immersive);
            assert!(Shown.visible(immersive));
            assert!(!Hidden.visible(immersive));
            for mode in [BarPolicy::Default, Shown, Hidden] {
                assert_ne!(
                    mode.visible(immersive),
                    mode.toggle(immersive).visible(immersive)
                );
            }
            assert_eq!(
                BarPolicy::Default.toggle(immersive).toggle(immersive),
                BarPolicy::Default
            );
        }
    }
    #[test]
    fn defaults_and_disk_round_trip() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("配置/settings.toml");
        assert_eq!(AppConfig::load(&path)?, AppConfig::default());
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, "swap_wheel_zoom = true")?;
        let mut c = AppConfig::load(&path)?;
        assert_eq!(c.cache_limit_mb, 256);
        assert!(!c.free_zoom_anchor && !c.minimap_rail && c.show_selection_bar);
        c.free_zoom_anchor = true;
        c.minimap_rail = true;
        c.show_selection_bar = false;
        assert_eq!(c.toolbar, BarPolicy::Default);
        c.toolbar = BarPolicy::Hidden;
        c.hud = BarPolicy::Shown;
        c.recent_files.push("书架/戏剧.pdf".into());
        c.spread_bookmarks.push(SpreadBookmark {
            path: "书架/封面.png".into(),
            mode: PageLayoutMode::Double,
            order: SpreadOrder::RightToLeft,
            cover: true,
        });
        c.bookmarks.push(Bookmark {
            path: c.recent_files[0].clone(),
            page: 379,
            page_count: 521,
            zoom: 64.,
            rotation: Rotation::R270,
            page_offset_x: Some(-13.75),
            page_offset_y: Some(512.125),
        });
        c.minimize_to_tray = true;
        c.close_to_tray = true;
        c.autostart = true;
        c.autostart_minimized = true;
        c.open_in_new_window = true;
        c.show_recent_on_home = false;
        c.restore_reading_position = false;
        c.keep_open_files = true;
        c.ordinary.store_session(c.recent_files.clone(), 0);
        c.disabled_plugins.push("quote".into());
        c.save(&path)?;
        c.page_gap = 9.5;
        c.save(&path)?;
        assert_eq!(AppConfig::load(&path)?, c);
        fs::write(&path, "page_gap = ???")?;
        assert!(AppConfig::load(&path).is_err());
        Ok(())
    }
}

#[test]
fn market_refresh_defaults_on_and_preserves_opt_out() -> Result<()> {
    let mut old: AppConfig = serde_json::from_str(r#"{"check_updates":false}"#)?;
    assert!(old.market_auto_refresh && !old.check_updates);
    assert!(toml::from_str::<AppConfig>("")?.market_auto_refresh);
    old.market_auto_refresh = false;
    let saved: AppConfig = toml::from_str(&toml::to_string(&old)?)?;
    assert!(!saved.market_auto_refresh);
    assert!(
        !serde_json::from_value::<AppConfig>(serde_json::to_value(saved)?)?.market_auto_refresh
    );
    Ok(())
}

#[test]
fn stale_recent_list_preserves_newest_from_both_instances() -> Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("settings.toml");
    let base = AppConfig {
        recent_files: (0..100).map(|i| PathBuf::from(i.to_string())).collect(),
        ..Default::default()
    };
    base.save(&path)?;
    for file in ["A", "B"] {
        let mut config = base.clone();
        config.recent_files.insert(0, file.into());
        config.recent_files.truncate(100);
        config.favorites[0].paths.push(file.into());
        config.merge_save(&base, &path)?;
    }
    let saved = AppConfig::load(&path)?;
    assert_eq!(saved.recent_files.len(), 100);
    assert_eq!(
        saved.recent_files[..2],
        [PathBuf::from("B"), PathBuf::from("A")]
    );
    assert_eq!(saved.favorites[0].paths.len(), 2);
    Ok(())
}

#[test]
fn favorite_identity_survives_legacy_import_and_rename() -> Result<()> {
    let group = "[[favorites]]\nname='我的收藏'\npaths=['书.pdf']\n";
    let old: AppConfig = toml::from_str(group)?;
    assert_eq!(old.favorites[0].id, FavoriteId::Builtin);
    let mut edited: AppConfig =
        toml::from_str(&format!("[[favorites]]\nname='自选'\npaths=[]\n{group}"))?;
    assert!(edited.favorites.iter().all(|g| g.id == FavoriteId::User));
    edited.favorites.remove(0);
    let again: AppConfig = toml::from_str(&toml::to_string(&edited)?)?;
    assert_eq!(again.favorites, edited.favorites);
    assert_eq!(again.favorites[0].name, "我的收藏");
    Ok(())
}
