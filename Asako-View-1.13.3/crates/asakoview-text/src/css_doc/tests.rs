use super::*;
#[test]
fn broken_declarations_recover_without_losing_spans() {
    let source = r##".框 { nope; color: #1234; &:hover { background:red } } @supports(display:grid){@container card (width > 20em){.box{color:color(a98-rgb 1 0 0);}}}"##;
    let doc = CssDoc::parse(source);
    assert!(!doc.errors.is_empty());
    assert_eq!(doc.palette[0].rgba, [17, 34, 51, 68]);
    assert_eq!(doc.palette[1].hits.len(), 2);
    assert_eq!(&source[doc.palette[0].hits[0].span.clone()], "#1234");
    assert!(
        doc.rules
            .iter()
            .any(|r| r.depth == 2 && &source[r.header.clone()] == ".box")
    );
}

#[test]
fn covers_color_spaces_and_skips_non_values() {
    let source = r##"/* #aaa */ #fff { content:"red"; background:url("#abc"),url(#abc),linear-gradient(#f00, #ff0000, red, rgb(255 0 0), hsl(0deg 100% 50%),hwb(0 0% 0%));box-shadow:0 0 2px #f008,0 0 2px #ff000088;--v:rgba(255,0,0,.5);border:hsla(120,100%,50%,1);color:color(display-p3 1 0 0); --c:lab(100% 0 0) lch(100% 0 90) oklab(1 0 0) oklch(1 0 0) color(srgb 1 1 1);outline:var(--x,color-mix(in srgb, currentColor,blue))}"##;
    let doc = CssDoc::parse(source);
    assert_eq!(
        doc.palette
            .iter()
            .map(|s| (s.rgba, s.hits.len()))
            .collect::<Vec<_>>(),
        vec![
            ([255, 0, 0, 255], 7),
            ([255, 0, 0, 136], 2),
            ([255, 0, 0, 128], 1),
            ([0, 255, 0, 255], 1),
            ([255; 4], 5),
            ([0, 0, 255, 255], 1)
        ]
    );
    assert_eq!(doc.expressions.len(), 3);
    assert_eq!(&source[doc.palette[0].hits[0].span.clone()], "#f00");
}
#[test]
fn nesting_and_fallback_graph() {
    let s = r#"@property --tone {syntax:"<color>";inherits:true;initial-value:blue}
:root {--a:var(--b);--b:var(--a);--brand: red;--alias:var(--brand);--x:var(--no, var(--alias, yellow));}
@layer base { @media print { .卡片 { --brand: lime; --c:var(--brand); &:hover{ border-color:red ! IMPORTANT; } div:focus{color:blue} } } }
@keyframes x {from {color:red} to {color:lime}}"#;
    let d = CssDoc::parse(s);
    assert_eq!(d.variables.iter().filter(|v| v.cycle).count(), 2);
    assert_eq!(d.variables[0].name, "--tone");
    assert_eq!(d.variables.last().unwrap().resolved, "lime");
    let x = d.variables.iter().find(|v| v.name == "--x").unwrap();
    assert_eq!(x.color, Some([255, 0, 0, 255]));
    assert_eq!(x.missing, ["--no"]);
    let decl = d.declarations.iter().find(|d| d.important).unwrap();
    assert_eq!(&s[decl.value.clone()], "red");
    assert_eq!(d.visible(s, &HashSet::from([2]), "border").len(), 4);
    assert_eq!(d.visible(s, &HashSet::from([2]), "").len(), 6);
    assert!(d.rules.iter().any(|r| &s[r.header.clone()] == "div:focus"));
}
