//! 通过宿主实际使用的读写边界验证母版、变体、会话和文件迁移。
use super::*;
use Surface::*;

#[test]
fn window_and_zoom_upgrade_without_pinning_old_workspaces() -> Result<()> {
    use PictureZoomMode::*;
    use PictureZoomScope::*;
    let mut c: AppConfig =
        toml::from_str("[[workspaces]]\nname='画册'\npaths=[]\n[workspaces.prefs]")?;
    let scope = Some("画册");
    assert!(!c.remember_window_bounds && c.last_window_bounds.is_none());
    assert!(c.picture_zoom_modes.is_empty());
    assert_eq!(c.pictures.default_zoom_mode, FitWindow);
    assert_eq!(c.pictures.zoom_mode_scope, Global);
    c.set_leaf(None, "pictures.default_zoom_mode", FitWidth)?;
    c.set_leaf(None, "pictures.zoom_mode_scope", PerImage)?;
    assert_eq!(c.prefs(scope).pictures.default_zoom_mode, FitWidth);
    assert_eq!(c.prefs(scope).pictures.zoom_mode_scope, PerImage);
    c.set_leaf(scope, "pictures.default_zoom_mode", ActualSize)?;
    c.set_leaf(scope, "pictures.zoom_mode_scope", Global)?;
    let mut saved: AppConfig = toml::from_str(&toml::to_string(&c)?)?;
    assert_eq!(saved.override_count(scope, "pictures"), 2);
    assert_eq!(saved.prefs(scope).pictures.default_zoom_mode, ActualSize);
    saved.clear_override(scope, "pictures.default_zoom_mode")?;
    assert_eq!(saved.prefs(scope).pictures.default_zoom_mode, FitWidth);
    assert_eq!(saved.prefs(scope).pictures.zoom_mode_scope, Global);
    saved.revert_section(scope, "pictures")?;
    assert_eq!(saved.prefs(scope).pictures.zoom_mode_scope, PerImage);
    assert_eq!(saved.override_count(scope, "pictures"), 0);
    Ok(())
}

#[test]
fn zoom_lru_and_concurrent_window_snapshots() -> Result<()> {
    use PictureZoomMode::*;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let mut base = AppConfig::default();
    let bounds = SavedWindowBounds {
        x: 20.,
        y: 16.,
        width: 920.,
        height: 640.,
        maximized: false,
    };
    base.remember_bounds(bounds);
    assert!(base.last_window_bounds.is_none());
    base.remember_window_bounds = true;
    base.remember_bounds(bounds);
    for i in 0..512 {
        base.remember_picture_zoom(format!("{i}.png").into(), FitWindow);
    }
    assert!(base.touch_picture_zoom(Path::new("0.png")));
    base.remember_picture_zoom("new.png".into(), FitWidth);
    assert_eq!(base.picture_zoom_modes.len(), 512);
    assert_eq!(base.picture_zoom(Path::new("1.png")), None);
    assert_eq!(base.picture_zoom(Path::new("0.png")), Some(FitWindow));
    base.save(&path)?;
    let mut late_writer = base.clone();
    let mut newer = base.clone();
    late_writer.remember_bounds(SavedWindowBounds { x: -980., ..bounds });
    newer.remember_bounds(SavedWindowBounds {
        y: 80.,
        maximized: true,
        ..bounds
    });
    newer.last_window_bounds_at = late_writer.last_window_bounds_at + 1;
    newer.remember_picture_zoom("2.png".into(), ActualSize);
    newer.remember_picture_zoom("a.png".into(), ActualSize);
    late_writer.touch_picture_zoom(Path::new("2.png"));
    late_writer.remember_picture_zoom("b.png".into(), FitWidth);
    newer.merge_save(&base, &path)?;
    late_writer.merge_save(&base, &path)?;
    let saved = AppConfig::load(&path)?;
    assert_eq!(saved.last_window_bounds, newer.last_window_bounds);
    assert_eq!(saved.picture_zoom_modes.len(), 512);
    for (key, mode) in [
        ("a.png", ActualSize),
        ("b.png", FitWidth),
        ("2.png", ActualSize),
    ] {
        assert_eq!(saved.picture_zoom(Path::new(key)), Some(mode));
    }
    Ok(())
}

#[test]
fn picture_options_upgrade_and_inherit_independently() -> Result<()> {
    use PictureSamplingMode::*;
    let old: PicturePrefs = toml::from_str("minimap = false")?;
    assert!(!old.minimap && old.hover_thumbnail && !old.map_online_enabled);
    assert_eq!(old.sampling, Auto);
    let mut c = AppConfig::default();
    c.add_workspace("照片", vec![]);
    let scope = Some("照片");
    c.set_leaf(None, "pictures.hover_thumbnail", false)?;
    c.set_leaf(None, "pictures.sampling", CatmullRom)?;
    c.set_leaf(scope, "pictures.map_online_enabled", true)?;
    c.set_leaf(scope, "pictures.sampling", Nearest)?;
    let mut saved: AppConfig = toml::from_str(&toml::to_string(&c)?)?;
    saved.normalize()?;
    let p = &saved.prefs(scope).pictures;
    assert!(!p.hover_thumbnail && p.map_online_enabled);
    assert!(!saved.pictures.map_online_enabled);
    assert_eq!(p.sampling, Nearest);
    assert_eq!(saved.override_count(scope, "pictures"), 2);
    saved.revert_section(scope, "pictures")?;
    assert_eq!(saved.prefs(scope).pictures.sampling, CatmullRom);
    assert!(!saved.prefs(scope).pictures.map_online_enabled);
    Ok(())
}

#[test]
fn ebook_engine_inherits_and_roundtrips() -> Result<()> {
    use EbookEngine::*;
    let mut c: AppConfig = toml::from_str("")?;
    assert_eq!(c.ebook_engine, Auto);
    c.add_workspace("Books", vec![]);
    let scope = Some("Books");
    c.set_leaf(None, "ebook_engine", Native)?;
    assert_eq!(c.prefs(scope).ebook_engine, Native);
    c.set_leaf(scope, "ebook_engine", Calibre)?;
    let serialized = toml::to_string(&c)?;
    assert!(serialized.contains("native") && serialized.contains("calibre"));
    let mut c: AppConfig = toml::from_str(&serialized)?;
    c.normalize()?;
    assert!(c.is_overridden(scope, "ebook_engine"));
    assert_eq!(c.prefs(scope).ebook_engine, Calibre);
    c.clear_override(scope, "ebook_engine")?;
    assert_eq!(c.prefs(scope).ebook_engine, Native);
    c.set_leaf(None, "ebook_engine", Auto)?;
    assert_eq!(c.prefs(scope).ebook_engine, Auto);
    assert!(!c.is_overridden(scope, "ebook_engine"));
    Ok(())
}

#[test]
fn legacy_borrows_materialize_once_and_capture_only_edits() -> Result<()> {
    let mut c = AppConfig::default();
    c.prefs_mut(None).theme_id = "sepia".into();
    c.workspaces.push(Workspace {
        name: "old".into(),
        paths: vec![],
        prefs: WindowPrefs::workspace(),
    });
    let a = Some("old");
    assert_eq!(c.prefs(a).theme_id, "sepia");
    assert!(!c.prefs(a).keep_open_files);
    assert!(std::ptr::eq(c.prefs(a), c.prefs(a)));
    c.prefs_mut(a).tabs.pinned = false;
    assert!(c.is_overridden(a, "tabs.pinned"));
    c.prefs_mut(None).tabs.axis = TabAxis::Vertical;
    assert!(!c.prefs(a).tabs.pinned);
    assert_eq!(c.prefs(a).tabs.axis, TabAxis::Vertical);
    c.normalize()?;
    assert_eq!(c.override_count(a, ""), 1);
    Ok(())
}

#[test]
fn leaf_isolation_and_explicit_same_value() -> Result<()> {
    let mut c = AppConfig::default();
    c.set_leaf(None, "keep_open_files", true)?;
    c.store_session(vec!["main".into()], 0);
    c.add_workspace("A", vec![]);
    c.add_workspace("B", vec![]);
    let a = Some("A");
    assert!(c.workspaces[0].overrides.is_empty());
    assert!(c.prefs(a).last_session.files.is_empty());
    assert!(!c.prefs(a).resume_on_start);
    assert_eq!(
        c.prefs(a).tabs,
        TabPrefs {
            axis: TabAxis::Horizontal,
            pinned: true,
            width: 240,
            hover_expand: true
        }
    );
    assert_eq!(c.extension_bar_side, DockSide::Right);
    assert!(!c.pictures.fit_margin);
    assert!(c.markdown_limit_images);
    c.set_leaf(a, "markdown_limit_images", false)?;
    assert!(!c.prefs(a).markdown_limit_images && c.prefs(Some("B")).markdown_limit_images);
    c.clear_override(a, "markdown_limit_images")?;
    assert!(c.prefs(a).markdown_limit_images);
    c.prefs_mut(a).store_session(vec!["A".into()], 0);
    c.set_leaf(a, "pictures.fit_margin", false)?;
    c.set_leaf(None, "pictures.fit_margin", true)?;
    c.set_leaf(None, "pictures.minimap", false)?;
    assert!(c.prefs(Some("B")).pictures.fit_margin);
    assert!(!c.prefs(a).pictures.fit_margin && !c.prefs(a).pictures.minimap);
    assert!(c.is_overridden(a, "pictures.fit_margin"));
    c.set_leaf(a, "pictures.keys.1", "next")?;
    c.set_leaf(None, "pictures.keys.0", "prev")?;
    assert_eq!(&c.prefs(a).pictures.keys[..2], ["prev", "next"]);
    assert_eq!(c.override_count(a, "pictures"), 2);
    c.clear_override(a, "pictures.fit_margin")?;
    assert!(c.prefs(a).pictures.fit_margin);
    c.set_leaf(a, "tabs.axis", TabAxis::Vertical)?;
    c.set_leaf(None, "tabs.width", 900)?;
    assert_eq!(c.prefs(a).tabs.width, 360);
    c.set_leaf(a, "tabs.width", 1)?;
    assert_eq!(c.prefs(a).tabs.width, 180);
    c.revert_section(a, "tabs")?;
    assert_eq!(c.prefs(a).tabs, c.tabs);
    c.set_leaf(a, "extension_bar_side", DockSide::Left)?;
    c.set_leaf(None, "extension_bar", ExtensionBar::Hover)?;
    assert_eq!(c.prefs(a).extension_bar, ExtensionBar::Hover);
    assert_eq!(c.prefs(a).extension_bar_side, DockSide::Left);
    assert!(c.set_leaf(a, "last_session.active", 1).is_err());
    assert!(c.set_leaf(Some("missing"), "tabs.width", 250).is_err());
    assert!(c.set_leaf(a, "pictures.fit_margin", 12).is_err());
    c.revert_workspace("A")?;
    assert!(c.workspaces[0].overrides.is_empty());
    assert_eq!(c.prefs(a).last_session.files, [PathBuf::from("A")]);
    c.set_leaf(None, "keep_open_files", false)?;
    assert_eq!(c.prefs(a).last_session, LastSession::default());
    Ok(())
}

#[test]
fn window_bar_inherits_only_unmodified_fields() -> Result<()> {
    let mut c = AppConfig::default();
    c.add_workspace("A", vec![]);
    let scope = Some("A");
    assert!(WindowBar.is_toolbar() && !ToolbarMenu.is_toolbar());
    c.set_node_delta(
        None,
        WindowBar,
        "settings",
        NodeDelta {
            parent: Some("left".into()),
            order: Some(-5),
            ..Default::default()
        },
    )?;
    c.set_node_delta(
        scope,
        WindowBar,
        "settings",
        NodeDelta {
            visible: Some(false),
            ..Default::default()
        },
    )?;
    let saved = toml::to_string(&c)?;
    assert!(saved.contains("window_bar"));
    let mut c: AppConfig = toml::from_str(&saved)?;
    let first = |c: &AppConfig, name: Option<&str>| {
        c.resolve_surface(name, WindowBar)
            .into_iter()
            .find(|n| n.parent == "left")
            .unwrap()
    };
    assert_eq!(first(&c, scope).id, "settings");
    assert!(!first(&c, scope).visible && first(&c, None).visible);
    c.revert_node(scope, WindowBar, "settings")?;
    assert_eq!(first(&c, scope), first(&c, None));
    c.revert_surface(None, WindowBar)?;
    assert_eq!(first(&c, scope).id, "desk");
    c.set_node_delta(
        scope,
        WindowBar,
        "desk",
        NodeDelta {
            parent: Some("right".into()),
            ..Default::default()
        },
    )?;
    assert_eq!(first(&c, scope).id, "workspace");
    c.set_node_delta(
        scope,
        WindowBar,
        "nested",
        NodeDelta {
            group: Some(true),
            ..Default::default()
        },
    )?;
    c.set_node_delta(
        scope,
        WindowBar,
        "left",
        NodeDelta {
            visible: Some(false),
            ..Default::default()
        },
    )?;
    c.set_node_delta(
        scope,
        WindowBar,
        "workspace",
        NodeDelta {
            parent: Some("nested".into()),
            ..Default::default()
        },
    )?;
    let nodes = c.resolve_surface(scope, WindowBar);
    assert_eq!(nodes.iter().filter(|n| n.group && n.visible).count(), 2);
    assert_eq!(nodes.len(), 11);
    assert_eq!(first(&c, scope).id, "workspace");
    Ok(())
}

#[test]
fn templates_and_node_inheritance() -> Result<()> {
    let mut c = AppConfig::default();
    let s = PictureToolbar;
    let a = Some("A");
    c.add_workspace("A", vec![]);
    for &surface in workbench::SURFACES {
        let nodes = resolve_surface(&c.workbench, &LayoutPatch::default(), surface);
        assert!(!nodes.is_empty());
        if matches!(surface, PictureMenu | GalleryMenu) {
            for id in [
                "copy_path",
                "reveal",
                "topmost",
                "borderless",
                "split",
                "lock_window",
                "flip_x",
                "flip_y",
                "image_info",
                "edit",
                "batch",
                "reading",
            ] {
                assert!(
                    nodes
                        .iter()
                        .any(|n| n.id == id && n.visible && n.parent.is_empty()),
                    "{surface:?} {id}"
                );
            }
        }
        if matches!(surface, PictureToolbar | GalleryToolbar) {
            for id in [
                "tree",
                "open",
                "sort",
                "reverse",
                "reload",
                "single",
                "double",
                "slides",
                "flip_x",
                "flip_y",
                "ground",
                "confine",
                "image_info",
                "minimap",
                "edit",
                "copy",
                "batch",
                "theme",
                "borderless",
            ] {
                assert!(
                    nodes
                        .iter()
                        .any(|n| n.id == id && n.visible && n.parent.is_empty()),
                    "{surface:?} {id}"
                );
            }
            // 底栏和右键菜单已承载的操作不默认挤占看图工具栏根层。
            for id in [
                "prev",
                "go",
                "next",
                "actual_size",
                "zoom_out",
                "zoom_in",
                "rotate_left",
                "rotate_right",
                "fit_window",
                "fit_width",
                "copy_path",
                "reveal",
                "lock_window",
                "topmost",
                "split",
                "thumbnails",
            ] {
                assert!(
                    !nodes
                        .iter()
                        .any(|n| n.id == id && n.visible && n.parent.is_empty()),
                    "{surface:?} 不应默认直出 {id}"
                );
            }
        }
    }
    c.set_node_delta(
        a,
        s,
        "flip_x",
        NodeDelta {
            order: Some(0),
            ..Default::default()
        },
    )?;
    c.set_node_delta(
        None,
        s,
        "flip_x",
        NodeDelta {
            title: Some("镜像".into()),
            ..Default::default()
        },
    )?;
    c.set_node_delta(
        None,
        s,
        "flip_y",
        NodeDelta {
            visible: Some(false),
            ..Default::default()
        },
    )?;
    let nodes = resolve_surface(&c.workbench, &c.workspaces[0].overrides.workbench, s);
    assert_eq!(nodes[0].title.as_deref(), Some("镜像"));
    assert!(!nodes.iter().find(|n| n.id == "flip_y").unwrap().visible);
    assert_eq!(c.override_count(a, "workbench"), 1);
    c.set_node_delta(
        a,
        s,
        "custom",
        NodeDelta {
            group: Some(true),
            title: Some("变换".into()),
            collapsed: Some(true),
            ..Default::default()
        },
    )?;
    c.set_node_delta(
        a,
        s,
        "flip_x",
        NodeDelta {
            parent: Some("custom".into()),
            ..Default::default()
        },
    )?;
    let text = toml::to_string(&c)?;
    let mut c: AppConfig = toml::from_str(&text)?;
    let effective = resolve_surface(&c.prefs(a).workbench, &LayoutPatch::default(), s);
    assert_eq!(effective[0].parent, "custom");
    c.revert_node(a, s, "flip_x")?;
    assert_eq!(c.override_count(a, "workbench"), 1);
    c.revert_surface(a, s)?;
    assert_eq!(c.prefs(a).workbench, c.workbench);
    c.revert_workbench(None)?;
    assert!(c.prefs(a).workbench.is_empty());
    Ok(())
}

#[test]
fn migration_backs_up_exact_source_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let source = "theme_id='sepia'\nextension_bar='hidden'\n[syntax_colors]\nsepia=[0,1,2,3,4,5,6,7]\n[[workspaces]]\nname='A'\npaths=[]\n[workspaces.prefs]\ntheme_id='obsidian'\nkeep_open_files=true\n[workspaces.prefs.last_session]\nfiles=['book']";
    fs::write(&path, source)?;
    let mut c = AppConfig::load(&path)?;
    assert_eq!(c.workspace_schema, 2);
    let text = fs::read_to_string(&path)?;
    assert!(!text.contains("workspaces.prefs"));
    assert_eq!(c, AppConfig::load(&path)?);
    let backups = fs::read_dir(dir.path().join("backups"))?.collect::<io::Result<Vec<_>>>()?;
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(backups[0].path())?, source);
    c.set_leaf(None, "follow_system_theme", true)?;
    let p = c.prefs(Some("A"));
    assert!(!p.follow_system_theme && p.syntax_colors.is_empty());
    assert_eq!(p.extension_bar, ExtensionBar::Hidden);
    assert_eq!(p.last_session.files, [PathBuf::from("book")]);
    Ok(())
}

#[test]
fn stale_writers_merge_new_sparse_subtrees_rename_and_revert() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let mut base = AppConfig::default();
    base.add_workspace("A", vec![]);
    base.add_workspace("B", vec![]);
    base.save(&path)?;
    let mut left = base.clone();
    let mut right = base.clone();
    let a = Some("A");
    left.set_leaf(a, "pictures.fit_margin", true)?;
    left.set_leaf(None, "syntax_colors.paper.2", 123)?;
    left.set_node_delta(
        a,
        PictureMenu,
        "rotate_left",
        NodeDelta {
            order: Some(5),
            ..Default::default()
        },
    )?;
    left.workspaces[0].name = "C".into();
    left.merge_save(&base, &path)?;
    right.set_leaf(a, "tabs.width", 220)?;
    right.set_leaf(None, "syntax_colors.paper.5", 555)?;
    right.set_leaf(Some("B"), "reduce_motion", true)?;
    right.set_node_delta(
        a,
        PictureMenu,
        "rotate_left",
        NodeDelta {
            visible: Some(false),
            ..Default::default()
        },
    )?;
    right.merge_save(&base, &path)?;
    let base = AppConfig::load(&path)?;
    let scope = Some("C");
    let view = base.prefs(scope);
    assert_eq!(view.tabs.width, 220);
    assert_eq!(view.syntax_colors["paper"], [0, 0, 123, 0, 0, 555, 0, 0]);
    assert!(view.pictures.fit_margin && base.prefs(Some("B")).reduce_motion);
    let node = &view.workbench.surfaces[&PictureMenu].nodes["rotate_left"];
    assert_eq!((node.visible, node.order), (Some(false), Some(5)));
    let mut local = base.clone();
    let mut disk = base.clone();
    disk.set_node_delta(
        scope,
        PictureMenu,
        "rotate_left",
        NodeDelta {
            title: Some("向左".into()),
            ..Default::default()
        },
    )?;
    disk.set_node_delta(
        scope,
        PictureMenu,
        "rotate_right",
        NodeDelta {
            visible: Some(false),
            ..Default::default()
        },
    )?;
    disk.merge_save(&base, &path)?;
    local.revert_workbench(scope)?;
    local.merge_save(&base, &path)?;
    let saved = AppConfig::load(&path)?;
    let nodes = &saved.prefs(scope).workbench.surfaces[&PictureMenu].nodes;
    assert_eq!(nodes.len(), 2);
    assert_eq!(
        nodes["rotate_left"],
        NodeDelta {
            title: Some("向左".into()),
            ..Default::default()
        }
    );
    assert!(nodes.contains_key("rotate_right"));
    Ok(())
}

fn snapshot() -> LastSession {
    let run = |first, len| SavedRun {
        first,
        len,
        title: "卷".into(),
        ..Default::default()
    };
    LastSession {
        files: (0..6).map(|i| i.to_string().into()).collect(),
        active: 2,
        groups: vec![
            run(0, 2),
            run(1, 2),
            run(2, 2),
            run(3, 3),
            run(4, usize::MAX),
        ],
        windows: vec![
            SavedSegment {
                first: 0,
                len: 3,
                active: Some(2),
                focused: true,
            },
            SavedSegment {
                first: 1,
                len: 5,
                ..Default::default()
            },
            SavedSegment {
                first: 3,
                len: 3,
                active: Some(4),
                focused: false,
            },
        ],
    }
}
#[test]
fn malformed_and_projected_runs_preserve_windows() -> Result<()> {
    let mut p = WindowPrefs::workspace();
    p.store_snapshot(snapshot());
    assert_eq!(p.last_session.groups.len(), 2);
    assert_eq!(p.last_session.windows.len(), 2);
    let mut v = serde_json::to_value(&p.last_session)?;
    v["groups"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"first":-1}));
    assert_eq!(serde_json::from_value::<LastSession>(v)?, p.last_session);
    let projected = snapshot().project_indices(&[3, 1, 5, 0, 5, 10]);
    assert_eq!(projected.active, 1);
    assert_eq!(projected.windows[0].active, Some(1));
    assert_eq!(projected.windows[1].active, Some(3));
    assert_eq!((projected.groups[1].first, projected.groups[1].len), (2, 2));
    assert_eq!(snapshot().project_indices(&[]), LastSession::default());
    p.store_session(vec!["book".into()], 0);
    assert!(p.last_session.groups.is_empty() && p.last_session.windows.is_empty());
    Ok(())
}

#[test]
fn workspace_v1_v2_import_targets_current_parent_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("book.asakoworkspace");
    fs::write(
        &path,
        "asakoview_workspace=1\n[workspace]\nname='A'\npaths=[]\n[workspace.prefs]\ntheme_id='sepia'\nkeep_open_files=true",
    )?;
    let mut c = AppConfig::default();
    c.set_leaf(None, "theme_id", "sepia")?;
    let original = c.ordinary.clone();
    let w = c.import_workspace(&path)?;
    assert!(!w.overrides.fields.contains_key("theme_id"));
    let mut s = snapshot();
    for p in &mut s.files {
        *p = dir.path().join(&*p);
    }
    w.prefs.store_snapshot(s);
    w.save_as(&path)?;
    assert!(fs::read_to_string(&path)?.contains("asakoview_workspace = 2"));
    let second = c.import_workspace(&path)?;
    assert_eq!(second.session.last_session.groups.len(), 2);
    assert_eq!(second.session.last_session.windows.len(), 2);
    assert_ne!(c.workspaces[0].id, c.workspaces[1].id);
    assert_eq!(c.ordinary, original);
    Ok(())
}

#[test]
fn reader_defaults_keep_explicit_minimap_and_compact_menus() {
    let fresh: PicturePrefs = serde_json::from_str("{}").unwrap();
    let old: PicturePrefs = serde_json::from_str(r#"{"minimap":false}"#).unwrap();
    assert!(fresh.minimap && !old.minimap && old.cover_page);
    for &surface in workbench::SURFACES {
        let nodes = resolve_surface(&Default::default(), &Default::default(), surface);
        assert!(!nodes.iter().any(|n| n.id == "clean"));
        let direct = |id| {
            nodes
                .iter()
                .any(|n| n.id == id && n.visible && n.parent.is_empty())
        };
        if matches!(surface, PictureMenu | GalleryMenu) {
            for id in ["minimap", "thumbnails", "fit_window", "fit_width"] {
                assert!(nodes.iter().any(|n| n.id == id && n.parent == "more"));
            }
        }
        if matches!(
            surface,
            PdfMenu | PageMenu | TextMenu | OfficeMenu | EbookMenu | PresentationMenu
        ) {
            assert!(direct("reading"));
        }
        if surface == EditorToolbar {
            assert!(direct("save_as") && direct("export"));
            assert!(
                !nodes
                    .iter()
                    .any(|n| matches!(n.id.as_str(), "topmost" | "lock_window" | "save"))
            );
        }
    }
}

#[test]
fn cover_defaults_only_for_missing_keys() -> Result<()> {
    let defaults = WindowPrefs::default();
    let missing: WindowPrefs = serde_json::from_str(r#"{"pictures":{}}"#)?;
    for prefs in [defaults, missing] {
        assert!(prefs.double_cover_page && prefs.pictures.cover_page);
    }
    let disabled: WindowPrefs =
        serde_json::from_str(r#"{"double_cover_page":false,"pictures":{"cover_page":false}}"#)?;
    assert!(!disabled.double_cover_page && !disabled.pictures.cover_page);
    Ok(())
}

#[test]
fn legacy_family_keeps_its_face_but_new_family_only_patch_inherits() -> Result<()> {
    for (id, dark) in [
        ("paper", false),
        ("sepia", false),
        ("obsidian", true),
        ("midnight", true),
    ] {
        for follow in [false, true] {
            let raw = format!(
                "theme_id='{id}'\nfollow_system_theme={follow}\n[[workspaces]]\nname='A'\npaths=[]\nid='a'\n[workspaces.overrides]\ntheme_id='obsidian'\nfollow_system_theme=false\n[[workspaces]]\nname='B'\npaths=[]\n[workspaces.prefs]\ntheme_id='sepia'"
            );
            let mut config: AppConfig = toml::from_str(&raw)?;
            assert_eq!(config.dark_mode, Some(dark));
            assert_eq!(config.follow_system_theme, follow);
            assert_eq!(config.prefs(Some("A")).dark_mode, Some(true));
            assert_eq!(config.prefs(Some("B")).dark_mode, Some(false));
            config.add_workspace("New", vec![]);
            config.set_leaf(Some("New"), "theme_id", "midnight")?;
            let mut after: AppConfig = toml::from_str(&toml::to_string(&config)?)?;
            assert!(!after.is_overridden(Some("New"), "dark_mode"));
            after.set_leaf(None, "dark_mode", false)?;
            assert_eq!(after.prefs(Some("New")).dark_mode, Some(false));
            assert_eq!(after.prefs(Some("A")).dark_mode, Some(true));
        }
    }
    Ok(())
}

#[test]
fn theme_directory_merges_by_id_and_color_without_resurrecting_deletions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("settings.toml");
    let mut base = AppConfig::default();
    let t = CustomTheme::new("原名".into(), [1; 9], [2; 9]);
    let id = t.id.clone();
    base.custom_themes.push(t);
    base.save(&file)?;
    let mut a = base.clone();
    let mut b = base.clone();
    a.custom_themes[0].light[1] = 0;
    a.custom_themes[0].dark[6] = 3;
    b.custom_themes[0].light[8] = 4;
    b.custom_themes[0].name = "改名".into();
    a.custom_themes
        .push(CustomTheme::new("同名".into(), [4; 9], [5; 9]));
    b.custom_themes
        .push(CustomTheme::new("同名".into(), [6; 9], [7; 9]));
    a.merge_save(&base, &file)?;
    b.merge_save(&base, &file)?;
    let result = AppConfig::load(&file)?;
    assert_eq!(result.custom_themes.len(), 3);
    let first = &result.custom_themes[0];
    assert_eq!(first.id, id);
    assert_eq!(first.name, "改名");
    assert_eq!((first.light[1], first.light[8], first.dark[6]), (0, 4, 3));
    let mut removed = result.clone();
    removed.custom_themes.remove(0);
    removed.merge_save(&result, &file)?;
    b.custom_themes[0].dark[2] = 8;
    b.merge_save(&base, &file)?;
    assert!(
        !AppConfig::load(&file)?
            .custom_themes
            .iter()
            .any(|x| x.id == id)
    );
    Ok(())
}

#[test]
fn obsidian_upgrade_once_even_for_non_default_and_new_profiles() -> Result<()> {
    for id in [
        "paper",
        "sepia",
        "midnight",
        "obsidian",
        "custom:x",
        "matcha-paper",
        "unknown",
        "",
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let mut src = "workspace_schema=2\nfollow_system_theme=true\nfuture=42\n".to_string();
        if !id.is_empty() {
            src.push_str(&format!("theme_id='{id}'"));
        }
        fs::write(&path, &src)?;
        let before = AppConfig::read_only(&path)?;
        assert!(!before.obsidian_default_migrated);
        let mut a = AppConfig::load(&path)?;
        assert!(a.obsidian_default_migrated && a.follow_system_theme);
        assert_eq!(a.dark_mode, before.dark_mode);
        assert_eq!(
            a.theme_id,
            if matches!(id, "paper" | "") {
                DEFAULT_THEME_ID
            } else {
                id
            }
        );
        assert_eq!(a, AppConfig::load(&path)?);
        assert!(fs::read_to_string(&path)?.contains("future"));
        a.theme_id = "paper".into();
        a.save(&path)?;
        assert_eq!(AppConfig::load(&path)?.theme_id, "paper");
        assert_eq!(fs::read_dir(dir.path().join("backups"))?.count(), 1);
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let mut a = AppConfig::load(&path)?;
    a.theme_id = "paper".into();
    a.save(&path)?;
    assert_eq!(AppConfig::load(&path)?.theme_id, "paper");
    Ok(())
}

#[test]
fn obsidian_sparse_appearance_and_locked_concurrent_upgrade() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let src = "workspace_schema=2\ntheme_id='sepia'\ndark_mode=true\n[[workspaces]]\nid='1'\nname='old'\npaths=[]\nfuture=7\n[workspaces.overrides]\ntheme_id='paper'\n[[workspaces]]\nid='2'\nname='new'\npaths=[]\nindependent_appearance=true\n[workspaces.overrides]\ntheme_id='paper'";
    fs::write(&path, src)?;
    let other = path.clone();
    let t = std::thread::spawn(move || AppConfig::load(&other));
    let mut a = AppConfig::load(&path)?;
    assert_eq!(a, t.join().unwrap()?);
    assert_eq!(a.theme_id, "sepia");
    assert_eq!(a.prefs(Some("old")).dark_mode, Some(false));
    assert_eq!(a.prefs(Some("new")).dark_mode, Some(true));
    assert!(!a.workspaces[1].overrides.fields.contains_key("dark_mode"));
    for w in &a.workspaces {
        assert_eq!(w.prefs.theme_id, DEFAULT_THEME_ID);
    }
    assert!(fs::read_to_string(&path)?.contains("future"));
    let backups = fs::read_dir(dir.path().join("backups"))?.collect::<io::Result<Vec<_>>>()?;
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(backups[0].path())?, src);
    a.set_leaf(Some("new"), "theme_id", "paper")?;
    a.save(&path)?;
    assert_eq!(AppConfig::load(&path)?.prefs(Some("new")).theme_id, "paper");
    Ok(())
}

#[test]
fn obsidian_legacy_inheritance_and_read_only_fallback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let src = "theme_id='paper'\n[[workspaces]]\nname='A'\npaths=[]\n[workspaces.prefs]\ntheme_id='paper'\n[[workspaces]]\nname='B'\npaths=[]\n[workspaces.prefs]\ntheme_id='obsidian'";
    fs::write(&path, src)?;
    fs::write(dir.path().join("backups"), "busy")?;
    assert!(AppConfig::load(&path).is_err());
    assert_eq!(fs::read_to_string(&path)?, src);
    assert_eq!(AppConfig::read_only(&path)?.theme_id, "paper");
    fs::remove_file(dir.path().join("backups"))?;
    let a = AppConfig::load(&path)?;
    assert!(!a.workspaces[0].overrides.fields.contains_key("theme_id"));
    assert!(a.workspaces[1].overrides.fields.contains_key("theme_id"));
    fs::write(&path, "broken=[")?;
    assert!(AppConfig::read_only(&path).is_err());
    assert!(AppConfig::load(&path).is_err());
    Ok(())
}

#[test]
fn fullscreen_hover_and_window_escape_are_independent_of_picture_reset() -> Result<()> {
    use EscapeAction::*;
    let mut c: AppConfig =
        toml::from_str("[[workspaces]]\nname='画册'\npaths=[]\n[workspaces.prefs]")?;
    let scope = Some("画册");
    let hover = "fullscreen_bottom_bar_hover";
    let escape = "escape_action";
    assert!(c.fullscreen_bottom_bar_hover && !picture_only(hover));
    assert_eq!(c.escape_action, CloseTabOrWindow);
    assert!(!picture_only(escape));
    c.set_leaf(None, hover, false)?;
    c.set_leaf(None, escape, CloseWindow)?;
    assert!(!c.prefs(scope).fullscreen_bottom_bar_hover);
    assert_eq!(c.prefs(scope).escape_action, CloseWindow);
    c.set_leaf(scope, hover, true)?;
    c.set_leaf(scope, escape, CloseTabOrWindow)?;
    let mut c: AppConfig = toml::from_str(&toml::to_string(&c)?)?;
    assert_eq!(c.prefs(scope).escape_action, CloseTabOrWindow);
    c.reset_picture_only(scope)?;
    assert_eq!(c.prefs(scope).escape_action, CloseTabOrWindow);
    assert!(c.is_overridden(scope, escape));
    c.clear_override(scope, escape)?;
    assert_eq!(c.prefs(scope).escape_action, CloseWindow);
    assert!(c.prefs(scope).fullscreen_bottom_bar_hover);
    c.clear_override(scope, hover)?;
    assert!(!c.prefs(scope).fullscreen_bottom_bar_hover);
    c.reset_picture_only(None)?;
    assert_eq!(c.escape_action, CloseWindow);
    Ok(())
}

#[test]
fn old_picture_escape_migrates_with_explicit_workspace_leaves() -> Result<()> {
    use EscapeAction::*;
    let old = r#"
        [pictures]
        escape_action = "close_window"
        [[workspaces]]
        name = "固定"
        paths = []
        id = "same"
        [workspaces.overrides]
        "pictures.escape_action" = "close_window"
        [[workspaces]]
        name = "继承"
        paths = []
        [workspaces.prefs]
        [[workspaces]]
        name = "旧全量"
        paths = []
        [workspaces.prefs.pictures]
        escape_action = "close_tab_or_window"
        [[workspaces]]
        name = "覆盖"
        paths = []
        id = "override"
        [workspaces.overrides]
        "pictures.escape_action" = "close_tab_or_window"
    "#;
    let mut c: AppConfig = toml::from_str(old)?;
    assert_eq!(c.escape_action, CloseWindow);
    assert_eq!(c.prefs(Some("继承")).escape_action, CloseWindow);
    assert!(!c.is_overridden(Some("继承"), "escape_action"));
    assert_eq!(c.prefs(Some("旧全量")).escape_action, CloseTabOrWindow);
    assert!(c.is_overridden(Some("旧全量"), "escape_action"));
    assert_eq!(c.prefs(Some("覆盖")).escape_action, CloseTabOrWindow);
    c.set_leaf(None, "escape_action", CloseTabOrWindow)?;
    let saved = toml::to_string(&c)?;
    assert!(!saved.contains("pictures.escape_action"));
    assert!(
        toml::from_str::<toml::Table>(&saved)?["pictures"]
            .get("escape_action")
            .is_none()
    );
    let mut c: AppConfig = toml::from_str(&saved)?;
    assert_eq!(c.prefs(Some("固定")).escape_action, CloseWindow);
    c.clear_override(Some("固定"), "escape_action")?;
    assert_eq!(c.prefs(Some("固定")).escape_action, CloseTabOrWindow);
    let both: AppConfig = toml::from_str(&format!("escape_action='close_tab_or_window'\n{old}"))?;
    assert_eq!(both.escape_action, CloseTabOrWindow);
    Ok(())
}

#[test]
fn new_reader_preferences_inherit_and_round_trip() -> Result<()> {
    use DoubleClickReturn::*;
    let mut c: AppConfig =
        toml::from_str("[[workspaces]]\nname='画册'\npaths=[]\n[workspaces.prefs]")?;
    let scope = Some("画册");
    let ticks = "show_scrollbar_outline_ticks";
    let hints = "pictures.show_boundary_hint";
    let mode = "pictures.double_click_return";
    assert!(!c.show_scrollbar_outline_ticks && c.pictures.show_boundary_hint);
    assert_eq!(c.pictures.double_click_return, FitWindow);

    c.set_leaf(None, ticks, true)?;
    c.set_leaf(None, hints, false)?;
    c.set_leaf(None, mode, Previous)?;
    let p = c.prefs(scope);
    assert!(p.show_scrollbar_outline_ticks && !p.pictures.show_boundary_hint);
    assert_eq!(p.pictures.double_click_return, Previous);
    c.set_leaf(scope, ticks, false)?;
    c.set_leaf(scope, hints, true)?;
    c.set_leaf(scope, mode, FitWidth)?;
    let mut c: AppConfig = toml::from_str(&toml::to_string(&c)?)?;
    let p = c.prefs(scope);
    assert!(!p.show_scrollbar_outline_ticks && p.pictures.show_boundary_hint);
    assert_eq!(p.pictures.double_click_return, FitWidth);
    c.reset_picture_only(scope)?;
    let p = c.prefs(scope);
    assert!(!p.show_scrollbar_outline_ticks && !p.pictures.show_boundary_hint);
    assert_eq!(p.pictures.double_click_return, Previous);
    c.clear_override(scope, ticks)?;
    assert!(c.prefs(scope).show_scrollbar_outline_ticks);
    c.reset_picture_only(None)?;
    assert!(c.show_scrollbar_outline_ticks && c.pictures.show_boundary_hint);
    assert_eq!(c.pictures.double_click_return, FitWindow);
    Ok(())
}

#[test]
fn zoom_survives_picture_only_reset() -> Result<()> {
    let mut a = AppConfig::default();
    a.add_workspace("W", vec![]);
    for scope in [None, Some("W")] {
        a.set_leaf(
            scope,
            "pictures.default_zoom_mode",
            PictureZoomMode::FitWidth,
        )?;
        a.set_leaf(
            scope,
            "pictures.zoom_mode_scope",
            PictureZoomScope::PerImage,
        )?;
        a.set_leaf(scope, "pictures.fit_margin", true)?;
        a.reset_picture_only(scope)?;
        let p = &a.prefs(scope).pictures;
        assert_eq!(p.default_zoom_mode, PictureZoomMode::FitWidth);
        assert_eq!(p.zoom_mode_scope, PictureZoomScope::PerImage);
        assert!(!p.fit_margin);
    }
    assert_eq!(a.override_count(Some("W"), "pictures"), 2);
    Ok(())
}

#[test]
fn manual_zoom_legacy_slots_and_concurrent_writes() -> Result<()> {
    use ZoomSlot::*;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    let mut base: AppConfig =
        toml::from_str("[[picture_zoom_modes]]\npath='book.epub'\nmode='fit_width'")?;
    let key = Path::new("book.epub");
    assert!(base.pictures.remember_file_zoom);
    assert_eq!(base.picture_zoom(key), Some(PictureZoomMode::FitWidth));
    assert_eq!(base.file_zoom(key, Page), None);
    base.set_file_zoom(key.into(), Page, Some(1.25));
    base.set_file_zoom(key.into(), Source, Some(f64::NAN));
    base.set_file_zoom(key.into(), Source, Some(9.));
    assert_eq!(base.file_zoom(key, Source), None);
    base.save(&path)?;
    let mut a = base.clone();
    let mut b = base.clone();
    a.set_file_zoom(key.into(), Reading, Some(1.75));
    a.remember_picture_zoom(key.into(), PictureZoomMode::ActualSize);
    b.set_file_zoom(key.into(), Page, None);
    b.set_file_zoom(key.into(), Source, Some(0.85));
    a.merge_save(&base, &path)?;
    b.merge_save(&base, &path)?;
    let mut saved = AppConfig::load(&path)?;
    assert_eq!(saved.picture_zoom(key), Some(PictureZoomMode::ActualSize));
    assert_eq!(saved.file_zoom(key, Reading), Some(1.75));
    assert_eq!(saved.file_zoom(key, Source), Some(0.85));
    assert_eq!(saved.file_zoom(key, Page), None);
    saved.set_leaf(None, "pictures.remember_file_zoom", false)?;
    saved.reset_picture_only(None)?;
    assert!(!saved.pictures.remember_file_zoom);
    Ok(())
}

#[test]
fn clearing_last_manual_slot_is_order_independent() -> Result<()> {
    use ZoomSlot::*;
    let dir = tempfile::tempdir()?;
    let key = Path::new("manual.epub");
    for reverse in [true, false] {
        let path = dir.path().join(format!("{reverse}.toml"));
        let mut base = AppConfig::default();
        base.set_file_zoom(key.into(), Page, Some(1.25));
        base.save(&path)?;
        let mut remove = base.clone();
        remove.set_file_zoom(key.into(), Page, None);
        let mut add = base.clone();
        add.set_file_zoom(key.into(), Reading, Some(1.5));
        let writers = if reverse {
            [add, remove]
        } else {
            [remove, add]
        };
        for c in writers {
            c.merge_save(&base, &path)?;
        }
        let result = AppConfig::load(&path)?;
        assert_eq!(result.file_zoom(key, Page), None);
        assert_eq!(result.file_zoom(key, Reading), Some(1.5));
        assert_eq!(result.picture_zoom(key), None);
    }
    Ok(())
}

#[test]
fn tree_width_migrates_clamps_and_merges_by_scope() -> Result<()> {
    assert_eq!(WindowPrefs::default().tree_width, 268);
    assert_eq!(toml::from_str::<WindowPrefs>("")?.tree_width, 268);
    let mut c: AppConfig = toml::from_str(
        r#"
        tree_width = 345
        [[workspaces]]
        name = "旧目录"
        paths = []
        [workspaces.prefs]
        "#,
    )?;
    let scope = Some("旧目录");
    let key = "tree_width";
    c.normalize()?;
    assert_eq!(c.prefs(scope).tree_width, 345);
    assert!(!c.is_overridden(scope, key));
    c.add_workspace("新目录", vec![]);
    c.set_leaf(None, key, 12)?;
    assert_eq!(c.prefs(scope).tree_width, 200);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("prefs.toml");
    c.save(&path)?;
    let base = AppConfig::load(&path)?;
    // 两份旧快照分别写母版和工作区；第二次保存不能带回已过期的母版。
    let mut ordinary = base.clone();
    ordinary.set_leaf(None, key, 375)?;
    ordinary.merge_save(&base, &path)?;
    let mut named = base.clone();
    named.set_leaf(scope, key, 512)?;
    named.merge_save(&base, &path)?;
    let mut merged = AppConfig::load(&path)?;
    assert_eq!(merged.prefs(None).tree_width, 375);
    assert_eq!(merged.prefs(Some("新目录")).tree_width, 375);
    assert_eq!(merged.prefs(scope).tree_width, 480);
    assert!(merged.is_overridden(scope, key));
    merged.clear_override(scope, key)?;
    merged.set_leaf(None, key, 302)?;
    merged.save(&path)?;
    let reloaded = AppConfig::load(&path)?;
    assert!(!reloaded.is_overridden(scope, key));
    assert_eq!(reloaded.prefs(scope).tree_width, 302);
    Ok(())
}

#[test]
fn reading_bars_defaults_migration_and_sparse_merge() -> Result<()> {
    let flags = |p: &WindowPrefs| {
        [
            p.show_hud_on_page_change,
            p.pdf_hud_pinned,
            p.ebook_hud_pinned,
            p.show_toolbar_page_counter,
        ]
    };
    let defaults = [false, false, false, true];
    let keys = [
        "show_hud_on_page_change",
        "pdf_hud_pinned",
        "ebook_hud_pinned",
        "show_toolbar_page_counter",
    ];
    assert_eq!(flags(&WindowPrefs::default()), defaults);
    assert_eq!(flags(&toml::from_str::<WindowPrefs>("")?), defaults);
    let mut c: AppConfig = toml::from_str(
        r#"
        show_hud_on_page_change = true
        pdf_hud_pinned = true
        ebook_hud_pinned = true
        show_toolbar_page_counter = false
        [[workspaces]]
        name = "继承"
        paths = []
        [workspaces.prefs]
        [[workspaces]]
        name = "静默"
        paths = []
        [workspaces.prefs]
        show_hud_on_page_change = false
    "#,
    )?;
    let scope = Some("继承");
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("prefs.toml");
    c.save(&path)?;
    assert!(!std::fs::read_to_string(&path)?.contains("legacy_missing_auto_hud"));
    c = AppConfig::load(&path)?;
    assert_eq!(flags(c.prefs(scope)), defaults.map(|v| !v));
    assert!(!c.prefs(Some("静默")).show_hud_on_page_change);
    assert!(keys.iter().all(|k| !c.is_overridden(scope, k)));
    let base = c.clone();
    // 两个窗口从同一快照写不同叶子；后保存者不能抹去先保存者的锁。
    let mut other = base.clone();
    for (i, key) in keys.iter().enumerate() {
        let writer = if i % 2 == 0 { &mut c } else { &mut other };
        writer.set_leaf(scope, key, defaults[i])?;
    }
    c.merge_save(&base, &path)?;
    other.merge_save(&base, &path)?;
    let mut merged = AppConfig::load(&path)?;
    assert_eq!(flags(merged.prefs(scope)), defaults);
    assert_eq!(flags(&merged), defaults.map(|v| !v));
    for key in keys {
        assert!(merged.is_overridden(scope, key));
        merged.clear_override(scope, key)?;
    }
    assert_eq!(flags(merged.prefs(scope)), flags(&merged));
    merged.set_leaf(None, keys[0], false)?;
    merged.save(&path)?;
    assert!(!AppConfig::load(&path)?.prefs(scope).show_hud_on_page_change);
    Ok(())
}

/// 缺键、显式同值和撤销覆盖必须能区分。特别是母版关闭按钮后，旧全量工作区
/// 不能把反序列化补出的 true 当成用户曾经选择过的覆盖。
#[test]
fn panel_defaults_legacy_sparse_and_inheritance() -> Result<()> {
    let keys = [
        "show_toolbar_collapse_button",
        "show_hud_collapse_button",
        "markdown_format_folded",
        "toolbar_folded",
        "pdf_hud_folded",
        "ebook_hud_folded",
        "sidebar_open",
        "presentation_notes_open",
        "pictures.classic_bar_folded",
        "pictures.filmstrip_open",
        "pictures.layers_open",
        "pictures.editor_sidebar_folded",
        "pictures.batch_sidebar_folded",
    ];
    let c: AppConfig = toml::from_str(
        r#"
        show_toolbar_collapse_button = false
        show_hud_collapse_button = false
        markdown_format_folded = true
        toolbar_folded = true
        pdf_hud_folded = true
        ebook_hud_folded = true
        sidebar_open = true
        presentation_notes_open = true
        sidebar_panel = "annotations"
        [pictures]
        classic_bar_folded = true
        filmstrip_open = true
        layers_open = true
        editor_sidebar_folded = true
        batch_sidebar_folded = true
        [[workspaces]]
        name = "旧版"
        paths = []
        [workspaces.prefs]
    "#,
    )?;
    let scope = Some("旧版");
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("settings.toml");
    c.save(&path)?;
    let mut c = AppConfig::load(&path)?;
    let flags = |p: &WindowPrefs| {
        [
            p.show_toolbar_collapse_button,
            p.show_hud_collapse_button,
            p.markdown_format_folded,
            p.toolbar_folded,
            p.pdf_hud_folded,
            p.ebook_hud_folded,
            p.sidebar_open,
            p.presentation_notes_open,
            p.pictures.classic_bar_folded,
            p.pictures.filmstrip_open,
            p.pictures.layers_open,
            p.pictures.editor_sidebar_folded,
            p.pictures.batch_sidebar_folded,
        ]
    };
    let defaults = keys.map(|k| k.starts_with("show_"));
    assert_eq!(flags(&toml::from_str::<WindowPrefs>("")?), defaults);
    assert_eq!(flags(c.prefs(scope)), defaults.map(|x| !x));
    assert_eq!(c.prefs(scope).sidebar_panel, SidebarPanel::Annotations);
    assert!(!c.is_overridden(scope, "sidebar_panel"));
    for (i, key) in keys.iter().enumerate() {
        assert!(!c.is_overridden(scope, key), "{key}");
        c.set_leaf(scope, key, !defaults[i])?;
        assert!(c.is_overridden(scope, key));
        c.set_leaf(scope, key, defaults[i])?;
    }
    c.set_leaf(scope, "sidebar_panel", SidebarPanel::Files)?;
    c.save(&path)?;
    let mut c = AppConfig::load(&path)?;
    assert_eq!(flags(c.prefs(scope)), defaults);
    assert_eq!(c.prefs(scope).sidebar_panel, SidebarPanel::Files);
    for key in keys.into_iter().chain(["sidebar_panel"]) {
        c.clear_override(scope, key)?;
    }
    assert_eq!(flags(c.prefs(scope)), flags(&c));
    assert_eq!(c.prefs(scope).sidebar_panel, SidebarPanel::Annotations);
    Ok(())
}
