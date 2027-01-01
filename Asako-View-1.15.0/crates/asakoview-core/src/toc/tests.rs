use super::*;
use crate::CharBox;

// 逐字模拟 PDFium；测试空格既没有字框也不能直接点击。
fn text(lines: &[&str]) -> PageText {
    PageText {
        chars: lines
            .iter()
            .enumerate()
            .flat_map(|(i, l)| {
                l.chars().enumerate().map(move |(j, ch)| CharBox {
                    ch,
                    bounds: (!ch.is_whitespace()).then_some(TextRect {
                        x: 8. * j as f64,
                        y: 20. * i as f64,
                        width: 7.,
                        height: 10.,
                    }),
                })
            })
            .collect(),
    }
}
fn pages(lines: &[&str], labels: &PageLabels, outline: &[OutlineItem]) -> Vec<usize> {
    Contents::detect(&text(lines))
        .links(0, 3000, labels, outline)
        .iter()
        .map(|l| match l.target {
            LinkTarget::Page { page, .. } => page,
            _ => unreachable!(),
        })
        .collect()
}
#[test]
fn chinese_and_english_leaders() {
    let lines = [
        "第一章 概述 …………… 12",
        "2.3 核心算法分析 ........ 45",
        "Title . . . 6",
        "Next — — — 30",
        "End___62",
        "A---10",
        "B···11",
        "C•••13",
    ];
    assert_eq!(
        pages(&lines, &Default::default(), &[]),
        [11, 44, 5, 29, 61, 9, 10, 12]
    );
    assert_eq!(Contents::detect(&text(&lines)).0[0].leader.unwrap().x, 0.);
}
#[test]
fn whitespace_requires_alignment_and_order() {
    let lines = [
        "Intro         8",
        "第 3 节 性能测试   88",
        "Appendix A  120",
    ];
    let hits = Contents::detect(&text(&lines)).links(0, 200, &Default::default(), &[]);
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[2].rects[0].x, 96.);
    for lines in [
        ["Intro         8", "Other        42", "Appendix      9"],
        ["Intro         8", "Other   42", "Appendix     99"],
        ["11            2", "22            4", "33            6"],
        ["Tom    12   200", "Roy    18   350", "Joe    80   900"],
        ["X = Y         3", "A = Z         4", "Y = X         5"],
        ["Year       2019", "Year       2022", "Year       2024"],
    ] {
        assert!(
            pages(&lines, &Default::default(), &[]).is_empty(),
            "{lines:?}"
        );
    }
}
#[test]
fn prose_years_equations_and_self_are_not_links() {
    let lines = [
        "今年是 2025",
        "式 (43)",
        "有 22",
        "段落  7",
        "X=Y ... 30",
        "1 ... 40",
        "Chapter ... 0",
        "Example ... 1",
        "Huge ... 4000",
        "Title .. 2",
        ".... 3",
        "Year ... 2024",
        "Record ... 12 34",
    ];
    assert!(pages(&lines, &Default::default(), &[]).is_empty());
    assert_eq!(
        pages(
            &["第八十章 …… … 2025", "Appendix ... 2090"],
            &Default::default(),
            &[]
        ),
        [2024, 2089]
    );
}
#[test]
fn labels_then_agreed_offset_then_physical() {
    let lines = [
        "Preface ... iv",
        "序章 ... 1",
        "算法 ... 12",
        "Appendix ... 80",
    ];
    let labels = PageLabels::from([("iv".into(), Some(3)), ("12".into(), Some(17))]);
    let mut outline = [
        OutlineItem {
            title: "序 章".into(),
            page: Some(10),
            depth: 0,
        },
        OutlineItem {
            title: "算法".into(),
            page: Some(21),
            depth: 1,
        },
    ];
    assert_eq!(pages(&lines, &labels, &outline), [3, 10, 17, 89]);
    assert_eq!(pages(&lines, &Default::default(), &outline), [10, 21, 89]);
    assert_eq!(pages(&lines, &labels, &outline[..1]), [3, 17, 79]);
    outline[1].page = Some(22);
    assert_eq!(pages(&lines, &labels, &outline), [3, 17, 79]);
}
