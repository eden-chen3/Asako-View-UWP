//! Whole-block syntax highlighting for the UWP Markdown/code viewer.
//!
//! Reuses the upstream line scanner (`asakoview_text::highlight`) and returns
//! UTF-8 text spans with token kinds. The C++ XAML side never needs byte/UTF-16
//! range conversion, so CJK and emoji stay intact in code blocks.

use asakoview_text::highlight::{HighlightState, SyntaxLang};
use serde_json::json;

fn push_span<'a>(spans: &mut Vec<serde_json::Value>, kind: &'a str, text: &'a str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.get("kind").and_then(|v| v.as_str()) == Some(kind)
    {
        if let Some(prev) = last.get("text").and_then(|v| v.as_str()) {
            let merged = format!("{prev}{text}");
            if let Some(obj) = last.as_object_mut() {
                obj.insert("text".into(), serde_json::Value::String(merged));
            }
            return;
        }
    }
    spans.push(json!({ "text": text, "kind": kind }));
}

pub fn highlight_code(lang: &str, code: &str) -> Vec<u8> {
    let syntax = SyntaxLang::from_label(lang.trim());
    let mut state = HighlightState::default();
    let mut spans = Vec::new();
    let lines: Vec<&str> = code.split('\n').collect();
    for (line_index, line) in lines.iter().enumerate() {
        let tokens = state.line(syntax, line);
        let mut pos = 0usize;
        for token in &tokens {
            let start = token.range.start.min(line.len());
            let end = token.range.end.min(line.len()).max(start);
            if start > pos {
                push_span(&mut spans, "Plain", &line[pos..start]);
            }
            if end > start {
                push_span(&mut spans, &format!("{:?}", token.kind), &line[start..end]);
            }
            pos = end.max(pos);
        }
        if pos < line.len() {
            push_span(&mut spans, "Plain", &line[pos..]);
        }
        if line_index + 1 < lines.len() {
            push_span(&mut spans, "Plain", "\n");
        }
    }
    json!({ "spans": spans }).to_string().into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn returns_kind_and_preserves_source() {
        let code = "fn main() {\n    // 你好\n    let s = \"x\";\n}\n";
        let bytes = highlight_code("rust", code);
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let spans = value["spans"].as_array().unwrap();
        let text: String = spans.iter().map(|s| s["text"].as_str().unwrap()).collect();
        assert_eq!(text, code);
        assert!(spans.iter().any(|s| s["kind"] == "Keyword"));
        assert!(spans.iter().any(|s| s["kind"] == "Comment"));
    }

    #[test]
    fn multiline_comment_state_is_carried() {
        let bytes = highlight_code("rust", "/* start\nstill comment */\nfn");
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let spans = value["spans"].as_array().unwrap();
        assert!(
            spans
                .iter()
                .any(|s| s["kind"] == "Comment" && s["text"].as_str().unwrap().contains("still"))
        );
    }
}
