"use strict";

const $ = selector => document.querySelector(selector);
const intro = $("#intro"), connect = $("#connect"), list = $("main");
const refresh = $("#refresh"), toggle = $("#toggle"), statusLine = $("#status");
const warning = $("#alert"), retry = $("#alert button");

// 与宿主的四个语言代码一致；切换语言只重排现有内容，不重复发起网络请求。
const copy = {
  "zh-CN": ["查看版本动态","连接 GitHub 后，在这里查看公开发布说明。仅在侧栏可见时每分钟刷新。","连接 GitHub","重试","预发布","最新","暂无发布说明","还没有公开发布的版本。","立即刷新","继续自动刷新","暂停自动刷新","正在刷新…","已暂停自动刷新","上次成功","已检查","GitHub 暂时限制了访问，请稍后再试。","GitHub 请求失败","连接超时。","未能更新，请检查网络连接。","请使用 AsakoView 1.3.2 或更高版本打开。"],
  "zh-TW": ["查看版本動態","連線 GitHub 後，在這裡查看公開發行說明。僅在側欄可見時每分鐘更新。","連線 GitHub","重試","預發行","最新","暫無發行說明","還沒有公開發行的版本。","立即重新整理","繼續自動更新","暫停自動更新","更新中…","已暫停自動更新","上次成功","已檢查","GitHub 暫時限制了存取，請稍後再試。","GitHub 請求失敗","連線逾時。","無法更新，請檢查網路連線。","請使用 AsakoView 1.3.2 或更新版本開啟。"],
  en: ["Release updates","Connect to GitHub to read public release notes. Refreshes every minute while visible.","Connect to GitHub","Retry","Pre-release","Latest","No release notes","No public releases yet.","Refresh now","Resume auto-refresh","Pause auto-refresh","Refreshing…","Auto-refresh paused","Last success","Checked","GitHub rate limit reached. Try again later.","GitHub request failed","Connection timed out.","Update failed. Check your connection.","Open in AsakoView 1.3.2 or later."],
  ja: ["リリース情報","GitHub に接続して公開リリースノートを表示します。表示中のみ毎分更新します。","GitHub に接続","再試行","プレリリース","最新","リリースノートなし","公開リリースはまだありません。","今すぐ更新","自動更新を再開","自動更新を一時停止","更新中…","自動更新を停止中","前回成功","確認済み","GitHub のアクセス制限中です。後でもう一度お試しください。","GitHub リクエスト失敗","接続がタイムアウトしました。","更新できません。接続を確認してください。","AsakoView 1.3.2 以降で開いてください。"]
};
let locale = "zh-CN", t = copy[locale], releases, httpStatus;
let connected = false, paused = false, timer, pending;
let checked, etag = "", nextCheck = 0, issue = "";
const visible = () => window.asako?.active && !document.hidden;
const running = () => connected && !paused && visible();

// 只绘制文本。即使远端正文里嵌了标签、链接或图片，也不会执行或加载它们。
function append(parent, tag, text) {
  const el = document.createElement(tag);
  el.textContent = text;
  parent.append(el);
  return el;
}

function showReleases(items) {
  const open = new Map(Array.from(list.children, el => [el.dataset.version, el.open]));
  const content = document.createDocumentFragment();
  items.forEach(({version, date, preview, notes}, index) => {
    const row = append(content, "details", "");
    row.dataset.version = version;
    row.open = open.get(version) ?? index === 0;
    const summary = append(row, "summary", "");
    append(summary, "b", version);
    if (preview || index === 0) append(summary, "span", preview ? t[4] : t[5]);
    append(summary, "time", new Date(date).toLocaleDateString(locale)).dateTime = date;
    const body = append(row, "div", "");
    body.className = "notes";
    for (let line of (notes || t[6]).split(/\r?\n/)) {
      line = line.trim();
      if (!line || /^#\s+AsakoView /i.test(line)) continue;
      const heading = /^#+\s+/.test(line), bullet = /^[-*] /.test(line);
      line = line.replace(/^#+\s+/, "").replace(/^[-*] /, "• ").replace(/\*\*|\x60/g, "");
      append(body, "div", line).className = heading ? "heading" : bullet ? "bullet" : "";
    }
  });
  if (!items.length) append(content, "p", t[7]);
  list.replaceChildren(content);
}

// 自动检查只更新状态栏，保留原列表、滚动位置和已展开的段落。
function controls() {
  intro.hidden = connected;
  refresh.hidden = toggle.hidden = list.hidden = !connected;
  refresh.disabled = retry.disabled = !!pending;
  refresh.title = refresh.ariaLabel = t[8];
  toggle.title = toggle.ariaLabel = paused ? t[9] : t[10];
  $("#toggle path").setAttribute("d", paused ? "M7 4l12 8-12 8Z" : "M8 5v14M16 5v14");
  warning.hidden = !issue;
  $("#alert span").textContent = issue ? t[issue] + (issue === 16 ? " (" + httpStatus + ")" : "") : "";
  const last = checked ? checked.toLocaleTimeString(locale, {hour12: false}) : "";
  statusLine.textContent = pending ? t[11] : paused ? t[12]
    : !checked ? "GitHub Releases" : (issue ? t[13] : t[14]) + " " + last;
}

function schedule() {
  clearTimeout(timer);
  if (running()) timer = setTimeout(load, Math.max(0, nextCheck - Date.now()));
}

async function load() {
  if (!connected || !visible() || pending) return;
  clearTimeout(timer);
  const request = pending = new AbortController();
  controls();
  try {
    const data = await window.asako.invoke(etag, {signal: request.signal, timeoutMs: 15000});
    if (pending !== request) return;
    if (data.status === 200) {
      if (!checked || !data.etag || data.etag !== etag) showReleases(releases = data.items);
      etag = data.etag || "";
    } else if (data.status !== 304 || !checked) {
      if ([403, 429].includes(data.status)) {
        paused = true;
        issue = 15;
      } else {
        issue = 16; httpStatus = data.status;
      }
      return;
    }
    checked = new Date();
    issue = "";
  } catch (error) {
    if (pending !== request) return;
    issue = error.name === "TimeoutError" ? 17 : 18;
  } finally {
    // 离开页面后旧任务即使晚到，也不能改新任务的状态或额外开启一个定时器。
    if (pending === request) {
      pending = null;
      nextCheck = Date.now() + 60000;
      controls();
      schedule();
    }
  }
}

function stopRefresh() {
  clearTimeout(timer);
  pending?.abort();
  pending = null;
  controls();
}

connect.onclick = () => {
  if (!window.asako?.invoke) {
    $("p").textContent = t[19];
    connect.disabled = true;
    return;
  }
  connected = true;
  controls();
  load();
};
refresh.onclick = retry.onclick = load;
toggle.onclick = () => {
  paused = !paused;
  if (paused) stopRefresh();
  else load();
};

// 关闭侧栏或切换页面时断开在途调用；短暂离开再回来，不会提前发出下一次请求。
function onVisibility() {
  if (!visible()) stopRefresh();
  else if (!pending) schedule();
}
window.addEventListener("asako:active", onVisibility);
document.addEventListener("visibilitychange", onVisibility);
window.addEventListener("pagehide", stopRefresh);
window.chrome.webview.addEventListener("message", ({data}) => {
  if (data.type !== "init" && data.type !== "context") return;
  if (Object.hasOwn(copy, data.language)) {
    const changed = data.language !== locale;
    document.documentElement.lang = locale = data.language;
    t = copy[locale];
    $("h1").textContent = t[0];
    $("#intro p").textContent = t[1];
    connect.textContent = t[2];
    retry.textContent = t[3];
    if (changed && releases) showReleases(releases);
    controls();
  }
  for (const [name, color] of Object.entries(data.colors)) {
    document.documentElement.style.setProperty("--" + name, color);
  }
});
