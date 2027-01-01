//! MS-PPT 是增量保存的。先读最后一次编辑，再逆向补全尚未映射的 persistId。
//! 不做文件级记录/字符串扫描：被替换的页和未被当前形状引用的图片都不应重新出现。
use super::*;
use cfb::CompoundFile;
use std::collections::HashSet;

type Ole = CompoundFile<File>;
fn directory(ole: &Ole) -> Option<&'static str> {
    ["PP97_DUALSTORAGE/", ""].into_iter().find(|dir| {
        ["PowerPoint Document", "Current User"]
            .iter()
            .all(|s| ole.is_stream(format!("{dir}{s}")))
    })
}
pub(super) fn identify(file: File) -> Result<(Ole, Format)> {
    ensure!(file.metadata()?.len() <= 384 * MIB as u64, Issue::Limit);
    let ole = Ole::open(file)?;
    if [
        "EncryptionInfo",
        "EncryptedPackage",
        "PP97_DUALSTORAGE/EncryptionInfo",
        "PP97_DUALSTORAGE/EncryptedPackage",
    ]
    .iter()
    .any(|n| ole.is_stream(n))
    {
        return Ok((ole, Format::Protected));
    }
    ensure!(directory(&ole).is_some(), Issue::Invalid);
    Ok((ole, Format::Legacy))
}
fn u32at(data: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(p..p + 4)?.try_into().ok()?))
}
#[derive(Clone, Copy)]
struct Record<'a> {
    header: u16,
    kind: u16,
    data: &'a [u8],
}
fn at(b: &[u8], offset: usize) -> Option<Record<'_>> {
    let h = u32at(b, offset)?;
    let start = offset + 8;
    Some(Record {
        header: h as u16,
        kind: (h >> 16) as u16,
        data: b.get(start..start + u32at(b, offset + 4)? as usize)?,
    })
}
fn records(mut data: &[u8]) -> impl Iterator<Item = Record<'_>> {
    std::iter::from_fn(move || {
        let r = at(data, 0)?;
        data = &data[8 + r.data.len()..];
        Some(r)
    })
    .take(100000)
}
fn directory_map(data: &[u8], mut edit: u32) -> Result<(u32, HashMap<u32, u32>)> {
    let mut map = HashMap::new();
    let mut visited = HashSet::new();
    let mut remaining = 64 * MIB;
    let mut doc = None;
    while edit != 0 {
        ensure!(
            visited.insert(edit) && visited.len() <= 4096,
            Issue::Invalid
        );
        let e = at(data, edit as usize)
            .filter(|r| r.kind == 4085)
            .context(Issue::Invalid)?
            .data;
        if e.len() >= 32 && u32at(e, 28).is_some_and(|n| n != 0) {
            bail!(Issue::Protected)
        }
        doc.get_or_insert(u32at(e, 16).context(Issue::Invalid)?);
        let offset = u32at(e, 12).context(Issue::Invalid)?;
        let mut d = at(data, offset as usize)
            .filter(|r| matches!(r.kind, 6001 | 6002))
            .context(Issue::Invalid)?
            .data;
        remaining = remaining.checked_sub(d.len()).context(Issue::Limit)?;
        while let Some(word) = u32at(d, 0) {
            d = &d[4..];
            let first = word & 0xfffff;
            for j in 0..(word >> 20) {
                map.entry(first + j)
                    .or_insert(u32at(d, 0).context(Issue::Invalid)?);
                d = &d[4..];
                ensure!(map.len() <= 100000, Issue::Limit);
            }
        }
        edit = u32at(e, 8).context(Issue::Invalid)?;
    }
    Ok((doc.context(Issue::Invalid)?, map))
}
#[derive(Default)]
struct Slide {
    id: u32,
    persist: u32,
    notes: u32,
    hidden: bool,
    next_title: bool,
    strings: Vec<String>,
    pictures: Vec<usize>,
}
impl Slide {
    fn text(&mut self, r: Record) {
        // TextHeaderAtom 的 TextType 0/6 分别表示普通、居中标题，顺序不一定最靠前。
        if r.kind == 3999 {
            self.next_title = matches!(u32at(r.data, 0), Some(0 | 6));
            return;
        }
        let text = match r.kind {
            4000 => String::from_utf16_lossy(
                &r.data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .collect::<Vec<_>>(),
            ),
            4008 => r.data.iter().copied().map(char::from).collect(),
            _ => return,
        };
        let text = text
            .trim_matches(['\0', ' ', '\r', '\n'])
            .replace(['\r', '\u{b}'], "\n");
        if !text.is_empty() && self.strings.last() != Some(&text) {
            if std::mem::take(&mut self.next_title) {
                self.strings.insert(0, text)
            } else {
                self.strings.push(text)
            }
        }
    }
    fn walk(&mut self, data: &[u8], depth: usize, speaker: bool) -> Result<()> {
        ensure!(depth < 24, Issue::Limit);
        for r in records(data) {
            match r.kind {
                1007 => self.notes = u32at(r.data, 16).unwrap_or(0),
                1017 => self.hidden = r.data.get(10).is_some_and(|x| x & 4 != 0),
                // Escher OPT：pib (260) 是 1 起算的 BStore 索引，后随复杂属性区，不把它当新属性。
                0xf00b => {
                    for attr in r
                        .data
                        .as_chunks::<6>()
                        .0
                        .iter()
                        .take((r.header >> 4) as usize)
                    {
                        if u16::from_le_bytes([attr[0], attr[1]]) & 0x3fff == 260
                            && let Some(i) = u32at(attr, 2).and_then(|i| i.checked_sub(1))
                        {
                            self.pictures.push(i as usize)
                        }
                    }
                }
                3999 | 4000 | 4008 => self.text(r),
                // 备注页中日期、页码、页脚也各自有 ClientTextbox。只认同一形状 ClientData
                // 里的 PlaceholderAtom（PT_NotesBody），不能用星号、语言或页码猜内容。
                0xf004 if speaker => {
                    let placement = records(r.data)
                        .filter(|c| c.kind == 0xf011)
                        .flat_map(|c| records(c.data))
                        .find(|p| p.kind == 3011)
                        .and_then(|p| p.data.get(4));
                    if placement == Some(&12) {
                        self.walk(r.data, depth + 1, speaker)?
                    }
                }
                0xf00d | 1036 | 0xf002 | 0xf003 | 0xf004 => {
                    self.walk(r.data, depth + 1, speaker)?
                }
                _ => {}
            }
        }
        Ok(())
    }
}
// 只从当前 Document 的 DrawingGroup 取 BSE.foDelay。未关联、已删除 BLIP 不参与预览。
fn store(data: &[u8], out: &mut Vec<u32>, depth: u8) {
    if depth >= 6 {
        return;
    }
    for r in records(data) {
        match r.kind {
            1035 | 0xf000 | 0xf001 => store(r.data, out, depth + 1),
            0xf007 => out.push(u32at(r.data, 28).unwrap_or(u32::MAX)),
            _ => {}
        }
    }
}
fn decode(r: Record) -> Result<Vec<u8>> {
    let skip = if r.header & 0x10 != 0 { 33 } else { 17 };
    ensure!(matches!(r.kind, 0xf01d..=0xf01f | 0xf02a), Issue::Invalid);
    let bytes = r.data.get(skip..).context(Issue::Invalid)?;
    ensure!(bytes.len() <= 32 * MIB, Issue::Limit);
    if r.kind != 0xf01f || bytes.starts_with(b"BM") {
        return Ok(bytes.to_vec());
    }
    // DIB 没有 BMP 的 14 字节文件头；补齐调色板后的像素偏移。
    let size = u32at(bytes, 0).context(Issue::Invalid)?;
    let bits = u32at(bytes, 12).context(Issue::Invalid)? >> 16;
    let colors = u32at(bytes, 32).unwrap_or(0).min(256);
    let offset = 14
        + size.min(124)
        + 4 * if colors == 0 && bits <= 8 {
            1 << bits
        } else {
            colors
        };
    let mut bmp = b"BM".to_vec();
    bmp.extend((14 + bytes.len() as u32).to_le_bytes());
    bmp.extend([0; 4]);
    bmp.extend(offset.to_le_bytes());
    bmp.extend(bytes);
    Ok(bmp)
}
pub(super) fn read(file: File, pdf: &mut Pdf) -> Result<DeckInfo> {
    let (mut ole, format) = identify(file)?;
    ensure!(format != Format::Protected, Issue::Protected);
    let dir = directory(&ole).context(Issue::Invalid)?;
    let mut stream = |name: &str, limit: usize| -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        ole.open_stream(format!("{dir}{name}"))?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= limit, Issue::Limit);
        Ok(bytes)
    };
    let user = stream("Current User", MIB)?;
    let current = at(&user, 0)
        .filter(|r| r.kind == 4086)
        .context(Issue::Invalid)?
        .data;
    ensure!(u32at(current, 4) != Some(0xf3d1c4df), Issue::Protected);
    let data = stream("PowerPoint Document", 128 * MIB)?;
    let pics = stream("Pictures", 192 * MIB).unwrap_or_default();
    let (doc, map) = directory_map(&data, u32at(current, 8).context(Issue::Invalid)?)?;
    let get = |id| map.get(&id).and_then(|&off| at(&data, off as usize));
    let doc = get(doc)
        .filter(|r| r.kind == 1000)
        .context(Issue::Invalid)?;
    let mut bse = Vec::new();
    store(doc.data, &mut bse, 0);
    let mut deck = DeckInfo {
        legacy: true,
        width: 720.,
        height: 540.,
        slides: vec![],
    };
    let mut slides = Vec::<Slide>::new();
    let mut notes = HashMap::new();
    for r in records(doc.data) {
        if r.kind == 1001
            && let (Some(x), Some(y)) = (u32at(r.data, 0), u32at(r.data, 4))
            && x > 0
            && y > 0
        {
            deck.height = (720. * y as f32 / x as f32).clamp(180., 1440.)
        }
        if r.kind != 4080 || !matches!(r.header >> 4, 0 | 2) {
            continue;
        }
        let mut body = false;
        for item in records(r.data) {
            if item.kind == 1011 {
                let id = u32at(item.data, 12).context(Issue::Invalid)?;
                let persist = u32at(item.data, 0).context(Issue::Invalid)?;
                if r.header >> 4 == 2 {
                    notes.insert(id, persist);
                    continue;
                }
                ensure!(slides.len() < MAX_SLIDES, Issue::Limit);
                slides.push(Slide {
                    id,
                    persist,
                    ..Default::default()
                });
                body = true;
            } else if body && let Some(s) = slides.last_mut() {
                s.text(item)
            }
        }
    }
    let (w, h) = (deck.width, deck.height);
    let mut remaining = 256 * MIB;
    for (i, s) in slides.iter_mut().enumerate() {
        let mut c = Canvas::default();
        let mut scan = |id, kind, slide: &mut Slide| -> Result<()> {
            let r = get(id).filter(|r| r.kind == kind).context(Issue::Invalid)?;
            remaining = remaining.checked_sub(r.data.len()).context(Issue::Limit)?;
            slide.walk(r.data, 0, kind == 1008)
        };
        if scan(s.persist, 1006, s).is_err() {
            c.warn(Warning::Damaged)
        }
        let mut note = Slide::default();
        if s.notes != 0
            && let Some(&id) = notes.get(&s.notes)
            && scan(id, 1008, &mut note).is_err()
        {
            c.warn(Warning::Damaged)
        }
        let mut text = s
            .strings
            .iter()
            .flat_map(|s| s.lines())
            .filter(|s| !s.trim().is_empty());
        let title = text.next().unwrap_or("").to_owned();
        let body = text
            .map(|s| format!("•  {s}"))
            .collect::<Vec<_>>()
            .join("\n");
        op!(
            c.ops,
            "0.96 0.97 0.99 rg 0 0 {w} {h} re f 0.12 0.42 0.54 rg 38 30 39 4 re f"
        );
        plain(
            &mut c,
            pdf,
            Rect::new(38., 48., w - 76., 57.),
            &title,
            (30., 0x192f47, true),
        )?;
        let mut ids = Vec::new();
        for &p in s.pictures.iter().take(128) {
            let Some(&offset) = bse.get(p) else {
                c.warn(Warning::Image);
                continue;
            };
            match pdf.image(&offset.to_string(), || {
                decode(at(&pics, offset as usize).context(Issue::Invalid)?)
            }) {
                Ok(image) => ids.push(image),
                Err(_) => c.warn(Warning::Image),
            }
        }
        let split = !ids.is_empty() && !body.is_empty();
        plain(
            &mut c,
            pdf,
            Rect::new(38., 120., if split { 316. } else { w - 76. }, h - 146.),
            &body,
            (19., 0x304960, false),
        )?;
        let left = if split { 370. } else { 38. };
        let top = if title.is_empty() { 48. } else { 112. };
        let cols = (ids.len() as f32).sqrt().ceil().max(1.) as usize;
        let dx = (w - left - 38.) / cols as f32;
        let dy = (h - top - 26.) / ids.len().div_ceil(cols).max(1) as f32;
        let has_images = !ids.is_empty();
        for (i, (id, iw, ih)) in ids.into_iter().enumerate() {
            let mut r = Rect::new(
                left + dx * (i % cols) as f32,
                top + dy * (i / cols) as f32,
                dx - 4.,
                dy - 4.,
            );
            if iw > 0 && ih > 0 {
                let k = (r.w / iw as f32).min(r.h / ih as f32);
                let (a, b) = (iw as f32 * k, ih as f32 * k);
                r = Rect::new(r.x + (r.w - a) / 2., r.y + (r.h - b) / 2., a, b)
            }
            blit(&mut c, id, r, None, &r.path())
        }
        if title.is_empty() && !has_images {
            placeholder(
                &mut c,
                Rect::new(38., 55., w - 76., h - 90.),
                Warning::Image,
            )
        }
        pdf.page(&c, h)?;
        deck.slides.push(SlideInfo {
            id: s.id,
            number: i + 1,
            title,
            hidden: s.hidden,
            notes: note.strings.join("\n"),
            warnings: c.warnings,
            ..Default::default()
        });
    }
    Ok(deck)
}
