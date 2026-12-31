//! AppContainer-safe AsakoView plugin runtime & GitHub plugin market.
//!
//! Deliberately avoids `CreateJobObjectW` (winjob), `winreg` HKCU proxy reads,
//! and classic DPAPI (`CryptProtectData`). Instead, privileged desktop operations
//! (`reveal_dir`, `pick_folder`, `protect_bytes` / `unprotect_bytes`) delegate to
//! native UWP C++/WinRT callbacks (`AsakoUwpHostCallbacks`).

use crate::{AsakoBuffer, AsakoUwpHostCallbacks};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use rhai::{
    AST, Array, Dynamic, Engine, EvalAltResult, Map,
    serde::{from_dynamic, to_dynamic},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

#[derive(Clone, Copy)]
struct HostCallbacks(AsakoUwpHostCallbacks);

// SAFETY: C++/WinRT host guarantees callback functions are thread-safe and live
// until `asako_plugin_shutdown_host` is called.
unsafe impl Send for HostCallbacks {}
unsafe impl Sync for HostCallbacks {}

struct PluginState {
    plugins_dir: PathBuf,
    data_dir: PathBuf,
    callbacks: Option<HostCallbacks>,
    ast_cache: HashMap<PathBuf, Arc<AST>>,
}

static HOST_STATE: OnceLock<Mutex<Option<PluginState>>> = OnceLock::new();

fn host_mutex() -> &'static Mutex<Option<PluginState>> {
    HOST_STATE.get_or_init(|| Mutex::new(None))
}

#[derive(Debug, Default, Deserialize)]
struct RawManifest {
    #[serde(default)]
    api: Option<u32>,
    id: String,
    name: String,
    version: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    entry: Option<String>,
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    launcher: Option<String>,
    #[serde(default)]
    show_in_bar: Option<bool>,
    #[serde(default)]
    commands: Vec<RawCommand>,
    #[serde(default)]
    views: Vec<RawView>,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone)]
struct RawCommand {
    id: String,
    title: String,
    #[serde(default)]
    entry: Option<String>,
    #[serde(default)]
    placement: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone)]
struct RawTabStyle {
    #[serde(default)]
    accent: Option<String>,
    #[serde(default)]
    tint: Option<String>,
    #[serde(default)]
    badge: Option<String>,
    #[serde(default)]
    dot: Option<String>,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone)]
struct RawView {
    id: String,
    title: String,
    #[serde(default)]
    location: String,
    #[serde(default)]
    page: String,
    #[serde(default)]
    handler: Option<String>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    tab_style: Option<RawTabStyle>,
}

#[derive(Debug, Default, Deserialize, Serialize, Clone)]
struct RawTheme {
    id: String,
    name: String,
    canvas: String,
    chrome: String,
    surface: String,
    elevated: String,
    line: String,
    ink: String,
    muted: String,
    accent: String,
    soft: String,
}

#[derive(Debug, Serialize)]
struct ScannedPlugin {
    id: String,
    name: String,
    version: String,
    author: String,
    description: String,
    dir: String,
    api: u32,
    icon: String,
    launcher: String,
    show_in_bar: bool,
    has_script: bool,
    has_theme: bool,
    has_views: bool,
    theme: Option<RawTheme>,
    commands: Vec<RawCommand>,
    views: Vec<RawView>,
}

#[derive(Debug, Serialize)]
struct MarketItem {
    id: String,
    name: String,
    version: String,
    author: String,
    description: String,
    repo: String,
    branch: String,
    subpath: String,
    stars: u64,
    official: bool,
    tags: Vec<String>,
    icon: String,
}

#[derive(Debug, Deserialize)]
struct GhSearchResponse {
    #[serde(default)]
    items: Vec<GhRepo>,
}

#[derive(Debug, Default, Clone, Deserialize)]
struct GhRepo {
    full_name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    stargazers_count: u64,
    #[serde(default)]
    default_branch: Option<String>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn safe_rel_path(rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\\') || rel.contains(':') {
        return None;
    }
    let p = Path::new(rel);
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Normal(seg) => {
                let s = seg.to_str()?;
                if s.is_empty() || s.contains('\0') {
                    return None;
                }
                out.push(s);
            }
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

pub fn init_host(plugins_dir: &str, callbacks: Option<AsakoUwpHostCallbacks>) -> Result<()> {
    let pdir = PathBuf::from(plugins_dir);
    let ddir = pdir
        .parent()
        .map(|p| p.join("plugin-data"))
        .unwrap_or_else(|| pdir.join("_data"));
    fs::create_dir_all(&pdir)?;
    fs::create_dir_all(&ddir)?;

    let mut guard = host_mutex().lock().unwrap();
    *guard = Some(PluginState {
        plugins_dir: pdir,
        data_dir: ddir,
        callbacks: callbacks.map(HostCallbacks),
        ast_cache: HashMap::new(),
    });
    Ok(())
}

pub fn shutdown_host() {
    crate::plugin_net::clear_all_sessions();
    if let Ok(mut guard) = host_mutex().lock() {
        *guard = None;
    }
}

fn read_manifest(dir: &Path) -> Result<RawManifest> {
    let path = dir.join("plugin.toml");
    let raw = fs::read_to_string(&path).with_context(|| format!("missing {}", path.display()))?;
    ensure!(raw.len() <= 64 * 1024, "plugin.toml too large");
    let m: RawManifest = toml::from_str(&raw)?;
    ensure!(valid_id(&m.id), "invalid plugin id");
    Ok(m)
}

fn read_theme(dir: &Path, manifest: &RawManifest) -> Option<RawTheme> {
    let rel = manifest.theme.as_deref()?;
    let safe = safe_rel_path(rel)?;
    let raw = fs::read_to_string(dir.join(safe)).ok()?;
    if raw.len() > 32 * 1024 {
        return None;
    }
    toml::from_str::<RawTheme>(&raw).ok()
}

pub fn scan_json() -> Result<Vec<u8>> {
    let plugins_dir = {
        let mut guard = host_mutex().lock().unwrap();
        let state = guard.as_mut().context("plugin host not initialized")?;
        // A rescan follows manual file changes and in-place updates. Drop
        // compiled ASTs so an already-installed command cannot keep running
        // the previous script after its files were replaced.
        state.ast_cache.clear();
        state.plugins_dir.clone()
    };

    let mut list = Vec::new();
    if let Ok(entries) = fs::read_dir(&plugins_dir) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Ok(m) = read_manifest(&dir) else {
                continue;
            };
            let theme = read_theme(&dir, &m);
            let script_rel = m
                .entry
                .clone()
                .or_else(|| (!m.commands.is_empty()).then(|| "main.rhai".to_string()));
            let has_script = script_rel
                .as_deref()
                .and_then(safe_rel_path)
                .is_some_and(|r| dir.join(r).is_file());
            let has_theme = theme.is_some();
            let has_views = !m.views.is_empty();
            let show_in_bar = m
                .show_in_bar
                .unwrap_or(has_views || !m.commands.is_empty() || m.launcher.is_some());

            list.push(ScannedPlugin {
                id: m.id,
                name: m.name,
                version: m.version,
                author: m.author,
                description: m.description,
                dir: dir.to_string_lossy().into_owned(),
                api: m.api.unwrap_or(1),
                icon: m.icon.unwrap_or_default(),
                launcher: m.launcher.unwrap_or_default(),
                show_in_bar,
                has_script,
                has_theme,
                has_views,
                theme,
                commands: m.commands,
                views: m.views,
            });
        }
    }
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(serde_json::to_vec(&list)?)
}

pub(crate) fn rhai_err(e: impl std::fmt::Display) -> Box<EvalAltResult> {
    e.to_string().into()
}

fn han_count(s: &str) -> rhai::INT {
    s.chars()
        .filter(|&c| {
            matches!(
                c,
                '\u{3400}'..='\u{4dbf}'
                    | '\u{4e00}'..='\u{9fff}'
                    | '\u{f900}'..='\u{faff}'
                    | '\u{20000}'..='\u{2fa1f}'
                    | '\u{30000}'..='\u{3347f}'
            )
        })
        .count() as rhai::INT
}

pub(crate) fn ensure_scoped(path: &Path, allowed_roots: &[PathBuf]) -> Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        allowed_roots.first().context("no sandbox root")?.join(path)
    };
    let clean_target = abs.components().fold(PathBuf::new(), |mut acc, c| {
        match c {
            Component::ParentDir => {
                acc.pop();
            }
            Component::CurDir => {}
            other => acc.push(other),
        }
        acc
    });
    for root in allowed_roots {
        let rc = root.components().fold(PathBuf::new(), |mut acc, c| {
            match c {
                Component::ParentDir => {
                    acc.pop();
                }
                Component::CurDir => {}
                other => acc.push(other),
            }
            acc
        });
        if clean_target.starts_with(&rc) {
            return Ok(clean_target);
        }
    }
    bail!("UWP 沙盒拦截：插件文件访问被限制在插件私有目录内");
}

fn build_engine(
    plugin_id: &str,
    allowed_roots: Vec<PathBuf>,
    callbacks: Option<HostCallbacks>,
) -> Engine {
    let mut engine = Engine::new();
    // Gallery plugins parse multi-megabyte HTML in Rhai, where the old 500k
    // operation cap could abort perfectly valid pages. Match the desktop host and
    // leave operations unlimited; call depth stays bounded so recursion cannot
    // exhaust the native stack. Plugins remain user-installed trusted scripts.
    engine.set_max_operations(0);
    engine.set_max_call_levels(64);

    // String & JSON/TOML helpers
    engine.register_fn("han_count", han_count);
    engine.register_fn("non_blank_count", |s: &str| {
        s.chars().filter(|c| !c.is_whitespace()).count() as rhai::INT
    });
    engine.register_fn(
        "json_parse",
        |s: &str| -> Result<Dynamic, Box<EvalAltResult>> {
            to_dynamic(serde_json::from_str::<serde_json::Value>(s).map_err(rhai_err)?)
        },
    );
    engine.register_fn(
        "json_stringify",
        |v: Dynamic| -> Result<String, Box<EvalAltResult>> {
            serde_json::to_string(&from_dynamic::<serde_json::Value>(&v)?).map_err(rhai_err)
        },
    );
    engine.register_fn(
        "toml_parse",
        |s: &str| -> Result<Dynamic, Box<EvalAltResult>> {
            to_dynamic(toml::from_str::<toml::Value>(s).map_err(rhai_err)?)
        },
    );
    engine.register_fn(
        "toml_stringify",
        |v: Dynamic| -> Result<String, Box<EvalAltResult>> {
            toml::to_string_pretty(&from_dynamic::<toml::Value>(&v)?).map_err(rhai_err)
        },
    );
    engine.register_fn("path_join", |base: &str, part: &str| {
        Path::new(base).join(part).to_string_lossy().into_owned()
    });
    engine.register_fn("now_unix", || {
        time::OffsetDateTime::now_utc().unix_timestamp() as rhai::INT
    });
    engine.register_fn("now_iso", || {
        let now = time::OffsetDateTime::now_utc();
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            now.year(),
            now.month() as u8,
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        )
    });

    // HTTPS API, downloads and per-plugin cookie sessions.
    crate::plugin_net::register(&mut engine, plugin_id, &allowed_roots);

    // Sandboxed FS operations (scoped to plugin dir + plugin-data dir)
    let r1 = allowed_roots.clone();
    engine.register_fn(
        "fs_read",
        move |p: &str| -> Result<String, Box<EvalAltResult>> {
            let safe = ensure_scoped(Path::new(p), &r1).map_err(rhai_err)?;
            fs::read_to_string(safe).map_err(rhai_err)
        },
    );
    let r2 = allowed_roots.clone();
    engine.register_fn(
        "fs_write",
        move |p: &str, text: &str| -> Result<(), Box<EvalAltResult>> {
            let safe = ensure_scoped(Path::new(p), &r2).map_err(rhai_err)?;
            if let Some(parent) = safe.parent() {
                fs::create_dir_all(parent).map_err(rhai_err)?;
            }
            fs::write(safe, text).map_err(rhai_err)
        },
    );
    let r3 = allowed_roots.clone();
    engine.register_fn("fs_exists", move |p: &str| -> bool {
        ensure_scoped(Path::new(p), &r3)
            .ok()
            .is_some_and(|s| s.exists())
    });
    let r4 = allowed_roots.clone();
    engine.register_fn(
        "fs_list",
        move |p: &str| -> Result<Array, Box<EvalAltResult>> {
            let safe = ensure_scoped(Path::new(p), &r4).map_err(rhai_err)?;
            let mut names = Vec::new();
            for entry in fs::read_dir(safe).map_err(rhai_err)? {
                let e = entry.map_err(rhai_err)?;
                names.push(Dynamic::from(e.path().to_string_lossy().into_owned()));
            }
            Ok(names)
        },
    );
    let r5 = allowed_roots.clone();
    engine.register_fn(
        "fs_mkdir",
        move |p: &str| -> Result<(), Box<EvalAltResult>> {
            let safe = ensure_scoped(Path::new(p), &r5).map_err(rhai_err)?;
            fs::create_dir_all(safe).map_err(rhai_err)
        },
    );
    let r6 = allowed_roots.clone();
    engine.register_fn(
        "fs_remove",
        move |p: &str| -> Result<(), Box<EvalAltResult>> {
            let safe = ensure_scoped(Path::new(p), &r6).map_err(rhai_err)?;
            if safe.is_dir() {
                fs::remove_dir_all(safe)
            } else {
                fs::remove_file(safe)
            }
            .map_err(rhai_err)
        },
    );

    let r7 = allowed_roots.clone();
    engine.register_fn(
        "fs_read_chunk",
        move |p: &str, offset: rhai::INT, length: rhai::INT| -> Result<Map, Box<EvalAltResult>> {
            let safe = ensure_scoped(Path::new(p), &r7).map_err(rhai_err)?;
            let offset = u64::try_from(offset).map_err(|_| rhai_err("文件偏移必须是非负整数"))?;
            let length = u64::try_from(length).map_err(|_| rhai_err("读取长度必须是正整数"))?;
            if length == 0 || length > (1 << 20) {
                return Err(rhai_err("读取长度必须在 1 到 1048576 之间"));
            }
            let mut file =
                fs::File::open(&safe).map_err(|e| rhai_err(format!("无法打开文件：{e}")))?;
            let size = file
                .metadata()
                .map_err(|e| rhai_err(format!("无法读取文件信息：{e}")))?
                .len();
            if offset > size {
                return Err(rhai_err("文件偏移越界"));
            }
            let wanted = length.min(size - offset);
            let mut bytes = vec![0u8; wanted as usize];
            file.seek(SeekFrom::Start(offset))
                .map_err(|e| rhai_err(format!("无法定位文件：{e}")))?;
            file.read_exact(&mut bytes)
                .map_err(|e| rhai_err(format!("读取文件失败：{e}")))?;
            let mut out = Map::new();
            out.insert(
                "base64".into(),
                Dynamic::from(BASE64_STANDARD.encode(&bytes)),
            );
            out.insert("offset".into(), Dynamic::from(offset as rhai::INT));
            out.insert(
                "size".into(),
                Dynamic::from(i64::try_from(size).map_err(|_| rhai_err("文件过大"))?),
            );
            Ok(out)
        },
    );

    let r8 = allowed_roots;
    engine.register_fn(
        "fs_append",
        move |p: &str, text: &str| -> Result<(), Box<EvalAltResult>> {
            let safe = ensure_scoped(Path::new(p), &r8).map_err(rhai_err)?;
            if let Some(parent) = safe.parent() {
                fs::create_dir_all(parent).map_err(rhai_err)?;
            }
            let mut file = fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&safe)
                .map_err(rhai_err)?;
            file.write_all(text.as_bytes()).map_err(rhai_err)
        },
    );

    engine.register_fn("env_get", |name: &str| {
        std::env::var(name).unwrap_or_default()
    });

    // UWP native host callbacks (replace explorer.exe & powershell.exe FolderPicker!)
    let cb_reveal = callbacks;
    engine.register_fn(
        "reveal_dir",
        move |path: &str| -> Result<(), Box<EvalAltResult>> {
            let Some(cb) = cb_reveal else {
                return Err(rhai_err("宿主未注册 reveal_dir 回调"));
            };
            let Some(f) = cb.0.reveal_dir_utf8 else {
                return Err(rhai_err("宿主未实现 reveal_dir"));
            };
            let rc = unsafe { f(cb.0.user_data, path.as_ptr(), path.len()) };
            if rc == 0 {
                Ok(())
            } else {
                Err(rhai_err(format!("reveal_dir 失败 ({rc})")))
            }
        },
    );

    let cb_pick = callbacks;
    engine.register_fn(
        "pick_folder",
        move |prompt: &str| -> Result<String, Box<EvalAltResult>> {
            let Some(cb) = cb_pick else {
                return Err(rhai_err("宿主未注册 pick_folder 回调"));
            };
            let Some(f) = cb.0.pick_folder_utf8 else {
                return Err(rhai_err("宿主未实现 pick_folder"));
            };
            let mut out = AsakoBuffer {
                ptr: std::ptr::null_mut(),
                len: 0,
                cap: 0,
            };
            let rc = unsafe { f(cb.0.user_data, prompt.as_ptr(), prompt.len(), &mut out) };
            if rc != 0 || out.ptr.is_null() {
                return Ok(String::new());
            }
            let s = unsafe {
                let bytes = std::slice::from_raw_parts(out.ptr, out.len);
                let txt = String::from_utf8_lossy(bytes).into_owned();
                // Buffer was allocated by Rust via asako_ffi_alloc or C++ callback; free via Rust vec if cap > 0
                if out.cap > 0 {
                    drop(Vec::from_raw_parts(out.ptr, out.len, out.cap));
                }
                txt
            };
            Ok(s)
        },
    );

    // Explicitly disabled external process APIs in UWP AppContainer
    engine.register_fn(
        "exec",
        |_program: &str, _args: Array| -> Result<Map, Box<EvalAltResult>> {
            Err(rhai_err(
                "UWP AppContainer 沙盒禁止执行外部进程，请改用 reveal_dir / pick_folder 等宿主接口",
            ))
        },
    );
    engine.register_fn("shell", |_line: &str| -> Result<Map, Box<EvalAltResult>> {
        Err(rhai_err(
            "UWP AppContainer 沙盒禁止调用 shell/cmd/powershell",
        ))
    });

    engine
}

/// Build the Rhai context object. Extra host paths are injected only into missing
/// keys, and a non-object context becomes `message` so plugins can still read it.
/// Command/view metadata already supplied by the C++ host is left untouched.
fn inject_script_context(
    raw: serde_json::Value,
    plugin_dir: &Path,
    plugin_data_dir: &Path,
    data_dir: &Path,
) -> serde_json::Value {
    let mut map = match raw {
        serde_json::Value::Object(map) => map,
        other => {
            let mut map = serde_json::Map::new();
            map.insert("message".to_string(), other);
            map
        }
    };
    if !map.contains_key("plugin_dir") {
        map.insert(
            "plugin_dir".to_string(),
            serde_json::Value::String(plugin_dir.to_string_lossy().into_owned()),
        );
    }
    if !map.contains_key("plugin_data_dir") {
        map.insert(
            "plugin_data_dir".to_string(),
            serde_json::Value::String(plugin_data_dir.to_string_lossy().into_owned()),
        );
    }
    if !map.contains_key("data_dir") {
        map.insert(
            "data_dir".to_string(),
            serde_json::Value::String(data_dir.to_string_lossy().into_owned()),
        );
    }
    serde_json::Value::Object(map)
}

pub fn run_command(plugin_id: &str, command_id: &str, ctx_json: &str) -> Result<Vec<u8>> {
    ensure!(valid_id(plugin_id), "invalid plugin id");

    let (plugin_dir, data_dir, data_root, callbacks, cached_ast) = {
        let guard = host_mutex().lock().unwrap();
        let st = guard.as_ref().context("plugin host not initialized")?;
        let pdir = st.plugins_dir.join(plugin_id);
        let ddir = st.data_dir.join(plugin_id);
        let script_hint = pdir.join("main.rhai");
        let cached = st.ast_cache.get(&script_hint).cloned();
        (pdir, ddir, st.data_dir.clone(), st.callbacks, cached)
    };

    // Locate directory matching plugin_id (folder name may differ from id)
    let actual_dir = if plugin_dir.join("plugin.toml").is_file() {
        plugin_dir
    } else {
        let parent = plugin_dir.parent().context("missing plugins dir")?;
        let mut found = None;
        for entry in fs::read_dir(parent)?.flatten() {
            let p = entry.path();
            if p.is_dir()
                && let Ok(m) = read_manifest(&p)
                && m.id == plugin_id
            {
                found = Some(p);
                break;
            }
        }
        found.context("plugin not found")?
    };

    let manifest = read_manifest(&actual_dir)?;
    let entry_fn: String = if let Some(cmd) = manifest.commands.iter().find(|c| c.id == command_id)
    {
        cmd.entry.clone().unwrap_or_else(|| cmd.id.clone())
    } else if manifest
        .views
        .iter()
        .any(|v| v.handler.as_deref() == Some(command_id))
    {
        command_id.to_string()
    } else {
        bail!("command or view handler not found: {command_id}");
    };
    let script_rel = manifest.entry.as_deref().unwrap_or("main.rhai");
    let script_path = actual_dir.join(safe_rel_path(script_rel).context("invalid script path")?);
    ensure!(script_path.is_file(), "script file not found");

    fs::create_dir_all(&data_dir)?;
    let engine = build_engine(
        plugin_id,
        vec![actual_dir.clone(), data_dir.clone()],
        callbacks,
    );

    let ast = if let Some(c) = cached_ast {
        c
    } else {
        let src = fs::read_to_string(&script_path)?;
        let compiled = Arc::new(engine.compile(&src).map_err(|e| anyhow::anyhow!("{e}"))?);
        if let Ok(mut guard) = host_mutex().lock()
            && let Some(st) = guard.as_mut()
        {
            st.ast_cache.insert(script_path.clone(), compiled.clone());
        }
        compiled
    };

    let raw_ctx: serde_json::Value =
        serde_json::from_str(ctx_json).unwrap_or(serde_json::Value::Object(Default::default()));
    let ctx_val = inject_script_context(raw_ctx, &actual_dir, &data_dir, &data_root);
    let ctx_dyn = to_dynamic(ctx_val).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut scope = rhai::Scope::new();
    let result: Dynamic = engine
        .call_fn(&mut scope, &ast, &entry_fn, (ctx_dyn,))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let json_val: serde_json::Value = from_dynamic(&result).unwrap_or_else(
        |_| serde_json::json!({ "action": "toast", "message": result.to_string() }),
    );
    Ok(serde_json::to_vec(&json_val)?)
}

const OFFICIAL_REPO: &str = "AsaMisogi/Asako-View";
const MARKET_TOPIC_PAGE: &str = "https://github.com/topics/asakoview-plugin";
const MARKET_API_SEARCH: &str = "https://api.github.com/search/repositories?q=topic:asakoview-plugin&sort=updated&order=desc&per_page=100&page=";
const MARKET_MAX_PAGES: usize = 3;
const MARKET_MAX_CANDIDATES: usize = 24;

/// 官方示例的元数据与桌面版 `plugins/<id>/plugin.toml` 保持一致；示例本身
/// 仍由 UWP 本地打包资产离线安装，不依赖网络。
fn builtin_samples() -> Vec<MarketItem> {
    vec![
        MarketItem {
            id: "draft".into(),
            name: "Draft · 二维图纸".into(),
            version: "1.0.0".into(),
            author: "AsakoView".into(),
            description: "离线查看文本 DXF 的直线、圆、圆弧和直段轻量多段线。可切换图层、两点测距，内置相机图纸示例。".into(),
            repo: OFFICIAL_REPO.into(),
            branch: "main".into(),
            subpath: "plugins/draft".into(),
            stars: 0,
            official: true,
            tags: vec!["Web 视图".into()],
            icon: "M3 3H21V21H3ZM3 16L16 3M9 21L21 9M7 12L9 14M11 8L13 10M15 4L17 6".into(),
        },
        MarketItem {
            id: "orbit".into(),
            name: "Orbit · 模型工作台".into(),
            version: "1.0.0".into(),
            author: "AsakoView".into(),
            description: "在独立标签页里旋转、缩放和检查 OBJ 网格。内置示例模型，可离线使用。".into(),
            repo: OFFICIAL_REPO.into(),
            branch: "main".into(),
            subpath: "plugins/orbit".into(),
            stars: 0,
            official: true,
            tags: vec!["Web 视图".into()],
            icon: "M12 2 22 7.5V17L12 22 2 17V7.5ZM2 7.5 12 13 22 7.5M12 13V22M7 5 17 10.5".into(),
        },
        MarketItem {
            id: "pulse".into(),
            name: "Pulse · 发布动态".into(),
            version: "1.0.0".into(),
            author: "AsakoView".into(),
            description: "在右侧栏查看 AsakoView 的公开版本记录。连接 GitHub 后每分钟更新，可随时暂停。需 AsakoView 1.3.2 或更高版本。".into(),
            repo: OFFICIAL_REPO.into(),
            branch: "main".into(),
            subpath: "plugins/pulse".into(),
            stars: 0,
            official: true,
            tags: vec!["Rhai 脚本".into(), "Web 视图".into()],
            icon: "M2 12H6L9 4L14 20L17 12H22".into(),
        },
        MarketItem {
            id: "markdown-quote".into(),
            name: "Markdown 摘录".into(),
            version: "1.0.0".into(),
            author: "AsakoView".into(),
            description: "将划词整理为带书名、页码的引用，或快速统计中文与字符数。".into(),
            repo: OFFICIAL_REPO.into(),
            branch: "main".into(),
            subpath: "plugins/markdown-quote".into(),
            stars: 0,
            official: true,
            tags: vec!["Rhai 脚本".into()],
            icon: "M4 6H10V12L6 18H3L6 12H4ZM15 6H21V12L17 18H14L17 12H15Z".into(),
        },
        MarketItem {
            id: "matcha-paper-theme".into(),
            name: "抹茶宣纸 Matcha Paper".into(),
            version: "1.0.0".into(),
            author: "AsakoView".into(),
            description: "米白纸面、苔绿边栏与深松墨色，为长时间阅读调配。".into(),
            repo: OFFICIAL_REPO.into(),
            branch: "main".into(),
            subpath: "plugins/matcha-paper-theme".into(),
            stars: 0,
            official: true,
            tags: vec!["主题".into()],
            icon: String::new(),
        },
    ]
}

/// ureq 只开启了 `native-tls-no-default` 特性，默认 provider 仍是 Rustls，
/// 不显式设置会导致所有 HTTPS 请求报 "provider Rustls requires feature"。
/// 统一走 Windows 原生 TLS（schannel）与系统根证书，AppContainer 内可用。
fn https_agent(timeout: Duration) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .tls_config(tls)
        .build()
        .into()
}

fn market_agent() -> ureq::Agent {
    https_agent(Duration::from_secs(10))
}

fn http_get_limited(
    agent: &ureq::Agent,
    url: &str,
    accept: &str,
    max_bytes: usize,
) -> std::result::Result<(u16, Vec<u8>), String> {
    match agent
        .get(url)
        .header("User-Agent", "AsakoView-UWP/0.1")
        .header("Accept", accept)
        .call()
    {
        Ok(mut resp) => {
            let status = resp.status().as_u16();
            let mut body = Vec::new();
            resp.body_mut()
                .as_reader()
                .take((max_bytes + 1) as u64)
                .read_to_end(&mut body)
                .map_err(|e| e.to_string())?;
            if body.len() > max_bytes {
                return Err("响应超过大小限制".into());
            }
            Ok((status, body))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// 与桌面版 `market::repository` 相同的仓库名校验；页面里提取到的路径只有
/// 通过这里才会被当作 owner/repo 使用，绝不跟随任意外链。
fn repository(input: &str) -> Option<String> {
    let s = input.trim().trim_end_matches('/');
    let s = s.strip_prefix("https://github.com/").unwrap_or(s);
    let s = s.strip_suffix(".git").unwrap_or(s);
    let (owner, repo) = s.split_once('/')?;
    if owner.len() > 39
        || repo.len() > 100
        || owner.starts_with('-')
        || !owner
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        || !repo
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        || owner.is_empty()
        || matches!(repo, "" | "." | "..")
        || owner == "topics"
    {
        return None;
    }
    Some(s.to_owned())
}

/// 桌面版 `market::candidates` 的移植：GitHub 先后使用 hovercard 与仓库标题
/// 卡片，两种标记都要识别。
fn topic_candidates(html: &str) -> Vec<String> {
    let mut repos = Vec::new();
    let mut seen = HashSet::new();
    for tag in html
        .split('<')
        .filter_map(|s| s.split_once('>').map(|(tag, _)| tag))
    {
        let attr = |key: &str| {
            let rest = tag.split_once(key)?.1;
            let quote = rest.chars().next()?;
            matches!(quote, '"' | '\'').then_some(())?;
            rest[1..].split_once(quote).map(|p| p.0)
        };
        let path = if attr("data-hovercard-type=") == Some("repository") {
            attr("data-hovercard-url=").and_then(|s| s.strip_suffix("/hovercard"))
        } else if tag.contains("REPOSITORY_CARD")
            || tag.contains("REPOSITORY_NAME_HEADING")
            || tag.contains("text-bold wb-break-word")
        {
            attr("href=")
        } else {
            None
        };
        if let Some(repo) = path.and_then(|p| p.strip_prefix('/')).and_then(repository)
            && seen.insert(repo.to_ascii_lowercase())
        {
            repos.push(repo);
        }
    }
    repos
}

fn fetch_search_page(
    agent: &ureq::Agent,
    page: usize,
) -> std::result::Result<GhSearchResponse, String> {
    let url = format!("{MARKET_API_SEARCH}{page}");
    let (status, body) = http_get_limited(agent, &url, "application/vnd.github+json", 2 << 20)?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    serde_json::from_slice::<GhSearchResponse>(&body).map_err(|e| e.to_string())
}

fn fetch_market_manifest(agent: &ureq::Agent, repo: &str, branch: &str) -> Option<String> {
    let branch = if branch.trim().is_empty() {
        "HEAD"
    } else {
        branch.trim()
    };
    let raw = format!(
        "https://raw.githubusercontent.com/{repo}/{}/plugin.toml",
        encode_url_path(branch)
    );
    let candidates = [
        raw.clone(),
        format!("https://gh-proxy.org/{raw}"),
        format!("https://ghfast.top/{raw}"),
    ];
    for url in candidates {
        if let Ok((status, body)) = http_get_limited(agent, &url, "*/*", 64 * 1024)
            && (200..300).contains(&status)
            && !body.is_empty()
        {
            return Some(String::from_utf8_lossy(&body).into_owned());
        }
    }
    None
}

fn parse_market_manifest(text: &str) -> Option<RawManifest> {
    if text.len() > 64 * 1024 {
        return None;
    }
    let m: RawManifest = toml::from_str(text).ok()?;
    if !valid_id(&m.id) || m.name.trim().is_empty() || m.version.trim().is_empty() {
        return None;
    }
    if !matches!(m.api.unwrap_or(1), 1 | 2) {
        return None;
    }
    let has_capability =
        m.entry.is_some() || m.theme.is_some() || !m.commands.is_empty() || !m.views.is_empty();
    has_capability.then_some(m)
}

fn market_tags(m: &RawManifest) -> Vec<String> {
    let mut tags = Vec::new();
    if m.entry.is_some() || !m.commands.is_empty() {
        tags.push("Rhai 脚本".to_string());
    }
    if !m.views.is_empty() {
        tags.push("Web 视图".to_string());
    }
    if m.theme.is_some() {
        tags.push("主题".to_string());
    }
    if tags.is_empty() {
        tags.push("社区插件".to_string());
    }
    tags
}

/// 原版 `market::parse` 会列出清单声明的入口文件并逐个校验存在性。
/// 返回空列表代表没有任何可用入口，调用方应跳过这个仓库。
fn market_entry_files(m: &RawManifest) -> Option<Vec<String>> {
    let mut files: Vec<String> = Vec::new();
    for view in &m.views {
        if safe_rel_path(&view.page).is_none() {
            return None;
        }
        files.push(view.page.clone());
    }
    if let Some(theme) = &m.theme {
        if safe_rel_path(theme).is_none() {
            return None;
        }
        files.push(theme.clone());
    }
    if m.entry.is_some() || !m.commands.is_empty() {
        let entry = m.entry.clone().unwrap_or_else(|| "main.rhai".to_string());
        if safe_rel_path(&entry).is_none() {
            return None;
        }
        files.push(entry);
    }
    files.sort();
    files.dedup();
    (!files.is_empty()).then_some(files)
}

fn encode_url_path(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn market_file_exists(agent: &ureq::Agent, repo: &str, branch: &str, rel: &str) -> bool {
    let branch = if branch.trim().is_empty() {
        "HEAD"
    } else {
        branch.trim()
    };
    let raw = format!(
        "https://raw.githubusercontent.com/{repo}/{}/{}",
        encode_url_path(branch),
        encode_url_path(rel)
    );
    let candidates = [
        raw.clone(),
        format!("https://gh-proxy.org/{raw}"),
        format!("https://ghfast.top/{raw}"),
    ];
    for url in candidates {
        if let Ok(resp) = agent
            .head(&url)
            .header("User-Agent", "AsakoView-UWP/0.1")
            .call()
        {
            let status = resp.status().as_u16();
            if (200..300).contains(&status) {
                return true;
            }
            if status == 404 {
                return false;
            }
        }
    }
    false
}

/// 原版市场发现源：GitHub Search API 的 `topic:asakoview-plugin`，按最近更新
/// 排序；API 被限流或不可达时退回抓取 topic 的 HTML 页面。结果只保留
/// `owner/repo` 并在后续逐个读取根目录 `plugin.toml` 清单。
fn discover_market_repos(agent: &ureq::Agent) -> Vec<GhRepo> {
    let mut found: Vec<GhRepo> = Vec::new();
    let mut seen = HashSet::new();
    let mut api_failed = false;

    for page in 1..=MARKET_MAX_PAGES {
        if found.len() >= MARKET_MAX_CANDIDATES {
            break;
        }
        match fetch_search_page(agent, page) {
            Ok(parsed) => {
                let count = parsed.items.len();
                for repo in parsed.items {
                    if repository(&repo.full_name).as_deref() != Some(repo.full_name.as_str()) {
                        continue;
                    }
                    if repo.full_name.eq_ignore_ascii_case(OFFICIAL_REPO) {
                        continue;
                    }
                    if seen.insert(repo.full_name.to_ascii_lowercase()) {
                        found.push(repo);
                    }
                }
                if count < 100 {
                    break;
                }
            }
            Err(_) => {
                api_failed = true;
                break;
            }
        }
    }

    if !api_failed {
        return found;
    }

    // API 限流/无法连接：退回 GitHub topic 页面解析。
    for page in 1..=MARKET_MAX_PAGES {
        if found.len() >= MARKET_MAX_CANDIDATES {
            break;
        }
        let url = format!("{MARKET_TOPIC_PAGE}?page={page}");
        let Ok((status, body)) = http_get_limited(agent, &url, "*/*", 2 << 20) else {
            break;
        };
        if !(200..300).contains(&status) {
            break;
        }
        let html = String::from_utf8_lossy(&body);
        let candidates = topic_candidates(&html);
        if candidates.is_empty() {
            break;
        }
        let mut added_this_page = 0usize;
        for repo in candidates {
            if repo.eq_ignore_ascii_case(OFFICIAL_REPO) || !seen.insert(repo.to_ascii_lowercase()) {
                continue;
            }
            found.push(GhRepo {
                full_name: repo,
                ..Default::default()
            });
            added_this_page += 1;
            if found.len() >= MARKET_MAX_CANDIDATES {
                break;
            }
        }
        if added_this_page == 0 {
            break;
        }
    }
    found
}

pub fn market_discover_json() -> Result<Vec<u8>> {
    let mut items = builtin_samples();
    let agent = market_agent();
    let repos = discover_market_repos(&agent);
    let mut seen_ids: HashSet<String> = items
        .iter()
        .map(|item| item.id.to_ascii_lowercase())
        .collect();

    for repo in repos.into_iter().take(MARKET_MAX_CANDIDATES) {
        if !seen_ids.insert(format!("repo:{}", repo.full_name.to_ascii_lowercase())) {
            continue;
        }
        let branch = repo
            .default_branch
            .clone()
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| "HEAD".into());
        let Some(manifest_text) = fetch_market_manifest(&agent, &repo.full_name, &branch) else {
            continue;
        };
        let Some(m) = parse_market_manifest(&manifest_text) else {
            continue;
        };
        let Some(entry_files) = market_entry_files(&m) else {
            continue;
        };
        if !entry_files
            .iter()
            .all(|f| market_file_exists(&agent, &repo.full_name, &branch, f))
        {
            continue;
        }
        if !seen_ids.insert(format!("id:{}", m.id.to_ascii_lowercase())) {
            continue;
        }
        let fallback_author = repo.full_name.split('/').next().unwrap_or("").to_string();
        let author = if m.author.trim().is_empty() {
            fallback_author
        } else {
            m.author.clone()
        };
        let description = if m.description.trim().is_empty() {
            repo.description
                .clone()
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| "GitHub 社区插件".into())
        } else {
            m.description.clone()
        };
        items.push(MarketItem {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            author,
            description,
            repo: repo.full_name.clone(),
            branch,
            subpath: String::new(),
            stars: repo.stargazers_count,
            official: false,
            tags: market_tags(&m),
            icon: m.icon.clone().unwrap_or_default(),
        });
    }

    Ok(serde_json::to_vec(&items)?)
}

fn normalize_repo_spec(raw: &str, branch_override: &str) -> Result<(String, String, String)> {
    let trimmed = raw.trim().trim_end_matches('/');
    // Match official sample shorthand
    for s in builtin_samples() {
        if trimmed.eq_ignore_ascii_case(&s.id) {
            return Ok((s.repo, s.branch, s.subpath));
        }
    }
    let clean = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
        .unwrap_or(trimmed);

    let parts: Vec<&str> = clean.split('/').filter(|p| !p.is_empty()).collect();
    ensure!(parts.len() >= 2, "仓库地址格式应为 作者/仓库名");
    let owner = parts[0];
    let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
    ensure!(valid_id(owner) && valid_id(repo), "仓库名包含非法字符");

    let mut branch = if !branch_override.trim().is_empty() {
        branch_override.trim().to_string()
    } else {
        "HEAD".to_string()
    };
    let mut subpath = String::new();
    if parts.len() >= 4 && parts[2] == "tree" {
        branch = parts[3].to_string();
        if parts.len() > 4 {
            subpath = parts[4..].join("/");
        }
    }
    Ok((format!("{owner}/{repo}"), branch, subpath))
}

fn mirror_urls(raw_url: &str, mirror_mode: u32) -> Vec<String> {
    // 0 = 中国大陆优先 (gh-proxy.org -> ghfast.top -> GitHub 直连)
    // 1 = 仅 GitHub 直连
    // 2 = 仅加速镜像
    match mirror_mode {
        1 => vec![raw_url.to_string()],
        2 => vec![
            format!("https://gh-proxy.org/{raw_url}"),
            format!("https://ghfast.top/{raw_url}"),
        ],
        _ => vec![
            format!("https://gh-proxy.org/{raw_url}"),
            format!("https://ghfast.top/{raw_url}"),
            raw_url.to_string(),
        ],
    }
}

fn download_bytes_with_mirrors(
    raw_url: &str,
    mirror_mode: u32,
    max_bytes: usize,
    timeout_secs: u64,
) -> Result<Vec<u8>> {
    let agent = https_agent(Duration::from_secs(timeout_secs));
    let mut errors = Vec::new();
    for candidate in mirror_urls(raw_url, mirror_mode) {
        match agent
            .get(&candidate)
            .header("User-Agent", "AsakoView-UWP/0.1")
            .call()
        {
            Ok(mut resp) if resp.status().is_success() => {
                let mut buf = Vec::new();
                if resp
                    .body_mut()
                    .as_reader()
                    .take((max_bytes + 1) as u64)
                    .read_to_end(&mut buf)
                    .is_ok()
                    && buf.len() <= max_bytes
                {
                    return Ok(buf);
                }
                errors.push(format!(
                    "{candidate}: 内容读取失败或超过 {} MiB",
                    max_bytes / (1024 * 1024)
                ));
            }
            Ok(resp) => {
                errors.push(format!("{candidate}: HTTP {}", resp.status().as_u16()));
            }
            Err(e) => {
                errors.push(format!("{candidate}: {e}"));
            }
        }
    }
    bail!("全部下载线路失败：{}", errors.join(" | "))
}

#[allow(dead_code)]
pub fn market_install(repo_or_id: &str, branch_override: &str) -> Result<String> {
    market_install_ex(repo_or_id, branch_override, 0)
}

pub fn market_install_ex(
    repo_or_id: &str,
    branch_override: &str,
    mirror_mode: u32,
) -> Result<String> {
    let plugins_dir = {
        let guard = host_mutex().lock().unwrap();
        guard
            .as_ref()
            .context("plugin host not initialized")?
            .plugins_dir
            .clone()
    };

    let (repo, branch, subpath) = normalize_repo_spec(repo_or_id, branch_override)?;
    let url = format!(
        "https://codeload.github.com/{repo}/zip/{}",
        encode_url_path(&branch)
    );
    let max_zip = if subpath.is_empty() {
        16 << 20
    } else {
        48 << 20
    };
    let zip_bytes = download_bytes_with_mirrors(&url, mirror_mode, max_zip, 35)?;

    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes))?;
    let stage = plugins_dir.join(format!(
        ".stage-{}",
        time::OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    fs::create_dir_all(&stage)?;

    let cleanup = |p: &Path| {
        let _ = fs::remove_dir_all(p);
    };

    let sub_prefix = if subpath.is_empty() {
        String::new()
    } else {
        format!("{}/", subpath.trim_matches('/'))
    };

    let mut total_written: u64 = 0;
    let mut count: usize = 0;
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let raw_name = entry.name()?.replace('\\', "/");
        // Strip top-level GitHub zip root folder (`repo-branch/...`)
        let Some((_root, inner)) = raw_name.split_once('/') else {
            continue;
        };
        let target_rel = if sub_prefix.is_empty() {
            inner
        } else {
            let Some(stripped) = inner.strip_prefix(&sub_prefix) else {
                continue;
            };
            stripped
        };
        if target_rel.is_empty() || target_rel.contains(".asakoview-") {
            continue;
        }
        let Some(safe_rel) = safe_rel_path(target_rel) else {
            continue;
        };
        count += 1;
        if count > 512 {
            cleanup(&stage);
            bail!("插件文件数量超过 512 项限制");
        }
        let dest = stage.join(safe_rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out_file = fs::File::create(&dest)?;
        let mut buf = Vec::new();
        entry.take((16 << 20) + 1).read_to_end(&mut buf)?;
        total_written += buf.len() as u64;
        if total_written > 16 << 20 {
            cleanup(&stage);
            bail!("插件解压体积超过 16 MiB 限制");
        }
        out_file.write_all(&buf)?;
    }

    let manifest = match read_manifest(&stage) {
        Ok(m) => m,
        Err(e) => {
            cleanup(&stage);
            return Err(e.context("未在目标路径中找到有效的 plugin.toml"));
        }
    };

    let final_dir = plugins_dir.join(&manifest.id);
    if final_dir.exists() {
        let _ = fs::remove_dir_all(&final_dir);
    }
    if let Err(e) = fs::rename(&stage, &final_dir) {
        cleanup(&stage);
        return Err(e.into());
    }

    // Invalidate AST cache for updated plugin
    if let Ok(mut guard) = host_mutex().lock()
        && let Some(st) = guard.as_mut()
    {
        st.ast_cache.clear();
    }

    Ok(format!(
        "已安装插件：{} v{}",
        manifest.name, manifest.version
    ))
}

pub fn uninstall(plugin_id: &str) -> Result<String> {
    ensure!(valid_id(plugin_id), "invalid plugin id");
    let plugins_dir = {
        let guard = host_mutex().lock().unwrap();
        guard
            .as_ref()
            .context("plugin host not initialized")?
            .plugins_dir
            .clone()
    };

    let mut removed = false;
    if let Ok(entries) = fs::read_dir(&plugins_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && let Ok(m) = read_manifest(&p)
                && m.id == plugin_id
            {
                fs::remove_dir_all(&p)?;
                removed = true;
            }
        }
    }
    if let Ok(mut guard) = host_mutex().lock()
        && let Some(st) = guard.as_mut()
    {
        st.ast_cache.clear();
    }
    ensure!(removed, "未找到插件 {plugin_id}");
    crate::plugin_net::clear_plugin_sessions(plugin_id);
    Ok(format!("已卸载插件：{plugin_id}"))
}

#[cfg(test)]
mod market_tests {
    use super::*;

    #[test]
    fn repository_only_accepts_owner_repo() {
        assert_eq!(repository("user/one").as_deref(), Some("user/one"));
        assert_eq!(
            repository("https://github.com/user/one.git").as_deref(),
            Some("user/one")
        );
        for bad in [
            "",
            "topics/x",
            "-owner/repo",
            "owner/..",
            "owner",
            "https://gitlab.com/a/b",
            "owner/repo/extra",
            "owner/rep o",
            "u/r?x=1",
        ] {
            assert!(repository(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn topic_html_extracts_hovercard_and_repository_cards() {
        let html = concat!(
            "<a data-hovercard-type=\"repository\" data-hovercard-url=\"/user/one/hovercard\" href=\"/user/one\">x</a>",
            "<a data-hovercard-type=\"user\" data-hovercard-url=\"/user/two/hovercard\"></a>",
            "<a class=\"text-bold wb-break-word\" href=\"/user/TWO\"><a data-hydro-click=\"REPOSITORY_CARD\" href=\"/user/two\">",
            "<a href=\"/topics/asakoview-plugin\">topic</a>",
            "<a data-hovercard-type='repository' data-hovercard-url='/user/one/hovercard'></a>",
            "<a href=\"/evil.com/x\"></a>"
        );
        assert_eq!(topic_candidates(html), ["user/one", "user/TWO"]);
    }

    #[test]
    fn community_manifest_requires_valid_id_and_capability() {
        let good = r#"api = 2
id = "sample-plugin"
name = "Sample"
version = "1.2.3"
author = "A"
description = "D"
entry = "main.rhai"
icon = "M0 0"
[[commands]]
id = "run"
title = "Run"
entry = "run"
"#;
        let m = parse_market_manifest(good).expect("valid manifest");
        assert_eq!(m.id, "sample-plugin");
        assert_eq!(m.version, "1.2.3");
        assert_eq!(market_tags(&m), vec!["Rhai 脚本".to_string()]);
        assert!(
            parse_market_manifest(&good.replace("id = \"sample-plugin\"", "id = \"bad id\""))
                .is_none()
        );
        assert!(parse_market_manifest("id = \"x\"\nname = \"X\"\nversion = \"1\"\n").is_none());
        assert!(
            parse_market_manifest("id = \"x\"\nname = \"X\"\nversion = \"\"\ntheme = \"t.toml\"\n")
                .is_none()
        );
        assert!(
            parse_market_manifest(
                "api = 3\nid = \"x\"\nname = \"X\"\nversion = \"1\"\ntheme = \"t.toml\"\n"
            )
            .is_none()
        );
    }

    #[test]
    fn official_samples_carry_versions_and_icons() {
        let samples = builtin_samples();
        assert_eq!(samples.len(), 5);
        let quote = samples.iter().find(|s| s.id == "markdown-quote").unwrap();
        assert_eq!(quote.version, "1.0.0");
        assert_eq!(quote.name, "Markdown 摘录");
        assert!(!quote.icon.is_empty());
        assert!(samples.iter().all(|s| s.official && s.version == "1.0.0"));
    }

    #[test]
    fn branch_path_encoding_keeps_slashes() {
        assert_eq!(encode_url_path("feature/a#1"), "feature/a%231");
        assert_eq!(encode_url_path("main"), "main");
    }

    #[test]
    fn manifest_entry_files_cover_views_theme_and_script() {
        let m: RawManifest = toml::from_str(
            "api = 2\nid = \"x\"\nname = \"X\"\nversion = \"1\"\nentry = \"main.rhai\"\ntheme = \"theme.toml\"\n[[views]]\nid = \"v\"\ntitle = \"V\"\npage = \"index.html\"\n",
        )
        .unwrap();
        assert_eq!(
            market_entry_files(&m),
            Some(vec![
                "index.html".to_string(),
                "main.rhai".to_string(),
                "theme.toml".to_string()
            ])
        );
        let command_only: RawManifest = toml::from_str(
            "api = 2\nid = \"x\"\nname = \"X\"\nversion = \"1\"\n[[commands]]\nid = \"run\"\ntitle = \"Run\"\n",
        )
        .unwrap();
        assert_eq!(
            market_entry_files(&command_only),
            Some(vec!["main.rhai".to_string()])
        );
        let bad: RawManifest = toml::from_str(
            "api = 2\nid = \"x\"\nname = \"X\"\nversion = \"1\"\nentry = \"../evil.rhai\"\n",
        )
        .unwrap();
        assert!(market_entry_files(&bad).is_none());
    }

    #[test]
    fn raw_view_keeps_icon_and_tab_style_for_host_scan() {
        let m: RawManifest = toml::from_str(
            r##"
api = 2
id = "gallery"
name = "Gallery"
version = "1.0.0"
icon = "M3 3H21V21H3Z"
[[views]]
id = "shelf"
title = "Shelf"
page = "shelf.html"
icon = "book"
[views.tab_style]
accent = "#127AcF"
tint = "#DDECFF"
badge = "  EX  "
dot = "#22AA55"
"##,
        )
        .expect("manifest with tab style");
        assert_eq!(m.views.len(), 1);
        let view = &m.views[0];
        assert_eq!(view.icon.as_deref(), Some("book"));
        let style = view.tab_style.as_ref().expect("tab style");
        assert_eq!(style.accent.as_deref(), Some("#127AcF"));
        assert_eq!(style.tint.as_deref(), Some("#DDECFF"));
        assert_eq!(style.badge.as_deref(), Some("  EX  "));
        assert_eq!(style.dot.as_deref(), Some("#22AA55"));

        // Older manifests without the optional fields stay valid and serialize
        // the missing values as null for the UWP host.
        let old: RawManifest = toml::from_str(
            "api = 2\nid = \"x\"\nname = \"X\"\nversion = \"1\"\n[[views]]\nid = \"v\"\ntitle = \"V\"\npage = \"index.html\"\n",
        )
        .expect("legacy manifest");
        assert!(old.views[0].icon.is_none());
        assert!(old.views[0].tab_style.is_none());
        let encoded = serde_json::to_value(&old.views[0]).expect("serialize view");
        assert!(encoded["icon"].is_null());
        assert!(encoded["tab_style"].is_null());
    }
}

#[cfg(test)]
mod runtime_tests {
    use super::*;

    #[test]
    fn script_context_injection_preserves_existing_keys_and_wraps_non_objects() {
        let plugin = Path::new("root").join("plugins").join("actual-folder");
        let data = Path::new("root").join("plugin-data");
        let plugin_data = data.join("demo");

        let mut existing = serde_json::Map::new();
        existing.insert(
            "plugin_dir".into(),
            serde_json::Value::String("preset".into()),
        );
        let ctx = inject_script_context(
            serde_json::Value::Object(existing),
            &plugin,
            &plugin_data,
            &data,
        );
        assert_eq!(ctx["plugin_dir"], "preset");
        assert_eq!(
            ctx["plugin_data_dir"],
            plugin_data.to_string_lossy().as_ref()
        );
        assert_eq!(ctx["data_dir"], data.to_string_lossy().as_ref());

        let ctx = inject_script_context(
            serde_json::json!({
                "message": {"op": "x"},
                "selected_text": "摘录",
                "doc_title": "标题",
                "page_number": 3
            }),
            &plugin,
            &plugin_data,
            &data,
        );
        assert_eq!(ctx["message"]["op"], "x");
        assert_eq!(ctx["selected_text"], "摘录");
        assert_eq!(ctx["doc_title"], "标题");
        assert_eq!(ctx["page_number"], 3);
        assert_eq!(ctx["plugin_dir"], plugin.to_string_lossy().as_ref());
        assert_eq!(
            ctx["plugin_data_dir"],
            plugin_data.to_string_lossy().as_ref()
        );
        assert_eq!(ctx["data_dir"], data.to_string_lossy().as_ref());

        let ctx = inject_script_context(
            serde_json::json!("raw message"),
            &plugin,
            &plugin_data,
            &data,
        );
        assert_eq!(ctx["message"], "raw message");
        assert_eq!(ctx["plugin_dir"], plugin.to_string_lossy().as_ref());

        let ctx = inject_script_context(serde_json::Value::Null, &plugin, &plugin_data, &data);
        assert!(ctx["message"].is_null());
        assert_eq!(
            ctx["plugin_data_dir"],
            plugin_data.to_string_lossy().as_ref()
        );
    }

    #[test]
    fn run_command_injects_script_paths_and_preserves_message() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let plugin = plugins.join("folder-name");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            r#"api = 2
id = "ctx-test"
name = "Ctx Test"
version = "1.0.0"
[[commands]]
id = "run"
title = "Run"
entry = "run"
"#,
        )
        .unwrap();
        fs::write(
            plugin.join("main.rhai"),
            r#"fn run(ctx) {
    #{
        message: ctx.message,
        selected_text: ctx.selected_text,
        doc_title: ctx.doc_title,
        page_number: ctx.page_number,
        plugin_dir: ctx.plugin_dir,
        plugin_data_dir: ctx.plugin_data_dir,
        data_dir: ctx.data_dir
    }
}
"#,
        )
        .unwrap();

        init_host(plugins.to_string_lossy().as_ref(), None).unwrap();
        let out = run_command(
            "ctx-test",
            "run",
            r#"{"message": {"op": "status"}, "selected_text": "摘录", "doc_title": "文档", "page_number": 2}"#,
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(json["message"]["op"], "status");
        assert_eq!(json["selected_text"], "摘录");
        assert_eq!(json["doc_title"], "文档");
        assert_eq!(json["page_number"], 2);
        assert_eq!(json["plugin_dir"], plugin.to_string_lossy().as_ref());
        let expected_data = dir.path().join("plugin-data");
        assert_eq!(json["data_dir"], expected_data.to_string_lossy().as_ref());
        assert_eq!(
            json["plugin_data_dir"],
            expected_data.join("ctx-test").to_string_lossy().as_ref()
        );

        // Existing keys win; non-object contexts are wrapped as `message`.
        let out = run_command(
            "ctx-test",
            "run",
            r#"{"message": "m", "plugin_dir": "preset", "plugin_data_dir": "preset-data", "data_dir": "preset-root"}"#,
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(json["plugin_dir"], "preset");
        assert_eq!(json["plugin_data_dir"], "preset-data");
        assert_eq!(json["data_dir"], "preset-root");

        let out = run_command("ctx-test", "run", r#""plain message""#).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(json["message"], "plain message");
        assert_eq!(json["plugin_dir"], plugin.to_string_lossy().as_ref());

        // Do not call shutdown_host() here: it clears the process-wide network
        // session bank shared with tests running in parallel. Reset only this
        // module's host state.
        *host_mutex().lock().unwrap() = None;
    }

    #[test]
    fn fs_read_chunk_reads_bounded_base64_slices_inside_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("plugin");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("page.bin");
        fs::write(&file, b"hello world").unwrap();
        let engine = build_engine("unit-fs", vec![root.clone()], None);
        let mut scope = rhai::Scope::new();
        scope.push("path", file.to_string_lossy().into_owned());
        scope.push(
            "outside",
            dir.path()
                .join("outside.bin")
                .to_string_lossy()
                .into_owned(),
        );

        let data = engine
            .eval_with_scope::<Map>(&mut scope, "fs_read_chunk(path, 0, 1048576)")
            .unwrap();
        assert_eq!(
            data["base64"].clone().into_string().unwrap(),
            BASE64_STANDARD.encode(b"hello world")
        );
        assert_eq!(data["offset"].as_int().unwrap(), 0);
        assert_eq!(data["size"].as_int().unwrap(), 11);

        let tail = engine
            .eval_with_scope::<Map>(&mut scope, "fs_read_chunk(path, 6, 100)")
            .unwrap();
        assert_eq!(
            tail["base64"].clone().into_string().unwrap(),
            BASE64_STANDARD.encode(b"world")
        );
        assert_eq!(tail["offset"].as_int().unwrap(), 6);
        assert_eq!(tail["size"].as_int().unwrap(), 11);

        let empty = engine
            .eval_with_scope::<Map>(&mut scope, "fs_read_chunk(path, 11, 10)")
            .unwrap();
        assert_eq!(empty["base64"].clone().into_string().unwrap(), "");
        assert_eq!(empty["size"].as_int().unwrap(), 11);

        for (script, expected) in [
            ("fs_read_chunk(path, 12, 1)", "偏移"),
            ("fs_read_chunk(path, -1, 1)", "偏移"),
            ("fs_read_chunk(path, 0, 0)", "长度"),
            ("fs_read_chunk(path, 0, 1048577)", "长度"),
            ("fs_read_chunk(path, 0, -1)", "长度"),
            ("fs_read_chunk(outside, 0, 1)", "沙盒"),
            (r#"fs_read_chunk("..\\outside.bin", 0, 1)"#, "沙盒"),
        ] {
            let err = engine
                .eval_with_scope::<Dynamic>(&mut scope, script)
                .unwrap_err()
                .to_string();
            assert!(err.contains(expected), "{script}: {err}");
        }
    }

    #[test]
    fn fs_append_and_env_get_are_scoped_and_read_environment() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("plugin");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("log.txt");
        fs::write(&file, "a").unwrap();
        let engine = build_engine("unit-fs-append", vec![root.clone()], None);
        let mut scope = rhai::Scope::new();
        scope.push("path", file.to_string_lossy().into_owned());
        scope.push(
            "missing",
            root.join("sub")
                .join("new.txt")
                .to_string_lossy()
                .into_owned(),
        );
        scope.push(
            "outside",
            dir.path()
                .join("outside.txt")
                .to_string_lossy()
                .into_owned(),
        );

        let _ = engine
            .eval_with_scope::<Dynamic>(&mut scope, r#"fs_append(path, "b")"#)
            .unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "ab");
        let _ = engine
            .eval_with_scope::<Dynamic>(&mut scope, r#"fs_append(missing, "c")"#)
            .unwrap();
        assert_eq!(
            fs::read_to_string(root.join("sub").join("new.txt")).unwrap(),
            "c"
        );

        let err = engine
            .eval_with_scope::<Dynamic>(&mut scope, r#"fs_append(outside, "x")"#)
            .unwrap_err()
            .to_string();
        assert!(err.contains("沙盒"), "{err}");
        assert!(!dir.path().join("outside.txt").exists());

        assert_eq!(
            engine
                .eval::<String>(r#"env_get("__ASAKO_UWP_MISSING_ENV__")"#)
                .unwrap(),
            ""
        );
        let expected = std::env::var("PATH").unwrap_or_default();
        assert_eq!(
            engine.eval::<String>(r#"env_get("PATH")"#).unwrap(),
            expected
        );
    }
}
