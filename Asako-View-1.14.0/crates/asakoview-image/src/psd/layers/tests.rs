//! 自行写出确定的图层记录与通道流，不依赖 Photoshop 或本机素材。
//! 兼容合成图故意与图层颜色不同，防止预览错误地复用扁平结果。
use super::*;
use flate2::{Compression, write::ZlibEncoder};
use std::{collections::HashMap, io::Write};

fn length(out: &mut Vec<u8>, n: usize, psb: bool) {
    if psb {
        out.extend((n as u64).to_be_bytes())
    } else {
        out.extend((n as u32).to_be_bytes())
    }
}
fn block(out: &mut Vec<u8>, key: &[u8; 4], data: &[u8]) {
    out.extend(b"8BIM");
    out.extend(key);
    length(out, data.len(), false);
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0)
    }
}
fn coords(out: &mut Vec<u8>, (t, l, b, r): Bounds) {
    for n in [t, l, b, r] {
        out.extend(n.to_be_bytes())
    }
}

struct Record {
    id: u32,
    bounds: Bounds,
    mode: [u8; 4],
    opacity: u8,
    hidden: bool,
    mask: Vec<u8>,
    tags: Vec<u8>,
    planes: Vec<(i16, Vec<u8>)>,
}
impl Record {
    fn empty(id: u32) -> Self {
        Self {
            id,
            bounds: (0, 0, 2, 2),
            mode: *b"norm",
            opacity: 255,
            hidden: false,
            mask: vec![],
            tags: vec![],
            planes: vec![],
        }
    }
    fn rgb(id: u32, color: [u8; 3]) -> Self {
        let mut l = Self::empty(id);
        for (i, v) in color.into_iter().enumerate() {
            l.planes.push((i as i16, vec![0, 0, v, v, v, v]));
        }
        l
    }
    fn divider(id: u32, kind: u32) -> Self {
        let mut l = Self::empty(id);
        let mut tag = kind.to_be_bytes().to_vec();
        tag.extend(b"8BIMpass");
        block(&mut l.tags, b"lsct", &tag);
        l
    }
    fn write(&self, psb: bool, records: &mut Vec<u8>, pixels: &mut Vec<u8>) {
        coords(records, self.bounds);
        records.extend((self.planes.len() as u16).to_be_bytes());
        for (id, data) in &self.planes {
            records.extend(id.to_be_bytes());
            length(records, data.len(), psb);
            pixels.extend(data);
        }
        records.extend(b"8BIM");
        records.extend(self.mode);
        records.extend([self.opacity, 0, if self.hidden { 2 } else { 0 }, 0]);
        let mut extra = vec![];
        length(&mut extra, self.mask.len(), false);
        extra.extend(&self.mask);
        extra.extend([0; 4]);
        extra.extend(b"\x03old");
        block(&mut extra, b"lyid", &self.id.to_be_bytes());
        extra.extend(&self.tags);
        length(records, extra.len(), false);
        records.extend(extra);
    }
}

fn document(psb: bool, bits: u16, mode: u16, layers: &[Record]) -> Vec<u8> {
    let mut data = b"8BPS\0".to_vec();
    data.push(if psb { 2 } else { 1 });
    data.extend([0; 6]);
    data.extend(mode.to_be_bytes());
    data.extend(2u32.to_be_bytes());
    data.extend(2u32.to_be_bytes());
    data.extend(bits.to_be_bytes());
    data.extend(mode.to_be_bytes());
    data.extend([0; 8]);
    let mut info = (-(layers.len() as i16)).to_be_bytes().to_vec();
    let mut pixels = vec![];
    for layer in layers {
        layer.write(psb, &mut info, &mut pixels)
    }
    info.extend(pixels);
    if !info.len().is_multiple_of(2) {
        info.push(0)
    }
    let mut section = vec![];
    if bits == 16 {
        length(&mut section, 0, psb);
        section.extend([0; 4]);
        section.extend(b"8BIMLr16");
    }
    length(&mut section, info.len(), psb);
    section.extend(info);
    length(&mut data, section.len(), psb);
    data.extend(section);
    data.extend([0; 2]);
    data.extend([77; 12]);
    data
}

fn zip(method: u16, data: &[u8]) -> Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(method.to_be_bytes().to_vec(), Compression::default());
    encoder.write_all(data)?;
    Ok(encoder.finish()?)
}

#[test]
fn psd_psb_mixed_compression_mask_and_unicode() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("图层.jpg");
    for psb in [false, true] {
        let mut l = Record::empty(10);
        let mut name = vec![];
        let words: Vec<_> = "叠加🌊".encode_utf16().collect();
        length(&mut name, words.len(), false);
        for c in words {
            name.extend(c.to_be_bytes())
        }
        block(&mut l.tags, b"luni", &name);
        coords(&mut l.mask, (0, 1, 2, 2));
        l.mask.extend([0, 0, 0, 0]);
        let mut rle = vec![0, 1];
        for _ in 0..2 {
            if psb {
                rle.extend([0; 2])
            }
            rle.extend([0, 2])
        }
        rle.extend([255, 50, 255, 100]);
        l.planes = vec![
            (0, vec![0, 0, 10, 20, 30, 40]),
            (1, rle),
            (2, zip(2, &[5, 6, 7, 8])?),
            (-1, zip(3, &[200, 184, 100, 155])?),
            (-2, vec![0, 0, 128, 255]),
        ];
        std::fs::write(&path, document(psb, 8, 3, &[l]))?;
        let mut source = File::open(&path)?;
        let tree = index(&source, &|| true)?.unwrap();
        // 连一行通道数据也没有预读，文件指针正好停在首个压缩方式字段。
        assert_eq!(source.stream_position()?, tree.layers[0].channels[0].offset);
        assert_eq!(
            (tree.width, tree.height, tree.color_mode, tree.bit_depth),
            (2, 2, 3, 8)
        );
        assert!(!tree.has_multiple_layers() && !tree.has_complex_layers);
        assert_eq!((&*tree.layers[0].name, tree.layers[0].id), ("叠加🌊", 10));
        let preview = render_psd_layers(&path, &HashMap::new(), &|| true)?;
        assert!(!preview.approximate);
        assert_eq!(preview.image[(0, 0)].0, [0; 4]);
        assert_eq!(preview.image[(1, 0)].0, [20, 50, 6, 64]);
        assert_eq!(preview.image[(1, 1)].0, [40, 100, 8, 255]);
        assert_eq!(crate::decode(&path)?[(1, 1)].0, [77, 77, 77, 255]);
    }
    Ok(())
}

#[test]
fn lr16_gray_prediction_and_signed_crop() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("gray.psb");
    for psb in [false, true] {
        let mut l = Record::empty(0);
        l.bounds = (-1, -1, 1, 1);
        // 第二行 0x12ff + 0x0002 = 0x1301，低字节进位且不继承上一行。
        l.planes = vec![
            (0, zip(3, &[0, 255, 1, 0, 0x12, 255, 0, 2])?),
            (-1, vec![0, 0, 0, 0, 0, 0, 0, 0, 128, 0]),
        ];
        std::fs::write(&path, document(psb, 16, 1, &[l]))?;
        let tree = probe_psd_layers(&path)?.unwrap();
        assert_eq!(tree.layers[0].name, "old");
        let out = render_psd_layers(&path, &HashMap::new(), &|| true)?.image;
        assert_eq!(out[(0, 0)].0, [19, 19, 19, 128]);
        assert_eq!(out[(1, 1)].0, [0; 4]);
    }
    Ok(())
}

#[test]
fn nested_groups_override_and_isolate_opacity_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("组.psd");
    let mut outer = Record::divider(9, 1);
    outer.opacity = 128;
    outer.hidden = true;
    let mut top = Record::rgb(6, [255, 0, 0]);
    top.mode = *b"mul ";
    let layers = [
        Record::rgb(1, [0, 0, 255]),
        Record::divider(0, 3),
        Record::divider(0, 3),
        Record::rgb(5, [128, 255, 0]),
        top,
        Record::divider(8, 2),
        outer,
    ];
    std::fs::write(&path, document(false, 8, 3, &layers))?;
    let tree = probe_psd_layers(&path)?.unwrap();
    assert!(tree.has_multiple_layers());
    assert_eq!(
        tree.layers
            .iter()
            .map(|l| l.id)
            .collect::<HashSet<_>>()
            .len(),
        layers.len()
    );
    assert!(!tree.layers[0].visible);
    assert_eq!(
        (tree.layers[2].depth, tree.layers[2].parent_id),
        (2, Some(8))
    );
    assert_eq!(tree.layers[1].parent_id, Some(9));
    assert_eq!(tree.layers[2].blend_mode, PsdBlendMode::Multiply);
    let pixel = |changes: &[(u32, bool)]| -> Result<[u8; 4]> {
        Ok(render_psd_layers(&path, &changes.iter().copied().collect(), &|| true)?.image[(1, 1)].0)
    };
    assert_eq!(pixel(&[(6, true)])?, [0, 0, 255, 255]);
    assert_eq!(pixel(&[(9, true)])?, [64, 0, 127, 255]);
    assert_eq!(pixel(&[(9, true), (8, false)])?, [0, 0, 255, 255]);
    assert_eq!(
        pixel(&[(9, true), (6, false), (1, false)])?,
        [128, 255, 0, 128]
    );
    Ok(())
}

#[test]
fn isolated_group_uses_mask_and_blends_only_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("isolate.psd");
    let mut group = Record::empty(9);
    block(&mut group.tags, b"lsct", &1u32.to_be_bytes());
    group.opacity = 128;
    coords(&mut group.mask, (0, 0, 2, 2));
    group.mask.extend([255, 0, 0, 0]);
    group.planes.push((-2, vec![0, 0, 255, 0, 128, 0]));
    let mut multiply = Record::rgb(2, [255, 0, 0]);
    multiply.mode = *b"mul ";
    std::fs::write(
        &path,
        document(
            false,
            8,
            3,
            &[
                Record::rgb(1, [0, 0, 255]),
                Record::divider(0, 3),
                multiply,
                group,
            ],
        ),
    )?;
    let out = render_psd_layers(&path, &HashMap::new(), &|| true)?.image;
    assert_eq!(out[(0, 0)].0, [128, 0, 127, 255]);
    assert_eq!(out[(1, 0)].0, [0, 0, 255, 255]);
    assert_eq!(out[(0, 1)].0, [64, 0, 191, 255]);
    Ok(())
}

#[test]
fn hidden_bad_pixels_never_read_and_adjustment_is_reported() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("effect.psb");
    let mut broken = Record::rgb(10, [0; 3]);
    broken.planes[0].1 = vec![255, 255]; // 非法压缩；探测和不可见组均不应触碰
    let mut group = Record::divider(11, 1);
    group.hidden = true;
    let mut adjustment = Record::empty(12);
    block(&mut adjustment.tags, b"curv", &[]);
    let mut file = document(
        true,
        8,
        3,
        &[Record::divider(0, 3), broken, group, adjustment],
    );
    std::fs::write(&path, &file)?;
    let tree = probe_psd_layers(&path)?.unwrap();
    assert!(tree.has_complex_layers);
    assert_eq!(tree.layers[0].kind, PsdLayerKind::AdjustmentOrSpecial);
    assert!(render_psd_layers(&path, &HashMap::new(), &|| true)?.approximate);
    assert!(!render_psd_layers(&path, &HashMap::from([(12, false)]), &|| true)?.approximate);
    assert!(render_psd_layers(&path, &HashMap::from([(11, true)]), &|| true).is_err());
    assert!(render_psd_layers(&path, &HashMap::new(), &|| false).is_err());
    file[14..18].copy_from_slice(&300000u32.to_be_bytes());
    file[18..22].copy_from_slice(&300000u32.to_be_bytes());
    std::fs::write(&path, &file)?;
    assert!(
        render_psd_layers(&path, &HashMap::new(), &|| true)
            .err()
            .unwrap()
            .to_string()
            .contains("512 MiB")
    );
    file[34..42].fill(255);
    std::fs::write(&path, &file)?;
    assert!(probe_psd_layers(&path).is_err());
    std::fs::write(&path, document(false, 8, 3, &[]))?;
    assert!(probe_psd_layers(&path)?.is_none());
    file[34..42].fill(0);
    std::fs::write(&path, &file)?;
    assert!(probe_psd_layers(&path)?.is_none());
    Ok(())
}
