//! AppContainer-safe HTTPS API, downloads and named cookie sessions for Rhai plugins.
//!
//! This is a trimmed port of the desktop `asakoview-plugin` API. Deliberate UWP
//! differences from the desktop host:
//!
//! * Session cookies live only in this process (no DPAPI encryption, no files in
//!   the plugin data directory). They survive across `run_command` calls while the
//!   host stays loaded, and are dropped on shutdown, uninstall, or app exit.
//! * System proxy discovery through the Windows registry is unavailable inside an
//!   AppContainer, so only proxy environment variables (`ureq::Proxy::try_from_env`)
//!   are used. An explicit per-request `proxy` option still overrides them.
//! * Every download target is confined to the plugin directory and plugin-data
//!   directory passed to [`register`]; the desktop build does not impose this.
//! * No connection pool is shared between calls; each request builds its own ureq
//!   agent. Redirects are disabled for the structured API and followed at most
//!   three times by the legacy string helpers.

use crate::plugins::{ensure_scoped, rhai_err};
use anyhow::{Context as _, Result, bail, ensure};
use cookie_store::CookieStore;
use rhai::{Dynamic, Engine, INT, Map};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};
use ureq::{
    Agent, Body,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, header},
};
use url::{Url, form_urlencoded};

const USER_AGENT: &str = "AsakoView-UWP/0.1";
const REQUEST_LIMIT: usize = 1 << 20;
const TEXT_LIMIT: u64 = 8 << 20;
const FILE_LIMIT: u64 = 128 << 20;
const HEADER_LIMIT: usize = 16 << 10;
const API_MAX_MS: INT = 30_000;
const DOWNLOAD_MAX_MS: INT = 120_000;

// `open_gallery` online pages: port of the desktop gallery fetch limits.
const GALLERY_IMAGE_LIMIT: u64 = 32 << 20;
const GALLERY_MAX_REDIRECTS: usize = 3;
const GALLERY_TIMEOUT: Duration = Duration::from_secs(45);
// The desktop host limits the shared and per-page header maps separately to
// 16 KiB each. The FFI receives the already merged map, so allow the sum here.
const GALLERY_HEADER_LIMIT: usize = 32 << 10;
const GALLERY_HEADER_VALUE_LIMIT: usize = 16 << 10;

const SET_COOKIE_LIMIT: usize = 4096;
const COOKIE_TEXT_LIMIT: usize = 16 << 10;
const MAX_SESSIONS_PER_PLUGIN: usize = 32;
const MAX_ORIGINS_PER_SESSION: usize = 32;
const MAX_COOKIES_PER_SESSION: usize = 128;

type SessionStores = BTreeMap<String, CookieStore>;
type PluginSessions = BTreeMap<String, SessionStores>;
type SessionBank = BTreeMap<String, PluginSessions>;

/// Process-wide cookie bank, keyed by plugin id, then session name, then HTTPS
/// origin (`scheme://host[:port]`). It is never written to disk.
fn session_bank() -> &'static Mutex<SessionBank> {
    static BANK: OnceLock<Mutex<SessionBank>> = OnceLock::new();
    BANK.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn lock_bank() -> MutexGuard<'static, SessionBank> {
    session_bank()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Drop all in-memory sessions (host shutdown or full re-initialization).
pub(crate) fn clear_all_sessions() {
    lock_bank().clear();
}

/// Drop the sessions of one plugin (uninstall/update).
pub(crate) fn clear_plugin_sessions(plugin_id: &str) {
    lock_bank().remove(plugin_id);
}

fn validate_session_name(name: &str) -> Result<()> {
    ensure!(
        (1..=32).contains(&name.len())
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "会话名需为 1–32 个英文字母、数字、下划线或连字符"
    );
    Ok(())
}

fn https_origin(url: &Url) -> Result<String> {
    ensure!(
        url.scheme() == "https"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none(),
        "会话需要无账号的 HTTPS 地址"
    );
    Ok(url.origin().ascii_serialization())
}

fn ensure_session<'a>(
    bank: &'a mut SessionBank,
    plugin_id: &str,
    name: &str,
) -> Result<&'a mut SessionStores> {
    validate_session_name(name)?;
    let sessions = bank.entry(plugin_id.to_owned()).or_default();
    if !sessions.contains_key(name) {
        ensure!(
            sessions.len() < MAX_SESSIONS_PER_PLUGIN,
            "每个插件最多使用 32 个会话"
        );
        sessions.insert(name.to_owned(), SessionStores::new());
    }
    sessions.get_mut(name).context("会话存储不可用")
}

/// Enter a session before a request. With `collect` the current cookie header is
/// assembled (and capped at 16 KiB); capture-only mode skips that work so a site
/// can still refresh or delete oversized old cookies.
fn begin_session(plugin_id: &str, name: &str, url: &Url, collect: bool) -> Result<String> {
    let origin = https_origin(url)?;
    validate_session_name(name)?;
    let mut bank = lock_bank();
    let stores = ensure_session(&mut bank, plugin_id, name)?;
    if !collect {
        return Ok(String::new());
    }
    let mut cookie = String::new();
    if let Some(jar) = stores.get(&origin) {
        for (key, value) in jar.get_request_values(url) {
            if !cookie.is_empty() {
                cookie.push_str("; ");
            }
            cookie.push_str(key);
            cookie.push('=');
            cookie.push_str(value);
        }
    }
    ensure!(cookie.len() <= COOKIE_TEXT_LIMIT, "会话 Cookie 超过 16 KiB");
    Ok(cookie)
}

fn compact(stores: &mut SessionStores) -> Result<()> {
    // Remove expired records (including tombstones left by deletion) before
    // checking the per-session caps, matching the desktop host.
    for jar in stores.values_mut() {
        if jar.iter_any().any(|cookie| cookie.is_expired()) {
            *jar = CookieStore::from_cookies(
                jar.iter_unexpired()
                    .cloned()
                    .map(Ok::<_, std::convert::Infallible>),
                false,
            )?;
        }
    }
    stores.retain(|_, jar| jar.iter_unexpired().next().is_some());
    ensure!(
        stores.len() <= MAX_ORIGINS_PER_SESSION
            && stores
                .values()
                .map(|jar| jar.iter_unexpired().count())
                .sum::<usize>()
                <= MAX_COOKIES_PER_SESSION,
        "每个会话最多保存 32 个来源和 128 个 Cookie"
    );
    Ok(())
}

/// Merge `Set-Cookie` into the session named for this request's URL. The update
/// is validated on a clone and committed atomically, so an over-limit or invalid
/// response header set cannot leave a partial session behind.
///
/// This runs immediately after response headers arrive (before the body is read)
/// and therefore also applies to 3xx/4xx/5xx, HEAD, and 304 responses. A session
/// that was cleared while the request was in flight is not resurrected.
fn finish_session(plugin_id: &str, name: &str, url: &Url, headers: &HeaderMap) -> Result<()> {
    if !headers.contains_key(header::SET_COOKIE) {
        return Ok(());
    }
    let origin = https_origin(url)?;
    let mut bank = lock_bank();
    let Some(stores) = bank.get_mut(plugin_id).and_then(|s| s.get_mut(name)) else {
        return Ok(());
    };
    let mut updated = stores.clone();
    let jar = updated.entry(origin).or_default();
    let mut changed = false;
    for value in headers.get_all(header::SET_COOKIE) {
        if let Ok(text) = value.to_str()
            && text.len() <= SET_COOKIE_LIMIT
        {
            // Like a browser, ignore malformed, foreign-domain, or already-expired
            // individual cookies; each one is parsed independently.
            changed |= jar.parse(text, url).is_ok();
        }
    }
    if !changed {
        return Ok(());
    }
    compact(&mut updated)?;
    *stores = updated;
    Ok(())
}

fn clear_session(plugin_id: &str, name: &str) -> Result<()> {
    validate_session_name(name)?;
    let mut bank = lock_bank();
    let now_empty = match bank.get_mut(plugin_id) {
        Some(sessions) => {
            sessions.remove(name);
            sessions.is_empty()
        }
        None => false,
    };
    if now_empty {
        bank.remove(plugin_id);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Request preparation (ported from the desktop `api.rs` with the same limits)
// ---------------------------------------------------------------------------

/// Headers that cannot change connection routing, proxy behavior, or message
/// framing. `HeaderName` normalizes case, so one header cannot be smuggled in
/// under two spellings.
fn allowed_header(name: &str) -> bool {
    matches!(
        name,
        "accept"
            | "accept-language"
            | "authorization"
            | "cookie"
            | "content-type"
            | "if-match"
            | "if-none-match"
            | "if-modified-since"
            | "if-unmodified-since"
            | "cache-control"
            | "user-agent"
            | "referer"
            | "origin"
            | "api-key"
            | "client-id"
    ) || (name.starts_with("x-")
        && ![
            "x-forwarded",
            "x-real-ip",
            "x-http-method",
            "x-method-override",
            "x-original-",
            "x-rewrite-",
            "x-proxy-",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix)))
}

fn headers(values: Map) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    let mut bytes = 0usize;
    for (name, value) in values {
        let value = value
            .into_immutable_string()
            .ok()
            .context("请求头的值必须是字符串")?;
        bytes += name.len() + value.len() + 4;
        ensure!(bytes <= HEADER_LIMIT, "请求头超过 16 KiB");
        let name = HeaderName::from_bytes(name.as_bytes()).context("请求头名称无效")?;
        ensure!(allowed_header(name.as_str()), "不支持该请求头");
        ensure!(!value.chars().any(char::is_control), "请求头不能含控制字符");
        let mut value = HeaderValue::from_bytes(value.as_bytes()).context("请求头的值无效")?;
        value.set_sensitive(true);
        ensure!(headers.insert(name, value).is_none(), "请求头重复");
    }
    // Keep compressed bytes from hiding the real text/body size.
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    Ok(headers)
}

/// Bound JSON and form bodies while they are serialized: escaping one string can
/// expand it several times, so checking only the resulting buffer is too late.
#[derive(Default)]
struct LimitedBody(Vec<u8>);

impl Write for LimitedBody {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > REQUEST_LIMIT - self.0.len() {
            return Err(io::Error::other("请求体超过 1 MiB"));
        }
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn form_body(fields: Map) -> Result<Vec<u8>> {
    let mut body = LimitedBody::default();
    for (name, value) in fields {
        let text: rhai::ImmutableString = if value.is_int() || value.is_float() || value.is_bool() {
            value.to_string().into()
        } else {
            value
                .into_immutable_string()
                .ok()
                .context("表单值只能是字符串、数字或布尔值")?
        };
        if !body.0.is_empty() {
            body.write_all(b"&")?;
        }
        for encoded in form_urlencoded::byte_serialize(name.as_bytes())
            .chain(["="])
            .chain(form_urlencoded::byte_serialize(text.as_bytes()))
        {
            body.write_all(encoded.as_bytes())?;
        }
    }
    Ok(body.0)
}

#[derive(Clone, Copy)]
enum RequestKind {
    Api,
    Download,
}

enum SessionMode {
    SendAndCapture(String),
    CaptureOnly(String),
}

const INVALID_PROXY: &str = "proxy 应为 direct 或无凭据的 HTTP(S) 代理地址";

/// Per-request proxy plan. Only `ProxyPlan::parse` can construct a proxy value,
/// and its error text never repeats the rejected input.
#[derive(Default)]
enum ProxyPlan {
    #[default]
    Default,
    Direct,
    Proxy(ureq::Proxy),
}

fn valid_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(host)) => {
            !host.trim_end_matches('.').is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }
        Some(_) => true,
        None => false,
    }
}

impl ProxyPlan {
    fn from_dynamic(value: Option<Dynamic>) -> Result<Self> {
        let raw = value
            .map(|value| value.into_string().ok().context(INVALID_PROXY))
            .transpose()?;
        Self::parse(raw.as_deref())
    }

    fn parse(raw: Option<&str>) -> Result<Self> {
        let Some(raw) = raw else {
            return Ok(Self::Default);
        };
        if raw == "direct" {
            return Ok(Self::Direct);
        }
        // Reject paths, credentials, and empty ports before the URL parser gets a
        // chance to "repair" a malformed proxy into another endpoint.
        let (scheme, authority) = raw
            .strip_suffix('/')
            .unwrap_or(raw)
            .split_once("://")
            .context(INVALID_PROXY)?;
        ensure!(
            raw.len() <= 16 << 10
                && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
                && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
                && !authority.is_empty()
                && !authority.contains(['/', '\\', '@', '?', '#', '*'])
                && !authority.ends_with(':'),
            INVALID_PROXY
        );
        let url = Url::parse(raw).ok().context(INVALID_PROXY)?;
        ensure!(valid_host(&url) && url.port() != Some(0), INVALID_PROXY);
        Ok(Self::Proxy(
            ureq::Proxy::new(url.as_str()).ok().context(INVALID_PROXY)?,
        ))
    }
}

fn default_proxy() -> Option<ureq::Proxy> {
    // UWP AppContainer cannot read the Windows registry proxy settings; env vars
    // are the only default source, and an explicit `proxy` option still wins.
    ureq::Proxy::try_from_env()
}

fn client_agent(timeout: Duration, max_redirects: u32) -> Agent {
    // The native-tls-no-default feature still defaults to Rustls unless selected.
    // Use Windows native TLS (schannel) and the platform root store.
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .proxy(default_proxy())
        .https_only(true)
        .max_redirects(max_redirects)
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .tls_config(tls)
        .build()
        .into()
}

/// Strict HTTPS address parser: no backslashes, controls, leading whitespace,
/// embedded credentials, or parser-normalized ambiguous forms.
fn address(raw: &str, base: Option<&Url>) -> Result<Url> {
    const INVALID: &str = "HTTPS 地址无效";
    ensure!(
        !raw.is_empty()
            && raw.len() <= 16 << 10
            && !raw.contains('\\')
            && !raw.chars().any(char::is_control)
            && raw.trim() == raw,
        INVALID
    );
    let absolute = raw
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"));
    ensure!(absolute || base.is_some(), "需要完整的 HTTPS 地址");
    ensure!(
        !raw.starts_with("///") && !(absolute && raw[8..].starts_with('/')),
        INVALID
    );
    let mut url = Url::options()
        .base_url(base)
        .parse(raw)
        .ok()
        .context(INVALID)?;
    ensure!(
        url.scheme() == "https"
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none(),
        "仅接受不含账号的 HTTPS 地址"
    );
    url.set_fragment(None);
    Ok(url)
}

struct PreparedRequest {
    req: Request<Vec<u8>>,
    url: Url,
    session: Option<SessionMode>,
    route: ProxyPlan,
    timeout: Duration,
}

fn prepare(mut args: Map, kind: RequestKind) -> Result<PreparedRequest> {
    // Downloads keep `capture_session` in the map so it is rejected as an unknown
    // argument instead of failing after a 302 has already updated the session.
    let (max_ms, capture) = match kind {
        RequestKind::Api => (API_MAX_MS, args.remove("capture_session")),
        RequestKind::Download => (DOWNLOAD_MAX_MS, None),
    };
    let session = match (args.remove("session"), capture) {
        (Some(_), Some(_)) => bail!("session 和 capture_session 不可同时指定"),
        (Some(name), None) => {
            let name = name.into_string().ok().context("session 必须是字符串")?;
            validate_session_name(&name)?;
            Some(SessionMode::SendAndCapture(name))
        }
        (None, Some(name)) => {
            let name = name
                .into_string()
                .ok()
                .context("capture_session 必须是字符串")?;
            validate_session_name(&name)?;
            Some(SessionMode::CaptureOnly(name))
        }
        (None, None) => None,
    };
    let raw = args
        .remove("url")
        .and_then(|value| value.into_immutable_string().ok())
        .context("url 必须是完整的 HTTPS 地址")?;
    let url = address(&raw, None)?;
    let route = ProxyPlan::from_dynamic(args.remove("proxy"))?;
    let method = args
        .remove("method")
        .unwrap_or_else(|| "GET".into())
        .into_string()
        .ok()
        .context("method 必须是字符串")?;
    let method = match method.to_ascii_uppercase().as_str() {
        "GET" => Method::GET,
        "HEAD" => Method::HEAD,
        "POST" => Method::POST,
        "PUT" => Method::PUT,
        "PATCH" => Method::PATCH,
        "DELETE" => Method::DELETE,
        _ => bail!("method 仅支持 GET、HEAD、POST、PUT、PATCH、DELETE"),
    };
    let ms = args
        .remove("timeout_ms")
        .unwrap_or_else(|| max_ms.into())
        .try_cast::<INT>()
        .filter(|n| (1..=max_ms).contains(n))
        .with_context(|| format!("timeout_ms 必须是 1 到 {max_ms} 的整数"))?;
    let mut headers = headers(match args.remove("headers") {
        None => Map::new(),
        Some(value) => value.try_cast::<Map>().context("headers 必须是键值表")?,
    })?;
    let payload = (
        args.remove("body"),
        args.remove("json"),
        args.remove("form"),
    );
    ensure!(
        !matches!(session, Some(SessionMode::SendAndCapture(_)))
            || !headers.contains_key(header::COOKIE),
        "session 和 Cookie 不可同时指定"
    );
    ensure!(args.is_empty(), "HTTPS 请求含未知参数");
    let body = match payload {
        (None, None, None) => Vec::new(),
        _ if matches!(method, Method::GET | Method::HEAD) => bail!("GET、HEAD 不接受请求体"),
        (Some(text), None, None) => {
            let text = text
                .into_immutable_string()
                .ok()
                .context("body 必须是字符串")?;
            ensure!(text.len() <= REQUEST_LIMIT, "请求体超过 1 MiB");
            text.into_owned().into_bytes()
        }
        (None, Some(json), None) => {
            let mut body = LimitedBody::default();
            serde_json::to_writer(&mut body, &json).context("json 无法序列化或超过 1 MiB")?;
            headers
                .entry(header::CONTENT_TYPE)
                .or_insert(HeaderValue::from_static("application/json"));
            body.0
        }
        (None, None, Some(form)) => {
            headers
                .entry(header::CONTENT_TYPE)
                .or_insert(HeaderValue::from_static(
                    "application/x-www-form-urlencoded",
                ));
            form_body(form.try_cast::<Map>().context("form 必须是键值表")?)?
        }
        _ => bail!("body、json、form 只能指定一个"),
    };
    let mut req = Request::builder()
        .method(method)
        .uri(url.as_str())
        .body(body)
        .context("HTTPS 地址无效")?;
    *req.headers_mut() = headers;
    Ok(PreparedRequest {
        req,
        url,
        session,
        route,
        timeout: Duration::from_millis(ms as u64),
    })
}

// ---------------------------------------------------------------------------
// Sending and response handling
// ---------------------------------------------------------------------------

/// Resolve only one unambiguous HTTPS Location. Relative locations are resolved
/// against the request URL; missing, repeated, or malformed values yield `None`.
fn redirect_url(headers: &HeaderMap, base: &Url) -> Option<String> {
    let mut locations = headers.get_all(header::LOCATION).iter();
    let location = locations.next()?.to_str().ok()?;
    if locations.next().is_some() {
        return None;
    }
    address(location, Some(base)).ok().map(String::from)
}

fn send_with_agent(plugin_id: &str, opts: PreparedRequest, agent: Agent) -> Result<Response<Body>> {
    let PreparedRequest {
        mut req,
        url,
        session,
        route,
        timeout,
    } = opts;
    let capture_name = match &session {
        Some(SessionMode::SendAndCapture(name)) => {
            let cookie = begin_session(plugin_id, name, &url, true)?;
            if !cookie.is_empty() {
                let mut value = HeaderValue::from_str(&cookie)
                    .ok()
                    .context("会话 Cookie 格式无效")?;
                value.set_sensitive(true);
                req.headers_mut().insert(header::COOKIE, value);
            }
            Some(name.clone())
        }
        Some(SessionMode::CaptureOnly(name)) => {
            // Capture-only never merges existing session cookies into the request;
            // a manually supplied Cookie header is left untouched.
            begin_session(plugin_id, name, &url, false)?;
            Some(name.clone())
        }
        None => None,
    };
    // Configuration applies to this request only. All 3xx responses are handed
    // back to the script; Authorization/Cookie/custom headers never follow a redirect.
    let config = agent
        .configure_request(req)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(timeout));
    let config = match &route {
        ProxyPlan::Default => config,
        ProxyPlan::Direct => config.proxy(None),
        ProxyPlan::Proxy(proxy) => config.proxy(Some(proxy.clone())),
    };
    let req = config.build();
    let result = if req.body().is_empty()
        && matches!(*req.method(), Method::GET | Method::HEAD | Method::DELETE)
    {
        agent.run(req.map(|_| ()))
    } else {
        agent.run(req)
    };
    match result {
        Ok(response) => {
            // Update the jar as soon as headers arrive, before any body read, so
            // 3xx/4xx/5xx, HEAD, and 304 responses are captured too.
            if let Some(name) = capture_name.as_deref() {
                finish_session(plugin_id, name, &url, response.headers())?;
            }
            Ok(response)
        }
        Err(ureq::Error::Timeout(_)) => bail!("HTTPS 请求超时"),
        // Never include the raw transport error: it can echo URLs, query strings,
        // or proxy details that may contain credentials.
        Err(_) => bail!("HTTPS 请求失败，请检查地址、网络或证书"),
    }
}

fn send(plugin_id: &str, opts: PreparedRequest) -> Result<Response<Body>> {
    let timeout = opts.timeout;
    let agent = client_agent(timeout, 0);
    send_with_agent(plugin_id, opts, agent)
}

fn transfer(body: Body, mut output: impl Write, limit: u64) -> Result<u64> {
    // Content-Length is used for early rejection and the final integrity check;
    // unknown lengths are still bounded by the bytes actually received.
    let expected = body.content_length();
    ensure!(expected.is_none_or(|n| n <= limit), "响应超过 {limit} 字节");
    let mut reader = body.into_reader();
    let mut buf = [0u8; 32 << 10];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= limit, "响应超过 {limit} 字节");
        output.write_all(&buf[..n])?;
    }
    ensure!(expected.is_none_or(|n| n == total), "响应不完整");
    Ok(total)
}

fn text(body: Body) -> Result<String> {
    let mut bytes = Vec::new();
    transfer(body, &mut bytes, TEXT_LIMIT)?;
    String::from_utf8(bytes).context("响应不是 UTF-8 文本")
}

/// Stream to a temporary file in the target's directory, then publish without
/// overwriting. Dropping the temp file on any error removes the partial download
/// without touching the target path.
fn save(body: Body, target: &Path) -> Result<INT> {
    let dir = target.parent().context("无效的下载路径")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let size = transfer(body, &mut tmp, FILE_LIMIT)?;
    tmp.as_file().sync_all()?;
    match tmp.persist_noclobber(target) {
        Ok(_) => {}
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => bail!("下载目标已存在"),
        Err(e) => return Err(e.error.into()),
    }
    Ok(size as INT)
}

fn finish_download(body: Body, target: &Path) -> Result<INT> {
    // Hide raw I/O details (which can carry URLs); keep explicit limits and
    // status errors that scripts rely on.
    match save(body, target) {
        Err(e) if e.is::<io::Error>() => bail!("下载失败，请检查网络或目标路径"),
        other => other,
    }
}

// ---------------------------------------------------------------------------
// Native gallery online images (`open_gallery`)
// ---------------------------------------------------------------------------

fn gallery_headers(raw: &str) -> Result<BTreeMap<String, HeaderValue>> {
    let parsed: serde_json::Value =
        serde_json::from_str(raw).context("在线图集请求头不是有效的 JSON")?;
    let serde_json::Value::Object(fields) = parsed else {
        bail!("在线图集请求头应为 JSON 对象");
    };
    let mut headers = BTreeMap::new();
    let mut total = 0usize;
    for (name, value) in fields {
        let name = name.to_ascii_lowercase();
        ensure!(
            matches!(
                name.as_str(),
                "referer" | "origin" | "user-agent" | "accept" | "cookie" | "authorization"
            ),
            "在线图集不支持此请求头"
        );
        let text = value.as_str().context("在线图集请求头的值必须是字符串")?;
        ensure!(text.len() <= GALLERY_HEADER_VALUE_LIMIT, "图集请求头过大");
        total += text.len();
        ensure!(total <= GALLERY_HEADER_LIMIT, "图集请求头过大");
        ensure!(
            !text.trim().is_empty()
                && text.is_ascii()
                && !text.bytes().any(|b| b < 0x20 || b == 0x7f),
            "图集请求头含无效字符"
        );
        let mut header = HeaderValue::from_str(text).context("图集请求头无效")?;
        header.set_sensitive(true);
        ensure!(headers.insert(name, header).is_none(), "图集请求头重复");
    }
    Ok(headers)
}

fn supported_image_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

/// Build and run one gallery image hop with no automatic redirects. Only the
/// header set chosen by `gallery_fetch_with` is attached; the default agent
/// User-Agent is still supplied by ureq when the plugin did not set one.
fn gallery_get(
    agent: &Agent,
    url: &Url,
    fields: &BTreeMap<String, HeaderValue>,
    remaining: Duration,
    route: &ProxyPlan,
) -> Result<Response<Body>> {
    let mut req = agent
        .get(url.as_str())
        .header("Accept-Encoding", "identity");
    for (name, value) in fields {
        req = req.header(name.as_str(), value.clone());
    }
    let config = req
        .config()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(remaining));
    let config = match route {
        ProxyPlan::Default => config,
        ProxyPlan::Direct => config.proxy(None),
        ProxyPlan::Proxy(proxy) => config.proxy(Some(proxy.clone())),
    };
    config.build().call().map_err(|error| match error {
        ureq::Error::Timeout(_) => anyhow::anyhow!("网络图片请求超时"),
        _ => anyhow::anyhow!("网络图片请求失败，请检查网络或证书"),
    })
}

/// Fetch one gallery image following at most three HTTPS redirects. Once the
/// scheme/host/port changes, all custom headers are dropped for the rest of the
/// chain (even if a later hop returns to the original origin).
fn gallery_fetch_with(
    start: &Url,
    headers: &BTreeMap<String, HeaderValue>,
    _route: &ProxyPlan,
    mut get: impl FnMut(&Url, &BTreeMap<String, HeaderValue>, Duration) -> Result<Response<Body>>,
) -> Result<Vec<u8>> {
    let started = Instant::now();
    let mut url = start.clone();
    let empty = BTreeMap::new();
    let mut same_origin = true;
    for hop in 0..=GALLERY_MAX_REDIRECTS {
        let remaining = GALLERY_TIMEOUT
            .checked_sub(started.elapsed())
            .context("网络图片请求超时")?;
        let fields = if same_origin { headers } else { &empty };
        let response = get(&url, fields, remaining)?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            ensure!(hop < GALLERY_MAX_REDIRECTS, "网络图片重定向次数过多");
            let location =
                redirect_url(response.headers(), &url).context("网络图片重定向缺少有效目标地址")?;
            let next = address(&location, None).context("网络图片重定向目标无效")?;
            same_origin &= next.origin() == url.origin();
            url = next;
            continue;
        }
        ensure!(status == 200, "网络图片请求失败：HTTP {status}");
        if let Some(mime) = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
        {
            let mime = mime.split(';').next().unwrap_or("").trim();
            ensure!(
                !mime.eq_ignore_ascii_case("text/html")
                    && !mime.eq_ignore_ascii_case("application/xhtml+xml"),
                "服务器返回了网页而非图片"
            );
        }
        let mut bytes = Vec::new();
        match transfer(response.into_body(), &mut bytes, GALLERY_IMAGE_LIMIT) {
            Ok(_) => {}
            Err(error) if error.is::<io::Error>() => {
                bail!("网络图片读取失败，请检查网络")
            }
            Err(error) => return Err(error),
        }
        ensure!(!bytes.is_empty(), "网络图片为空");
        ensure!(
            supported_image_magic(&bytes),
            "服务器返回的内容不是受支持的图片"
        );
        return Ok(bytes);
    }
    unreachable!()
}

/// FFI entry point for `open_gallery` remote pages. `headers_json` is the merged
/// public + per-page header object. Errors never echo URLs or header values.
pub(crate) fn gallery_fetch(url: &str, headers_json: &str, proxy: Option<&str>) -> Result<Vec<u8>> {
    let url = address(url, None)?;
    let headers = gallery_headers(headers_json)?;
    let route = ProxyPlan::parse(proxy)?;
    let agent = client_agent(GALLERY_TIMEOUT, 0);
    gallery_fetch_with(&url, &headers, &route, |url, fields, remaining| {
        gallery_get(&agent, url, fields, remaining, &route)
    })
}

fn unpack(response: Response<Body>, base: &Url, head: bool) -> Result<Map> {
    let (parts, body) = response.into_parts();
    let status = parts.status.as_u16();
    // Lower-case names; duplicate headers yield the first value. Never expose
    // session cookies or credentials to the page.
    let mut headers = Map::new();
    for name in parts.headers.keys() {
        if !matches!(
            name.as_str(),
            "set-cookie" | "authorization" | "proxy-authorization" | "cookie"
        ) && let Ok(value) = parts.headers[name].to_str()
        {
            headers.insert(name.as_str().into(), value.into());
        }
    }
    // HEAD and 304 Content-Length describe the would-be GET body, not a body sent here.
    let text = if head || matches!(status, 204 | 304) {
        String::new()
    } else {
        match text(body) {
            Err(e) if e.is::<io::Error>() => bail!("HTTPS 响应读取失败"),
            other => other?,
        }
    };
    Ok([
        ("status".into(), INT::from(status).into()),
        (
            "redirect_url".into(),
            redirect_url(&parts.headers, base)
                .unwrap_or_default()
                .into(),
        ),
        ("headers".into(), Dynamic::from_map(headers)),
        ("body".into(), text.into()),
    ]
    .into_iter()
    .collect())
}

fn request(plugin_id: &str, args: Map) -> Result<Map> {
    let opts = prepare(args, RequestKind::Api)?;
    let head = opts.req.method() == Method::HEAD;
    let base = opts.url.clone();
    let response = send(plugin_id, opts)?;
    unpack(response, &base, head)
}

fn download(plugin_id: &str, args: Map, target: &Path, allowed_roots: &[PathBuf]) -> Result<INT> {
    let opts = prepare(args, RequestKind::Download)?;
    ensure!(opts.req.method() != Method::HEAD, "下载不支持 HEAD");
    // UWP safety boundary: the desktop host accepts a larger target surface, but
    // here every target goes through the same allowed-roots check as fs_write.
    let target = ensure_scoped(target, allowed_roots)?;
    ensure!(!target.try_exists()?, "下载目标已存在");
    let parent = target.parent().context("无效的下载路径")?;
    ensure!(parent.is_dir(), "下载目标父目录不存在");
    let response = send(plugin_id, opts)?;
    let status = response.status().as_u16();
    ensure!(status == 200, "HTTP {status}");
    finish_download(response.into_body(), &target)
}

/// Legacy `https_download(url, target)`: HTTPS GET, up to three redirects, final
/// status 200, 128 MiB cap, same UWP target confinement and no-overwrite rule.
fn legacy_download(url: &str, target: &Path, allowed_roots: &[PathBuf]) -> Result<INT> {
    let url = address(url, None)?;
    let target = ensure_scoped(target, allowed_roots)?;
    ensure!(!target.try_exists()?, "下载目标已存在");
    let parent = target.parent().context("无效的下载路径")?;
    ensure!(parent.is_dir(), "下载目标父目录不存在");
    let agent = client_agent(Duration::from_secs(120), 3);
    let response = match agent
        .get(url.as_str())
        .header("Accept-Encoding", "identity")
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Timeout(_)) => bail!("HTTPS 请求超时"),
        Err(_) => bail!("HTTPS 请求失败，请检查地址、网络或证书"),
    };
    let status = response.status().as_u16();
    ensure!(status == 200, "HTTP {status}");
    finish_download(response.into_body(), &target)
}

/// Legacy `https_get(url)`: HTTPS GET with at most three redirects, final status
/// 200, and an 8 MiB UTF-8 body.
fn legacy_get(url: &str) -> Result<String> {
    let url = address(url, None)?;
    let agent = client_agent(Duration::from_secs(30), 3);
    let response = match agent
        .get(url.as_str())
        .header("Accept-Encoding", "identity")
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Timeout(_)) => bail!("HTTPS 请求超时"),
        Err(_) => bail!("HTTPS 请求失败，请检查地址、网络或证书"),
    };
    let status = response.status().as_u16();
    ensure!(status == 200, "HTTP {status}");
    match text(response.into_body()) {
        Err(e) if e.is::<io::Error>() => bail!("HTTPS 响应读取失败"),
        other => other,
    }
}

/// Register the HTTPS and session API for one plugin. The closures capture the
/// plugin id (a session namespace) and the sandbox roots (download targets).
pub(crate) fn register(engine: &mut Engine, plugin_id: &str, allowed_roots: &[PathBuf]) {
    let id = plugin_id.to_owned();
    engine.register_fn(
        "https_request",
        move |opts: Map| -> std::result::Result<Map, Box<rhai::EvalAltResult>> {
            request(&id, opts).map_err(rhai_err)
        },
    );

    let id = plugin_id.to_owned();
    let roots = allowed_roots.to_vec();
    engine.register_fn(
        "https_download",
        move |opts: Map, target: &str| -> std::result::Result<INT, Box<rhai::EvalAltResult>> {
            download(&id, opts, Path::new(target), &roots).map_err(rhai_err)
        },
    );

    let roots = allowed_roots.to_vec();
    engine.register_fn(
        "https_download",
        move |url: &str, target: &str| -> std::result::Result<INT, Box<rhai::EvalAltResult>> {
            legacy_download(url, Path::new(target), &roots).map_err(rhai_err)
        },
    );

    engine.register_fn(
        "https_get",
        move |url: &str| -> std::result::Result<String, Box<rhai::EvalAltResult>> {
            legacy_get(url).map_err(rhai_err)
        },
    );

    let id = plugin_id.to_owned();
    engine.register_fn(
        "https_session_cookie",
        move |name: &str, url: &str| -> std::result::Result<String, Box<rhai::EvalAltResult>> {
            let url = address(url, None).map_err(rhai_err)?;
            begin_session(&id, name, &url, true).map_err(rhai_err)
        },
    );

    let id = plugin_id.to_owned();
    engine.register_fn(
        "https_session_clear",
        move |name: &str| -> std::result::Result<(), Box<rhai::EvalAltResult>> {
            clear_session(&id, name).map_err(rhai_err)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhai::Engine;
    use std::fs;
    use ureq::{SendBody, middleware::MiddlewareNext};

    fn map_from(code: &str) -> Map {
        Engine::new()
            .eval::<Map>(code)
            .expect("valid Rhai map literal")
    }

    fn cookie_headers(values: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append(
                header::SET_COOKIE,
                HeaderValue::from_str(value).expect("valid test Set-Cookie"),
            );
        }
        headers
    }

    #[test]
    fn request_options_accept_methods_headers_and_defaults() -> Result<()> {
        let prepared = prepare(
            map_from(r#"#{url: "https://example.invalid/list"}"#),
            RequestKind::Api,
        )?;
        assert_eq!(prepared.req.method(), Method::GET);
        assert_eq!(prepared.timeout, Duration::from_secs(30));
        assert!(matches!(prepared.route, ProxyPlan::Default));
        assert!(prepared.req.body().is_empty());
        assert_eq!(prepared.req.headers()[header::ACCEPT_ENCODING], "identity");

        for method in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"] {
            let mut args = map_from(r#"#{url: "https://example.invalid/list"}"#);
            args.insert("method".into(), method.to_ascii_lowercase().into());
            args.insert("timeout_ms".into(), 750_i64.into());
            let mut headers = Map::new();
            headers.insert("If-None-Match".into(), "v1".into());
            args.insert("headers".into(), Dynamic::from_map(headers));
            let prepared = prepare(args, RequestKind::Api)?;
            assert_eq!(prepared.req.method().as_str(), method);
            assert_eq!(prepared.timeout, Duration::from_millis(750));
            assert_eq!(prepared.req.headers()["if-none-match"], "v1");
        }
        Ok(())
    }

    #[test]
    fn request_options_reject_bad_arguments_and_oversized_inputs() -> Result<()> {
        for invalid in [
            r#"url: "https://user@example.invalid""#,
            r#"url: "https:/example.invalid""#,
            r#"url: "http://example.invalid""#,
            r#"method: "CONNECT""#,
            "timeout_ms: 0",
            "timeout_ms: 30001",
            "headers: []",
            "body: 1",
            "method: \"HEAD\", json: #{}",
            r#"method: "POST", json: #{}, body: """#,
            r#"method: "POST", form: #{x: []}"#,
            r#"method: "POST", form: #{}, json: #{}"#,
            r#"proxy: "http://user@example.invalid""#,
            r#"headers: #{Host: "other"}"#,
            r#"headers: #{"Transfer-Encoding": "chunked"}"#,
            r#"headers: #{"X-Forwarded-For": "test"}"#,
            r#"headers: #{"X-Real-IP": "test"}"#,
            r#"headers: #{"X-Method-Override": "DELETE"}"#,
            r#"headers: #{Accept: "1", accept: "2"}"#,
            r#"headers: #{Origin: "a\r\nb"}"#,
            r#"session: "account", headers: #{cookie: ""}"#,
            r#"capture_session: false"#,
        ] {
            let code =
                format!(r#"let a = #{{url: "https://example.invalid"}}; a += #{{{invalid}}}; a"#);
            let args = map_from(&code);
            assert!(prepare(args, RequestKind::Api).is_err(), "{invalid}");
        }

        for key in ["body", "json"] {
            let mut args = map_from(r#"#{url: "https://example.invalid/", method: "POST"}"#);
            args.insert(key.into(), "x".repeat(REQUEST_LIMIT + 1).into());
            let err = prepare(args, RequestKind::Api)
                .err()
                .expect("oversized body must be rejected");
            assert!(err.to_string().contains("1 MiB"), "{key}: {err}");
        }
        let mut fields = Map::new();
        fields.insert("a".into(), "?".repeat(REQUEST_LIMIT / 2).into());
        assert!(form_body(fields).is_err());

        let mut big_headers = Map::new();
        big_headers.insert("X-Big".into(), "x".repeat(17 << 10).into());
        let mut args = map_from(r#"#{url: "https://example.invalid/"}"#);
        args.insert("headers".into(), Dynamic::from_map(big_headers));
        let err = prepare(args, RequestKind::Api)
            .err()
            .expect("oversized headers must be rejected");
        assert!(err.to_string().contains("16 KiB"));

        let mut args = map_from(r#"#{url: "https://example.invalid/"}"#);
        args.insert("capture_session".into(), "site".into());
        let err = prepare(args, RequestKind::Download)
            .err()
            .expect("capture_session must be rejected for downloads");
        assert!(err.to_string().contains("未知参数"));

        let prepared = prepare(
            map_from(r#"#{url: "https://example.invalid/"}"#),
            RequestKind::Download,
        )?;
        assert_eq!(prepared.timeout, Duration::from_secs(120));
        for (value, ok) in [(0_i64, false), (120_000, true), (120_001, false)] {
            let mut args = map_from(r#"#{url: "https://example.invalid/"}"#);
            args.insert("timeout_ms".into(), value.into());
            assert_eq!(prepare(args, RequestKind::Download).is_ok(), ok, "{value}");
        }
        Ok(())
    }

    #[test]
    fn request_bodies_are_encoded_and_content_type_can_be_overridden() -> Result<()> {
        let json = prepare(
            map_from(
                r#"#{url: "https://example.invalid/api", method: "POST", json: #{q: "漫画"}}"#,
            ),
            RequestKind::Api,
        )?;
        assert_eq!(json.req.headers()[header::CONTENT_TYPE], "application/json");
        assert_eq!(json.req.body(), r#"{"q":"漫画"}"#.as_bytes());

        let form = prepare(
            map_from(
                r#"#{url: "https://example.invalid/search", method: "POST", form: #{"a&b": "画 +?", page: 2, safe: true}}"#,
            ),
            RequestKind::Api,
        )?;
        assert_eq!(
            form.req.headers()[header::CONTENT_TYPE],
            "application/x-www-form-urlencoded"
        );
        assert_eq!(form.req.body(), b"a%26b=%E7%94%BB+%2B%3F&page=2&safe=true");

        let custom = prepare(
            map_from(
                r#"#{url: "https://example.invalid/", method: "POST", json: #{x: 1}, headers: #{"Content-Type": "application/vnd.test+json"}}"#,
            ),
            RequestKind::Api,
        )?;
        assert_eq!(
            custom.req.headers()[header::CONTENT_TYPE],
            "application/vnd.test+json"
        );

        let raw = prepare(
            map_from(r#"#{url: "https://example.invalid/", method: "PUT", body: "原文"}"#),
            RequestKind::Api,
        )?;
        assert_eq!(raw.req.body(), "原文".as_bytes());
        Ok(())
    }

    #[test]
    fn rhai_reports_option_and_session_errors_before_network() {
        let mut engine = Engine::new();
        register(&mut engine, "unit-options-engine", &[]);
        for (script, expected) in [
            (
                r#"https_request(#{url: "https://example.invalid/", session: "a", capture_session: "b"})"#,
                "不可同时指定",
            ),
            (
                r#"https_request(#{url: "https://example.invalid/", capture_session: ""})"#,
                "1–32",
            ),
            (
                r#"https_request(#{url: "https://example.invalid/", capture_session: "a/b"})"#,
                "1–32",
            ),
            (
                r#"https_request(#{url: "https://example.invalid/", bogus: 1})"#,
                "未知参数",
            ),
            (
                r#"https_request(#{url: "http://example.invalid/"})"#,
                "HTTPS",
            ),
            (
                r#"https_download(#{url: "https://example.invalid/", capture_session: "site"}, "target.bin")"#,
                "未知参数",
            ),
            (
                r#"https_session_cookie("a/b", "https://example.invalid/")"#,
                "1–32",
            ),
            (r#"https_session_clear("a/b")"#, "1–32"),
            (
                r#"https_session_cookie("site", "http://example.invalid/")"#,
                "HTTPS",
            ),
            (
                r#"https_download("http://example.invalid/", "target.bin")"#,
                "HTTPS",
            ),
            (r#"https_get("http://example.invalid/")"#, "HTTPS"),
        ] {
            let err = engine.eval::<Dynamic>(script).unwrap_err().to_string();
            assert!(err.contains(expected), "{script}: {err}");
        }

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("x.bin");
        let mut scope = rhai::Scope::new();
        scope.push("target", target.display().to_string());
        let err = engine
            .eval_with_scope::<Dynamic>(
                &mut scope,
                r#"https_download(#{url: "https://example.invalid/", method: "HEAD"}, target)"#,
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("下载不支持 HEAD"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn response_unpack_filters_headers_and_resolves_safe_redirects() -> Result<()> {
        let base = Url::parse("https://example.invalid/a/b?q=old")?;
        for (location, expected) in [
            ("../c?q=new#x", "https://example.invalid/c?q=new"),
            ("//cdn.invalid/image", "https://cdn.invalid/image"),
            ("http://example.invalid/", ""),
            ("https://user@example.invalid/", ""),
            ("", ""),
        ] {
            let response = Response::builder()
                .status(302)
                .header("Location", location)
                .header("Set-Cookie", "sid=secret")
                .header("Authorization", "Bearer secret")
                .header("Cookie", "private")
                .header("Proxy-Authorization", "private")
                .header("Retry-After", "10")
                .body(Body::builder().data(""))?;
            let map = unpack(response, &base, false)?;
            assert_eq!(map["status"].as_int().unwrap(), 302);
            assert_eq!(map["redirect_url"].clone().into_string().unwrap(), expected);
            let headers = map["headers"].clone().try_cast::<Map>().unwrap();
            assert_eq!(headers["retry-after"].clone().into_string().unwrap(), "10");
            for hidden in [
                "set-cookie",
                "authorization",
                "cookie",
                "proxy-authorization",
            ] {
                assert!(!headers.contains_key(hidden), "{hidden}");
            }
        }
        let mut headers = HeaderMap::new();
        headers.append(header::LOCATION, "/x".parse()?);
        headers.append(header::LOCATION, "/y".parse()?);
        assert!(redirect_url(&headers, &base).is_none());
        Ok(())
    }

    #[test]
    fn response_bodies_are_bounded_and_empty_for_no_content_or_head() -> Result<()> {
        let base = Url::parse("https://example.invalid/")?;
        for (status, head) in [(204, false), (304, false), (200, true)] {
            let response = Response::builder()
                .status(status)
                .body(Body::builder().limit(1024).data(""))?;
            let result = unpack(response, &base, head)?;
            assert_eq!(result["status"].as_int().unwrap(), INT::from(status));
            assert_eq!(result["body"].clone().into_string().unwrap(), "");
        }
        for body in [
            Body::builder().data([0xff]),
            Body::builder().limit((8 << 20) + 1).data(""),
        ] {
            assert!(unpack(Response::new(body), &base, false).is_err());
        }
        Ok(())
    }

    #[test]
    fn response_headers_update_sessions_before_body_reads() -> Result<()> {
        fn mock(req: Request<SendBody>, _: MiddlewareNext) -> Result<Response<Body>, ureq::Error> {
            match (req.method().as_str(), req.uri().path()) {
                ("GET", "/redirect") => Ok(Response::builder()
                    .status(302)
                    .header("Location", "/next")
                    .header("Set-Cookie", "sid=old; Path=/")
                    .header("Set-Cookie", "sort=date; Path=/books")
                    .body(Body::builder().data(""))?),
                ("HEAD", "/broken") => {
                    // capture_session must not send the stored cookie.
                    assert!(!req.headers().contains_key(header::COOKIE));
                    Ok(Response::builder()
                        .status(304)
                        .header("Set-Cookie", "sid=fresh; Path=/")
                        // Declared length 9 with only one byte: reading the body fails,
                        // but the header must already have been captured.
                        .body(Body::builder().limit(9).data([2]))?)
                }
                ("GET", "/use") => {
                    let cookie = &req.headers()[header::COOKIE];
                    assert!(cookie.is_sensitive());
                    assert_eq!(cookie, "sid=fresh");
                    Ok(Response::builder().body(Body::builder().data(""))?)
                }
                ("GET", "/capture-only") => {
                    // Manual Cookie is sent verbatim in capture-only mode.
                    assert_eq!(req.headers()[header::COOKIE], "manual=1");
                    Ok(Response::builder()
                        .status(404)
                        .header("Set-Cookie", "prefs=1; Path=/")
                        .body(Body::builder().limit(9).data([2]))?)
                }
                _ => unreachable!(),
            }
        }

        let agent = Agent::config_builder().middleware(mock).build().new_agent();
        let pid = "unit-cookie-network";
        let base = Url::parse("https://example.invalid/")?;

        // `session` creates the bucket, sends nothing (empty), and captures 302 cookies.
        let opts = prepare(
            map_from(r#"#{url: "https://example.invalid/redirect", session: "Site_1"}"#),
            RequestKind::Api,
        )?;
        let response = send_with_agent(pid, opts, agent.clone())?;
        assert_eq!(response.status().as_u16(), 302);
        let saved = begin_session(pid, "Site_1", &base, true)?;
        assert!(saved.contains("sid=old") && !saved.contains("sort=date"));

        // HEAD/304: no stored cookie is sent with capture_session; the new cookie is saved.
        let opts = prepare(
            map_from(
                r#"#{url: "https://example.invalid/broken", method: "HEAD", capture_session: "Site_1"}"#,
            ),
            RequestKind::Api,
        )?;
        let head = opts.req.method() == Method::HEAD;
        let response = send_with_agent(pid, opts, agent.clone())?;
        assert_eq!(response.status().as_u16(), 304);
        let map = unpack(response, &base, head)?;
        assert_eq!(map["body"].clone().into_string().unwrap(), "");
        let current = begin_session(pid, "Site_1", &base, true)?;
        assert_eq!(current, "sid=fresh");

        // `session` now sends the refreshed cookie.
        let opts = prepare(
            map_from(r#"#{url: "https://example.invalid/use", session: "Site_1"}"#),
            RequestKind::Api,
        )?;
        let response = send_with_agent(pid, opts, agent.clone())?;
        assert_eq!(response.status().as_u16(), 200);

        // capture_session allows a manual Cookie, keeps it out of the jar, and still
        // records response cookies when the body later fails to read.
        let opts = prepare(
            map_from(
                r#"#{url: "https://example.invalid/capture-only", capture_session: "cap", headers: #{Cookie: "manual=1"}}"#,
            ),
            RequestKind::Api,
        )?;
        let response = send_with_agent(pid, opts, agent)?;
        assert_eq!(response.status().as_u16(), 404);
        assert!(unpack(response, &base, false).is_err());
        let captured = begin_session(pid, "cap", &base, true)?;
        assert_eq!(captured, "prefs=1");
        Ok(())
    }

    #[test]
    fn proxy_plans_are_strict_and_redact_rejected_input() -> Result<()> {
        assert!(matches!(ProxyPlan::parse(None)?, ProxyPlan::Default));
        assert!(matches!(
            ProxyPlan::parse(Some("direct"))?,
            ProxyPlan::Direct
        ));
        for raw in [
            "https://SECRET.test/",
            "http://[::1]:9000",
            "http://localhost",
            "http://127.0.0.1:7890",
        ] {
            assert!(
                matches!(ProxyPlan::parse(Some(raw))?, ProxyPlan::Proxy(_)),
                "{raw}"
            );
        }
        for bad in [
            "",
            "direct ",
            "https://@secret",
            "socks://secret",
            "https://secret:0",
            "http://secret:",
            "http://secret:99999",
            "http://secret#",
            "http://secret//",
            "http://secret/..",
            "http://secret?x",
            "http://secret;direct",
            "http://*.secret",
            "http://%2A.secret",
            "http://a:b@secret",
        ] {
            let err = ProxyPlan::parse(Some(bad)).err().expect("must reject");
            assert!(!err.to_string().contains("secret"), "{bad}: {err}");
        }
        Ok(())
    }

    #[test]
    fn downloads_require_sandboxed_new_targets_and_reject_head() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let plugin = dir.path().join("plugin");
        let data = dir.path().join("plugin-data");
        fs::create_dir_all(&plugin)?;
        fs::create_dir_all(&data)?;
        let roots = vec![plugin.clone(), data.clone()];
        let existing = plugin.join("exists.bin");
        fs::write(&existing, b"old")?;
        let outside = dir.path().join("outside.bin");

        let options = || map_from(r#"#{url: "https://example.invalid/file"}"#);
        for (target, expected) in [
            (existing.clone(), "已存在"),
            (plugin.join("missing").join("file.bin"), "父目录"),
            (plugin.join("..").join("outside.bin"), "沙盒"),
            (
                plugin
                    .join("..")
                    .join("plugin-data")
                    .join("..")
                    .join("outside.bin"),
                "沙盒",
            ),
            (outside.clone(), "沙盒"),
        ] {
            let err = download("unit-download", options(), &target, &roots).unwrap_err();
            assert!(err.to_string().contains(expected), "{target:?}: {err}");
        }
        assert_eq!(fs::read(&existing)?, b"old");
        assert!(!outside.exists());

        let head_target = plugin.join("head.bin");
        let err = download(
            "unit-download",
            map_from(r#"#{url: "https://example.invalid/", method: "HEAD"}"#),
            &head_target,
            &roots,
        )
        .unwrap_err();
        assert!(err.to_string().contains("下载不支持 HEAD"));
        assert!(!head_target.exists());

        let err = legacy_download("https://example.invalid/file", &outside, &roots).unwrap_err();
        assert!(err.to_string().contains("沙盒"));
        let err = legacy_download("https://example.invalid/file", &existing, &roots).unwrap_err();
        assert!(err.to_string().contains("已存在"));
        let err = legacy_download(
            "https://example.invalid/file",
            &plugin.join("missing").join("file.bin"),
            &roots,
        )
        .unwrap_err();
        assert!(err.to_string().contains("父目录"));
        assert_eq!(fs::read(&existing)?, b"old");
        Ok(())
    }

    #[test]
    fn session_cookies_round_trip_are_origin_path_scoped_and_clearable() -> Result<()> {
        let pid = "unit-cookie-roundtrip";
        let root = Url::parse("https://example.invalid/")?;
        // As in a real request, the session bucket exists before headers arrive.
        begin_session(pid, "Site_1", &root, false)?;
        finish_session(
            pid,
            "Site_1",
            &root,
            &cookie_headers(&[
                "sid=old; Path=/; HttpOnly",
                "sort=date; Path=/books",
                "prefs=1; Path=/",
                "wide=1; Domain=example.invalid; Path=/",
            ]),
        )?;

        let cookies = begin_session(pid, "Site_1", &root, true)?;
        assert!(cookies.contains("sid=old"), "{cookies}");
        assert!(cookies.contains("prefs=1"), "{cookies}");
        assert!(cookies.contains("wide=1"), "{cookies}");
        assert!(!cookies.contains("sort=date"), "{cookies}");

        let books = begin_session(
            pid,
            "Site_1",
            &Url::parse("https://example.invalid/books/1")?,
            true,
        )?;
        assert!(books.contains("sort=date"), "{books}");
        assert!(books.contains("sid=old"), "{books}");

        let bookshelf = begin_session(
            pid,
            "Site_1",
            &Url::parse("https://example.invalid/bookshelf")?,
            true,
        )?;
        assert!(!bookshelf.contains("sort=date"), "{bookshelf}");

        // Origin isolation includes scheme, host, and port; a parent-domain cookie
        // never appears in another origin's bucket.
        for other in [
            "https://other.invalid/",
            "https://example.invalid:8443/",
            "https://sub.example.invalid/",
        ] {
            let cookie = begin_session(pid, "Site_1", &Url::parse(other)?, true)?;
            assert_eq!(cookie, "", "{other}");
        }
        // Session names are case-sensitive.
        assert_eq!(begin_session(pid, "site_1", &root, true)?, "");

        // Same name on the same path overwrites the old value.
        finish_session(pid, "Site_1", &root, &cookie_headers(&["sid=new; Path=/"]))?;
        let refreshed = begin_session(pid, "Site_1", &root, true)?;
        assert!(refreshed.contains("sid=new"), "{refreshed}");
        assert!(!refreshed.contains("sid=old"), "{refreshed}");

        // An expired cookie deletes the stored one.
        finish_session(
            pid,
            "Site_1",
            &root,
            &cookie_headers(&["prefs=; Path=/; Max-Age=0"]),
        )?;
        let after_delete = begin_session(pid, "Site_1", &root, true)?;
        assert!(!after_delete.contains("prefs"), "{after_delete}");

        clear_session(pid, "Site_1")?;
        assert_eq!(begin_session(pid, "Site_1", &root, true)?, "");
        assert!(clear_session(pid, "bad/name").is_err());
        Ok(())
    }

    #[test]
    fn session_storage_enforces_origin_cookie_size_and_session_limits() -> Result<()> {
        let pid = "unit-cookie-limits";
        begin_session(pid, "s", &Url::parse("https://origin0.invalid/")?, false)?;
        for i in 0..MAX_ORIGINS_PER_SESSION {
            let url = Url::parse(&format!("https://origin{i}.invalid/"))?;
            let cookie = format!("c{i}=1; Path=/");
            finish_session(pid, "s", &url, &cookie_headers(&[cookie.as_str()]))?;
        }
        let extra = Url::parse("https://origin32.invalid/")?;
        let err =
            finish_session(pid, "s", &extra, &cookie_headers(&["c32=1; Path=/"])).unwrap_err();
        assert!(err.to_string().contains("32 个来源"), "{err}");
        // Atomic rejection: the 33rd origin was not committed.
        assert_eq!(begin_session(pid, "s", &extra, true)?, "");

        let jar_url = Url::parse("https://cookies.invalid/")?;
        begin_session(pid, "many", &jar_url, false)?;
        for i in 0..MAX_COOKIES_PER_SESSION {
            let cookie = format!("c{i}=1; Path=/");
            finish_session(pid, "many", &jar_url, &cookie_headers(&[cookie.as_str()]))?;
        }
        let err = finish_session(pid, "many", &jar_url, &cookie_headers(&["c128=1; Path=/"]))
            .unwrap_err();
        assert!(err.to_string().contains("128 个 Cookie"), "{err}");
        let header = begin_session(pid, "many", &jar_url, true)?;
        assert!(
            !header.contains("c128"),
            "{}",
            &header[..header.len().min(80)]
        );
        assert_eq!(header.split(';').count(), MAX_COOKIES_PER_SESSION);

        // Oversized Set-Cookie entries (> 4096 bytes) are ignored individually.
        let size_pid = "unit-cookie-size-limits";
        let huge = format!("huge={}; Path=/", "x".repeat(4090));
        begin_session(size_pid, "s", &jar_url, false)?;
        finish_session(size_pid, "s", &jar_url, &cookie_headers(&[huge.as_str()]))?;
        assert_eq!(begin_session(size_pid, "s", &jar_url, true)?, "");

        // A stored cookie header is capped at 16 KiB ...
        let mut big = HeaderMap::new();
        for i in 0..5 {
            big.append(
                header::SET_COOKIE,
                HeaderValue::from_str(&format!("k{i}={}; Path=/", "x".repeat(3900)))?,
            );
        }
        begin_session(size_pid, "big", &jar_url, false)?;
        finish_session(size_pid, "big", &jar_url, &big)?;
        let err = begin_session(size_pid, "big", &jar_url, true).unwrap_err();
        assert!(err.to_string().contains("16 KiB"), "{err}");
        // ... but capture-only mode must still be allowed to refresh those cookies.
        assert_eq!(begin_session(size_pid, "big", &jar_url, false)?, "");

        // Per-plugin session cap.
        let session_pid = "unit-cookie-session-limit";
        for i in 0..MAX_SESSIONS_PER_PLUGIN {
            begin_session(session_pid, &format!("s{i}"), &jar_url, false)?;
        }
        let err = begin_session(session_pid, "s32", &jar_url, false).unwrap_err();
        assert!(err.to_string().contains("32 个会话"), "{err}");
        Ok(())
    }

    #[test]
    fn gallery_headers_are_strict_whitelisted_and_sensitive() -> Result<()> {
        let headers = gallery_headers(
            r#"{"Referer":"https://site.invalid/g/","User-Agent":"ASV-Hentai/1.6.5","Cookie":"sid=1","Authorization":"Bearer t","Accept":"image/*"}"#,
        )?;
        assert_eq!(headers.len(), 5);
        assert!(headers.contains_key("referer"));
        assert!(headers["cookie"].is_sensitive());
        assert!(headers["authorization"].is_sensitive());
        assert_eq!(headers["user-agent"], "ASV-Hentai/1.6.5");

        for invalid in [
            "[]",
            "null",
            "{",
            r#"{"x-token":"1"}"#,
            r#"{"Referer":1}"#,
            r#"{"Referer":""}"#,
            r#"{"Referer":" "}"#,
            r#"{"Referer":"a\r\nb"}"#,
            r#"{"Referer":"图片"}"#,
            r#"{"Referer":"a\u007fb"}"#,
        ] {
            let err = gallery_headers(invalid).unwrap_err();
            assert!(!err.to_string().contains("图片"), "{invalid}: {err}");
        }
        let huge = format!(r#"{{"Referer":"{}"}}"#, "a".repeat((16 << 10) + 1));
        assert!(gallery_headers(&huge).is_err());
        Ok(())
    }

    #[test]
    fn gallery_fetch_strips_custom_headers_after_cross_origin_redirects() -> Result<()> {
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Vec<(String, bool, bool, bool, bool, bool)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let recorder = seen.clone();
        let mock = move |req: Request<SendBody>,
                         _: MiddlewareNext|
              -> Result<Response<Body>, ureq::Error> {
            let host = req.uri().host().unwrap_or("").to_owned();
            let path = req.uri().path().to_owned();
            let user_agent = req
                .headers()
                .get(header::USER_AGENT)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("")
                .to_owned();
            recorder.lock().unwrap().push((
                format!("{host}{path}"),
                req.headers().contains_key(header::COOKIE),
                req.headers().contains_key(header::REFERER),
                req.headers().contains_key(header::AUTHORIZATION),
                req.headers().contains_key(header::ACCEPT_ENCODING),
                user_agent == "ASV-Hentai/1.6.5",
            ));
            let next = match (host.as_str(), path.as_str()) {
                ("example.invalid", "/start") => Some("https://cdn.invalid/next"),
                ("cdn.invalid", "/next") => Some("https://example.invalid/final"),
                _ => None,
            };
            if let Some(location) = next {
                return Ok(Response::builder()
                    .status(302)
                    .header("Location", location)
                    .body(Body::builder().data(""))?);
            }
            assert_eq!(path, "/final");
            Ok(Response::builder()
                .status(200)
                .header("Content-Type", "image/jpeg")
                .body(
                    Body::builder()
                        .data([0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F']),
                )?)
        };

        let agent = Agent::config_builder().middleware(mock).build().new_agent();
        let headers = gallery_headers(
            r#"{"referer":"https://site.invalid/g/","user-agent":"ASV-Hentai/1.6.5","cookie":"sid=secret","authorization":"Bearer secret"}"#,
        )?;
        let route = ProxyPlan::parse(None)?;
        let start = Url::parse("https://example.invalid/start")?;
        let bytes = gallery_fetch_with(&start, &headers, &route, |url, fields, remaining| {
            gallery_get(&agent, url, fields, remaining, &route)
        })?;
        assert_eq!(bytes.len(), 10);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].0, "example.invalid/start");
        assert!(seen[0].1 && seen[0].2 && seen[0].3 && seen[0].4 && seen[0].5);
        for row in &seen[1..] {
            assert!(!row.1 && !row.2 && !row.3, "{row:?}");
            assert!(row.4, "{row:?}");
            assert!(!row.5, "{row:?}");
        }
        Ok(())
    }

    #[test]
    fn gallery_fetch_enforces_redirect_and_status_limits() -> Result<()> {
        use std::sync::{Arc, Mutex};
        let calls = Arc::new(Mutex::new(0usize));
        let counter = calls.clone();
        let redirecting =
            move |_: Request<SendBody>, _: MiddlewareNext| -> Result<Response<Body>, ureq::Error> {
                *counter.lock().unwrap() += 1;
                Ok(Response::builder()
                    .status(302)
                    .header("Location", "https://example.invalid/loop")
                    .body(Body::builder().data(""))?)
            };
        let agent = Agent::config_builder()
            .middleware(redirecting)
            .build()
            .new_agent();
        let route = ProxyPlan::parse(None)?;
        let empty = BTreeMap::new();
        let url = Url::parse("https://example.invalid/loop")?;
        let err = gallery_fetch_with(&url, &empty, &route, |url, fields, remaining| {
            gallery_get(&agent, url, fields, remaining, &route)
        })
        .unwrap_err();
        assert!(err.to_string().contains("重定向次数过多"), "{err}");
        assert_eq!(*calls.lock().unwrap(), GALLERY_MAX_REDIRECTS + 1);

        let html_agent = Agent::config_builder()
            .middleware(
                |_: Request<SendBody>, _: MiddlewareNext| -> Result<Response<Body>, ureq::Error> {
                    Ok(Response::builder()
                        .status(200)
                        .header("Content-Type", "text/html; charset=utf-8")
                        .body(Body::builder().data("<html>not an image</html>"))?)
                },
            )
            .build()
            .new_agent();
        let err = gallery_fetch_with(&url, &empty, &route, |url, fields, remaining| {
            gallery_get(&html_agent, url, fields, remaining, &route)
        })
        .unwrap_err();
        assert!(err.to_string().contains("网页而非图片"), "{err}");

        let missing_agent = Agent::config_builder()
            .middleware(
                |_: Request<SendBody>, _: MiddlewareNext| -> Result<Response<Body>, ureq::Error> {
                    Ok(Response::builder()
                        .status(404)
                        .body(Body::builder().data("missing"))?)
                },
            )
            .build()
            .new_agent();
        let err = gallery_fetch_with(&url, &empty, &route, |url, fields, remaining| {
            gallery_get(&missing_agent, url, fields, remaining, &route)
        })
        .unwrap_err();
        assert!(err.to_string().contains("HTTP 404"), "{err}");

        for sample in [
            &b"\x89PNG\r\n\x1a\nrest"[..],
            &b"GIF87arest"[..],
            &b"GIF89arest"[..],
            &b"RIFF\x00\x00\x00\x00WEBPrest"[..],
        ] {
            assert!(supported_image_magic(sample));
        }
        assert!(!supported_image_magic(b"RIFF\x00\x00\x00\x00WAVE"));
        assert!(!supported_image_magic(b"<html>"));
        Ok(())
    }

    #[test]
    fn gallery_fetch_rejects_bad_urls_headers_and_proxies_before_network() {
        let err = gallery_fetch("http://example.invalid/", "{}", None).unwrap_err();
        assert!(err.to_string().contains("HTTPS"), "{err}");
        let err = gallery_fetch("https://user@example.invalid/", "{}", None).unwrap_err();
        assert!(err.to_string().contains("HTTPS"), "{err}");
        let err =
            gallery_fetch("https://example.invalid/", r#"{"x-token":"secret"}"#, None).unwrap_err();
        assert!(err.to_string().contains("不支持"), "{err}");
        let err = gallery_fetch(
            "https://example.invalid/",
            "{}",
            Some("http://user:secret@127.0.0.1:7890"),
        )
        .unwrap_err();
        assert!(!err.to_string().contains("secret"), "{err}");
    }
}
