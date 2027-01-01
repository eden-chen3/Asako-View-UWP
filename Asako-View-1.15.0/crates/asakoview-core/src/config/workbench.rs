//! 自定义菜单只存相对内置模板的差量，绝不保存一整排按钮的副本。ID 是命令契约，
//! 不是译文；同一 ID 在不同 surface 可分别调整。宿主最后按文档能力过滤。
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 看图和图集的工具栏共用这些持久化 ID。
/// 由模板提供默认位置，旧工作区仍只覆盖自己改过的节点。
pub mod picture_command {
    pub const FILMSTRIP: &str = "filmstrip";
    pub const SAMPLING: &str = "sampling";
    pub const FREE_ROTATE: &str = "free_rotate";
    pub const LAYERS: &str = "layers";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    WindowBar,
    HomeToolbar,
    PdfToolbar,
    TextToolbar,
    OfficeToolbar,
    PresentationToolbar,
    PictureToolbar,
    GalleryToolbar,
    EbookToolbar,
    EditorToolbar,
    BatchToolbar,
    ExtensionToolbar,
    HomeMenu,
    TabMenu,
    PdfMenu,
    PageMenu,
    TextMenu,
    OfficeMenu,
    PresentationMenu,
    PictureMenu,
    GalleryMenu,
    EbookMenu,
    TreeMenu,
    SelectionMenu,
    RecentMenu,
    FavoriteMenu,
    WorkspaceMenu,
    BatchMenu,
    ToolbarMenu,
    ExtensionMenu,
    EditorMenu,
}

impl Surface {
    pub fn is_toolbar(self) -> bool {
        use Surface::*;
        matches!(
            self,
            WindowBar
                | HomeToolbar
                | PdfToolbar
                | TextToolbar
                | OfficeToolbar
                | PresentationToolbar
                | PictureToolbar
                | GalleryToolbar
                | EbookToolbar
                | EditorToolbar
                | BatchToolbar
                | ExtensionToolbar
        )
    }
    pub fn is_window_bar(self) -> bool {
        self == Self::WindowBar
    }
}

pub const SURFACES: &[Surface] = {
    use Surface::*;
    &[
        WindowBar,
        HomeToolbar,
        PdfToolbar,
        TextToolbar,
        OfficeToolbar,
        PresentationToolbar,
        PictureToolbar,
        GalleryToolbar,
        EbookToolbar,
        EditorToolbar,
        BatchToolbar,
        ExtensionToolbar,
        HomeMenu,
        TabMenu,
        PdfMenu,
        PageMenu,
        TextMenu,
        OfficeMenu,
        PresentationMenu,
        PictureMenu,
        GalleryMenu,
        EbookMenu,
        TreeMenu,
        SelectionMenu,
        RecentMenu,
        FavoriteMenu,
        WorkspaceMenu,
        BatchMenu,
        ToolbarMenu,
        ExtensionMenu,
        EditorMenu,
    ]
};

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeDelta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    /// None 跟随母版，空串明确移回根层；非空值须为同栏的分组 ID。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// 同层按值升序；内置项间隔 1024，只改一个值即可插入两项之间。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collapsed: Option<bool>,
    /// 只有创建用户分组时需要 true，未知命令不会因导入配置而变成可执行项。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<bool>,
}
impl NodeDelta {
    fn overlay(&mut self, delta: &Self) {
        macro_rules! apply {
            ($($key:ident),*) => {$(if delta.$key.is_some() { self.$key.clone_from(&delta.$key); })*}
        }
        apply!(visible, parent, order, title, collapsed, group);
    }
    pub(super) fn changed(&self, old: &Self) -> Self {
        let mut delta = self.clone();
        macro_rules! diff {
            ($($key:ident),*) => {$(if self.$key == old.$key {delta.$key = None;})*}
        }
        diff!(visible, parent, order, title, collapsed, group);
        delta
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SurfacePatch {
    pub nodes: BTreeMap<String, NodeDelta>,
}
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct LayoutPatch {
    pub surfaces: BTreeMap<Surface, SurfacePatch>,
}
/// 普通窗口和变体使用同一套节点语义，第一层的基底是内置注册表。
pub type WorkbenchLayout = LayoutPatch;

// 仅消费旧文档命令，分组、作者标题和其他工作台的同名节点原封不动。
impl<'de> Deserialize<'de> for LayoutPatch {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut surfaces = BTreeMap::<Surface, SurfacePatch>::deserialize(d)?;
        use Surface::*;
        for (surface, patch) in &mut surfaces {
            if matches!(
                surface,
                PdfToolbar
                    | PdfMenu
                    | PageMenu
                    | OfficeToolbar
                    | OfficeMenu
                    | EbookToolbar
                    | EbookMenu
                    | PresentationToolbar
                    | PresentationMenu
            ) && patch
                .nodes
                .get("invert")
                .is_some_and(|n| n.group != Some(true))
                && let Some(node) = patch.nodes.remove("invert")
            {
                patch.nodes.entry("paper".into()).or_insert(node);
            }
        }
        Ok(Self { surfaces })
    }
}

impl LayoutPatch {
    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty()
    }
    pub fn len(&self) -> usize {
        self.surfaces.values().map(|s| s.nodes.len()).sum()
    }
    pub fn set_node_delta(&mut self, surface: Surface, id: &str, delta: NodeDelta) {
        if id.is_empty() || delta == NodeDelta::default() {
            return;
        }
        self.surfaces
            .entry(surface)
            .or_default()
            .nodes
            .entry(id.into())
            .or_default()
            .overlay(&delta);
    }
    pub fn revert_node(&mut self, surface: Surface, id: &str) {
        if let Some(s) = self.surfaces.get_mut(&surface) {
            s.nodes.remove(id);
            if s.nodes.is_empty() {
                self.revert_surface(surface);
            }
        }
    }
    pub fn revert_surface(&mut self, surface: Surface) {
        self.surfaces.remove(&surface);
    }
    pub fn revert_workbench(&mut self) {
        self.surfaces.clear();
    }
    pub(super) fn overlay(&mut self, patch: &Self) {
        for (&surface, s) in &patch.surfaces {
            for (id, d) in &s.nodes {
                self.set_node_delta(surface, id, d.clone());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutNode {
    pub id: String,
    pub visible: bool,
    pub parent: String,
    pub order: i64,
    /// 无自定义标题时由宿主按 ID 本地化，避免配置绑定语言。
    pub title: Option<String>,
    pub collapsed: bool,
    pub group: bool,
}

// 工具栏按阅读步骤排，右键从当前文件开始。! 表示仍注册在可选仓库，
// 但不在默认菜单中显示；先装模板再叠差量，旧版本无需回写整份配置。
const FILE: &str = "copy_path reveal rename_file";
const WINDOW: &str = "borderless immersive_fullscreen topmost lock_window split";
const FIT: &str = "fit_window fit_width";
const NAV: &str = "!prev !go !next !actual_size !zoom_out !zoom_in";
const IMAGE: &str = "rotate_left rotate_right flip_x flip_y image_info";
const READER: &str = "minimap view search paper theme borderless immersive_fullscreen";
// 文件和窗口操作由右键直出；仅在用户显式开启后进入工具栏。
const OPTIONAL_WINDOW: &str = "!copy_path !reveal !lock_window !topmost !split !sync !stack";
const PAGE_MENU: &str = "copy search view paper";
fn template(surface: Surface) -> (&'static [&'static str], &'static str) {
    use Surface::*;
    match surface {
        WindowBar => (
            &[
                "desk workspace vertical_tabs",
                "new_tab all_tabs favorites fold_extensions settings bars_toggle",
            ],
            "",
        ),
        HomeToolbar | HomeMenu => (
            &[
                "open open_directory new_draft recent favorites workspaces settings",
                WINDOW,
            ],
            "extensions about",
        ),
        PictureToolbar | GalleryToolbar => (
            &[
                "tree open",
                "sort reverse reload",
                "single double spread_order cover_page",
                "filmstrip layers slides free_rotate flip_x flip_y sampling ground confine image_info minimap",
                "copy batch edit theme borderless immersive_fullscreen",
                "!rotate_left !rotate_right !fit_window !fit_width !thumbnails",
                OPTIONAL_WINDOW,
                NAV,
            ],
            "external_edit",
        ),
        PictureMenu | GalleryMenu => (
            &[
                "copy",
                FILE,
                "rotate_left rotate_right flip_x flip_y",
                "image_info edit batch",
                WINDOW,
                "reading",
                NAV,
            ],
            "single double spread_order cover_page slides sort reverse ground confine reload minimap thumbnails fit_window fit_width external_edit",
        ),
        PdfToolbar => (
            &[
                "side tree open save_pdf pdf_edit mode select hand pen highlight underline note",
                "!single !double !spread_order !cover_page !gap",
                READER,
                OPTIONAL_WINDOW,
                NAV,
            ],
            "copy outline thumbnails rotate_right fit_window fit_width save_as export_text font_smaller font_larger",
        ),
        PdfMenu => (
            &[FILE, "pdf_edit", PAGE_MENU, WINDOW, "reading", NAV],
            "select hand pen highlight rotate_right thumbnails minimap open save_pdf save_as outline single double spread_order cover_page gap fit_window fit_width",
        ),
        PageMenu => (
            &[FILE, PAGE_MENU, WINDOW, "reading", NAV],
            "select hand pen highlight rotate_right thumbnails minimap open save_pdf save_as outline single double spread_order cover_page gap fit_window fit_width",
        ),
        TextToolbar => (
            &[
                "side tree open save_text syntax svg",
                "mode font_smaller font_larger",
                "search minimap paper theme borderless immersive_fullscreen",
                OPTIONAL_WINDOW,
            ],
            "undo redo wrap line_numbers copy cut paste select_all save_as encoding margin fit_width fit_window actual_size",
        ),
        TextMenu => (
            &[
                FILE,
                "copy cut paste select_all search paper save_text",
                WINDOW,
                "reading",
            ],
            "open undo redo wrap minimap mode syntax svg line_numbers font_smaller font_larger save_as encoding margin fit_width fit_window actual_size",
        ),
        OfficeToolbar | EbookToolbar => (
            &[
                "side tree open save_text save_pdf mode select hand pen font_smaller font_larger",
                "!single !double !spread_order !cover_page !gap",
                READER,
                OPTIONAL_WINDOW,
                NAV,
            ],
            "copy outline thumbnails rotate_right fit_window fit_width export_text",
        ),
        OfficeMenu | EbookMenu => (
            &[FILE, PAGE_MENU, "mode", WINDOW, "reading", NAV],
            "rotate_right thumbnails minimap save_text save_pdf export_text font_smaller font_larger outline select hand single double fit_window fit_width cover_page spread_order gap",
        ),
        PresentationToolbar => (
            &[
                "side tree open mode present select hand pen",
                READER,
                OPTIONAL_WINDOW,
                NAV,
                "!first !last",
            ],
            "copy thumbnails outline fit_window fit_width single double rotate_right export_text font_smaller font_larger",
        ),
        PresentationMenu => (
            &[
                FILE,
                PAGE_MENU,
                "present",
                WINDOW,
                "reading",
                NAV,
                "!first !last",
            ],
            "rotate_right thumbnails minimap select hand outline single double fit_window fit_width",
        ),
        EditorToolbar => (
            &[
                "save_as export undo redo crop draw",
                IMAGE,
                FIT,
                "!actual_size !zoom_out !zoom_in",
                "copy_path reveal",
                "borderless immersive_fullscreen split",
            ],
            "",
        ),
        EditorMenu => (
            &[
                "save_as export undo redo crop draw",
                IMAGE,
                FIT,
                "!actual_size !zoom_out !zoom_in",
                FILE,
                WINDOW,
            ],
            "",
        ),
        BatchToolbar => (
            &["add remove output run", "copy_path reveal", WINDOW],
            "clear",
        ),
        BatchMenu => (&["add remove output run", FILE, WINDOW], "clear"),
        ExtensionToolbar => (
            &["reload extensions settings", "copy_path reveal", WINDOW],
            "use_native fit_width fit_window actual_size",
        ),
        ExtensionMenu => (
            &["reload extensions settings", FILE, WINDOW],
            "use_native fit_width fit_window actual_size",
        ),
        TabMenu => (
            &[
                "new_tab group_tab tear merge close close_others",
                FILE,
                WINDOW,
            ],
            "close_right close_left",
        ),
        TreeMenu | RecentMenu | FavoriteMenu | WorkspaceMenu => (
            &["open open_separate open_directory", FILE, "favorite remove"],
            "set_root refresh",
        ),
        SelectionMenu => (
            &["copy cut paste highlight underline strike note find_selection web_search"],
            "select_all",
        ),
        ToolbarMenu => (&["customize toolbar hud", WINDOW], "settings"),
    }
}

/// 返回含隐藏项的平面节点列表，同层已排序；编辑器和渲染器共用此结果。
/// 失效父组或循环引用回到根层，避免导入工作区后菜单递归或丢失入口。
pub fn resolve_surface(
    ordinary: &WorkbenchLayout,
    patch: &LayoutPatch,
    surface: Surface,
) -> Vec<LayoutNode> {
    let (root, more) = template(surface);
    let mut nodes = BTreeMap::new();
    let mut insert = |id: &str, parent: &str, group: bool| {
        let visible = !id.starts_with('!');
        let id = id.trim_start_matches('!');
        let order = (nodes.len() as i64 + 1) * 1024;
        nodes.insert(
            id.to_owned(),
            LayoutNode {
                id: id.into(),
                visible,
                parent: parent.into(),
                order,
                title: None,
                collapsed: false,
                group,
            },
        );
    };
    if surface.is_window_bar() {
        // 两个固定容器之间是系统标签区；空区也保留，方便把节点移回去。
        for (side, ids) in ["left", "right"].into_iter().zip(root) {
            insert(side, "", true);
            for id in ids.split_ascii_whitespace() {
                insert(id, side, false);
            }
        }
    } else {
        for id in root.iter().flat_map(|s| s.split_ascii_whitespace()) {
            insert(id, "", false);
        }
        insert("more", "", true);
        for id in more.split_ascii_whitespace() {
            insert(id, "more", false);
        }
    }
    for layout in [ordinary, patch] {
        let Some(s) = layout.surfaces.get(&surface) else {
            continue;
        };
        for (id, d) in &s.nodes {
            if !surface.is_window_bar() && d.group == Some(true) && !id.is_empty() {
                nodes.entry(id.clone()).or_insert_with(|| LayoutNode {
                    id: id.clone(),
                    visible: true,
                    parent: String::new(),
                    order: i64::MAX,
                    title: None,
                    collapsed: false,
                    group: true,
                });
            }
            if let Some(n) = nodes.get_mut(id) {
                if surface.is_window_bar() && n.group {
                    continue;
                }
                n.visible = d.visible.unwrap_or(n.visible);
                n.order = d.order.unwrap_or(n.order);
                if let Some(p) = &d.parent
                    && (!surface.is_window_bar() || matches!(p.as_str(), "left" | "right"))
                {
                    n.parent.clone_from(p);
                }
                if d.title.is_some() {
                    n.title.clone_from(&d.title);
                }
                n.collapsed = d.collapsed.unwrap_or(n.collapsed);
            }
        }
    }
    // 老预设可把输出项挂在“更多”下；保留用户标题和可见性，但固定在编辑栏起点。
    if surface == Surface::EditorToolbar {
        for id in ["save_as", "export"] {
            let output = nodes.get_mut(id).unwrap();
            output.parent.clear();
        }
    }
    let mut valid = BTreeSet::new();
    valid.insert(String::new());
    for id in nodes.keys().cloned().collect::<Vec<_>>() {
        let mut chain = BTreeSet::new();
        let mut current = &id;
        while !valid.contains(current) {
            chain.insert(current.clone());
            let parent = &nodes[current].parent;
            if parent.is_empty() {
                break;
            }
            if chain.contains(parent) || !nodes.get(parent).is_some_and(|n| n.group) {
                let orphan = current.clone();
                nodes.get_mut(&orphan).unwrap().parent.clear();
                break;
            }
            current = parent;
        }
        valid.extend(chain);
    }
    let mut result: Vec<_> = nodes.into_values().collect();
    result.sort_by_key(|n| {
        let output =
            surface == Surface::EditorToolbar && matches!(n.id.as_str(), "save_as" | "export");
        (!output, n.order)
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_outputs_stay_direct_even_with_legacy_overflow() {
        let mut patch = LayoutPatch::default();
        patch.set_node_delta(
            Surface::EditorToolbar,
            "export",
            NodeDelta {
                parent: Some("more".into()),
                order: Some(i64::MAX),
                ..Default::default()
            },
        );
        let nodes = resolve_surface(&patch, &Default::default(), Surface::EditorToolbar);
        assert_eq!(nodes[0].id, "save_as");
        assert_eq!(nodes[1].id, "export");
        assert!(nodes[1].parent.is_empty());
    }

    #[test]
    fn picture_toolbar_includes_viewer_commands_in_both_surfaces() {
        for surface in [Surface::PictureToolbar, Surface::GalleryToolbar] {
            let nodes = resolve_surface(&LayoutPatch::default(), &LayoutPatch::default(), surface);
            let direct = nodes
                .iter()
                .filter(|n| n.visible && n.parent.is_empty() && !n.group)
                .map(|n| n.id.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            assert_eq!(
                direct,
                "tree open sort reverse reload single double spread_order cover_page filmstrip layers slides free_rotate flip_x flip_y sampling ground confine image_info minimap copy batch edit theme borderless immersive_fullscreen"
            );
        }
    }

    #[test]
    fn bottom_controls_are_opt_in_even_inside_more() {
        let mut ordinary = LayoutPatch::default();
        let mut workspace = LayoutPatch::default();
        for &surface in SURFACES {
            let items = resolve_surface(&ordinary, &workspace, surface);
            let (rows, more) = template(surface);
            let count = rows
                .iter()
                .map(|s| s.split_ascii_whitespace().count())
                .sum::<usize>();
            assert_eq!(
                items.len(),
                count
                    + 1
                    + usize::from(surface.is_window_bar())
                    + more.split_ascii_whitespace().count(),
                "{surface:?} 重复命令"
            );
            for item in items {
                if matches!(
                    item.id.as_str(),
                    "prev"
                        | "go"
                        | "next"
                        | "zoom_out"
                        | "zoom_in"
                        | "actual_size"
                        | "first"
                        | "last"
                ) {
                    if item.id == "actual_size"
                        && matches!(
                            surface,
                            Surface::TextMenu
                                | Surface::TextToolbar
                                | Surface::ExtensionMenu
                                | Surface::ExtensionToolbar
                        )
                    {
                        assert!(item.visible && item.parent == "more");
                    } else {
                        assert!(!item.visible, "{surface:?} {}", item.id);
                    }
                }
            }
        }
        let surface = Surface::PictureToolbar;
        let visible = |base: &LayoutPatch, delta: &LayoutPatch| {
            resolve_surface(base, delta, surface)
                .into_iter()
                .find(|n| n.id == "go")
                .unwrap()
                .visible
        };
        ordinary.set_node_delta(
            surface,
            "go",
            NodeDelta {
                visible: Some(true),
                ..Default::default()
            },
        );
        assert!(visible(&ordinary, &workspace));
        workspace.set_node_delta(
            surface,
            "go",
            NodeDelta {
                visible: Some(false),
                ..Default::default()
            },
        );
        assert!(!visible(&ordinary, &workspace));
        workspace.revert_surface(surface);
        assert!(visible(&ordinary, &workspace));
        ordinary.revert_surface(surface);
        assert!(!visible(&ordinary, &workspace));
    }
}
