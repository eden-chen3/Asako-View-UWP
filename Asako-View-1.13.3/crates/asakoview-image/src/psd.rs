//! PSD / PSB 默认只读兼容合成图，不加载编辑器专用图层、路径和智能对象。
//! 最大样本的图层块超过 500 MB，直接 seek 到尾部像素，比解出每层后自行合成
//! 更快，也能保留 Photoshop 已经计算好的混合效果。
use super::DisplaySource;
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use rayon::prelude::*;
use std::io::{Read, Seek, SeekFrom};

// 看图器明确请求图层面板/显隐预览时才走下面两个入口，composite 不构建索引。
mod layers;
pub use layers::*;

fn read<const N: usize>(input: &mut impl Read) -> Result<[u8; N]> {
    let mut raw = [0; N];
    input.read_exact(&mut raw)?;
    Ok(raw)
}

/// PSB 不是把每个长度都加宽：资源区仍用 32 位，图层长度变为 64 位，
/// 合成图的 PackBits 行表从 16 位变为 32 位。像素平面仍按相同顺序排列。
fn layer_length(input: &mut impl Read, psb: bool) -> Result<u64> {
    Ok(if psb {
        u64::from_be_bytes(read(input)?)
    } else {
        u32::from_be_bytes(read(input)?).into()
    })
}

/// 只遍历资源头，不将缩略图、历史或 XMP 读到内存。资源损坏不妨碍跳至合成图。
fn embedded_profile(input: &mut (impl Read + Seek), end: u64) -> Result<Option<Vec<u8>>> {
    while input.stream_position()? + 12 <= end {
        let sig: [u8; 4] = read(input)?;
        // 兼容 Photoshop 规范允许的合法资源签名（含 ImageReady/PhotoDeluxe 扩展段），
        // 避免误判损坏并向界面抛出虚假的「ICC 不可用」警告。
        if !matches!(&sig, b"8BIM" | b"MeSa" | b"AgHg" | b"PHUT" | b"DCSR") {
            return Ok(None);
        }
        let id = u16::from_be_bytes(read(input)?);
        let [name]: [u8; 1] = read(input)?;
        input.seek_relative(i64::from(name) + i64::from(name % 2 == 0))?;
        let len = u32::from_be_bytes(read(input)?) as u64;
        ensure!(input.stream_position()? + len <= end, "图像资源长度无效");
        if &sig == b"8BIM" && id == 1039 {
            ensure!(len <= 8 << 20, "ICC 过大");
            let mut profile = vec![0; len as usize];
            input.read_exact(&mut profile)?;
            return Ok(Some(profile));
        }
        input.seek_relative((len + len % 2) as i64)?;
    }
    Ok(None)
}

pub(super) fn composite(
    mut input: impl Read + Seek,
    mut display: Option<&mut DisplaySource>,
    active: &dyn Fn() -> bool,
) -> Result<RgbaImage> {
    let header: [u8; 26] = read(&mut input)?;
    ensure!(&header[..4] == b"8BPS", "不是 Photoshop 文件");
    let psb = match u16::from_be_bytes([header[4], header[5]]) {
        1 => false,
        2 => true,
        _ => bail!("未知的 Photoshop 文件版本"),
    };
    let channels = usize::from(u16::from_be_bytes([header[12], header[13]]));
    let h = u32::from_be_bytes(header[14..18].try_into().unwrap());
    let w = u32::from_be_bytes(header[18..22].try_into().unwrap());
    let edge = if psb { 300_000 } else { super::MAX_EDGE };
    ensure!(
        (1..=edge).contains(&w) && (1..=edge).contains(&h),
        super::Failure(super::DecodeKind::Limit, "PSD / PSB 尺寸无效或超限")
    );
    let bytes = match u16::from_be_bytes([header[22], header[23]]) {
        8 => 1,
        16 => 2,
        _ => bail!(super::Failure(
            super::DecodeKind::Unsupported,
            "PSD / PSB 仅支持每通道 8 或 16 位"
        )),
    };
    let colors = match u16::from_be_bytes([header[24], header[25]]) {
        1 => 1,
        3 => 3,
        _ => bail!(super::Failure(
            super::DecodeKind::Unsupported,
            "PSD / PSB 仅支持 RGB 或灰度合成图"
        )),
    };
    ensure!((colors..=56).contains(&channels), "PSD / PSB 通道数量无效");

    // 浏览不再用丢行丢列换内存。整图编辑仍要求一张可独立分配且单边不超限的位图。
    let orientation = image::metadata::Orientation::NoTransforms;
    let tiled = if let Some(info) = display.as_deref_mut() {
        info.use_tiles((w, h), 0, None, orientation)?
    } else {
        ensure!(
            super::check_size(w, h).is_ok(),
            super::Failure(
                super::DecodeKind::Limit,
                "完整编辑需要的位图超过 512 MiB，请使用原图分块浏览"
            )
        );
        false
    };
    let mode = u32::from_be_bytes(read(&mut input)?);
    input.seek_relative(i64::from(mode))?;
    let resources = u32::from_be_bytes(read(&mut input)?);
    let end = input.stream_position()? + u64::from(resources);
    if let Some(info) = display.as_deref_mut().filter(|i| i.read_profile) {
        info.profile = embedded_profile(&mut input, end).unwrap_or_else(|_| Some(vec![]));
    }
    input.seek(SeekFrom::Start(end))?;
    let layers = layer_length(&mut input, psb)?;
    let start = input.stream_position()?;
    let last = start.checked_add(layers).context("图层长度溢出")?;
    let mut alpha = false;
    if channels > colors && layers >= if psb { 10 } else { 6 } {
        let length = layer_length(&mut input, psb)?;
        // 负层数意味着首个附加通道存全图透明度。正层数后的通道可能只是蒙版或专色。
        alpha = length >= 2 && i16::from_be_bytes(read(&mut input)?) < 0;
    }
    ensure!(last <= i64::MAX as u64, "PSD / PSB 图层越界");
    input.seek(SeekFrom::Start(last))?;
    let compression = u16::from_be_bytes(read(&mut input).context(super::Failure(
        super::DecodeKind::MissingComposite,
        "缺少合成图，请开启最大兼容性后重新保存",
    ))?);
    ensure!(
        compression <= 1,
        super::Failure(
            super::DecodeKind::Unsupported,
            "仅支持未压缩或 RLE 压缩的 PSD / PSB 合成图"
        )
    );
    let width = w as usize;
    let height = h as usize;
    let planes = colors + usize::from(alpha);
    let stride = width * bytes;
    let mut offsets = Vec::with_capacity(planes * height + 1);
    offsets.push(0u64);
    if compression == 1 {
        for i in 0..planes * height {
            if i % 4096 == 0 {
                ensure!(active(), "已切换图片");
            }
            let size = if psb {
                u32::from_be_bytes(read(&mut input)?) as u64
            } else {
                u16::from_be_bytes(read(&mut input)?) as u64
            };
            // 单行损坏不能撑爆读取缓冲区；允许字面量细分、尾部空操作与对齐。
            ensure!(
                size > 0 && size <= (stride * 2 + 1024) as u64,
                "PackBits 行长度无效"
            );
            offsets.push(offsets.last().unwrap() + size);
        }
        input.seek_relative(((channels - planes) * height * if psb { 4 } else { 2 }) as i64)?;
    } else {
        offsets.extend((1..=planes * height).map(|n| n as u64 * stride as u64));
    }
    let origin = input.stream_position()?;
    // 在分配画布前验证实际文件长度；跳过未使用的额外通道。
    ensure!(
        input.seek(SeekFrom::End(0))? >= origin + offsets.last().unwrap(),
        super::Failure(
            super::DecodeKind::MissingComposite,
            "PSD / PSB 合成图数据不完整"
        )
    );
    let row_size = width * 4;
    // 每次只读本条带所需的各色平面；同一份合成规则同时供普通文件和超大画布使用。
    let rows = ((8 << 20) / (stride * planes)).max(1);
    let mut blocks = vec![Vec::new(); planes];
    let mut decode = |top: u32, out: &mut RgbaImage| -> Result<()> {
        for (band, dst) in out.as_mut().chunks_mut(row_size * rows).enumerate() {
            ensure!(active(), "已切换图片");
            let first = top as usize + band * rows;
            let end = first + dst.len() / row_size;
            for (ch, block) in blocks.iter_mut().enumerate() {
                ensure!(active(), "已切换图片");
                let base = ch * height;
                let begin = offsets[base + first];
                let len = offsets[base + end] - begin;
                // 极窄图的异常行表也不能导致单个条带一次分配数百 MiB。
                ensure!(len <= 32 << 20, "PSD / PSB 行数据异常");
                block.resize(len as usize, 0);
                input.seek(SeekFrom::Start(origin + begin))?;
                input
                    .read_exact(block)
                    .context(super::DecodeStage::Pixels)?;
            }
            // active 允许捕获非 Sync 的调用者状态，因此在进入并行行组前检查，
            // 不把它跨线程传给 Rayon。每组最多约 8 MiB 平面数据。
            ensure!(active(), "已切换图片");
            dst.par_chunks_mut(row_size).enumerate().try_for_each_init(
                || vec![0u8; stride * planes],
                |row, (line, rgba)| -> Result<()> {
                    for (channel, buf) in row.chunks_exact_mut(stride).enumerate() {
                        let base = channel * height + first;
                        let i = base + line;
                        let range = |n: usize| (offsets[n] - offsets[base]) as usize;
                        let src = &blocks[channel][range(i)..range(i + 1)];
                        if compression == 0 {
                            buf.copy_from_slice(src);
                        } else {
                            unpack(src, buf).context(super::DecodeStage::Pixels)?;
                        }
                    }
                    for (x, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        // 16 位样本为大端，显示管线是 RGBA8，保留高八位。
                        let i = x * bytes;
                        let mut rgb = if colors == 3 {
                            [row[i], row[stride + i], row[2 * stride + i]]
                        } else {
                            [row[i]; 3]
                        };
                        let a = if alpha { row[colors * stride + i] } else { 255 };
                        // Photoshop 的兼容合成图半透明处已叠白底。还原直通色，
                        // 否则缩放、导出或放在暗色画布上时会出现一圈白边。
                        if a > 0 && a < 255 {
                            let opacity = u32::from(a);
                            rgb = rgb.map(|c| {
                                let premultiplied = u32::from(c.saturating_sub(255 - a));
                                ((premultiplied * 255 + opacity / 2) / opacity) as u8
                            });
                        }
                        pixel.copy_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    };
    if tiled {
        return super::Pyramid::build(display.unwrap(), (w, h), orientation, active, decode);
    }
    ensure!(active(), "已切换图片");
    let mut out = RgbaImage::new(w, h);
    decode(0, &mut out)?;
    Ok(out)
}

/// PackBits 每行独立解码。严格检查源、目标两端长度，异常不能越过下一行，
/// 也不能让上一次复用的工作缓冲残留在输出中。
fn unpack(mut src: &[u8], mut dst: &mut [u8]) -> Result<()> {
    const INVALID: &str = "PSD / PSB 的 RLE 行数据损坏";
    while let Some((&tag, rest)) = src.split_first() {
        src = rest;
        match tag {
            0..=127 => {
                let count = usize::from(tag) + 1;
                let (bytes, next) = src.split_at_checked(count).context(INVALID)?;
                let (pixels, tail) = dst.split_at_mut_checked(count).context(INVALID)?;
                pixels.copy_from_slice(bytes);
                src = next;
                dst = tail;
            }
            128 => {} // PackBits 空操作。
            _ => {
                let count = 257 - usize::from(tag);
                let (&value, next) = src.split_first().context(INVALID)?;
                let (pixels, tail) = dst.split_at_mut_checked(count).context(INVALID)?;
                pixels.fill(value);
                src = next;
                dst = tail;
            }
        }
    }
    ensure!(dst.is_empty(), INVALID);
    Ok(())
}
