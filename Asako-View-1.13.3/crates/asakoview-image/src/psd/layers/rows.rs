//! 同一图层的平面首尾相接，每个通道拥有独立的有界缓冲游标。
//! Raw/RLE 跳过视口外整行，ZIP 只顺序展开到需要的行；没有整层像素副本。
use super::*;
use crate::psd::unpack;
use flate2::bufread::ZlibDecoder;
use std::io::{self, BufReader};

struct Window<'a> {
    file: &'a File,
    pos: u64,
    end: u64,
    active: &'a dyn Fn() -> bool,
}
impl Read for Window<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !(self.active)() {
            return Err(io::Error::other("已切换图片"));
        }
        let n = (self.end - self.pos).min(buf.len() as u64) as usize;
        if n == 0 {
            return Ok(0);
        }
        // 读文件只在发起任务的线程进行。不同通道共享句柄，每次补充缓冲前定位；
        // Rayon 只接收已填好的条带，不持有文件游标或非 Sync 的 active。
        self.file.seek(SeekFrom::Start(self.pos))?;
        let n = self.file.read(&mut buf[..n])?;
        self.pos += n as u64;
        Ok(n)
    }
}

type Input<'a> = BufReader<Window<'a>>;
enum Coding<'a> {
    Plain(Input<'a>),
    PackBits {
        table: Input<'a>,
        data: Input<'a>,
        psb: bool,
    },
    Zip {
        data: ZlibDecoder<Input<'a>>,
        predict: bool,
    },
}

pub(super) struct Plane<'a> {
    coding: Coding<'a>,
    stride: usize,
    bytes: usize,
    row: usize,
    height: usize,
    active: &'a dyn Fn() -> bool,
}

/// 行暂存区由各通道轮流使用。按实际需要增长，容量受最大边长和位深限制。
#[derive(Default)]
pub(super) struct Scratch {
    raw: Vec<u8>,
    packed: Vec<u8>,
}
impl<'a> Plane<'a> {
    pub(super) fn open(
        file: &'a File,
        tree: &PsdLayerTree,
        ch: Channel,
        rect: Bounds,
        active: &'a dyn Fn() -> bool,
    ) -> Result<Self> {
        let width = i64::from(rect.3) - i64::from(rect.1);
        let height = i64::from(rect.2) - i64::from(rect.0);
        ensure!(
            (1..=300_000).contains(&width) && (1..=300_000).contains(&height),
            "图层通道尺寸无效或超限"
        );
        let height = height as usize;
        let bytes = (tree.bit_depth / 8) as usize;
        let stride = width as usize * bytes;
        let last = ch.offset + ch.len; // 已由元数据索引验证
        let window = |pos, end| Window {
            file,
            pos,
            end,
            active,
        };
        let mut header = window(ch.offset, last);
        let method = u16::from_be_bytes(read(&mut header)?);
        let pos = header.pos;
        let buf = |at| BufReader::with_capacity(64 << 10, window(at, last));
        let coding = match method {
            0 => {
                end(pos, stride as u64 * height as u64, last)?;
                Coding::Plain(buf(pos))
            }
            1 => {
                let first = end(pos, height as u64 * if tree.psb { 4 } else { 2 }, last)?;
                Coding::PackBits {
                    table: BufReader::new(window(pos, first)),
                    data: buf(first),
                    psb: tree.psb,
                }
            }
            2 | 3 => Coding::Zip {
                data: ZlibDecoder::new(buf(pos)),
                predict: method == 3,
            },
            _ => anyhow::bail!("不支持的 PSD 图层压缩方式：{method}"),
        };
        Ok(Self {
            coding,
            stride,
            bytes,
            row: 0,
            height,
            active,
        })
    }

    /// 只允许顺序前进。对负坐标图层，第一行请求可能不是通道的第 0 行。
    pub(super) fn samples<'s>(
        &mut self,
        target: usize,
        scratch: &'s mut Scratch,
    ) -> Result<&'s [u8]> {
        ensure!(self.row <= target && target < self.height, "图层行索引越界");
        let Scratch { raw, packed } = scratch;
        raw.resize(self.stride, 0);
        match &mut self.coding {
            Coding::Plain(data) => {
                if target != self.row {
                    advance(data, (target - self.row) as u64 * self.stride as u64)?
                }
                data.read_exact(raw)?;
            }
            Coding::PackBits { table, data, psb } => {
                let mut skip = 0;
                for row in self.row..=target {
                    let len = if *psb {
                        u32be(table)? as usize
                    } else {
                        u16::from_be_bytes(read(table)?) as usize
                    };
                    ensure!(
                        len > 0 && len <= 2 * self.stride + 1024,
                        "图层 PackBits 行长度无效"
                    );
                    if row != target {
                        skip += len as u64;
                        continue;
                    }
                    if skip > 0 {
                        advance(data, skip)?
                    }
                    packed.resize(len, 0);
                    data.read_exact(packed)?;
                    unpack(packed, raw)?;
                }
            }
            Coding::Zip { data, predict } => {
                for row in self.row..=target {
                    if row % 64 == 0 {
                        ensure!((self.active)(), "已切换图片")
                    }
                    data.read_exact(raw).context("PSD 图层 ZIP 数据不完整")?;
                }
                if target + 1 == self.height {
                    ensure!(data.read(&mut [0])? == 0, "PSD 图层 ZIP 输出长度超限");
                }
                if *predict {
                    // 8 位按字节差分；16 位是大端样本之间的模 65536 差分，
                    // 低字节向高字节的进位不能丢，且每一行必须重新从零开始。
                    if self.bytes == 1 {
                        let mut prev = 0u8;
                        for byte in raw.iter_mut() {
                            prev = prev.wrapping_add(*byte);
                            *byte = prev
                        }
                    } else {
                        let mut prev = 0u16;
                        for word in raw.as_chunks_mut::<2>().0 {
                            prev = prev.wrapping_add(u16::from_be_bytes(*word));
                            *word = prev.to_be_bytes();
                        }
                    }
                }
            }
        }
        self.row = target + 1;
        Ok(raw)
    }
}

fn advance(data: &mut Input<'_>, n: u64) -> Result<()> {
    // 只在首次定位裁剪起点时调用，后续行连续。计入可能已预读但未消费的字节。
    let pos = data.get_ref().pos - data.buffer().len() as u64;
    let next = end(pos, n, data.get_ref().end)?;
    let remaining = data.buffer().len();
    io::BufRead::consume(data, remaining);
    data.get_mut().pos = next;
    Ok(())
}
