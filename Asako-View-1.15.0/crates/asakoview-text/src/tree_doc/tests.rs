use super::*;
#[test]
fn json_ranges_and_duplicate_names() {
    let s = r#"{"a/b~":["中",12345678901234567890],"a\/b~":false}"#;
    let d = TreeDoc::json(s).unwrap();
    assert_eq!(d.nodes[4].occurrence, 2);
    assert_eq!(d.path(s, 3), "/a~1b~0/1");
    assert_eq!(d.value(s, 3), "12345678901234567890");
    assert_eq!(d.at(s.find("中").unwrap()), 2);
    let pretty = d.format(s, true).unwrap();
    assert_eq!(
        TreeDoc::json(&pretty)
            .unwrap()
            .format(&pretty, false)
            .unwrap(),
        s
    );
    for bad in [
        "01",
        "[1,]",
        "{\"z\":1,}",
        "[1.e1]",
        "true false",
        "\"\\uD800\"",
        "[1e+]",
        "[1 2]",
    ] {
        assert!(TreeDoc::json(bad).is_err(), "{bad}");
    }
    let e = TreeDoc::json("{\n \"甲\": ?}").unwrap_err();
    assert_eq!((e.line, e.column), (2, 7));
}
#[test]
fn bounded_iterative_document() {
    assert!(TreeDoc::json(&format!("{}0{}", "[".repeat(5000), "]".repeat(5000))).is_err());
    let s = format!(
        "{}{}0{}",
        "[".repeat(500),
        "1,".repeat(70000),
        "]".repeat(500)
    );
    assert!(TreeDoc::json(&s).unwrap().format(&s, true).is_err());
}
#[test]
fn large_groups_and_reveal() {
    let s = format!("[{}{{\"key\":true}}]", "0,".repeat(20000));
    let d = TreeDoc::json(&s).unwrap();
    let mut p = Projection::default();
    p.refresh(&d);
    assert_eq!(p.rows.len(), 202);
    let (hits, ids) = d
        .search(&s, "/20000/key", true, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(hits.len(), 1);
    p.reveal(&d, &ids);
    assert_eq!(p.rows[p.index(&d, ids[0])], Row::Node(ids[0]));
    p.level(&d, 0);
    assert_eq!(p.rows.len(), 1);
}
#[test]
fn xml_spans_and_protected_content() {
    let s = r#"<?xml version="1.0"?><r xmlns:x='urn:t'><x:a/><x:a a = '1&amp;2'>pre <b/> post<![CDATA[&]]><!-- note --></x:a><s xml:space="preserve"> <a/>  <b/> </s><?ok data?></r>"#;
    let d = TreeDoc::xml(s).unwrap();
    let id = d.at(s.find("1&amp;").unwrap());
    assert_eq!(d.path(s, id), "/r[1]/x:a[2]/@a");
    assert_eq!(d.value(s, id), "1&2");
    assert_eq!(
        d.search(s, "@a", true, &AtomicBool::new(false)).unwrap().1,
        [id]
    );
    assert_eq!(d.nodes[d.at(s.find("CDATA").unwrap())].kind, CData);
    assert_eq!(d.nodes[d.at(s.find("note").unwrap())].kind, Comment);
    let pretty = d.format(s, true).unwrap();
    assert!(pretty.contains("pre <b/> post"));
    assert!(pretty.contains(" <a/>  <b/> "));
    assert_eq!(
        TreeDoc::xml(&pretty)
            .unwrap()
            .format(&pretty, false)
            .unwrap(),
        s
    );
    for bad in [
        "<!DOCTYPE x SYSTEM 'file:///a'><x/>",
        "<!DOCTYPE r [<!ENTITY x 'x'>]><r>&x;</r>",
        "<a>&bogus;</a>",
        "<x></y>",
        "<a><b/>",
        "<a/><b/>",
    ] {
        assert!(TreeDoc::xml(bad).is_err(), "{bad}");
    }
}

#[test]
fn reveal_overrides_manual_fold_and_distinguishes_exact_paths() {
    let text = r#"{"a":{"name":"中文","name2":"中"}} "#;
    let doc = TreeDoc::json(text).unwrap();
    let mut p = Projection::default();
    p.toggle(&doc, Row::Node(1));
    assert_eq!(p.rows.len(), 2);
    let cancel = AtomicBool::new(false);
    let (_, ids) = doc.search(text, "/a/name", true, &cancel).unwrap();
    assert_eq!(ids, [2]);
    p.reveal(&doc, &ids);
    assert_eq!(p.rows[p.index(&doc, 2)], Row::Node(2));
    assert_eq!(
        doc.search(text, "/a/name", false, &cancel).unwrap().1,
        [2, 3]
    );
}

#[test]
fn find_skips_stale_or_out_of_order_nodes() {
    let input = r#"["中","中","中","中"]"#;
    let mut doc = TreeDoc::json(input).unwrap();
    doc.nodes[2].source_span.start = 0;
    doc.nodes[3].source_span.start = usize::MAX;
    doc.nodes[4].value_span = 0..0;
    let (hits, ids) = doc
        .search(input, "中", true, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(ids, [1]);
    assert_eq!(hits.len(), 1);
    assert!(
        doc.search("x", "中", true, &AtomicBool::new(false))
            .unwrap()
            .0
            .is_empty()
    );
}
