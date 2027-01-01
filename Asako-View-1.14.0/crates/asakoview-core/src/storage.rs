//! 用户数据和 v1 备份。调用方应先刷完后台写队列，并在恢复期间暂停写入。
//! ZIP 只描述本机设置、笔记与用户插件，不递归收录书籍、内置插件或备份历史。
use crate::{
    annotation::Notebook,
    config::AppConfig,
    flow::{Book, DIR as FLOW},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const SETTINGS: &str = "settings.toml";
const NOTES: &str = "annotations.toml";
const PLUGINS: &str = "plugins";
const MANIFEST: &str = "manifest.json";
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 32768;

pub fn data_dir() -> Result<PathBuf> {
    let absolute = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    #[cfg(windows)]
    let base =
        absolute("APPDATA").or_else(|| absolute("USERPROFILE").map(|p| p.join("AppData/Roaming")));
    #[cfg(not(windows))]
    let base =
        absolute("XDG_DATA_HOME").or_else(|| absolute("HOME").map(|p| p.join(".local/share")));
    Ok(base
        .context("系统用户数据目录不可用，已暂停写入")?
        .join("AsakoView"))
}
pub fn settings_path() -> Result<PathBuf> {
    Ok(data_dir()?.join(SETTINGS))
}
pub fn annotations_path() -> Result<PathBuf> {
    Ok(data_dir()?.join(NOTES))
}
pub fn plugins_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join(PLUGINS))
}
pub fn backups_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("backups"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub app_version: String,
    pub exported_at_unix: u64,
    pub annotation_books: usize,
    /// None 为旧包：不替换本机流式笔记；Some(0) 表示明确备份了空库。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_books: Option<usize>,
    pub plugin_files: usize,
}

#[derive(Debug)]
pub struct ImportResult {
    pub config: AppConfig,
    pub notebook: Notebook,
    pub manifest: BackupManifest,
    pub rollback_path: PathBuf,
}

/// 锁住稳定的旁路文件而不是即将被 rename 替换的 inode。不要删锁文件：
/// 等待中的进程可能已打开它；进程崩溃时系统会随句柄关闭自动解锁。
pub(crate) fn lock_data(root: &Path) -> Result<File> {
    fs::create_dir_all(root)?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".asakoview.lock"))?;
    file.lock()?;
    Ok(file)
}

/// 调用方持有数据锁。先完整同步原始字节，再原子发布；多次导入旧备份时
/// 不覆盖用户已有的迁移前文件，也不把包含私人路径的副本放进扩展目录。
pub(crate) fn backup_settings(path: &Path, source: &str, workspace: bool) -> Result<()> {
    let dir = path.with_file_name("backups");
    fs::create_dir_all(&dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    temp.write_all(source.as_bytes())?;
    temp.as_file().sync_all()?;
    let ts = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let upgrade = if workspace { "v2" } else { "obsidian" };
    temp.persist_noclobber(dir.join(format!("settings.pre-{upgrade}-{ts}.toml")))?;
    Ok(())
}

pub fn export_backup(destination: &Path) -> Result<BackupManifest> {
    let _guard = lock_data(&data_dir()?)?;
    export_from(&data_dir()?, destination, false)
}

pub fn inspect_backup(source: &Path) -> Result<BackupManifest> {
    Ok(unpack(source, None)?.0)
}

pub fn import_backup(source: &Path) -> Result<ImportResult> {
    import_into(&data_dir()?, source)
}

// Windows 下联接点不一定是 symlink。整棵用户插件树都不能跟随重解析点，
// 否则导出可能把其他目录打包，恢复时也可能把数据交给旧插件留下的链接。
pub(crate) fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    let m = match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "拒绝重解析点：{}",
            path.display()
        );
    }
    ensure!(
        m.is_file() || m.is_dir(),
        "不支持链接或特殊文件：{}",
        path.display()
    );
    Ok(Some(m))
}

// 在非 Windows 上导出的文件同样应可在 Windows 安全恢复。禁止盘符、ADS、
// 设备名、尾随空格及点等 Windows 会重新解释的名字，且不接受混用路径分隔符。
pub fn valid_component(s: &str) -> bool {
    if s.is_empty()
        || s.ends_with(['.', ' '])
        || s.contains(['/', '\\', ':', '?', '*', '<', '>', '|', '"'])
        || s.chars().any(char::is_control)
    {
        return false;
    }
    let base = s.split('.').next().unwrap().trim_end().to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

fn options() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)
}

fn export_from(root: &Path, destination: &Path, snapshot: bool) -> Result<BackupManifest> {
    let dir = destination
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    // 首次启动时这两个文件可能尚不存在，不能仅靠 canonicalize 目标文件来判断。
    if root.try_exists()? && dir.canonicalize()? == root.canonicalize()? {
        let leaf = destination
            .file_name()
            .context("请选择备份文件名")?
            .to_string_lossy()
            .to_ascii_lowercase();
        ensure!(
            !matches!(
                leaf.trim_end_matches(['.', ' ']),
                SETTINGS | NOTES | PLUGINS | FLOW | "backups" | ".asakoview.lock"
            ),
            "不能覆盖用户数据文件"
        );
    }
    let flow = root.join(FLOW);
    let has_flow = metadata(&flow)?.is_some();
    if has_flow {
        ensure!(
            !dir.canonicalize()?.starts_with(flow.canonicalize()?),
            crate::FileIssue::BackupManifest
        );
    }
    let plugins = root.join(PLUGINS);
    let has_plugins = metadata(&plugins)?.is_some();
    if has_plugins {
        ensure!(
            !dir.canonicalize()?.starts_with(plugins.canonicalize()?),
            "不能在插件目录内保存备份"
        );
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    let mut zip = ZipWriter::new(&mut temp);
    let mut remaining = MAX_BYTES;
    let mut manifest = BackupManifest {
        format_version: 1,
        app_version: env!("CARGO_PKG_VERSION").into(),
        exported_at_unix: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        annotation_books: 0,
        flow_books: Some(0),
        plugin_files: 0,
    };
    for name in [SETTINGS, NOTES] {
        let path = root.join(name);
        // 原样保留旧版配置的注释、顺序与额外字段。首次启动还没有文件时才合成默认值。
        let source = if let Some(m) = metadata(&path)? {
            ensure!(m.len() <= remaining, crate::FileIssue::BackupSize);
            fs::read_to_string(path)?
        } else if name == SETTINGS {
            toml::to_string_pretty(&AppConfig::default())?
        } else {
            toml::to_string_pretty(&Notebook::default())?
        };
        if name == NOTES {
            manifest.annotation_books = toml::from_str::<Notebook>(&source)?.books.len();
        } else {
            toml::from_str::<AppConfig>(&source)?;
        }
        remaining = remaining
            .checked_sub(source.len() as u64)
            .context(crate::FileIssue::BackupSize)?;
        zip.start_file(name, options())?;
        zip.write_all(source.as_bytes())?;
    }
    let mut dirs = Vec::new();
    if has_plugins {
        dirs.push((plugins, PLUGINS.to_owned()));
    }
    let mut entries = 3;
    if has_flow {
        for item in fs::read_dir(&flow)? {
            let path = item?.path();
            let m = metadata(&path)?.context(crate::FileIssue::BackupManifest)?;
            if path.extension().is_none_or(|s| s != "toml") {
                continue;
            }
            entries += 1;
            ensure!(entries <= MAX_ENTRIES, crate::FileIssue::BackupEntries);
            ensure!(m.len() <= remaining, crate::FileIssue::BackupSize);
            let leaf = path
                .file_name()
                .and_then(|n| n.to_str())
                .context(crate::FileIssue::BackupManifest)?;
            let source = fs::read_to_string(&path)?;
            Book::parse(leaf, &source).context(crate::FileIssue::BackupManifest)?;
            remaining = remaining
                .checked_sub(source.len() as u64)
                .context(crate::FileIssue::BackupSize)?;
            zip.start_file(format!("{FLOW}/{leaf}"), options())?;
            zip.write_all(source.as_bytes())?;
            *manifest.flow_books.as_mut().unwrap() += 1;
        }
    }
    while let Some((dir, prefix)) = dirs.pop() {
        for item in fs::read_dir(dir)? {
            entries += 1;
            ensure!(entries <= MAX_ENTRIES, crate::FileIssue::BackupEntries);
            let item = item?;
            let path = item.path();
            let leaf = item
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("插件文件名不是 UTF-8"))?;
            ensure!(valid_component(&leaf), "无效插件文件名：{leaf}");
            let name = format!("{prefix}/{leaf}");
            let m = metadata(&path)?.context("插件在备份过程中被移除")?;
            if m.is_dir() {
                zip.add_directory(format!("{name}/"), options())?;
                dirs.push((path, name));
            } else {
                ensure!(m.len() <= remaining, crate::FileIssue::BackupSize);
                zip.start_file(name, options())?;
                let size = io::copy(&mut File::open(path)?.take(remaining + 1), &mut zip)?;
                ensure!(size == m.len(), "备份过程中插件文件发生变化");
                remaining -= size;
                manifest.plugin_files += 1;
            }
        }
    }
    zip.start_file(MANIFEST, options())?;
    zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
    zip.finish()?.as_file().sync_all()?;
    // 包括回滚快照在内，只发布可通过同一套导入校验的备份。
    inspect_backup(temp.path())?;
    if snapshot {
        temp.persist_noclobber(destination)?;
    } else {
        temp.persist(destination)?;
    }
    Ok(manifest)
}

/// 检查和恢复走完全相同的读取路径。检查也读完整个压缩流以验证 CRC，
/// 不信任目录声明的大小；恢复只向全新临时目录写，绝不直接 extract 到用户目录。
fn unpack(path: &Path, stage: Option<&Path>) -> Result<(BackupManifest, AppConfig, Notebook)> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    ensure!(zip.len() <= MAX_ENTRIES, crate::FileIssue::BackupEntries);
    zip.validate_header_consistency()?;
    let mut files = Vec::new();
    let mut explicit = BTreeSet::new();
    let mut remaining = MAX_BYTES;
    let (mut manifest, mut config, mut notebook) = (None, None, None);
    let mut count = 0;
    let mut flow_count = 0;
    if let Some(root) = stage {
        fs::create_dir(root.join(PLUGINS))?;
    }
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.into_owned();
        let dir = entry.is_dir();
        let clean = name.strip_suffix('/').unwrap_or(&name);
        ensure!(
            !entry.is_symlink() && clean.split('/').all(valid_component),
            "非法备份路径：{name}"
        );
        let key = clean.to_lowercase();
        ensure!(explicit.insert(key.clone()), "重复备份条目：{name}");
        let size = entry.size();
        ensure!(size <= remaining, crate::FileIssue::BackupSize);
        remaining -= size;
        if dir {
            ensure!(
                size == 0 && (clean == PLUGINS || clean.starts_with("plugins/")),
                "非法目录：{name}"
            );
            ensure!(entry.take(1).read(&mut [0])? == 0, "目录不能携带数据");
            if let Some(root) = stage {
                fs::create_dir_all(root.join(clean))?;
            }
            continue;
        }
        files.push(key);
        let mut reader = (&mut entry).take(size + 1);
        if name.starts_with("plugins/") {
            count += 1;
            let copied = if let Some(root) = stage {
                let out = root.join(&name);
                fs::create_dir_all(out.parent().unwrap())?;
                let mut f = File::create_new(out)?;
                let n = io::copy(&mut reader, &mut f)?;
                f.sync_all()?;
                n
            } else {
                io::copy(&mut reader, &mut io::sink())?
            };
            ensure!(copied == size, "插件文件长度不符：{name}");
            continue;
        }
        ensure!(
            matches!(name.as_str(), MANIFEST | SETTINGS | NOTES) || name.starts_with("flow-notes/"),
            "未知备份文件：{name}"
        );
        let mut s = String::new();
        ensure!(
            reader.read_to_string(&mut s)? as u64 == size,
            "备份条目长度不符：{name}"
        );
        match name.as_str() {
            MANIFEST => {
                let m: BackupManifest =
                    serde_json::from_str(&s).context(crate::FileIssue::BackupManifest)?;
                ensure!(
                    m.format_version == 1,
                    "不支持的备份版本 {}",
                    m.format_version
                );
                manifest = Some(m);
                continue;
            }
            SETTINGS => config = Some(toml::from_str::<AppConfig>(&s).context(SETTINGS)?),
            NOTES => notebook = Some(toml::from_str::<Notebook>(&s).context(NOTES)?),
            _ => {
                Book::parse(name.strip_prefix("flow-notes/").unwrap(), &s)
                    .context(crate::FileIssue::BackupManifest)?;
                if let Some(root) = stage {
                    fs::create_dir_all(root.join(FLOW))?;
                }
                flow_count += 1;
            }
        }
        if let Some(root) = stage {
            let mut f = File::create_new(root.join(name))?;
            f.write_all(s.as_bytes())?;
            f.sync_all()?;
        }
    }
    // 只保存完整路径，在有序表中查找以“文件名/”开头的条目；
    // 先出现子文件、后出现同名父文件的压缩包也必须拒绝。
    for name in files {
        let prefix = format!("{name}/");
        ensure!(
            !explicit
                .range(prefix.clone()..)
                .next()
                .is_some_and(|key| key.starts_with(&prefix)),
            "文件与目录冲突：{name}"
        );
    }
    let m = manifest
        .context("缺少 manifest.json")
        .context(crate::FileIssue::BackupManifest)?;
    let notes = notebook
        .context("缺少 annotations.toml")
        .context(crate::FileIssue::BackupManifest)?;
    ensure!(
        m.plugin_files == count
            && m.annotation_books == notes.books.len()
            && m.flow_books.unwrap_or(0) == flow_count,
        crate::FileIssue::BackupManifest
    );
    if let Some(root) = stage
        && m.flow_books.is_some()
    {
        fs::create_dir_all(root.join(FLOW))?;
    }
    Ok((
        m,
        config
            .context("缺少 settings.toml")
            .context(crate::FileIssue::BackupManifest)?,
        notes,
    ))
}

fn import_into(root: &Path, source: &Path) -> Result<ImportResult> {
    let _guard = lock_data(root)?;
    let stage = tempfile::tempdir_in(root)?;
    let (manifest, config, notebook) = unpack(source, Some(stage.path()))?;
    let backups = root.join("backups");
    metadata(&backups)?;
    let ts = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let rollback_path = backups.join(format!("pre-import-{ts}.asakoviewbak"));
    export_from(root, &rollback_path, true).context("无法保存回滚快照，未执行导入")?;
    // 回滚快照也完成了本机配置的路径和内容校验。仍持有全局写锁，在安装前处理
    // 授权，避免另一进程或意外退出后的首次启动读到备份带来的可执行程序和许可。
    let config = localize_settings(root, stage.path(), config)?;
    install(root, stage.path())
        .with_context(|| format!("导入失败，可从 {} 恢复", rollback_path.display()))?;
    Ok(ImportResult {
        manifest,
        config,
        notebook,
        rollback_path,
    })
}

fn localize_settings(root: &Path, stage: &Path, config: AppConfig) -> Result<AppConfig> {
    let editor = AppConfig::load_locked(&root.join(SETTINGS))?.external_image_editor;
    if editor == config.external_image_editor
        && config.extension_grants.is_empty()
        && config.extension_home.is_none()
        && config.extension_overrides.is_empty()
    {
        // 解包只做只读校验。即使不需改授权，也要在暂存区完成旧格式迁移，
        // 确保返回给宿主的 ID 和原子安装到磁盘的 ID 完全相同。
        return AppConfig::load(&stage.join(SETTINGS));
    }
    // 备份能恢复扩展代码，但恢复前后的插件即便同名也可能已换过内容，必须重新授权。
    // 只改这几个字段，保留其他版本写入的未知选项；外部编辑器沿用本机用户的选择。
    let path = stage.join(SETTINGS);
    let mut settings: toml::Table = toml::from_str(&fs::read_to_string(&path)?)?;
    settings.remove("extension_grants");
    settings.remove("extension_home");
    settings.remove("extension_overrides");
    settings.remove("external_image_editor");
    if let Some(editor) = editor {
        settings.insert(
            "external_image_editor".into(),
            toml::Value::try_from(editor)?,
        );
    }
    crate::config::atomic_toml(&settings, &path)?;
    AppConfig::load(&path)
}

// 文件用同卷 rename 原子替换；Windows 不能覆盖非空目录，因此最后切换插件树。
// 任一操作失败即逆序复原，绝不把旧插件中已删除的脚本混入新版本。
fn install(root: &Path, stage: &Path) -> Result<()> {
    let old = stage.join("old");
    fs::create_dir(&old)?;
    let mut changed = vec![];
    let result = (|| -> Result<()> {
        for name in [SETTINGS, NOTES, FLOW, PLUGINS] {
            if name == FLOW && !stage.join(FLOW).try_exists()? {
                continue;
            }
            let dest = root.join(name);
            let existed = metadata(&dest)?.is_some();
            if existed {
                if matches!(name, PLUGINS | FLOW) {
                    fs::rename(&dest, old.join(name))?;
                } else {
                    fs::copy(&dest, old.join(name))?;
                }
            }
            changed.push((name, existed));
            fs::rename(stage.join(name), dest)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut failures = vec![];
        for (name, existed) in changed.into_iter().rev() {
            let dest = root.join(name);
            let restore = if existed {
                // Windows 不能用 rename 覆盖已安装的非空目录，先将新库移回暂存区。
                if dest.is_dir() {
                    fs::rename(&dest, stage.join(name))
                        .and_then(|_| fs::rename(old.join(name), dest))
                } else {
                    fs::rename(old.join(name), dest)
                }
            } else if dest.is_dir() {
                fs::remove_dir_all(dest)
            } else if dest.exists() {
                fs::remove_file(dest)
            } else {
                Ok(())
            };
            if let Err(e) = restore {
                failures.push(format!("{name}: {e}"));
            }
        }
        ensure!(
            failures.is_empty(),
            "{error}；部分文件回滚失败：{failures:?}"
        );
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests;

/// 路径不存在也是一种基线：确认后有别人新建同名文件，不能当成已同意覆盖。
pub type Version = (u64, SystemTime);
pub fn version(path: &Path) -> io::Result<Option<Version>> {
    match fs::metadata(path) {
        Ok(m) => Ok(Some((m.len(), m.modified()?))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
#[derive(Debug)]
pub struct Changed(pub PathBuf);
impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ctrl+Shift+S: {}", self.0.display())
    }
}
impl std::error::Error for Changed {}

/// 临时文件已回读、刷盘并关闭。每次短退避都使上一次校验失效，
/// 所以复查紧贴每次提交；版本冲突保留成品，其他失败仍由 TempPath 清理。
pub fn commit_checked(
    mut temp: tempfile::TempPath,
    target: &Path,
    expected: Option<Version>,
    check_source: impl Fn() -> bool,
) -> Result<Version> {
    let saved = version(&temp)?.context("missing stage")?;
    for attempt in 1..=5 {
        if !check_source() || !version(target).is_ok_and(|v| v == expected) {
            return Err(Changed(temp.keep()?).into());
        }
        let result = if expected.is_none() {
            temp.persist_noclobber(target)
        } else {
            temp.persist(target)
        };
        match result {
            Ok(()) => return Ok(saved),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(Changed(e.path.keep()?).into());
            }
            Err(e) if attempt < 5 && matches!(e.error.raw_os_error(), Some(5 | 32 | 33)) => {
                temp = e.path;
                std::thread::sleep(std::time::Duration::from_millis(40 * attempt));
            }
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}

// Shell 和 EXE 共用交接格式。tempfile 负责随机数、独占创建和错误回收。
pub const BATCH_HEADER: &str = "AsakoView-Batch/1";
const BATCH_PREFIX: &str = "asakoview-transfer-";
pub struct BatchFile(tempfile::TempPath);
impl BatchFile {
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn handoff(mut self) {
        self.0.disable_cleanup(true);
    }
}
pub fn batch_file(files: &[PathBuf]) -> io::Result<BatchFile> {
    let mut file = tempfile::Builder::new()
        .prefix(BATCH_PREFIX)
        .rand_bytes(24)
        .suffix(".avlist")
        .tempfile()?;
    writeln!(file, "{BATCH_HEADER}")?;
    for path in files {
        let text = path
            .to_str()
            .filter(|p| !p.contains(['\r', '\n']))
            .ok_or(io::ErrorKind::InvalidInput)?;
        writeln!(file, "{text}")?;
    }
    Ok(BatchFile(file.into_temp_path()))
}
pub fn batch_candidate(path: &Path) -> bool {
    path.parent() == Some(std::env::temp_dir().as_path())
        && path
            .file_name()
            .and_then(|p| p.to_str())
            .and_then(|s| s.strip_prefix(BATCH_PREFIX))
            .and_then(|s| s.strip_suffix(".avlist"))
            .is_some_and(|id| id.len() == 24 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

#[test]
fn two_processes_merge_real_settings_and_marks() -> Result<()> {
    use crate::annotation::{Annotation, Color, LocalMark, Mark, NativeLayer};
    use std::process::Command;
    let book = PathBuf::from("same.pdf");
    if let Some(root) = std::env::var_os("ASAKOVIEW_MERGE_TEST") {
        let root = PathBuf::from(root);
        let id = std::env::var("ASAKOVIEW_MERGE_ID")?.parse::<u64>()?;
        let mut settings = AppConfig::default();
        if id == 1 {
            settings.theme_id = "sepia".into();
        } else {
            settings.content_font_size = 29.;
        }
        settings.recent_files.push(format!("{id}.txt").into());
        let mark = LocalMark {
            annotation: Annotation {
                id,
                page: 0,
                color: Color::Amber,
                mark: Mark::Note {
                    position: (0., 0.),
                    text: id.to_string(),
                },
            },
            excerpt: String::new(),
        };
        let mut notes = Notebook::default();
        for path in [book, PathBuf::from(format!("{id}.pdf"))] {
            notes.books.insert(path.clone(), vec![mark.clone()]);
            notes.layers.insert(path, NativeLayer::default());
        }
        settings.merge_save(&AppConfig::default(), &root.join(SETTINGS))?;
        notes.merge_save(&Notebook::default(), &root.join(NOTES))?;
        let old = notes.clone();
        for list in notes.books.values_mut() {
            list[0].excerpt = format!("second {id}");
        }
        return notes.merge_save(&old, &root.join(NOTES));
    }
    let root = tempfile::tempdir()?;
    let start = |id: &str| {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "storage::two_processes_merge_real_settings_and_marks",
            ])
            .env("ASAKOVIEW_MERGE_TEST", root.path())
            .env("ASAKOVIEW_MERGE_ID", id)
            .spawn()
    };
    let mut a = start("1")?;
    let mut b = start("2")?;
    assert!(a.wait()?.success() && b.wait()?.success());
    let config = AppConfig::load(&root.path().join(SETTINGS))?;
    assert_eq!(
        (
            &*config.theme_id,
            config.content_font_size,
            config.recent_files.len()
        ),
        ("sepia", 29., 2)
    );
    let path = root.path().join(NOTES);
    let base = Notebook::load(&path)?;
    assert_eq!(base.books.len(), 3);
    assert_eq!(base.books[&book].len(), 2);
    assert!(
        base.books[&book]
            .iter()
            .all(|m| m.excerpt.starts_with("second"))
    );
    let mut a = base.clone();
    let mut b = base.clone();
    a.books.get_mut(&book).unwrap().remove(0);
    b.books.get_mut(&book).unwrap()[0].excerpt = "conflict".into();
    a.merge_save(&base, &path)?;
    assert!(
        b.merge_save(&base, &path)
            .unwrap_err()
            .is::<crate::annotation::MergeConflict>()
    );
    assert_eq!(Notebook::load(&path)?.books[&book].len(), 1);
    Ok(())
}

#[cfg(windows)]
#[test]
fn retry_requires_fresh_baseline() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let root = tempfile::tempdir()?;
    let path = root.path().join("target.txt");
    for change in [true, false] {
        fs::write(&path, "old")?;
        let expected = version(&path)?;
        let mut stage = tempfile::NamedTempFile::new_in(root.path())?;
        stage.write_all(b"local")?;
        let temp = stage.into_temp_path();
        let lock = File::options().read(true).share_mode(3).open(&path)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let dest = path.clone();
        let writer = std::thread::spawn(move || {
            commit_checked(temp, &dest, expected, || {
                let _ = tx.try_send(());
                true
            })
        });
        rx.recv()?;
        std::thread::sleep(std::time::Duration::from_millis(15));
        if change {
            fs::write(&path, "external")?;
        }
        drop(lock);
        let result = writer.join().unwrap();
        if change {
            let e = result.unwrap_err();
            assert_eq!(
                fs::read_to_string(&e.downcast_ref::<Changed>().unwrap().0)?,
                "local"
            );
            assert_eq!(fs::read_to_string(&path)?, "external");
        } else {
            assert_eq!(Some(result?), version(&path)?);
            assert_eq!(fs::read_to_string(&path)?, "local");
        }
    }
    Ok(())
}
