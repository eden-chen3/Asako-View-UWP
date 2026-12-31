//! Native pure-Rust EPUB 2/3, FB2, CBZ & (non-DRM) PalmDOC/MOBI/AZW/AZW3 reader
//! (no Calibre, network or external process required; AppContainer-safe).
//! EPUB parses `META-INF/container.xml` -> OPF manifest/spine -> XHTML chapters;
//! CBZ turns naturally-sorted zip image entries into one chapter per page; MOBI
//! ports the upstream PalmDOC/MOBI record decoder (compression 1/2, FDST/KF8)
//! into memory and rewrites `<img recindex>` / `kindle:embed:` images to
//! `epub://kindle-image/N` virtual URIs. All formats become structured
//! Markdown-ready JSON with `![alt](epub://...)` image tokens, plus safe
//! on-demand asset extraction for illustrations, covers and comic pages.

use anyhow::{Context, Result, bail, ensure};
use roxmltree::{Document, Node};
use serde::Serialize;
use std::{
    cmp::Ordering,
    collections::HashMap,
    io::{Cursor, Read},
};
use zip::ZipArchive;

const MAX_ASSET_BYTES: usize = 16 << 20;
const MAX_MOBI_TEXT_BYTES: usize = 64 << 20;
const MOBI_CHAPTER_SOFT_LIMIT: usize = 6000;
const MOBI_PAGEBREAK_MARKER: &str = "\u{1e}ASAKO-MOBI-PAGEBREAK\u{1e}";
const MOBI_IMAGE_URI_PREFIX: &str = "epub://kindle-image/";

#[derive(Serialize)]
struct EbookChapter {
    title: String,
    text: String,
}

#[derive(Serialize)]
struct EbookDoc {
    format: String,
    title: String,
    author: String,
    cover: String,
    chapters: Vec<EbookChapter>,
}

fn norm_zip_path(base_dir: &str, href: &str) -> String {
    let raw = href.split('#').next().unwrap_or(href);
    let raw = raw.split('?').next().unwrap_or(raw);
    let decoded = percent_decode(raw).replace('\\', "/");
    let combined = if base_dir.is_empty() || decoded.starts_with('/') {
        decoded.trim_start_matches('/').to_string()
    } else {
        format!("{base_dir}/{decoded}")
    };
    let mut parts = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn percent_decode(input: &str) -> String {
    let b = input.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex_val(b[i + 1]), hex_val(b[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn find_zip_index(zip: &mut ZipArchive<Cursor<&[u8]>>, wanted: &str) -> Option<usize> {
    if let Some(i) = zip.index_for_name(wanted) {
        return Some(i);
    }
    let lower = wanted.to_ascii_lowercase();
    for i in 0..zip.len() {
        if let Some(Ok(name)) = zip.name_for_index(i)
            && name.eq_ignore_ascii_case(&lower)
        {
            return Some(i);
        }
    }
    None
}

fn find_zip_text(zip: &mut ZipArchive<Cursor<&[u8]>>, wanted: &str) -> Option<String> {
    let idx = find_zip_index(zip, wanted)?;
    let file = zip.by_index(idx).ok()?;
    let mut buf = Vec::new();
    file.take((16 << 20) + 1).read_to_end(&mut buf).ok()?;
    if buf.len() > (16 << 20) {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn decode_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn img_href_attr<'a, 'input>(node: Node<'a, 'input>) -> Option<&'a str> {
    for attr in node.attributes() {
        let name = attr.name();
        if name.eq_ignore_ascii_case("src")
            || name.eq_ignore_ascii_case("href")
            || name.ends_with(":href")
        {
            let v = attr.value().trim();
            if !v.is_empty()
                && !v.starts_with("http://")
                && !v.starts_with("https://")
                && !v.starts_with("data:")
            {
                return Some(v);
            }
        }
    }
    None
}

/// Where embedded image references inside HTML should be resolved to.
#[derive(Clone, Copy)]
enum ImageMode<'a> {
    /// EPUB/XHTML chapters: resolve relative hrefs against the chapter directory.
    Zip { base_dir: &'a str },
    /// MOBI/PalmDOC: resolve `recindex`, numeric `src`, and `kindle:embed:` to
    /// a virtual image record URI. `max_recindex` is the number of image records.
    Mobi { max_recindex: usize },
}

impl ImageMode<'_> {
    fn is_mobi(self) -> bool {
        matches!(self, ImageMode::Mobi { .. })
    }

    fn image_from_node(self, node: Node<'_, '_>, use_alt: bool) -> Option<(String, String)> {
        match self {
            ImageMode::Zip { base_dir } => {
                let href = img_href_attr(node)?;
                let resolved = norm_zip_path(base_dir, href);
                if resolved.is_empty() {
                    return None;
                }
                let alt = if use_alt {
                    node.attribute("alt")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("插图")
                        .replace(']', "")
                } else {
                    "插图".to_string()
                };
                Some((alt, format!("epub://{resolved}")))
            }
            ImageMode::Mobi { max_recindex } => {
                let recindex = node
                    .attribute("recindex")
                    .and_then(parse_recindex_value)
                    .or_else(|| {
                        node.attributes()
                            .filter(|attr| is_mobi_image_attr(attr.name()))
                            .find_map(|attr| parse_mobi_image_ref(attr.value()))
                    })?;
                if recindex > max_recindex {
                    return None;
                }
                let alt = if use_alt {
                    node.attribute("alt")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("图片")
                        .replace(']', "")
                } else {
                    "图片".to_string()
                };
                Some((alt, format!("{MOBI_IMAGE_URI_PREFIX}{recindex}")))
            }
        }
    }
}

fn is_mobi_image_attr(name: &str) -> bool {
    name.eq_ignore_ascii_case("src")
        || name.eq_ignore_ascii_case("href")
        || name.to_ascii_lowercase().ends_with(":href")
}

fn parse_recindex_value(value: &str) -> Option<usize> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse::<usize>().ok().filter(|n| *n > 0)
}

/// MOBI images are referenced either numerically (`<img recindex="00001">`,
/// `<img src="1">`) or as `kindle:embed:<base32 image index>`. The index is
/// 1-based in both forms, matching `first_image_record + recindex - 1`.
fn parse_mobi_image_ref(value: &str) -> Option<usize> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix("kindle:embed:") {
        let id = rest.split(['?', '#']).next().unwrap_or(rest).trim();
        return usize::from_str_radix(id, 32).ok().filter(|n| *n > 0);
    }
    parse_recindex_value(value)
}

fn mobi_image_from_tag(tag: &str, max_recindex: usize) -> Option<(String, String)> {
    let recindex = extract_attr_fallback(tag, "recindex")
        .as_deref()
        .and_then(parse_recindex_value)
        .or_else(|| {
            extract_attr_fallback(tag, "src")
                .as_deref()
                .and_then(parse_mobi_image_ref)
        })
        .or_else(|| {
            extract_attr_fallback(tag, "xlink:href")
                .as_deref()
                .and_then(parse_mobi_image_ref)
        })
        .or_else(|| {
            extract_attr_fallback(tag, "href")
                .as_deref()
                .and_then(parse_mobi_image_ref)
        })?;
    if recindex > max_recindex {
        return None;
    }
    let alt = extract_attr_fallback(tag, "alt")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "图片".to_string())
        .replace(']', "");
    Some((alt, format!("{MOBI_IMAGE_URI_PREFIX}{recindex}")))
}

/// Converts chapter XHTML/HTML to clean readable Markdown-compatible text while
/// preserving embedded illustrations as standalone `![alt](epub://...)` lines.
fn html_to_markdown(html: &str, chap_dir: &str) -> (Option<String>, String) {
    html_to_markdown_mode(html, ImageMode::Zip { base_dir: chap_dir })
}

fn html_to_markdown_mode(html: &str, mode: ImageMode<'_>) -> (Option<String>, String) {
    let mut detected_title: Option<String> = None;
    if let Ok(doc) = Document::parse(html) {
        let mut out = String::new();
        walk_html(
            doc.root_element(),
            mode,
            &mut out,
            &mut detected_title,
            false,
        );
        let cleaned = collapse_blank_lines(&out);
        if !cleaned.is_empty() {
            return (detected_title, cleaned);
        }
    }

    // Fallback parser for malformed HTML5/XHTML chapters/MOBI markup. It keeps
    // <img>/<image> references (including unquoted MOBI attributes) and, in
    // MOBI mode, emits heading markers and synthetic pagebreak markers.
    let mut text = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    let mut skip_depth = 0usize;
    let mut tag_buf = String::new();
    for ch in html.chars() {
        if ch == '<' {
            in_tag = true;
            tag_buf.clear();
            continue;
        }
        if in_tag {
            if ch != '>' {
                tag_buf.push(ch);
                continue;
            }
            in_tag = false;
            let raw_tag = tag_buf.trim();
            let lowered = raw_tag.to_ascii_lowercase();
            let tag_name = lowered.split_whitespace().next().unwrap_or("");
            let tag_norm = tag_name.trim_end_matches('/');
            let base_name = tag_norm.trim_start_matches('/');
            let closing = tag_name.starts_with('/');
            let self_closing = raw_tag.ends_with('/');

            // Script/style/head blocks are removed entirely. Also recover from
            // an unclosed <head> as soon as <body> begins.
            if matches!(base_name, "script" | "style" | "head") {
                if closing {
                    skip_depth = skip_depth.saturating_sub(1);
                } else if !self_closing {
                    skip_depth += 1;
                }
                continue;
            }
            if tag_norm == "body" && !closing {
                skip_depth = 0;
            }
            if skip_depth > 0 {
                continue;
            }

            if mode.is_mobi()
                && !closing
                && (tag_norm == "mbp:pagebreak"
                    || tag_norm == "pagebreak"
                    || tag_norm.ends_with(":pagebreak")
                    || ((tag_norm == "div" || tag_norm == "hr")
                        && extract_attr_fallback(raw_tag, "class").is_some_and(|class| {
                            class.split_whitespace().any(|word| {
                                word.eq_ignore_ascii_case("pagebreak")
                                    || word.eq_ignore_ascii_case("mbp_pagebreak")
                            })
                        })))
            {
                text.push_str("\n\n");
                text.push_str(MOBI_PAGEBREAK_MARKER);
                text.push_str("\n\n");
                continue;
            }

            if matches!(tag_name, "img" | "image" | "img/" | "image/") && !closing {
                match mode {
                    ImageMode::Zip { base_dir } => {
                        if let Some(src) = extract_attr_fallback(raw_tag, "src")
                            .or_else(|| extract_attr_fallback(raw_tag, "xlink:href"))
                            .or_else(|| extract_attr_fallback(raw_tag, "href"))
                            && !is_remote_or_data(&src)
                        {
                            let resolved = norm_zip_path(base_dir, &src);
                            if !resolved.is_empty() {
                                text.push_str("\n\n![插图](epub://");
                                text.push_str(&resolved);
                                text.push_str(")\n\n");
                            }
                        }
                    }
                    ImageMode::Mobi { max_recindex } => {
                        if let Some((alt, uri)) = mobi_image_from_tag(raw_tag, max_recindex) {
                            text.push_str("\n\n![");
                            text.push_str(&alt);
                            text.push_str("](");
                            text.push_str(&uri);
                            text.push_str(")\n\n");
                        }
                    }
                }
            } else if mode.is_mobi() && matches!(base_name, "h1" | "h2" | "h3" | "h4") {
                text.push_str("\n\n");
                if !closing {
                    text.push_str(match base_name {
                        "h1" => "# ",
                        "h2" => "## ",
                        "h3" => "### ",
                        _ => "#### ",
                    });
                }
            } else if matches!(
                tag_name,
                "p" | "/p"
                    | "br"
                    | "br/"
                    | "div"
                    | "/div"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "/h1"
                    | "/h2"
                    | "/h3"
                    | "/h4"
                    | "li"
                    | "tr"
                    | "/tr"
                    | "blockquote"
                    | "/blockquote"
            ) {
                text.push('\n');
            }
            continue;
        }
        if skip_depth == 0 {
            text.push(ch);
        }
    }
    (
        detected_title,
        collapse_blank_lines(&decode_entities(&text)),
    )
}

fn is_remote_or_data(value: &str) -> bool {
    let value = value.trim();
    value.starts_with("http://") || value.starts_with("https://") || value.starts_with("data:")
}

/// Small, forgiving HTML attribute reader for the fallback parser. Handles
/// double/single-quoted and unquoted values; attribute names are matched whole
/// (so `data-src` never masquerades as `src`).
fn extract_attr_fallback(tag: &str, attr_name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len()
            && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/' || bytes[i] == b'>')
        {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'=' {
            i += 1;
            continue;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if name_start == i {
            i += 1;
            continue;
        }
        let name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let value_start;
        let value_end;
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            value_start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            value_end = i;
            if i < bytes.len() {
                i += 1;
            }
        } else {
            value_start = i;
            while i < bytes.len()
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'>'
                && !(bytes[i] == b'/' && (i + 1 == bytes.len() || bytes[i + 1] == b'>'))
            {
                i += 1;
            }
            value_end = i;
        }
        if name.eq_ignore_ascii_case(attr_name) {
            let value = decode_entities(tag[value_start..value_end].trim());
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn walk_html(
    node: Node<'_, '_>,
    mode: ImageMode<'_>,
    out: &mut String,
    detected_title: &mut Option<String>,
    skip: bool,
) {
    if node.is_text() {
        if !skip && let Some(t) = node.text() {
            out.push_str(t);
        }
        return;
    }
    if !node.is_element() {
        for c in node.children() {
            walk_html(c, mode, out, detected_title, skip);
        }
        return;
    }
    let name = node.tag_name().name().to_ascii_lowercase();
    if matches!(name.as_str(), "script" | "style" | "head" | "title") {
        if name == "title" && detected_title.is_none() {
            let t: String = node.descendants().filter_map(|n| n.text()).collect();
            let t = t.trim();
            if !t.is_empty() {
                *detected_title = Some(t.to_string());
            }
        }
        return;
    }

    if mode.is_mobi()
        && (name == "pagebreak"
            || ((name == "div" || name == "hr")
                && node.attribute("class").is_some_and(|class| {
                    class.split_whitespace().any(|word| {
                        word.eq_ignore_ascii_case("pagebreak")
                            || word.eq_ignore_ascii_case("mbp_pagebreak")
                    })
                })))
    {
        out.push_str("\n\n");
        out.push_str(MOBI_PAGEBREAK_MARKER);
        out.push_str("\n\n");
        return;
    }

    if name == "svg" {
        // Only pull embedded raster/cover images out of SVG wrappers.
        for desc in node
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("image"))
        {
            if let Some((alt, uri)) = mode.image_from_node(desc, false) {
                out.push_str("\n\n![");
                out.push_str(&alt);
                out.push_str("](");
                out.push_str(&uri);
                out.push_str(")\n\n");
            }
        }
        return;
    }

    if name == "img" || name == "image" {
        if let Some((alt, uri)) = mode.image_from_node(node, true) {
            out.push_str("\n\n![");
            out.push_str(&alt);
            out.push_str("](");
            out.push_str(&uri);
            out.push_str(")\n\n");
        }
        return;
    }

    match name.as_str() {
        "h1" | "h2" | "h3" | "h4" => {
            if !out.ends_with("\n\n") {
                out.push_str("\n\n");
            }
            let level = match name.as_str() {
                "h1" => "# ",
                "h2" => "## ",
                "h3" => "### ",
                _ => "#### ",
            };
            out.push_str(level);
            let start = out.len();
            for c in node.children() {
                walk_html(c, mode, out, detected_title, false);
            }
            if detected_title.is_none() {
                let heading = out[start..].trim().to_string();
                if !heading.is_empty() {
                    *detected_title = Some(heading);
                }
            }
            out.push_str("\n\n");
        }
        "p" | "div" | "section" | "article" | "figure" => {
            for c in node.children() {
                walk_html(c, mode, out, detected_title, false);
            }
            out.push_str("\n\n");
        }
        "br" | "hr" => {
            out.push_str(if name == "hr" { "\n\n---\n\n" } else { "\n" });
        }
        "li" => {
            out.push_str("- ");
            for c in node.children() {
                walk_html(c, mode, out, detected_title, false);
            }
            out.push('\n');
        }
        "blockquote" => {
            out.push_str("\n> ");
            for c in node.children() {
                walk_html(c, mode, out, detected_title, false);
            }
            out.push_str("\n\n");
        }
        _ => {
            for c in node.children() {
                walk_html(c, mode, out, detected_title, false);
            }
        }
    }
}

fn collapse_blank_lines(raw: &str) -> String {
    let mut lines = Vec::new();
    let mut empty_run = 0;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            empty_run += 1;
            if empty_run <= 1 && !lines.is_empty() {
                lines.push(String::new());
            }
        } else {
            empty_run = 0;
            lines.push(trimmed.to_string());
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

fn parse_ncx_titles(
    zip: &mut ZipArchive<Cursor<&[u8]>>,
    ncx_path: &str,
) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(xml) = find_zip_text(zip, ncx_path) else {
        return map;
    };
    let Ok(doc) = Document::parse(&xml) else {
        return map;
    };
    let base_dir = ncx_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    for np in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "navPoint")
    {
        let label = np
            .children()
            .find(|n| n.tag_name().name() == "navLabel")
            .and_then(|nl| nl.descendants().find(|n| n.tag_name().name() == "text"))
            .and_then(|t| t.text())
            .map(str::trim)
            .unwrap_or("");
        let src = np
            .children()
            .find(|n| n.tag_name().name() == "content")
            .and_then(|c| c.attribute("src"))
            .unwrap_or("");
        if !label.is_empty() && !src.is_empty() {
            let key = norm_zip_path(base_dir, src);
            map.entry(key).or_insert_with(|| label.to_string());
        }
    }
    map
}

fn parse_epub(bytes: &[u8]) -> Result<EbookDoc> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).context("无效的 EPUB 压缩包")?;
    let container_xml =
        find_zip_text(&mut zip, "META-INF/container.xml").context("EPUB 缺少 container.xml")?;
    let container = Document::parse(&container_xml)?;
    let opf_path = container
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .context("container.xml 缺少 rootfile")?;

    let opf_dir = opf_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let opf_xml = find_zip_text(&mut zip, opf_path).context("EPUB 缺少 OPF 清单")?;
    let opf = Document::parse(&opf_xml)?;

    let mut book_title = String::new();
    let mut book_author = String::new();
    let mut cover_meta_id = String::new();
    for node in opf.descendants().filter(Node::is_element) {
        if node.tag_name().name() == "title" && book_title.is_empty() {
            book_title = node.text().unwrap_or("").trim().to_string();
        } else if node.tag_name().name() == "creator" && book_author.is_empty() {
            book_author = node.text().unwrap_or("").trim().to_string();
        } else if node.tag_name().name() == "meta"
            && node
                .attribute("name")
                .is_some_and(|n| n.eq_ignore_ascii_case("cover"))
            && let Some(c) = node.attribute("content")
        {
            cover_meta_id = c.trim().to_string();
        }
    }

    let mut manifest: HashMap<String, (String, String)> = HashMap::new();
    let mut ncx_path: Option<String> = None;
    let mut cover_path = String::new();
    for item in opf
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "item")
    {
        let Some(id) = item.attribute("id") else {
            continue;
        };
        let Some(href) = item.attribute("href") else {
            continue;
        };
        let media = item.attribute("media-type").unwrap_or("");
        let resolved = norm_zip_path(opf_dir, href);
        if media == "application/x-dtbncx+xml" || resolved.to_ascii_lowercase().ends_with(".ncx") {
            ncx_path = Some(resolved.clone());
        }
        let is_cover_prop = item
            .attribute("properties")
            .is_some_and(|p| p.split_whitespace().any(|t| t == "cover-image"));
        if cover_path.is_empty()
            && media.starts_with("image/")
            && (is_cover_prop || (!cover_meta_id.is_empty() && id == cover_meta_id))
        {
            cover_path = resolved.clone();
        }
        manifest.insert(id.to_string(), (resolved, media.to_string()));
    }

    let ncx_titles = ncx_path
        .as_deref()
        .map(|p| parse_ncx_titles(&mut zip, p))
        .unwrap_or_default();

    let mut chapters = Vec::new();
    for itemref in opf
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "itemref")
    {
        if chapters.len() >= 512 {
            break;
        }
        let Some(idref) = itemref.attribute("idref") else {
            continue;
        };
        let Some((chap_path, media)) = manifest.get(idref) else {
            continue;
        };
        if !media.contains("html")
            && !media.contains("xml")
            && !chap_path.to_ascii_lowercase().ends_with(".xhtml")
            && !chap_path.to_ascii_lowercase().ends_with(".html")
            && !chap_path.to_ascii_lowercase().ends_with(".htm")
        {
            continue;
        }
        let Some(html) = find_zip_text(&mut zip, chap_path) else {
            continue;
        };
        let chap_dir = chap_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let (detected_title, text) = html_to_markdown(&html, chap_dir);
        if text.trim().is_empty() {
            continue;
        }
        let ch_title = ncx_titles
            .get(chap_path)
            .cloned()
            .or(detected_title)
            .unwrap_or_else(|| format!("第 {} 章", chapters.len() + 1));
        chapters.push(EbookChapter {
            title: ch_title,
            text,
        });
    }

    // Prepend cover image page only if first chapter doesn't already reference it.
    if !cover_path.is_empty()
        && !chapters
            .first()
            .is_some_and(|c| c.text.contains(&cover_path))
    {
        chapters.insert(
            0,
            EbookChapter {
                title: "封面".into(),
                text: format!("![封面](epub://{cover_path})"),
            },
        );
    }

    ensure!(!chapters.is_empty(), "未在 EPUB 中找到可阅读的章节正文");
    Ok(EbookDoc {
        format: "EPUB".into(),
        title: if book_title.is_empty() {
            "未命名电子书".into()
        } else {
            book_title
        },
        author: book_author,
        cover: cover_path,
        chapters,
    })
}

fn parse_fb2(bytes: &[u8]) -> Result<EbookDoc> {
    let xml = String::from_utf8_lossy(bytes);
    let doc = Document::parse(&xml).context("FB2 XML 解析失败")?;
    let title = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "book-title")
        .and_then(|n| n.text())
        .unwrap_or("FB2 电子书")
        .trim()
        .to_string();
    let mut chapters = Vec::new();
    for sec in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "section")
    {
        if sec
            .children()
            .any(|c| c.is_element() && c.tag_name().name() == "section")
        {
            continue;
        }
        let ch_title = sec
            .children()
            .find(|c| c.tag_name().name() == "title")
            .map(|t| {
                t.descendants()
                    .filter_map(|n| n.text())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_else(|| format!("第 {} 节", chapters.len() + 1));
        let mut body = String::new();
        for p in sec.children().filter(|c| c.tag_name().name() == "p") {
            let line: String = p.descendants().filter_map(|n| n.text()).collect();
            let line = line.trim();
            if !line.is_empty() {
                if !body.is_empty() {
                    body.push_str("\n\n");
                }
                body.push_str(line);
            }
        }
        if !body.is_empty() {
            chapters.push(EbookChapter {
                title: ch_title.trim().to_string(),
                text: body,
            });
        }
    }
    ensure!(!chapters.is_empty(), "FB2 中未找到可阅读正文");
    Ok(EbookDoc {
        format: "FB2".into(),
        title,
        author: String::new(),
        cover: String::new(),
        chapters,
    })
}

// ---------------------------------------------------------------------------
// CBZ comics: one chapter per naturally-sorted image page
// ---------------------------------------------------------------------------

/// Rejects directories, archive bookkeeping files and hidden files. Paths are
/// checked at any directory depth, so nested `ComicInfo.xml` / `Thumbs.db` /
/// `__MACOSX` entries never become pages.
fn is_cbz_image_entry(name: &str) -> bool {
    if name.ends_with('/') {
        return false;
    }
    let unified = name.replace('\\', "/");
    let parts: Vec<&str> = unified.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty()
        || parts
            .iter()
            .any(|part| part.starts_with('.') || part.eq_ignore_ascii_case("__MACOSX"))
    {
        return false;
    }
    let base = parts[parts.len() - 1];
    if base.eq_ignore_ascii_case("ComicInfo.xml")
        || base.eq_ignore_ascii_case("Thumbs.db")
        || base.eq_ignore_ascii_case("desktop.ini")
    {
        return false;
    }
    let Some((_, ext)) = base.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg"
            | "jpeg"
            | "jpe"
            | "jfif"
            | "png"
            | "apng"
            | "webp"
            | "gif"
            | "bmp"
            | "dib"
            | "tif"
            | "tiff"
    )
}

enum NaturalPart {
    Number { digits: String, width: usize },
    Text(String),
}

fn finish_natural_part(raw: String, is_digit: bool) -> NaturalPart {
    if is_digit {
        let trimmed = raw.trim_start_matches('0');
        NaturalPart::Number {
            digits: if trimmed.is_empty() {
                "0".to_string()
            } else {
                trimmed.to_string()
            },
            width: raw.len(),
        }
    } else {
        NaturalPart::Text(raw.to_lowercase())
    }
}

fn natural_parts(value: &str) -> Vec<NaturalPart> {
    let mut parts = Vec::new();
    let mut buf = String::new();
    let mut digit_run: Option<bool> = None;
    for ch in value.chars() {
        let is_digit = ch.is_ascii_digit();
        if let Some(previous) = digit_run
            && previous != is_digit
        {
            parts.push(finish_natural_part(std::mem::take(&mut buf), previous));
        }
        digit_run = Some(is_digit);
        buf.push(ch);
    }
    if let Some(previous) = digit_run {
        parts.push(finish_natural_part(buf, previous));
    }
    parts
}

/// Natural, case-insensitive ordering: `page2.jpg` < `page10.jpg`, and
/// `page2.jpg` < `page02.jpg` < `page002.jpg` as deterministic tie-breakers.
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let left = natural_parts(a);
    let right = natural_parts(b);
    for (x, y) in left.iter().zip(right.iter()) {
        let order = match (x, y) {
            (
                NaturalPart::Number {
                    digits: da,
                    width: wa,
                },
                NaturalPart::Number {
                    digits: db,
                    width: wb,
                },
            ) => da
                .len()
                .cmp(&db.len())
                .then_with(|| da.cmp(db))
                .then_with(|| wa.cmp(wb)),
            (NaturalPart::Text(a), NaturalPart::Text(b)) => a.cmp(b),
            (NaturalPart::Number { .. }, NaturalPart::Text(_)) => Ordering::Less,
            (NaturalPart::Text(_), NaturalPart::Number { .. }) => Ordering::Greater,
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len()).then_with(|| a.cmp(b))
}

fn parse_cbz(bytes: &[u8]) -> Result<EbookDoc> {
    let zip = ZipArchive::new(Cursor::new(bytes)).context("无效的 CBZ 压缩包")?;
    let mut pages: Vec<String> = Vec::new();
    for index in 0..zip.len() {
        let Some(Ok(name)) = zip.name_for_index(index) else {
            continue;
        };
        if is_cbz_image_entry(&name) {
            pages.push(name.into_owned());
        }
    }
    pages.sort_by(|a, b| natural_cmp(a, b));
    ensure!(!pages.is_empty(), "CBZ 中未找到可阅读的图片页");

    let mut chapters = Vec::with_capacity(pages.len());
    for (index, path) in pages.iter().enumerate() {
        let title = format!("第 {} 页", index + 1);
        chapters.push(EbookChapter {
            title: title.clone(),
            text: format!("![{title}](epub://{path})"),
        });
    }
    Ok(EbookDoc {
        format: "CBZ".into(),
        title: "CBZ 漫画".into(),
        author: String::new(),
        cover: pages[0].clone(),
        chapters,
    })
}

// ---------------------------------------------------------------------------
// PalmDOC / MOBI / AZW / AZW3 / PRC (non-DRM, pure in-memory decoder)
// ---------------------------------------------------------------------------

struct MobiInfo {
    offsets: Vec<usize>,
    records: usize,
    palm: bool,
    text_record_count: usize,
    compression: u16,
    flags: usize,
    text_length: usize,
    version: usize,
    codepage: usize,
    mobi_header_len: usize,
    first_image: usize,
    fdst: usize,
    flows: usize,
}

fn read_be16(bytes: &[u8], at: usize) -> Option<usize> {
    bytes
        .get(at..at.checked_add(2)?)
        .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
}

fn read_be32(bytes: &[u8], at: usize) -> Option<usize> {
    bytes
        .get(at..at.checked_add(4)?)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

/// Parses and validates the PalmDB record table plus the PalmDOC/MOBI header.
/// Nothing here seeks or allocates according to untrusted lengths except the
/// record table (bounded by the input size).
fn parse_mobi_info(bytes: &[u8]) -> Result<MobiInfo> {
    ensure!(
        bytes.len() >= 78,
        "无效的 MOBI/AZW 文件（PalmDB 文件头过短）"
    );
    let palm = &bytes[60..68] == b"TEXtREAd";
    ensure!(
        palm || &bytes[60..68] == b"BOOKMOBI",
        "无效的 MOBI/AZW 文件（缺少 PalmDOC/MOBI 文件头）"
    );
    let records = read_be16(bytes, 76).context("MOBI 记录数量损坏")?;
    ensure!(records > 1, "MOBI 记录数量损坏");
    let table_len = records.checked_mul(8).context("MOBI 记录表过大")?;
    let table_end = 78usize.checked_add(table_len).context("MOBI 记录表过大")?;
    ensure!(table_end <= bytes.len(), "MOBI 记录表损坏");
    let mut offsets = Vec::with_capacity(records + 1);
    for index in 0..records {
        offsets.push(read_be32(bytes, 78 + index * 8).context("MOBI 记录表损坏")?);
    }
    offsets.push(bytes.len());
    ensure!(
        offsets.windows(2).all(|pair| pair[0] <= pair[1]),
        "MOBI 记录偏移损坏"
    );
    ensure!(offsets[0] >= table_end, "MOBI 记录偏移损坏");
    ensure!(
        offsets[1] - offsets[0] >= if palm { 16 } else { 40 },
        "电子书记录损坏"
    );

    let record0 = &bytes[offsets[0]..offsets[1]];
    let mut header = [0u8; 244];
    let header_copy = record0.len().min(header.len());
    header[..header_copy].copy_from_slice(&record0[..header_copy]);

    ensure!(palm || &header[16..20] == b"MOBI", "电子书记录损坏");
    ensure!(
        read_be16(&header, 12) == Some(0),
        "正文受 DRM 保护，请使用授权阅读器打开。"
    );
    let compression = read_be16(&header, 0).context("电子书记录损坏")? as u16;
    ensure!(
        matches!(compression, 1 | 2),
        "原生引擎不支持此 MOBI 压缩方式（如 HUFF/CDIC），请先用 Calibre 转换。"
    );
    let text_record_count = read_be16(&header, 8).context("电子书记录损坏")?;
    ensure!(
        text_record_count > 0 && text_record_count < records,
        "电子书记录损坏"
    );

    let (mobi_header_len, version, codepage, first_image_raw, fdst, flows) = if palm {
        (0, 0, 0, 0, 0, 0)
    } else {
        let mobi_header_len = read_be32(&header, 20).unwrap_or(0);
        let version = read_be32(&header, 36).unwrap_or(0);
        let codepage = read_be32(&header, 28).unwrap_or(0);
        let first_image_raw = read_be32(&header, 108).unwrap_or(0);
        let (fdst, flows) = if version == 8 && mobi_header_len >= 184 {
            (
                read_be32(&header, 192).unwrap_or(0),
                read_be32(&header, 196).unwrap_or(0),
            )
        } else {
            (0, 0)
        };
        (
            mobi_header_len,
            version,
            codepage,
            first_image_raw,
            fdst,
            flows,
        )
    };
    let flags = if !palm && mobi_header_len >= 228 {
        read_be16(&header, 242).unwrap_or(0)
    } else {
        0
    };
    let first_image = if !palm && first_image_raw > text_record_count && first_image_raw < records {
        first_image_raw
    } else {
        text_record_count + 1
    };
    Ok(MobiInfo {
        offsets,
        records,
        palm,
        text_record_count,
        compression,
        flags,
        text_length: read_be32(&header, 4).unwrap_or(0),
        version,
        codepage,
        mobi_header_len,
        first_image,
        fdst,
        flows,
    })
}

/// Removes MOBI trailing entries (multibyte overlap / extra data flags)
/// before decompressing a text record.
fn mobi_record_body(mut data: &[u8], flags: usize) -> Option<&[u8]> {
    for _ in 0..(flags >> 1).count_ones() {
        let mut len = 0usize;
        for (index, &byte) in data.iter().rev().take(4).enumerate() {
            len |= usize::from(byte & 127) << (index * 7);
            if byte >= 128 {
                break;
            }
        }
        data = data.get(..data.len().checked_sub(len)?)?;
    }
    if flags & 1 != 0 {
        let len = 1 + usize::from(data.last()? & 3);
        data = data.get(..data.len().checked_sub(len)?)?;
    }
    Some(data)
}

/// PalmDOC LZ77 decoder, ported from the upstream Kindle record decoder.
/// Back-references stay within the current record (each record is independent).
fn mobi_unpack(mut data: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let start = out.len();
    while let Some((&byte, rest)) = data.split_first() {
        data = rest;
        match byte {
            0 | 9..=127 => out.push(byte),
            1..=8 => {
                let (literal, rest) = data.split_at_checked(byte.into())?;
                out.extend_from_slice(literal);
                data = rest;
            }
            128..=191 => {
                let (&low, rest) = data.split_first()?;
                data = rest;
                let pair = usize::from(u16::from_be_bytes([byte & 63, low]));
                let back = pair >> 3;
                if back == 0 || back > out.len() - start {
                    return None;
                }
                // Overlapping copies are legal and commonly encode runs.
                for _ in 0..3 + (pair & 7) {
                    out.push(out[out.len() - back]);
                }
            }
            _ => out.extend_from_slice(&[b' ', byte ^ 128]),
        }
    }
    Some(())
}

fn decode_mobi_text(bytes: &[u8], info: &MobiInfo) -> Result<String> {
    let mut text = Vec::new();
    for record_index in 1..=info.text_record_count {
        let start = *info.offsets.get(record_index).context("电子书记录损坏")?;
        let end = *info
            .offsets
            .get(record_index + 1)
            .context("电子书记录损坏")?;
        let record = bytes.get(start..end).context("电子书记录损坏")?;
        let body = mobi_record_body(record, info.flags).context("电子书记录损坏")?;
        if info.compression == 1 {
            ensure!(
                text.len()
                    .checked_add(body.len())
                    .is_some_and(|len| len <= MAX_MOBI_TEXT_BYTES),
                "MOBI 正文解压后超过 64 MiB 限制"
            );
            text.extend_from_slice(body);
        } else {
            mobi_unpack(body, &mut text).context("电子书记录损坏")?;
            ensure!(
                text.len() <= MAX_MOBI_TEXT_BYTES,
                "MOBI 正文解压后超过 64 MiB 限制"
            );
        }
    }
    if info.text_length != 0 {
        ensure!(text.len() >= info.text_length, "电子书记录损坏");
        text.truncate(info.text_length);
    }

    // KF8 stores independent CSS / SVG flows after the main HTML stream inside
    // the same decompressed text stream. FDST gives the exact first-flow end;
    // never guess it by searching for </body>.
    if !info.palm
        && info.version == 8
        && info.flows > 1
        && info.fdst > info.text_record_count
        && info.fdst < info.records
        && let Some(directory_len) = info.flows.checked_mul(8).and_then(|n| n.checked_add(12))
    {
        let start = *info.offsets.get(info.fdst).context("电子书记录损坏")?;
        let end = *info.offsets.get(info.fdst + 1).context("电子书记录损坏")?;
        if end.saturating_sub(start) >= directory_len {
            let directory = &bytes[start..start + 24];
            if &directory[..4] == b"FDST"
                && read_be32(directory, 4) == Some(12)
                && read_be32(directory, 8) == Some(info.flows)
                && read_be32(directory, 12) == Some(0)
                && read_be32(directory, 16).is_some_and(|end| end > 0)
                && read_be32(directory, 16) == read_be32(directory, 20)
            {
                let flow_end = read_be32(directory, 16).unwrap_or(0);
                text.truncate(flow_end);
            }
        }
    }

    let codepage = if info.palm { 0 } else { info.codepage };
    let encoding = match codepage {
        1252 => encoding_rs::WINDOWS_1252,
        936 | 54936 => encoding_rs::GB18030,
        950 => encoding_rs::BIG5,
        932 => encoding_rs::SHIFT_JIS,
        1251 => encoding_rs::WINDOWS_1251,
        65001 => encoding_rs::UTF_8,
        0 if std::str::from_utf8(&text).is_ok() => encoding_rs::UTF_8,
        0 => encoding_rs::WINDOWS_1252,
        _ => bail!("无法识别 MOBI 文本编码（代码页 {codepage}），请先用 Calibre 转换。"),
    };
    Ok(if encoding == encoding_rs::UTF_8 {
        String::from_utf8_lossy(&text).into_owned()
    } else {
        encoding.decode(&text).0.into_owned()
    })
}

/// Minimal EXTH metadata reader: author (100), cover offset (201), updated
/// title (503). Malformed EXTH sections are ignored without blocking reading.
fn mobi_exth_metadata(
    bytes: &[u8],
    info: &MobiInfo,
) -> (Option<String>, Option<String>, Option<usize>) {
    if info.palm || info.mobi_header_len < 8 {
        return (None, None, None);
    }
    let Some(record0) = info.offsets.get(0).copied().and_then(|start| {
        let end = *info.offsets.get(1)?;
        bytes.get(start..end)
    }) else {
        return (None, None, None);
    };
    let Some(exth_start) = 16usize.checked_add(info.mobi_header_len) else {
        return (None, None, None);
    };
    let Some(exth_header_end) = exth_start.checked_add(12) else {
        return (None, None, None);
    };
    if exth_header_end > record0.len() || &record0[exth_start..exth_start + 4] != b"EXTH" {
        return (None, None, None);
    }
    let exth_end = read_be32(record0, exth_start + 4)
        .and_then(|len| exth_start.checked_add(len))
        .map(|end| end.min(record0.len()))
        .unwrap_or(record0.len());
    let count = read_be32(record0, exth_start + 8).unwrap_or(0);
    let mut pos = exth_header_end;
    let mut title = None;
    let mut authors = Vec::new();
    let mut cover_offset = None;
    for _ in 0..count {
        let Some(record_end) = pos.checked_add(8) else {
            break;
        };
        if record_end > exth_end {
            break;
        }
        let tag = read_be32(record0, pos).unwrap_or(0);
        let len = read_be32(record0, pos + 4).unwrap_or(0);
        let Some(next) = pos.checked_add(len) else {
            break;
        };
        if len < 8 || next > exth_end {
            break;
        }
        let data = &record0[pos + 8..next];
        match tag {
            100 => {
                let value = String::from_utf8_lossy(data)
                    .trim_matches(|ch: char| ch == '\0' || ch.is_whitespace())
                    .to_string();
                if !value.is_empty() {
                    authors.push(value);
                }
            }
            201 if data.len() >= 4 => {
                cover_offset = read_be32(data, 0);
            }
            503 => {
                let value = String::from_utf8_lossy(data)
                    .trim_matches(|ch: char| ch == '\0' || ch.is_whitespace())
                    .to_string();
                if !value.is_empty() {
                    title = Some(value);
                }
            }
            _ => {}
        }
        pos = next;
    }
    let cover = cover_offset
        .filter(|offset| {
            info.first_image
                .checked_add(*offset)
                .is_some_and(|record| record < info.records)
        })
        .map(|offset| offset + 1);
    let author = (!authors.is_empty()).then(|| authors.join("、"));
    (title, author, cover)
}

fn looks_like_html(source: &str) -> bool {
    source
        .split('<')
        .skip(1)
        .any(|part| part.starts_with(|ch: char| ch.is_ascii_alphabetic()) && part.contains('>'))
}

fn parse_mobi(bytes: &[u8]) -> Result<EbookDoc> {
    let info = parse_mobi_info(bytes)?;
    let (exth_title, author, cover_recindex) = mobi_exth_metadata(bytes, &info);
    let decoded = decode_mobi_text(bytes, &info)?;
    let source = decoded
        .trim_start_matches('\u{feff}')
        .trim_end_matches('\0');
    let is_html = looks_like_html(source);
    let (detected_title, markdown) = if is_html {
        let max_recindex = info.records.saturating_sub(info.first_image);
        html_to_markdown_mode(source, ImageMode::Mobi { max_recindex })
    } else {
        (None, collapse_blank_lines(source))
    };
    ensure!(
        !markdown.trim().is_empty(),
        "未在 MOBI/AZW 中找到可阅读的正文"
    );

    let mut chapters = Vec::new();
    for text in split_mobi_chapters(&markdown, is_html) {
        let title = markdown_chapter_title(&text)
            .unwrap_or_else(|| format!("第 {} 章", chapters.len() + 1));
        chapters.push(EbookChapter { title, text });
    }
    ensure!(!chapters.is_empty(), "未在 MOBI/AZW 中找到可阅读的正文");

    let title = exth_title
        .filter(|title| !title.trim().is_empty())
        .or_else(|| detected_title.filter(|title| !title.trim().is_empty()))
        .unwrap_or_else(|| "MOBI 电子书".to_string());
    let cover = cover_recindex
        .map(|recindex| format!("{MOBI_IMAGE_URI_PREFIX}{recindex}"))
        .unwrap_or_default();
    Ok(EbookDoc {
        format: "MOBI".into(),
        title,
        author: author.unwrap_or_default(),
        cover,
        chapters,
    })
}

fn markdown_heading_level(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    let level = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    if (1..=4).contains(&level) && trimmed.as_bytes().get(level) == Some(&b' ') {
        Some(level)
    } else {
        None
    }
}

fn markdown_chapter_title(text: &str) -> Option<String> {
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    markdown_heading_level(line)?;
    let title = line.trim().trim_start_matches('#').trim();
    if title.is_empty() {
        None
    } else {
        Some(title.chars().take(120).collect())
    }
}

fn push_mobi_chunk(chapters: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        chapters.push(trimmed.to_string());
    }
    current.clear();
}

fn split_long_markdown_block(block: &str, limit: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut rest = block.trim();
    while rest.chars().count() > limit {
        let mut cutoff = 0usize;
        let mut count = 0usize;
        for (index, ch) in rest.char_indices() {
            if count == limit {
                cutoff = index;
                break;
            }
            count += 1;
            cutoff = index + ch.len_utf8();
        }
        if cutoff == 0 {
            break;
        }
        let window = &rest[..cutoff];
        let mut cut = cutoff;
        for delimiter in ['\n', ' '] {
            if let Some(pos) = window.rfind(delimiter)
                && pos > 0
                && window[..pos].chars().count() >= limit / 2
            {
                cut = pos;
                break;
            }
        }
        let piece = rest[..cut].trim();
        if !piece.is_empty() {
            pieces.push(piece.to_string());
        }
        rest = rest[cut..].trim_start();
    }
    if !rest.trim().is_empty() {
        pieces.push(rest.trim().to_string());
    }
    pieces
}

/// Splits converted MOBI Markdown on synthetic pagebreaks, at h1-h3 headings,
/// and at paragraph boundaries once a chunk grows beyond the soft char limit.
fn split_mobi_chapters(markdown: &str, split_headings: bool) -> Vec<String> {
    let mut chapters = Vec::new();
    let mut current = String::new();
    for segment in markdown.split(MOBI_PAGEBREAK_MARKER) {
        for block in segment.split("\n\n") {
            let block = block.trim();
            if block.is_empty() {
                continue;
            }
            let heading_split = split_headings
                && block
                    .lines()
                    .next()
                    .and_then(markdown_heading_level)
                    .is_some_and(|level| level <= 3);
            if !current.is_empty() && heading_split {
                push_mobi_chunk(&mut chapters, &mut current);
            }
            let block_chars = block.chars().count();
            if block_chars > MOBI_CHAPTER_SOFT_LIMIT {
                if !current.is_empty() {
                    push_mobi_chunk(&mut chapters, &mut current);
                }
                let mut pieces = split_long_markdown_block(block, MOBI_CHAPTER_SOFT_LIMIT);
                if let Some(last) = pieces.pop() {
                    for piece in pieces {
                        if !piece.is_empty() {
                            chapters.push(piece);
                        }
                    }
                    current = last;
                }
                continue;
            }
            if !current.is_empty()
                && current.chars().count() + 2 + block_chars > MOBI_CHAPTER_SOFT_LIMIT
            {
                push_mobi_chunk(&mut chapters, &mut current);
            }
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(block);
        }
        push_mobi_chunk(&mut chapters, &mut current);
    }
    chapters
}

fn looks_like_mobi(bytes: &[u8]) -> bool {
    bytes
        .get(60..68)
        .is_some_and(|signature| signature == b"BOOKMOBI" || signature == b"TEXtREAd")
}

fn kindle_image_recindex(asset_path: &str) -> Option<usize> {
    let path = asset_path.trim().trim_start_matches('/');
    let path = path.strip_prefix("epub://").unwrap_or(path);
    let path = path.trim_start_matches('/');
    let rest = path.strip_prefix("kindle-image/")?;
    let digits = rest.split(['?', '#']).next()?.trim();
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok().filter(|n| *n > 0)
}

fn extract_mobi_image(bytes: &[u8], recindex: usize) -> Result<Vec<u8>> {
    ensure!(recindex > 0, "无效的 MOBI 图片编号");
    let info = parse_mobi_info(bytes)?;
    ensure!(
        recindex <= info.records.saturating_sub(info.first_image),
        "找不到 MOBI 图片: {recindex}"
    );
    let index = info
        .first_image
        .checked_add(recindex - 1)
        .context("MOBI 图片编号溢出")?;
    ensure!(index < info.records, "找不到 MOBI 图片: {recindex}");
    let start = *info.offsets.get(index).context("电子书记录损坏")?;
    let end = *info.offsets.get(index + 1).context("电子书记录损坏")?;
    let data = bytes.get(start..end).context("电子书记录损坏")?;
    ensure!(data.len() <= MAX_ASSET_BYTES, "插图体积超过 16 MiB 限制");
    Ok(data.to_vec())
}

pub fn open_ebook_json(bytes: &[u8], ext: &str) -> Result<Vec<u8>> {
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    let doc = match lower.as_str() {
        "epub" | "kepub" => parse_epub(bytes)?,
        "fb2" => parse_fb2(bytes)?,
        "cbz" => parse_cbz(bytes)?,
        "mobi" | "azw" | "azw3" | "prc" => {
            let mut doc = parse_mobi(bytes)?;
            doc.format = lower.to_ascii_uppercase();
            doc
        }
        "cbr" | "cb7" | "cbt" => bail!(
            "当前原生引擎不支持 .{lower} 漫画归档（RAR/7z/TAR 需要额外解码库），请转换为 .cbz 后重试"
        ),
        _ => bail!(
            "当前原生电子书引擎暂不支持 .{lower}，已支持 EPUB / KEPUB / FB2 / CBZ / MOBI / AZW / AZW3 / PRC"
        ),
    };
    Ok(serde_json::to_vec(&doc)?)
}

pub fn extract_asset_bytes(epub_bytes: &[u8], asset_path: &str) -> Result<Vec<u8>> {
    let is_zip = epub_bytes.starts_with(b"PK\x03\x04")
        || epub_bytes.starts_with(b"PK\x05\x06")
        || epub_bytes.starts_with(b"PK\x07\x08");
    if !is_zip {
        if let Some(recindex) = kindle_image_recindex(asset_path) {
            return extract_mobi_image(epub_bytes, recindex);
        }
        if looks_like_mobi(epub_bytes) {
            bail!("无效的 MOBI 插图路径（应为 epub://kindle-image/N）");
        }
    }

    let raw = asset_path.trim_start_matches("epub://");
    let normalized = norm_zip_path("", raw);
    ensure!(!raw.is_empty() || !normalized.is_empty(), "无效的插图路径");
    let mut zip = ZipArchive::new(Cursor::new(epub_bytes)).context("无效的 EPUB/CBZ 压缩包")?;
    let idx = (if raw.is_empty() {
        None
    } else {
        find_zip_index(&mut zip, raw)
    })
    .or_else(|| find_zip_index(&mut zip, &normalized))
    .with_context(|| {
        format!(
            "找不到插图资源: {}",
            if raw.is_empty() {
                normalized.as_str()
            } else {
                raw
            }
        )
    })?;
    let file = zip.by_index(idx)?;
    let mut buf = Vec::new();
    file.take(MAX_ASSET_BYTES as u64 + 1)
        .read_to_end(&mut buf)?;
    ensure!(buf.len() <= MAX_ASSET_BYTES, "插图体积超过 16 MiB 限制");
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    const TEST_IMAGE_1: &[u8] = b"\x89PNG\r\n\x1a\nkindle-one";
    const TEST_IMAGE_2: &[u8] = b"GIF89a-kindle-two";

    fn write_zip(files: &[(&str, &[u8])]) -> Result<Vec<u8>> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            writer.start_file(
                *name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )?;
            writer.write_all(data)?;
        }
        Ok(writer.finish()?.into_inner())
    }

    #[test]
    fn natural_order_compares_page_numbers() {
        let mut names = vec!["p10.jpg", "p2.jpg", "p02.jpg", "p1.jpg", "p002.jpg"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            ["p1.jpg", "p2.jpg", "p02.jpg", "p002.jpg", "p10.jpg"]
        );
    }

    #[test]
    fn cbz_natural_sort_filters_and_extracts_pages() -> Result<()> {
        let files: [(&str, &[u8]); 11] = [
            ("chapter10/page10.jpg", b"page-10"),
            ("chapter2/page2.jpg", b"page-2"),
            ("chapter2/page20.png", b"page-20"),
            ("chapter1/page1.jpg", b"page-1"),
            ("__MACOSX/chapter1/page1.jpg", b"mac"),
            ("chapter1/.hidden.jpg", b"hidden"),
            ("chapter1/._page1.jpg", b"resource"),
            ("ComicInfo.xml", b"<ComicInfo/>"),
            ("Thumbs.db", b"thumbs"),
            ("chapter2/Thumbs.db", b"thumbs"),
            ("notes.txt", b"notes"),
        ];
        let bytes = write_zip(&files)?;
        let doc = parse_cbz(&bytes)?;
        assert_eq!(doc.format, "CBZ");
        assert_eq!(doc.cover, "chapter1/page1.jpg");
        let paths = [
            "chapter1/page1.jpg",
            "chapter2/page2.jpg",
            "chapter2/page20.png",
            "chapter10/page10.jpg",
        ];
        assert_eq!(doc.chapters.len(), paths.len());
        for (index, path) in paths.iter().enumerate() {
            let page = index + 1;
            assert_eq!(doc.chapters[index].title, format!("第 {page} 页"));
            assert_eq!(
                doc.chapters[index].text,
                format!("![第 {page} 页](epub://{path})")
            );
        }
        assert_eq!(
            extract_asset_bytes(&bytes, "epub://chapter2/page20.png")?,
            b"page-20"
        );
        assert_eq!(
            extract_asset_bytes(&bytes, "chapter1/page1.jpg")?,
            b"page-1"
        );
        let json: serde_json::Value = serde_json::from_slice(&open_ebook_json(&bytes, "cbz")?)?;
        assert_eq!(json["cover"], "chapter1/page1.jpg");
        assert_eq!(json["chapters"].as_array().map(Vec::len), Some(4));

        assert!(!is_cbz_image_entry("chapter2/"));
        assert!(!is_cbz_image_entry("ComicInfo.xml"));
        assert!(parse_cbz(&write_zip(&[])?).is_err());
        let err = open_ebook_json(b"", "cbr").unwrap_err().to_string();
        assert!(err.contains("RAR") && err.contains(".cbr"), "{err}");
        Ok(())
    }

    #[test]
    fn zip_asset_extraction_enforces_16_mib_limit() -> Result<()> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file(
            "big.png",
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
        )?;
        writer.write_all(&vec![0u8; MAX_ASSET_BYTES + 1])?;
        let bytes = writer.finish()?.into_inner();
        let err = extract_asset_bytes(&bytes, "epub://big.png").unwrap_err();
        assert!(err.to_string().contains("16 MiB"), "{err}");
        Ok(())
    }

    #[derive(Default)]
    struct MobiTestSpec<'a> {
        palm: bool,
        compression: u16,
        codepage: usize,
        drm: bool,
        version: u32,
        text_records: &'a [Vec<u8>],
        extra_records: &'a [Vec<u8>],
        record0_extra: &'a [u8],
        text_length: usize,
        first_image: usize,
        fdst: usize,
        flows: usize,
    }

    fn build_mobi(spec: &MobiTestSpec<'_>) -> Vec<u8> {
        let mut header = vec![0u8; 244];
        header[..2].copy_from_slice(&spec.compression.to_be_bytes());
        header[4..8].copy_from_slice(&(spec.text_length as u32).to_be_bytes());
        header[8..10].copy_from_slice(&(spec.text_records.len() as u16).to_be_bytes());
        header[10..12].copy_from_slice(&4096u16.to_be_bytes());
        if spec.drm {
            header[13] = 1;
        }
        if !spec.palm {
            header[16..20].copy_from_slice(b"MOBI");
            header[20..24].copy_from_slice(&228u32.to_be_bytes());
            header[28..32].copy_from_slice(&(spec.codepage as u32).to_be_bytes());
            header[36..40].copy_from_slice(&spec.version.to_be_bytes());
            header[108..112].copy_from_slice(&(spec.first_image as u32).to_be_bytes());
            header[192..196].copy_from_slice(&(spec.fdst as u32).to_be_bytes());
            header[196..200].copy_from_slice(&(spec.flows as u32).to_be_bytes());
        }
        let mut record0 = header;
        record0.extend_from_slice(spec.record0_extra);
        let total = 1 + spec.text_records.len() + spec.extra_records.len();
        let mut records: Vec<&[u8]> = Vec::with_capacity(total);
        records.push(&record0);
        records.extend(spec.text_records.iter().map(Vec::as_slice));
        records.extend(spec.extra_records.iter().map(Vec::as_slice));
        let mut palm = vec![0u8; 78 + 8 * total];
        palm[60..68].copy_from_slice(if spec.palm { b"TEXtREAd" } else { b"BOOKMOBI" });
        palm[76..78].copy_from_slice(&(total as u16).to_be_bytes());
        for (index, record) in records.iter().enumerate() {
            let start = palm.len() as u32;
            palm[78 + 8 * index..82 + 8 * index].copy_from_slice(&start.to_be_bytes());
            palm.extend_from_slice(record);
        }
        palm
    }

    fn palmdoc_literals(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len());
        for &byte in data {
            if byte == 0 || (9..=127).contains(&byte) {
                out.push(byte);
            } else {
                out.push(1);
                out.push(byte);
            }
        }
        out
    }

    fn mobi_records(parts: &[&[u8]], compression: u16) -> Vec<Vec<u8>> {
        parts
            .iter()
            .map(|part| {
                if compression == 1 {
                    part.to_vec()
                } else {
                    palmdoc_literals(part)
                }
            })
            .collect()
    }

    fn build_exth(records: &[(u32, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (tag, data) in records {
            body.extend_from_slice(&tag.to_be_bytes());
            body.extend_from_slice(&((8 + data.len()) as u32).to_be_bytes());
            body.extend_from_slice(data);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"EXTH");
        out.extend_from_slice(&((12 + body.len()) as u32).to_be_bytes());
        out.extend_from_slice(&(records.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn mobi_lz77_text_chapters_and_images() -> Result<()> {
        let html = r#"<html><head><style>p{color:red}</style><title>测试书</title><script>alert("bad")</script></head><body><h1>第一章</h1><p>你好，世界。</p><img recindex="00001"><mbp:pagebreak/><h1>第二章</h1><p>尾声。</p><img src="kindle:embed:0002"></body></html>"#;
        let bytes = html.as_bytes();
        let split = bytes.len() / 2;
        let text_records = mobi_records(&[&bytes[..split], &bytes[split..]], 2);
        let images = vec![TEST_IMAGE_1.to_vec(), TEST_IMAGE_2.to_vec()];
        let spec = MobiTestSpec {
            compression: 2,
            text_records: &text_records,
            extra_records: &images,
            text_length: bytes.len(),
            first_image: 1 + text_records.len(),
            ..Default::default()
        };
        let book = build_mobi(&spec);
        let doc = parse_mobi(&book)?;
        assert_eq!(doc.chapters.len(), 2);
        assert_eq!(doc.chapters[0].title, "第一章");
        assert_eq!(doc.chapters[1].title, "第二章");
        assert!(doc.chapters[0].text.contains("你好，世界。"));
        assert!(
            doc.chapters[0]
                .text
                .contains("![图片](epub://kindle-image/1)")
        );
        assert!(
            doc.chapters[1]
                .text
                .contains("![图片](epub://kindle-image/2)")
        );
        assert!(!doc.chapters[0].text.contains("color:red"));
        assert!(!doc.chapters[0].text.contains("alert"));
        assert!(!doc.chapters[0].text.contains("测试书"));
        assert_eq!(
            extract_asset_bytes(&book, "epub://kindle-image/1")?,
            TEST_IMAGE_1
        );
        assert_eq!(extract_asset_bytes(&book, "kindle-image/2")?, TEST_IMAGE_2);
        assert!(extract_asset_bytes(&book, "epub://kindle-image/3").is_err());
        assert!(extract_asset_bytes(&book, "epub://chapter1/page1.jpg").is_err());

        let json: serde_json::Value = serde_json::from_slice(&open_ebook_json(&book, "azw3")?)?;
        assert_eq!(json["format"], "AZW3");
        assert_eq!(json["chapters"][0]["title"].as_str(), Some("第一章"));
        Ok(())
    }

    #[test]
    fn mobi_compression1_codepages_drm_and_unsupported() -> Result<()> {
        for (codepage, data, expected) in [
            (936usize, vec![0xd6u8, 0xd0], "中"),
            (54936, vec![0xd6, 0xd0], "中"),
            (1252, vec![0x93, 0x94], "“”"),
            (65001, "花".as_bytes().to_vec(), "花"),
        ] {
            let records = mobi_records(&[&data[..1], &data[1..]], 1);
            let spec = MobiTestSpec {
                compression: 1,
                codepage,
                text_records: &records,
                text_length: data.len(),
                ..Default::default()
            };
            let book = build_mobi(&spec);
            let doc = parse_mobi(&book)?;
            assert_eq!(doc.chapters.len(), 1);
            assert_eq!(doc.chapters[0].text, expected);
        }

        let palm_html = "<p>Palm 你好</p>";
        let palm_records = mobi_records(&[palm_html.as_bytes()], 1);
        let palm_spec = MobiTestSpec {
            palm: true,
            compression: 1,
            text_records: &palm_records,
            text_length: palm_html.len(),
            ..Default::default()
        };
        let palm_book = build_mobi(&palm_spec);
        let palm_doc = parse_mobi(&palm_book)?;
        assert_eq!(palm_doc.chapters[0].text, "Palm 你好");

        let records = mobi_records(&[b"<p>x</p>"], 1);
        let drm_spec = MobiTestSpec {
            compression: 1,
            drm: true,
            text_records: &records,
            text_length: 8,
            ..Default::default()
        };
        let drm_book = build_mobi(&drm_spec);
        let drm_err = parse_mobi(&drm_book).err().unwrap().to_string();
        assert!(drm_err.contains("DRM"), "{drm_err}");
        let extract_err = extract_asset_bytes(&drm_book, "epub://kindle-image/1")
            .unwrap_err()
            .to_string();
        assert!(extract_err.contains("DRM"), "{extract_err}");

        let huff_spec = MobiTestSpec {
            compression: 17480,
            text_records: &records,
            text_length: 8,
            ..Default::default()
        };
        let huff_book = build_mobi(&huff_spec);
        let huff_err = parse_mobi(&huff_book).err().unwrap().to_string();
        assert!(huff_err.contains("HUFF/CDIC"), "{huff_err}");
        Ok(())
    }

    #[test]
    fn mobi_decoder_handles_backrefs_and_trailers() {
        let mut out = Vec::new();
        mobi_unpack(&[b'a', 0x80, 8, 0xc1, 2, 0, 1], &mut out).unwrap();
        assert_eq!(out, b"aaaa A\0\x01");
        assert!(mobi_unpack(&[0x80, 8], &mut out).is_none());
        assert!(mobi_unpack(&[8, 10], &mut out).is_none());
        assert_eq!(mobi_record_body(b"abc\0x\x82", 3), Some(b"abc".as_slice()));
        assert_eq!(mobi_record_body(b"\xff", 2), None);
        assert_eq!(mobi_record_body(b"\x03", 1), None);
    }

    #[test]
    fn mobi_kf8_fdst_bounds_main_flow_and_xml_html_works() -> Result<()> {
        let html = r#"<html xmlns:mbp="http://mobipocket.com/ns/mbp"><head><style type="text/css">p{color:red}</style></head><body><h1>Flow 章</h1><p>正文甲。</p><mbp:pagebreak/><h2>Flow 二</h2><p>正文乙。</p><img recindex="1"/></body></html>"#;
        let flow = b"p{color:blue}FLOW-SHOULD-BE-REMOVED";
        let mut decoded = html.as_bytes().to_vec();
        decoded.extend_from_slice(flow);
        let main_len = html.len();
        let total_len = decoded.len();
        let split = decoded.len() / 2;
        let text_records = mobi_records(&[&decoded[..split], &decoded[split..]], 2);
        let mut fdst = Vec::new();
        fdst.extend_from_slice(b"FDST");
        fdst.extend_from_slice(&12u32.to_be_bytes());
        fdst.extend_from_slice(&2u32.to_be_bytes());
        fdst.extend_from_slice(&0u32.to_be_bytes());
        fdst.extend_from_slice(&(main_len as u32).to_be_bytes());
        fdst.extend_from_slice(&(main_len as u32).to_be_bytes());
        fdst.extend_from_slice(&(total_len as u32).to_be_bytes());
        assert_eq!(fdst.len(), 28);
        let extras = vec![fdst, TEST_IMAGE_1.to_vec()];
        let spec = MobiTestSpec {
            compression: 2,
            version: 8,
            text_records: &text_records,
            extra_records: &extras,
            text_length: total_len,
            first_image: 1 + text_records.len() + 1,
            fdst: 1 + text_records.len(),
            flows: 2,
            ..Default::default()
        };
        let book = build_mobi(&spec);
        let doc = parse_mobi(&book)?;
        assert_eq!(doc.chapters.len(), 2);
        assert_eq!(doc.chapters[0].title, "Flow 章");
        assert_eq!(doc.chapters[1].title, "Flow 二");
        let all: String = doc
            .chapters
            .iter()
            .map(|chapter| chapter.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all.contains("正文甲。") && all.contains("正文乙。"));
        assert!(!all.contains("FLOW-SHOULD-BE-REMOVED"));
        assert!(!all.contains("color:red") && !all.contains("color:blue"));
        assert_eq!(
            extract_asset_bytes(&book, "epub://kindle-image/1")?,
            TEST_IMAGE_1
        );
        Ok(())
    }

    #[test]
    fn mobi_exth_metadata_and_cover() -> Result<()> {
        let html = "<html><body><p>Exth body.</p></body></html>";
        let text_records = mobi_records(&[html.as_bytes()], 1);
        let exth = build_exth(&[
            (100, "作者甲".as_bytes()),
            (503, "EXTH 标题".as_bytes()),
            (201, &1u32.to_be_bytes()),
        ]);
        let images = vec![TEST_IMAGE_1.to_vec(), TEST_IMAGE_2.to_vec()];
        let spec = MobiTestSpec {
            compression: 1,
            text_records: &text_records,
            extra_records: &images,
            record0_extra: &exth,
            text_length: html.len(),
            first_image: 1 + text_records.len(),
            ..Default::default()
        };
        let book = build_mobi(&spec);
        let doc = parse_mobi(&book)?;
        assert_eq!(doc.title, "EXTH 标题");
        assert_eq!(doc.author, "作者甲");
        assert_eq!(doc.cover, "epub://kindle-image/2");
        assert_eq!(doc.chapters[0].text, "Exth body.");
        assert_eq!(
            extract_asset_bytes(&book, "epub://kindle-image/2")?,
            TEST_IMAGE_2
        );
        Ok(())
    }
}
