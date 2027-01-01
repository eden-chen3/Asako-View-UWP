use super::*;

#[test]
fn backup_roundtrip_and_automatic_snapshot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let archive = root.join("书房.asakoviewbak");
    let mut settings = AppConfig {
        ordinary: crate::config::WindowPrefs {
            bars_collapsed: true,
            ..Default::default()
        },
        ..Default::default()
    };
    settings.fonts.ui_font = "黑体".into();
    // 新版备份须同时保留全局几何、母版缩放偏好和独立的单图记忆。
    settings.remember_window_bounds = true;
    settings.remember_bounds(crate::config::SavedWindowBounds {
        x: -1280.,
        y: 80.,
        width: 950.,
        height: 640.,
        maximized: true,
    });
    settings.pictures.default_zoom_mode = crate::config::PictureZoomMode::FitWidth;
    settings.pictures.zoom_mode_scope = crate::config::PictureZoomScope::PerImage;
    settings.remember_picture_zoom(
        "照片.jpg".into(),
        crate::config::PictureZoomMode::ActualSize,
    );
    settings.save(&root.join(SETTINGS))?;
    let mut notes = Notebook::default();
    notes.books.insert("中文.pdf".into(), vec![]);
    notes.save(&root.join(NOTES))?;
    let plugin = root.join("plugins/示例");
    fs::create_dir_all(plugin.join("empty"))?;
    fs::write(plugin.join("asset.bin"), [0, 255])?;
    let manifest = export_from(root, &archive, false)?;
    assert_eq!(inspect_backup(&archive)?, manifest);
    assert_eq!((manifest.annotation_books, manifest.plugin_files), (1, 1));
    AppConfig::default().save(&root.join(SETTINGS))?;
    Notebook::default().save(&root.join(NOTES))?;
    fs::write(plugin.join("extra"), "旧版")?;
    fs::write(plugin.join("asset.bin"), [3])?;
    let result = import_into(root, &archive)?;
    assert_eq!(result.config, settings);
    assert_eq!(AppConfig::load(&root.join(SETTINGS))?, settings);
    assert_eq!(result.notebook, notes);
    assert_eq!(Notebook::load(&root.join(NOTES))?, notes);
    assert_eq!(fs::read(plugin.join("asset.bin"))?, [0, 255]);
    assert!(plugin.join("empty").is_dir() && !plugin.join("extra").exists());
    assert!(result.rollback_path.starts_with(root.join("backups")));
    assert_eq!(inspect_backup(&result.rollback_path)?.plugin_files, 2);
    import_into(root, &result.rollback_path)?;
    assert_eq!(fs::read_to_string(plugin.join("extra"))?, "旧版");
    assert_eq!(AppConfig::load(&root.join(SETTINGS))?, AppConfig::default());
    Ok(())
}

fn fixture(path: &Path, version: u32, settings: &str, notes: &str, extra: &[&str]) -> Result<()> {
    let mut zip = ZipWriter::new(File::create(path)?);
    let m = BackupManifest {
        format_version: version,
        app_version: "0.5.0".into(),
        exported_at_unix: 1,
        annotation_books: 0,
        flow_books: None,
        plugin_files: extra.len(),
    };
    for (name, s) in [
        (MANIFEST, serde_json::to_string(&m)?.as_str()),
        (SETTINGS, settings),
        (NOTES, notes),
    ] {
        zip.start_file(name, options())?;
        zip.write_all(s.as_bytes())?;
    }
    for name in extra {
        zip.start_file(name, options())?;
        zip.write_all(b"test")?;
    }
    zip.finish()?;
    Ok(())
}

#[test]
fn legacy_backup_publishes_the_same_workspace_ids() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let archive = dir.path().join("old.asakoviewbak");
    fixture(
        &archive,
        1,
        "[[workspaces]]\nname='archive'\npaths=[]\n[workspaces.prefs]\ntheme_id='sepia'",
        "[books]\n",
        &[],
    )?;
    let result = import_into(dir.path(), &archive)?;
    let path = dir.path().join(SETTINGS);
    assert!(fs::read_to_string(&path)?.contains("workspace_schema = 2"));
    assert_eq!(result.config, AppConfig::load(&path)?);
    Ok(())
}

#[test]
fn backup_cannot_install_launch_permissions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let archive = root.join("transfer.asakoviewbak");
    let input = r#"
        theme_id = "sepia"
        future_setting = "保留"
        extension_grants = ["demo"]
        extension_home = "demo:home"
        [extension_overrides]
        png = "demo:view"
        [external_image_editor]
        executable = 'C:\foreign.exe'
        ctrl_e = true
    "#;
    fixture(&archive, 1, input, "[books]\n", &[])?;
    let path = root.join(SETTINGS);
    for editor in [
        None,
        Some(crate::config::ExternalImageEditor {
            executable: r"C:\本机程序\editor.exe".into(),
            ctrl_e: false,
        }),
    ] {
        AppConfig {
            external_image_editor: editor.clone(),
            ..Default::default()
        }
        .save(&path)?;
        let result = import_into(root, &archive)?;
        // 不调用 UI 层的恢复/写回逻辑，模拟刚换完文件就退出，然后冷启动。
        let disk = AppConfig::load(&path)?;
        assert_eq!(disk, result.config);
        assert_eq!(disk.theme_id, "sepia");
        assert_eq!(disk.external_image_editor, editor);
        assert!(disk.extension_grants.is_empty());
        assert!(disk.extension_home.is_none());
        assert!(disk.extension_overrides.is_empty());
        let settings: toml::Table = toml::from_str(&fs::read_to_string(&path)?)?;
        assert_eq!(settings["future_setting"].as_str(), Some("保留"));
    }
    Ok(())
}

#[test]
fn reject_invalid_before_snapshot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let archive = root.join("bad.asakoviewbak");
    fs::write(&archive, "bad")?;
    fs::write(root.join(SETTINGS), "theme_id='paper'")?;
    assert!(import_into(root, &archive).is_err());
    let notes = "[books]\n";
    for (version, settings, n) in [
        (2, "", notes),
        (1, "theme_id=???", notes),
        (1, "", "books=?"),
    ] {
        fixture(&archive, version, settings, n, &[])?;
        assert!(import_into(root, &archive).is_err());
    }
    for paths in [
        vec!["plugins/../escape"],
        vec!["plugins/..\\escape"],
        vec!["plugins/C:/abc"],
        vec!["/plugins/abc"],
        vec!["plugins/abc:ads"],
        vec!["plugins/NUL.txt"],
        vec!["plugins/a", "plugins/A"],
        vec!["plugins/a", "plugins/a/b"],
        vec!["plugins/a/b", "plugins/a"],
    ] {
        fixture(&archive, 1, "", notes, &paths)?;
        assert!(inspect_backup(&archive).is_err(), "{paths:?}");
    }
    assert_eq!(fs::read_to_string(root.join(SETTINGS))?, "theme_id='paper'");
    assert!(!root.join("backups").exists());
    Ok(())
}

#[test]
fn duplicate_zip_headers_and_oversized_entry() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let archive = dir.path().join("invalid.asakoviewbak");
    fixture(&archive, 1, "", "[books]\n", &["plugins/a", "plugins/b"])?;
    // 正常的 ZipWriter 不允许精确重复。等长替换本地头和中央目录中的第二个名字。
    let mut bytes = fs::read(&archive)?;
    let name = b"plugins/b";
    let locations = bytes
        .windows(name.len())
        .enumerate()
        .filter_map(|(i, w)| (w == name).then_some(i))
        .collect::<Vec<_>>();
    assert_eq!(locations.len(), 2);
    for &i in &locations {
        bytes[i + name.len() - 1] = b'a';
    }
    fs::write(&archive, &bytes)?;
    assert!(inspect_backup(&archive).is_err());
    // 伪造 ZIP32 的解压大小，无须真的分配 512 MiB。
    for (&i, delta) in locations.iter().zip([8, 22]) {
        bytes[i + name.len() - 1] = b'b';
        bytes[i - delta..i - delta + 4].copy_from_slice(&(MAX_BYTES as u32 + 1).to_le_bytes());
    }
    fs::write(&archive, &bytes)?;
    let error = inspect_backup(&archive).unwrap_err().to_string();
    assert!(error.contains("512 MiB"), "{error}");
    Ok(())
}

#[test]
fn restore_previous_files_if_directory_commit_fails() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let stage = tempfile::tempdir_in(dir.path())?;
    for name in [SETTINGS, NOTES] {
        fs::write(dir.path().join(name), "old")?;
        fs::write(stage.path().join(name), "new")?;
    }
    fs::create_dir(dir.path().join(PLUGINS))?;
    for (dir, value) in [(dir.path(), "old"), (stage.path(), "new")] {
        fs::create_dir(dir.join(FLOW))?;
        fs::write(dir.join(FLOW).join("a.toml"), value)?;
    }
    assert!(install(dir.path(), stage.path()).is_err());
    assert_eq!(
        fs::read_to_string(dir.path().join(FLOW).join("a.toml"))?,
        "old"
    );
    assert!(dir.path().join(PLUGINS).is_dir());
    for name in [SETTINGS, NOTES] {
        assert_eq!(fs::read_to_string(dir.path().join(name))?, "old");
    }
    Ok(())
}

#[test]
fn flow_library_snapshot_legacy_and_manifest_validation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let key = root.join("first.epub");
    let base = Book::empty(&key, (1, 2));
    let mut b = base.clone();
    b.marks
        .push(crate::flow::Mark::capture("文字", 0..3, 1, crate::flow::Kind::Note, 22).unwrap());
    b.save(root, &base)?;
    let zip = root.join("new.zip");
    assert_eq!(export_from(root, &zip, false)?.flow_books, Some(1));
    let legacy = root.join("old.zip");
    fixture(
        &legacy,
        1,
        &toml::to_string(&AppConfig::default())?,
        &toml::to_string(&Notebook::default())?,
        &[],
    )?;
    import_into(root, &legacy)?;
    assert_eq!(Book::load(root, &key)?, Some(b.clone()));
    let mut changed = b.clone();
    changed.marks[0].note = Some("保留".into());
    changed.save(root, &b)?;
    let restored = import_into(root, &zip)?;
    assert_eq!(Book::load(root, &key)?, Some(b));
    import_into(root, &restored.rollback_path)?;
    assert_eq!(Book::load(root, &key)?, Some(changed));
    fixture(
        &legacy,
        1,
        &toml::to_string(&AppConfig::default())?,
        &toml::to_string(&Notebook::default())?,
        &["flow-notes/other.toml"],
    )?;
    assert!(inspect_backup(&legacy).is_err());
    Ok(())
}
