// 页面只能传来上一次的版本标记，不能让它决定网址、凭据或本机操作。
// 改成自己的接口时，也应把联网范围和输入检查放在这个边界上。
fn releases(ctx) {
    let tag = ctx.message;
    if type_of(tag) != "string" || tag.len() > 256 { throw "需要一个有效的版本标记"; }
    let headers = #{ Accept: "application/vnd.github+json", "User-Agent": "AsakoView-Pulse" };
    if tag != "" { headers["If-None-Match"] = tag; }
    let response = https_request(#{
        url: "https://api.github.com/repos/AsaMisogi/Asako-View/releases?per_page=6",
        timeout_ms: 12000,
        headers: headers
    });
    // 304 没有正文；非成功状态也不把服务端的诊断信息直接显示给读者。
    let result = #{ status: response.status };
    if response.status == 200 {
        let items = [];
        for item in json_parse(response.body) {
            // 把资源下载地址、作者资料等界面用不到的字段留在后台。
            items.push(#{
                version: item.tag_name,
                date: item.published_at,
                preview: item.prerelease,
                notes: item.body
            });
        }
        result.items = items;
        result.etag = response.headers["etag"];
    }
    #{ action: "reply", data: result }
}
