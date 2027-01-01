//! 仅整理已提取的一页，不依赖 PDFium。保留后端的字符顺序和原文，
//! 不按整页 y 坐标重新排序（会把双栏、脚注和正文相互穿插）。
use asakoview_core::{PageText, TextRect};
use std::ops::Range;

#[derive(Debug)]
pub struct PdfSourcePage {
    /// 与后端一致，从 0 开始。页眉与空页提示属于界面，不参与搜索。
    pub page: usize,
    pub header: String,
    pub raw_text: String,
    pub lines: Vec<PdfSourceLine>,
    pub empty_hint: Option<&'static str>,
    /// 预计算好的排版纯文本，避免选区/点击/搜索/复制时反复重新拼接分配。
    formatted: String,
}
#[derive(Debug)]
pub struct PdfSourceLine {
    pub number: usize,
    pub text: String,
    /// 原始 PageText::chars 的下标，便于反查字框。不是 UTF-8 字节下标。
    pub char_range: Range<usize>,
    /// 展示时在段前额外留白，不把视觉空行混入正文行号。
    pub paragraph_start: bool,
}

impl PdfSourcePage {
    pub fn new(page: usize, source: &PageText) -> Self {
        let mut lines = vec![];
        let mut text = String::new();
        let mut start = 0;
        let mut last: Option<TextRect> = None;
        let mut breaks = 0;
        let mut paragraph = true;
        let finish =
            |lines: &mut Vec<PdfSourceLine>, text: &mut String, start, end, paragraph_start| {
                if !text.trim().is_empty() {
                    lines.push(PdfSourceLine {
                        number: lines.len() + 1,
                        text: text.trim_end().into(),
                        char_range: start..end,
                        paragraph_start,
                    });
                }
                text.clear();
            };
        for (i, c) in source.chars.iter().enumerate() {
            if matches!(c.ch, '\r' | '\n') {
                if c.ch != '\n' || i == 0 || source.chars[i - 1].ch != '\r' {
                    breaks += 1;
                }
                if !text.is_empty() {
                    finish(&mut lines, &mut text, start, i, paragraph);
                }
                start = i + 1;
                continue;
            }
            if c.ch.is_whitespace() {
                if !text.is_empty() && !text.ends_with(' ') {
                    text.push(' ');
                }
                continue;
            }
            let bounds = c.bounds.filter(|b| b.height > 0. && b.width > 0.);
            let mut wrap = false;
            let mut gap = false;
            let mut large_gap = false;
            if let (Some(a), Some(b)) = (last, bounds) {
                // 标点的紧框常比汉字矮，取较大字高，并用重叠区而非顶边差判断同一行。
                let em = a.height.max(b.height);
                let overlap = (a.y + a.height).min(b.y + b.height) - a.y.max(b.y);
                let dx = b.x - a.x - a.width;
                let reset = b.x <= a.x && overlap < 0.2 * a.height.min(b.height);
                wrap = reset || overlap < -0.12 * em || b.x + em < a.x || dx > 3.0 * em;
                large_gap = b.y - (a.y + a.height) > em || b.y + em < a.y;
                gap = dx > 0.32 * em;
            }
            if wrap && !text.is_empty() {
                finish(&mut lines, &mut text, start, i, paragraph);
                start = i;
            }
            if text.is_empty() {
                paragraph = lines.is_empty() || breaks >= 2 || large_gap;
            } else if gap && !text.ends_with(' ') {
                text.push(' ');
            }
            text.push(c.ch);
            last = bounds;
            breaks = 0;
        }
        finish(&mut lines, &mut text, start, source.chars.len(), paragraph);
        let empty_hint = lines
            .is_empty()
            .then_some("本页没有可提取的文字，可切换到阅览模式查看原页。");
        let mut formatted = String::new();
        for line in &lines {
            if line.number > 1 {
                formatted.push_str(if line.paragraph_start { "\n\n" } else { "\n" });
            }
            formatted.push_str(&line.text);
        }
        Self {
            page,
            header: format!("第 {} 页", page + 1),
            raw_text: source.text(),
            lines,
            empty_hint,
            formatted,
        }
    }

    pub fn formatted_text(&self) -> &str {
        &self.formatted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use asakoview_core::CharBox;
    #[test]
    fn layout_and_raw_content_are_independent() {
        let glyph = |ch, x, y| CharBox {
            ch,
            bounds: Some(TextRect {
                x,
                y,
                width: 8.,
                height: 10.,
            }),
        };
        let source = PageText {
            chars: vec![
                glyph('第', 0., 0.),
                glyph('一', 10., 0.),
                glyph('行', 0., 10.),
                glyph('\r', 0., 15.),
                glyph('\n', 0., 15.),
                glyph('新', 0., 48.),
                glyph('段', 10., 48.),
            ],
        };
        let p = PdfSourcePage::new(4, &source);
        assert_eq!(p.header, "第 5 页");
        assert_eq!(p.formatted_text(), "第一\n行\n\n新段");
        assert_eq!(p.lines[2].number, 3);
        assert_eq!(p.raw_text, "第一行\r\n新段");
        assert_eq!(
            source.selection(p.lines[2].char_range.clone()).as_deref(),
            Some("新段")
        );
        let p = PdfSourcePage::new(0, &PageText { chars: vec![] });
        assert!(p.empty_hint.is_some() && p.raw_text.is_empty());
    }
}
