# Pulse · 发布动态

在 AsakoView **1.3.2 或更高版本**，进入 **设置 → 插件与 Mod → 插件市场** 安装 Pulse，或在本地插件中导入 `pulse` 文件夹。核对来源后启用。开发版如果已经发现它，直接启用即可。按 Ctrl+K 搜「发布动态」，点 **连接 GitHub**。

右侧栏显示最近 6 条公开发布记录。点版本号展开或收起说明。可见时每分钟检查一次，右上角可立即刷新或暂停。访问受限时自动暂停，稍后点播放图标继续。断网不清空当前列表。

## 改成自己的接口

- [plugin.toml](plugin.toml) 把侧栏和后端函数 `releases` 配对。复制为新插件时，先改 ID、名称和视图标题。
- [main.rhai](main.rhai) 固定接口地址，用 `https_request` 读取 JSON。替换网址和字段映射，保留状态判断；服务器没有 ETag 时，每次会取完整数据。
- [pulse.js](pulse.js) 用 `await window.asako.invoke(...)` 取得结果。`showReleases` 决定如何展示，`onVisibility` 负责页面离开和返回。所有远端文字都经 `textContent` 显示。

第一次点击连接前不发请求。只访问 GitHub 公开发布接口，不需要令牌，不发送阅读内容，也不写入本地文件。界面仅在当前页面保留上次结果和 ETag。此示例只查看发布记录，不下载或安装更新。
