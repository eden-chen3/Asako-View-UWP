//! 只建索引，不解析通道内容。长度字段按 Adobe Photoshop File Formats
//! 的 Layer and Mask Information 分级校验；跳过智能对象和不认识的附加块。
use super::{layer_length, read};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

mod render;
mod rows;
pub use render::{PsdCompositeResult, render_psd_layers};
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PsdBlendMode {
    Normal,
    PassThrough,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    SoftLight,
    HardLight,
    Difference,
    Exclusion,
    Other([u8; 4]),
}

impl PsdBlendMode {
    fn parse(key: [u8; 4]) -> Self {
        use PsdBlendMode::*;
        match &key {
            b"norm" => Normal,
            b"pass" => PassThrough,
            b"mul " => Multiply,
            b"scrn" => Screen,
            b"over" => Overlay,
            b"dark" => Darken,
            b"lite" => Lighten,
            b"div " => ColorDodge,
            b"idiv" => ColorBurn,
            b"sLit" => SoftLight,
            b"hLit" => HardLight,
            b"diff" => Difference,
            b"smud" => Exclusion,
            _ => Other(key),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PsdLayerKind {
    Normal,
    GroupStart,
    GroupEnd,
    AdjustmentOrSpecial,
}

/// 顺序与 Photoshop 面板一致，自上向下；GroupEnd 只是边界，不显示为可切换项。
#[derive(Debug, Clone)]
pub struct PsdLayerTree {
    pub width: u32,
    pub height: u32,
    pub bit_depth: u16,
    /// PSD 原始颜色模式编号，1 是灰度，3 是 RGB。
    pub color_mode: u16,
    pub has_complex_layers: bool,
    pub layers: Vec<PsdLayer>,
    psb: bool,
}

impl PsdLayerTree {
    /// 单个背景层不需要显示图层开关。无图层文档由 probe_psd_layers 返回 None。
    pub fn has_multiple_layers(&self) -> bool {
        self.layers
            .iter()
            .filter(|l| {
                matches!(
                    l.kind,
                    PsdLayerKind::Normal | PsdLayerKind::AdjustmentOrSpecial
                )
            })
            .nth(1)
            .is_some()
    }
}

type Bounds = (i32, i32, i32, i32);
#[derive(Debug, Clone)]
pub struct PsdLayer {
    /// 优先使用 lyid；缺失或重复时分配稳定且不冲突的本文件 ID。
    pub id: u32,
    pub name: String,
    /// 与文件一致：(上, 左, 下, 右)，右下为排他边界；允许负坐标。
    pub bounds: Bounds,
    /// 图层本身的眼睛状态，不把祖先组的隐藏写回此值。
    pub visible: bool,
    pub opacity: u8,
    pub blend_mode: PsdBlendMode,
    pub kind: PsdLayerKind,
    pub depth: usize,
    pub parent_id: Option<u32>,
    channels: Vec<Channel>,
    mask: Option<Mask>,
    complex: bool,
    // 面板序号在本次解析内有效。合成沿索引遍历，不做深递归或按名字查找。
    parent: Option<usize>,
    group_start: Option<usize>,
}

#[derive(Debug, Clone, Copy)]
struct Channel {
    id: i16,
    len: u64,
    offset: u64,
}
#[derive(Debug, Clone, Copy)]
struct Mask {
    bounds: Bounds,
    default: u8,
    flags: u8,
}

pub fn probe_psd_layers(path: &Path) -> Result<Option<PsdLayerTree>> {
    index(&File::open(path)?, &|| true)
}

fn u32be(r: &mut impl Read) -> Result<u32> {
    Ok(u32::from_be_bytes(read(r)?))
}
fn bounds(r: &mut impl Read) -> Result<Bounds> {
    let [t, l, b, r] = [
        i32::from_be_bytes(read(r)?),
        i32::from_be_bytes(read(r)?),
        i32::from_be_bytes(read(r)?),
        i32::from_be_bytes(read(r)?),
    ];
    Ok((t, l, b, r))
}

fn end(start: u64, len: u64, limit: u64) -> Result<u64> {
    start
        .checked_add(len)
        .filter(|&n| n <= limit)
        .context("PSD / PSB 图层区段越界")
}

fn skip(r: &mut impl Seek, to: u64) -> Result<()> {
    let n = to
        .checked_sub(r.stream_position()?)
        .context("PSD / PSB 图层记录长度不足")?;
    if n != 0 {
        r.seek_relative(i64::try_from(n)?)?
    }
    Ok(())
}

/// 精确读到记录末尾，不让 BufReader 在最后一条记录后顺带预读像素。
/// 本地累计位置，校验每个嵌套区段时不向系统反复查询文件指针。
struct Metadata<'a> {
    file: &'a File,
    pos: u64,
}
impl Read for Metadata<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for Metadata<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        if from != SeekFrom::Current(0) {
            self.pos = self.file.seek(from)?
        }
        Ok(self.pos)
    }
    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.pos)
    }
}

/// 除图层区和通道长度外，PSB 只将指定键的附加块长度扩到 64 位。
fn tag(r: &mut (impl Read + Seek), psb: bool, limit: u64) -> Result<([u8; 4], u64, u64)> {
    let sig = read::<4>(r)?;
    ensure!(matches!(&sig, b"8BIM" | b"8B64"), "图层附加块签名无效");
    let key = read::<4>(r)?;
    let wide = psb
        && matches!(
            &key,
            b"LMsk"
                | b"Lr16"
                | b"Lr32"
                | b"Layr"
                | b"Mt16"
                | b"Mt32"
                | b"Mtrn"
                | b"Alph"
                | b"FMsk"
                | b"lnk2"
                | b"FEid"
                | b"FXid"
                | b"PxSD"
        );
    let len = layer_length(r, wide)?;
    Ok((key, len, end(r.stream_position()?, len, limit)?))
}

fn index(file: &File, active: &dyn Fn() -> bool) -> Result<Option<PsdLayerTree>> {
    ensure!(active(), "已切换图片");
    let len = file.metadata()?.len();
    let mut r = Metadata { file, pos: 0 };
    ensure!(read::<4>(&mut r)? == *b"8BPS", "不是 Photoshop 文件");
    let version = u16::from_be_bytes(read(&mut r)?);
    ensure!(matches!(version, 1 | 2), "未知 Photoshop 版本");
    let psb = version == 2;
    r.seek_relative(8)?; // 6 个保留字节及文档合成图通道数
    let height = u32be(&mut r)?;
    let width = u32be(&mut r)?;
    ensure!(
        width.min(height) > 0 && width.max(height) <= if psb { 300_000 } else { crate::MAX_EDGE },
        "PSD / PSB 尺寸无效"
    );
    let bit_depth = u16::from_be_bytes(read(&mut r)?);
    let color_mode = u16::from_be_bytes(read(&mut r)?);
    for _ in 0..2 {
        let n = u32be(&mut r)?;
        r.seek_relative(n.into())?;
    }
    let total = layer_length(&mut r, psb)?;
    if total == 0 {
        return Ok(None);
    }
    let limit = end(r.stream_position()?, total, len)?;
    let size = layer_length(&mut r, psb)?;
    let mut last = end(r.stream_position()?, size, limit)?;
    // 16/32 位文件常将主表留空，实际记录在全局附加块 Lr16 / Lr32 中，
    // 块长已给出，内容直接从层数开始，不再重复读取长度。
    if size == 0 {
        if limit - r.stream_position()? < 4 {
            return Ok(None);
        }
        let n = u32be(&mut r)?;
        let after = end(r.stream_position()?, n.into(), limit)?;
        skip(&mut r, after)?;
        let wanted = match bit_depth {
            16 => b"Lr16",
            32 => b"Lr32",
            _ => b"Layr",
        };
        while limit - r.stream_position()? >= 12 {
            ensure!(active(), "已切换图片");
            let (key, n, stop) = tag(&mut r, psb, limit)?;
            if &key == wanted {
                last = stop;
                break;
            }
            skip(&mut r, end(stop, (4 - n % 4) % 4, limit)?)?;
        }
        if last <= r.stream_position()? {
            return Ok(None);
        }
    }
    ensure!(last - r.stream_position()? >= 2, "图层计数缺失");
    let count = i16::from_be_bytes(read(&mut r)?).unsigned_abs() as usize;
    if count == 0 {
        return Ok(None);
    }
    let mut layers = Vec::with_capacity(count);
    let mut names = 0usize;
    let mut ids = HashSet::with_capacity(count);
    for _ in 0..count {
        ensure!(active(), "已切换图片");
        let mut layer = record(&mut r, psb, last, &mut names, active)?;
        if !ids.insert(layer.id) {
            layer.id = 0
        }
        layers.push(layer);
    }
    // 所有记录之后才是通道数据。只累加、核对偏移，不读压缩方式或行表。
    let mut pos = r.stream_position()?;
    let mut next = 1;
    for layer in &mut layers {
        if layer.id == 0 {
            while !ids.insert(next) {
                next += 1
            }
            layer.id = next;
        }
        for ch in &mut layer.channels {
            ch.offset = pos;
            pos = end(pos, ch.len, last)?;
        }
    }
    // PSD 磁盘顺序由底到顶：先遇到组尾分隔符，最后才是组名。
    layers.reverse();
    let mut stack = Vec::<usize>::new();
    for i in 0..layers.len() {
        if layers[i].kind == PsdLayerKind::GroupEnd {
            layers[i].group_start = Some(stack.pop().context("图层组缺少开始标记")?);
        }
        let parent = stack.last().copied();
        layers[i].parent = parent;
        layers[i].parent_id = parent.map(|n| layers[n].id);
        layers[i].depth = stack.len();
        if layers[i].kind == PsdLayerKind::GroupStart {
            stack.push(i)
        }
    }
    ensure!(stack.is_empty(), "图层组缺少结束标记");
    let has_complex_layers = layers.iter().any(|l| l.complex);
    Ok(Some(PsdLayerTree {
        width,
        height,
        bit_depth,
        color_mode,
        psb,
        has_complex_layers,
        layers,
    }))
}

fn record(
    r: &mut (impl Read + Seek),
    psb: bool,
    limit: u64,
    names: &mut usize,
    active: &dyn Fn() -> bool,
) -> Result<PsdLayer> {
    // 固定字段分两次成块读取；通道描述最长 56×10，不按不可信的额外区长度分配。
    let header = read::<18>(r)?;
    let rect = bounds(&mut &header[..16])?;
    let count = u16::from_be_bytes([header[16], header[17]]) as usize;
    ensure!(count <= 56, "PSD / PSB 图层通道数无效");
    let mut data = [0u8; 56 * 10 + 16];
    let size = count * if psb { 10 } else { 6 } + 16;
    r.read_exact(&mut data[..size])?;
    let mut fields = &data[..size];
    let mut channels = Vec::with_capacity(count);
    for _ in 0..count {
        channels.push(Channel {
            id: i16::from_be_bytes(read(&mut fields)?),
            len: layer_length(&mut fields, psb)?,
            offset: 0,
        });
    }
    ensure!(&read::<4>(&mut fields)? == b"8BIM", "图层混合模式签名无效");
    let mut blend_mode = PsdBlendMode::parse(read(&mut fields)?);
    let [opacity, clipping, flags, _] = read(&mut fields)?;
    let extra = u32be(&mut fields)?;
    let stop = end(r.stream_position()?, extra.into(), limit)?;
    let mask_len = u32be(r)?;
    let mask_end = end(r.stream_position()?, mask_len.into(), stop)?;
    let mask = if mask_len != 0 {
        ensure!(mask_len >= 18, "图层蒙版记录不完整");
        let bounds = bounds(r)?;
        let [default, flags] = read(r)?;
        Some(Mask {
            bounds,
            default,
            flags,
        })
    } else {
        None
    };
    skip(r, mask_end)?;
    let ranges = u32be(r)?;
    let after = end(r.stream_position()?, ranges.into(), stop)?;
    skip(r, after)?;
    let [length] = read(r)?;
    let mut raw = [0u8; 255];
    let n = length as usize;
    r.read_exact(&mut raw[..n])?;
    r.seek_relative(((3 - n % 4) % 4) as i64)?;
    let mut name = pascal(&raw[..n]);
    let mut id = 0;
    let mut kind = PsdLayerKind::Normal;
    let mut complex = clipping != 0
        || mask.is_some_and(|m| m.flags & 0x10 != 0)
        || channels.iter().any(|ch| ch.id == -3);
    while r.stream_position()?.saturating_add(12) <= stop {
        ensure!(active(), "已切换图片");
        let (key, len, to) = tag(r, psb, stop)?;
        match &key {
            b"lyid" if len >= 4 => id = u32be(r)?,
            b"luni" if len >= 4 => {
                let chars = u32be(r)? as usize;
                ensure!((chars as u64) * 2 <= len - 4, "图层 Unicode 名称长度无效");
                // 累计限制名称存储，避免伪造名称将轻量探测变成大块分配。
                ensure!(
                    chars <= 65536 && *names + chars * 3 <= 16 << 20,
                    "图层名称过大"
                );
                let mut words = vec![0u16; chars];
                r.read_exact(bytemuck::cast_slice_mut(&mut words))?;
                for word in &mut words {
                    *word = u16::from_be(*word)
                }
                if let Ok(unicode) = String::from_utf16(&words) {
                    let clean = unicode.trim_end_matches('\0');
                    if !clean.is_empty() {
                        name = clean.to_owned()
                    }
                }
            }
            b"lsct" | b"lsdk" if len >= 4 => {
                kind = match u32be(r)? {
                    1 | 2 => PsdLayerKind::GroupStart,
                    3 => PsdLayerKind::GroupEnd,
                    _ => kind,
                };
                if len >= 12 && &read::<4>(r)? == b"8BIM" {
                    blend_mode = PsdBlendMode::parse(read(r)?)
                }
            }
            b"brit" | b"levl" | b"curv" | b"expA" | b"vibA" | b"hue " | b"hue2" | b"blnc"
            | b"blwh" | b"phfl" | b"mixr" | b"clrL" | b"nvrt" | b"post" | b"thrs" | b"grdm"
            | b"selc" | b"SoCo" | b"GdFl" | b"PtFl" => {
                kind = PsdLayerKind::AdjustmentOrSpecial;
                complex = true;
            }
            // 文本、智能对象等通常还带可显示的栅格快照；保留快照，提示效果可能有差异。
            b"lrFX" | b"lfx2" | b"lmfx" | b"lfxs" | b"vmsk" | b"vsms" | b"SoLd" | b"SoLE"
            | b"PlLd" | b"TySh" | b"tySh" | b"FXid" | b"FEid" => complex = true,
            b"iOpa" if len >= 1 => complex |= read::<1>(r)?[0] != 255,
            _ => {}
        }
        skip(r, to)?;
        if len % 2 == 1 && to < stop {
            r.seek_relative(1)?
        }
    }
    skip(r, stop)?;
    *names += name.len();
    ensure!(*names <= 16 << 20, "图层名称过大");
    if kind == PsdLayerKind::Normal && !channels.iter().any(|c| c.id == 0) {
        kind = PsdLayerKind::AdjustmentOrSpecial;
        complex = true;
    }
    complex |= matches!(blend_mode, PsdBlendMode::Other(_));
    Ok(PsdLayer {
        id,
        name,
        bounds: rect,
        visible: flags & 2 == 0,
        opacity,
        blend_mode,
        kind,
        channels,
        mask,
        complex,
        depth: 0,
        parent: None,
        parent_id: None,
        group_start: None,
    })
}

/// 新导出器有时写 UTF-8，旧 Photoshop Pascal 名称按 MacRoman 回退。
fn pascal(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    const HIGH: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{a0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";
    bytes
        .iter()
        .map(|&b| {
            if b < 128 {
                char::from(b)
            } else {
                HIGH.chars().nth((b - 128) as usize).unwrap_or('�')
            }
        })
        .collect()
}
