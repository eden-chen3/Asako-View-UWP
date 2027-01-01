//! 页眉页脚属于文档而不是某个 PageId。序号使用最终物理位置；拆分页可以保留原编号。
//! 模板、日期和文件名随内容标记进入 PDF，不引用侧车、临时路径或本机绝对路径。
use super::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq)]
pub enum HeaderFooter {
    #[default]
    Keep,
    Set(Arc<HeaderFooterSpec>),
    Clear,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaderFooterSpec {
    /// 前三项为页眉，后三项为页脚，均按左、中、右排列。
    pub slots: [String; 6],
    /// 0 起、升序、互不相交；空集合代表全部。
    pub ranges: Vec<RangeInclusive<usize>>,
    pub skip_first: bool,
    pub start: u32,
    pub family: String,
    pub pt: f32,
    pub bold: bool,
    pub rgba: [u8; 4],
    /// 上、下、左、右，以毫米为单位；排版时只转换一次。
    pub margins: [f64; 4],
    pub file: String,
    pub date: String,
    /// 乱序拆分时只在每张纸上保存自己的编号事实，重开后汇总，避免 O(N²) 的页码表。
    #[serde(skip)]
    pub fixed: Arc<BTreeMap<usize, HeaderNumber>>,
}
impl Default for HeaderFooterSpec {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            ranges: vec![],
            skip_first: false,
            start: 1,
            family: "Microsoft YaHei".into(),
            pt: 11.,
            bold: false,
            rgba: [52, 57, 65, 255],
            margins: [10., 10., 15., 15.],
            file: String::new(),
            date: String::new(),
            fixed: Default::default(),
        }
    }
}
#[derive(Debug, Copy, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaderNumber {
    pub page: u32,
    pub pages: usize,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaderStamp {
    pub version: u8,
    pub rule: HeaderFooterSpec,
    pub number: HeaderNumber,
    pub slot: usize,
    pub fixed: bool,
    pub output_pages: usize,
}
impl HeaderStamp {
    /// PDFium 字符串采用 PDFDocEncoding；把有界 UTF-8 JSON 转成纯 ASCII，
    /// 避开括号、反斜线和非 ASCII 字符在内容流二次生成时的转义问题。
    pub fn encode(&self) -> Result<String> {
        use std::fmt::Write;
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() <= 32768, "页眉和页脚规则过长");
        let mut out = String::with_capacity(2 * bytes.len());
        for b in bytes {
            write!(out, "{b:02X}")?;
        }
        Ok(out)
    }
    pub fn decode(text: &str) -> Result<Self> {
        ensure!(
            text.len() <= 65536 && text.len() % 2 == 0 && text.is_ascii(),
            "页眉和页脚标记异常"
        );
        let data = (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let s: Self = serde_json::from_slice(&data)?;
        ensure!(s.version == 1 && s.slot < 6, "不支持的页眉和页脚标记");
        s.rule.validate(s.output_pages)?;
        Ok(s)
    }
}

impl HeaderFooterSpec {
    pub fn style(&self) -> PdfTextStyle {
        PdfTextStyle {
            family: self.family.clone(),
            size_pt: self.pt,
            bold: self.bold,
            rgba: self.rgba,
            align: PdfTextAlign::Left,
        }
    }
    pub fn validate(&self, n: usize) -> Result<()> {
        ensure!(n > 0 && n <= i32::MAX as usize, "页数无效");
        ensure!(
            self.slots.iter().any(|t| !t.trim().is_empty()),
            "请输入页眉或页脚"
        );
        ensure!(
            !self.family.trim().is_empty()
                && (4.0..=144.0).contains(&self.pt)
                && self.margins.iter().all(|v| (0.0..=1000.).contains(v)),
            "字号或边距越界"
        );
        ensure!(
            !self.file.contains(['\\', '/']) && self.file.len() <= 1024 && self.date.len() <= 64,
            "文件名或日期无效"
        );
        let mut next = 0;
        for range in &self.ranges {
            ensure!(
                !range.is_empty() && *range.start() >= next && *range.end() < n,
                "页眉和页脚范围越界"
            );
            next = *range.end() + 1;
        }
        let count = self.count(n);
        ensure!(count > 0, "没有参与编号的页面");
        ensure!(
            self.start.checked_add((count - 1) as u32).is_some(),
            "页码溢出"
        );
        for t in &self.slots {
            ensure!(
                t.len() <= 2048
                    && !t.chars().any(char::is_control)
                    && (t.is_empty() || !t.trim().is_empty()),
                "槽位须为单行且不超过 2048 字节"
            );
            self.expand(
                t,
                HeaderNumber {
                    page: self.start,
                    pages: n,
                    count,
                },
            )?;
        }
        Ok(())
    }
    fn before(&self, end: usize) -> usize {
        let begin = usize::from(self.skip_first);
        if self.ranges.is_empty() {
            return end.saturating_sub(begin);
        }
        self.ranges
            .iter()
            .take_while(|r| *r.start() < end)
            .map(|r| {
                end.min(r.end().saturating_add(1))
                    .saturating_sub(begin.max(*r.start()))
            })
            .sum()
    }
    pub fn count(&self, n: usize) -> usize {
        self.before(n)
    }
    pub fn number(&self, i: usize, n: usize) -> Option<HeaderNumber> {
        if i >= n
            || self.skip_first && i == 0
            || !self.ranges.is_empty() && !self.ranges.iter().any(|r| r.contains(&i))
        {
            return None;
        }
        if let Some(num) = self.fixed.get(&i) {
            return Some(*num);
        }
        Some(HeaderNumber {
            page: self.start.checked_add(self.before(i) as u32)?,
            pages: n,
            count: self.count(n),
        })
    }
    /// 单次扫描，不将文件名中的花括号重新当作变量展开。
    pub fn expand(&self, template: &str, num: HeaderNumber) -> Result<String> {
        let mut text = String::new();
        let mut rest = template;
        while let Some(at) = rest.find(['{', '}']) {
            text.push_str(&rest[..at]);
            rest = &rest[at..];
            if rest.starts_with("{{") || rest.starts_with("}}") {
                text.push_str(&rest[..1]);
                rest = &rest[2..];
                continue;
            }
            let end = rest.find('}').context("变量缺少右花括号")?;
            match &rest[..=end] {
                "{page}" => text.push_str(&num.page.to_string()),
                "{pages}" => text.push_str(&num.pages.to_string()),
                "{count}" => text.push_str(&num.count.to_string()),
                "{file}" => text.push_str(&self.file),
                "{date}" => text.push_str(&self.date),
                other => anyhow::bail!("不支持的变量：{other}"),
            }
            ensure!(text.len() <= 4096, "展开后的页眉或页脚过长");
            rest = &rest[end + 1..];
        }
        text.push_str(rest);
        ensure!(
            text.len() <= 4096 && !text.chars().any(char::is_control),
            "展开后的页眉或页脚过长或含控制字符"
        );
        Ok(text)
    }
    /// 预览和写回共用纸面坐标。基线距字框顶 1em、距底 0.3em；字宽由各自的真实字面提供。
    pub fn layout(
        &self,
        size: PageMetrics,
        num: HeaderNumber,
        mut measure: impl FnMut(usize, &str) -> Result<f64>,
    ) -> Result<Vec<HeaderLine>> {
        let [top, bottom, left, right] = self.margins.map(|mm| mm * 72. / 25.4);
        let em = f64::from(self.pt);
        let mut ends = [left; 2];
        let mut out = vec![];
        let limit = size.width - right;
        for (slot, t) in self.slots.iter().enumerate() {
            if t.is_empty() {
                continue;
            }
            let text = self.expand(t, num)?;
            ensure!(!text.trim().is_empty(), "槽位 {} 展开为空", slot + 1);
            let width = measure(slot, &text)?;
            let row = slot / 3;
            let x = match slot % 3 {
                0 => left,
                1 => (left + limit - width) / 2.,
                _ => limit - width,
            };
            let baseline = if row == 0 {
                top + em
            } else {
                size.height - bottom - 0.3 * em
            };
            ensure!(
                x >= ends[row] - 0.001
                    && x + width <= limit + 0.001
                    && baseline >= em
                    && baseline + 0.3 * em <= size.height,
                "槽位 {} 文字越界或重叠，请缩短文字或调小字号",
                slot + 1
            );
            if row == 1 && ends[0] > left {
                ensure!(baseline >= top + 2.3 * em, "页眉与页脚重叠")
            }
            ends[row] = x + width + 0.2 * em;
            out.push(HeaderLine {
                slot,
                text,
                x,
                baseline,
                width,
            });
        }
        Ok(out)
    }
}

#[derive(Debug, Clone)]
pub struct HeaderLine {
    pub slot: usize,
    pub text: String,
    pub x: f64,
    pub baseline: f64,
    pub width: f64,
}

impl HeaderFooter {
    pub fn rule(&self) -> Option<&HeaderFooterSpec> {
        if let Self::Set(rule) = self {
            Some(rule)
        } else {
            None
        }
    }
    /// 选页不改变参与者，只调整输出位置。默认保存每页原编号；重编则按输出物理次序连续计数。
    pub fn selection(&self, n: usize, selected: &[usize], renumber: bool) -> Self {
        let Some(rule) = self.rule() else {
            return self.clone();
        };
        if !renumber && selected.iter().copied().eq(0..n) {
            return self.clone();
        }
        let mut copy = rule.clone();
        copy.ranges.clear();
        copy.fixed = Default::default();
        copy.skip_first = false;
        for (at, &i) in selected.iter().enumerate() {
            if let Some(num) = rule.number(i, n) {
                if !renumber {
                    Arc::make_mut(&mut copy.fixed).insert(at, num);
                }
                push_member(&mut copy.ranges, at);
            }
        }
        if copy.ranges.is_empty() {
            return Self::Clear;
        }
        if copy.ranges == [0..=selected.len() - 1] {
            copy.ranges.clear()
        }
        Self::Set(Arc::new(copy))
    }
}
pub fn push_member(ranges: &mut Vec<RangeInclusive<usize>>, i: usize) {
    if let Some(r) = ranges.last_mut()
        && r.end().checked_add(1) == Some(i)
    {
        *r = *r.start()..=i
    } else {
        ranges.push(i..=i)
    }
}

/// 错误链携带页、槽和精确字符，交给前台本地化；不把整行私有正文带入日志。
#[derive(Debug)]
pub struct HeaderFontIssue {
    pub page: usize,
    pub slot: usize,
    pub glyphs: String,
}
impl std::fmt::Display for HeaderFontIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "第 {} 页槽位 {} 无法嵌入：{}",
            self.page, self.slot, self.glyphs
        )
    }
}
impl std::error::Error for HeaderFontIssue {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbering_follows_physical_slots_and_frozen_context() -> Result<()> {
        let mut rule = HeaderFooterSpec {
            file: "{page}书.pdf".into(),
            date: "2027-01-01".into(),
            skip_first: true,
            start: 10,
            ranges: vec![0..=2, 4..=4],
            ..Default::default()
        };
        rule.slots[0] = "{{{page}}}/{pages}/{count} {file} {date}".into();
        rule.validate(8)?;
        assert_eq!(rule.number(0, 8), None);
        assert_eq!(rule.number(1, 8).unwrap().page, 10);
        assert_eq!(
            rule.expand(&rule.slots[0], rule.number(4, 8).unwrap())?,
            "{12}/8/3 {page}书.pdf 2027-01-01"
        );
        assert!(rule.validate(4).is_err());
        for s in ["{other}", "{", "}", "{page"] {
            assert!(rule.expand(s, rule.number(4, 8).unwrap()).is_err())
        }
        rule.slots[1] = "过长".into();
        assert!(
            rule.layout(
                PageMetrics {
                    width: 100.,
                    height: 200.
                },
                rule.number(4, 8).unwrap(),
                |_, _| Ok(80.)
            )
            .is_err()
        );
        Ok(())
    }
    #[test]
    fn gap_moves_slice_not_swap_and_ignores_invalid_or_adjacent() {
        let doc = DocumentMetadata {
            id: DocumentId(1),
            kind: crate::DocumentKind::Pdf,
            path: "example.pdf".into(),
            title: None,
            author: None,
            outline: vec![],
            pages: vec![
                PageMetrics {
                    width: 420.,
                    height: 590.
                };
                1000
            ],
        };
        let mut s = EditSnapshot::new(&doc, (0, std::time::UNIX_EPOCH));
        let initial = s.clone();
        for (from, gap) in [(1, 1), (1, 2), (0, 0), (999, 1000), (0, 1001), (1000, 0)] {
            assert_eq!(s.move_to_gap(from, gap), None)
        }
        assert_eq!(s, initial);
        assert_eq!(s.move_to_gap(1, 1000), Some(999));
        assert_eq!(
            (s.pages[1].id, s.pages[998].id, s.pages[999].id),
            (PageId(3), PageId(1000), PageId(2))
        );
        assert_eq!(s.move_to_gap(999, 1), Some(1));
        assert_eq!(s, initial);
    }
}
