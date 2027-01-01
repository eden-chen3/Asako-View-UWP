//! 静态图谱只能推断同作用域、祖先和 :root，真实级联由关联页面的 computed style 提供。
//! 依赖用显式栈做后序求值，长链不占 Rust 调用栈；环内变量不能用自身 fallback 解环。
use super::*;
impl CssDoc {
    pub(super) fn resolve(&mut self, text: &str) {
        let mut scopes = HashMap::new();
        let mut names = vec![];
        let mut defaults = HashMap::new();
        for (i, d) in self.declarations.iter().enumerate() {
            let rule = &self.rules[d.rule];
            let scope = &text[rule.header.clone()];
            if let Some(name) = &rule.property
                && d.name.eq_ignore_ascii_case("initial-value")
            {
                defaults.insert(name.as_str(), i);
                names.push((name.as_str(), i));
            }
            if d.name.starts_with("--") {
                let entry = scopes.entry((scope, d.name.as_str())).or_insert(i);
                if d.important || !self.declarations[*entry].important {
                    *entry = i;
                }
                names.push((d.name.as_str(), i));
            }
        }
        let mut deps = HashMap::new();
        for &(_, i) in &names {
            let d = &self.declarations[i];
            let edges = d
                .refs
                .iter()
                .map(|r| {
                    let name = r.name.as_str();
                    let mut scope = Some(d.rule);
                    while let Some(id) = scope {
                        let rule = &self.rules[id];
                        if let Some(&index) = scopes.get(&(&text[rule.header.clone()], name)) {
                            return Some(index);
                        }
                        scope = rule.parent;
                    }
                    scopes
                        .get(&(":root", name))
                        .or_else(|| scopes.get(&("html", name)))
                        .or_else(|| defaults.get(name))
                        .copied()
                })
                .collect::<Vec<_>>();
            deps.insert(i, edges);
        }
        let mut cycle = HashSet::new();
        let mut values: HashMap<usize, Option<String>> = HashMap::new();
        let mut active = HashMap::new();
        for &(name, root) in &names {
            let mut stack = vec![(root, 0)];
            while let Some(&(i, j)) = stack.last() {
                if values.contains_key(&i) {
                    stack.pop();
                    continue;
                }
                active.insert(i, stack.len() - 1);
                let edges = &deps[&i];
                if let Some(edge) = edges.get(j) {
                    stack.last_mut().unwrap().1 += 1;
                    if let Some(&next) = edge.as_ref() {
                        if let Some(&pos) = active.get(&next) {
                            cycle.extend(stack[pos..].iter().map(|&(k, _)| k));
                        } else if !values.contains_key(&next) {
                            stack.push((next, 0));
                        }
                    }
                    continue;
                }
                let d = &self.declarations[i];
                // 只展开有界的展示值，防止 var(--a) var(--a) 逐层倍增。
                // 超过源文件规模的表达式仍保留原值与全部可点击的引用范围。
                let value = if cycle.contains(&i) {
                    None
                } else {
                    substitute(text, d, edges, &values)
                };
                values.insert(i, value);
                active.remove(&i);
                stack.pop();
            }
            let d = &self.declarations[root];
            let missing = d
                .refs
                .iter()
                .zip(&deps[&root])
                .filter(|(_, v)| v.is_none())
                .map(|(r, _)| r.name.clone())
                .collect();
            let resolved = values[&root]
                .as_deref()
                .unwrap_or(&text[d.value.clone()])
                .to_owned();
            let mut input = Parser::new(&resolved);
            let mut v = Values::default();
            let _ = v.scan(&mut input, false, true);
            let color = v
                .colors
                .first()
                .filter(|(_, span)| span.len() == resolved.len())
                .map(|(rgba, _)| *rgba);
            drop(input);
            self.variables.push(Variable {
                name: name.into(),
                definition: root,
                resolved,
                cycle: cycle.contains(&root),
                missing,
                color,
            });
        }
    }
}
fn substitute(
    text: &str,
    d: &Declaration,
    edges: &[Option<usize>],
    values: &HashMap<usize, Option<String>>,
) -> Option<String> {
    let mut out = String::new();
    let mut at = d.value.start;
    // 引用已按起点排序；命中定义就整体跳过内嵌 fallback，否则只遍历回退子区间。
    let mut ends = vec![];
    for (r, edge) in d.refs.iter().zip(edges) {
        if r.span.start < at {
            continue;
        }
        while let Some(&(end, next)) = ends.last()
            && end <= r.span.start
        {
            out.push_str(&text[at..end]);
            at = next;
            ends.pop();
        }
        out.push_str(&text[at..r.span.start]);
        if let Some(value) = edge.and_then(|i| values.get(&i)?.as_deref()) {
            if out.len() + value.len() > text.len().max(4096) {
                return None;
            }
            out.push_str(value);
            at = r.span.end;
        } else {
            let fallback = r.fallback.as_ref()?;
            ends.push((fallback.end, r.span.end));
            at = fallback.start;
        }
    }
    while let Some((end, next)) = ends.pop() {
        out.push_str(&text[at..end]);
        at = next;
    }
    out.push_str(&text[at..d.value.end]);
    Some(out.trim().to_owned())
}
