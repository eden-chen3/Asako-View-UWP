fn quote(ctx) {
    let body = ctx.selected_text;
    body.trim();
    if body == "" { return #{ action: "toast", message: "请先选中文字" }; }
    body.replace("\r\n", "\n");
    body.replace("\r", "\n");
    body.replace("\n", "\n> ");
    let source = "——《" + ctx.doc_title + "》第 " + ctx.page_number + " 页";
    #{ action: "copy", text: "> " + body + "\n> " + source, toast: "已复制 Markdown 引用" }
}

fn count(ctx) {
    let s = ctx.selected_text;
    if s == "" { return #{ action: "toast", message: "请先选中文字" }; }
    let summary = "中文 " + han_count(s) + " 字   ·   共 " + s.len() + " 字符   ·   非空 " + non_blank_count(s);
    #{ action: "toast", message: summary }
}
