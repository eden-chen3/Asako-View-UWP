//! 只读容器的帧头，跳过压缩像素。不必等整轮播放结束或把动画解压两次，
//! 就能拿到准确的总帧数和时间轴。实际画面（含帧间依赖）始终由 image 解码。
use super::*;

pub struct Timeline {
    // 第 i 帧的结束时间，单位微秒；最后一项同时是整个循环的时长。
    ends: Vec<u64>,
}

impl Timeline {
    pub fn count(&self) -> usize {
        self.ends.len()
    }
    pub fn total(&self) -> Duration {
        Duration::from_micros(*self.ends.last().unwrap())
    }
    pub fn start(&self, index: usize) -> Duration {
        Duration::from_micros(if index == 0 { 0 } else { self.ends[index - 1] })
    }
    pub fn delay(&self, index: usize) -> Duration {
        self.start(index + 1) - self.start(index)
    }
    /// 恰好落在帧交界时算作下一帧；拖到最右端显示末帧，而不是跳到开头。
    pub fn frame_at(&self, time: Duration) -> usize {
        self.ends
            .partition_point(|end| u128::from(*end) <= time.as_micros())
            .min(self.count() - 1)
    }
    fn push(&mut self, us: u64) -> Result<()> {
        // 防止畸形文件用大量空帧放大内存。零延迟沿用播放端的 10 ms 下限。
        ensure!(self.count() < 1_000_000, "动画帧数超过 100 万");
        self.ends
            .push(self.ends.last().copied().unwrap_or_default() + us.max(10_000));
        Ok(())
    }
}

pub fn timeline(path: &Path, active: impl Fn() -> bool) -> Result<Option<Timeline>> {
    let file = open(path)?;
    ensure!(file.metadata()?.len() <= MAX_BYTES, "动图文件超过 512 MiB");
    let source = Source {
        file,
        active: &active,
    };
    timeline_from_reader(BufReader::with_capacity(64 << 10, source))
}

/// 网络缓存可借用 Cursor<&[u8]> 读取帧头，无需复制压缩数据。
pub fn timeline_from_reader(mut input: impl BufRead + Seek) -> Result<Option<Timeline>> {
    let mut table = Timeline { ends: Vec::new() };
    match image::guess_format(input.fill_buf()?).ok() {
        Some(ImageFormat::Gif) => gif(&mut input, &mut table)?,
        Some(ImageFormat::Png) => png(&mut input, &mut table)?,
        Some(ImageFormat::WebP) => webp(&mut input, &mut table)?,
        _ => {}
    }
    Ok((table.count() > 1).then_some(table))
}

fn read<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut buf = [0; N];
    input.read_exact(&mut buf)?;
    Ok(buf)
}

/// GIF 的 LZW 图像、注释和应用扩展都是多段 0–255 字节子块，不能靠搜索
/// 0x2C 来计帧：压缩数据和调色板中也可能有这个字节。
fn gif(input: &mut (impl Read + Seek), table: &mut Timeline) -> Result<()> {
    fn palette(input: &mut impl Seek, flags: u8) -> io::Result<()> {
        if flags & 0x80 != 0 {
            input.seek_relative(6 << (flags & 7))?;
        }
        Ok(())
    }
    let screen = read::<13>(input)?;
    palette(input, screen[10])?;
    let mut delay = 0;
    loop {
        let marker = match read::<1>(input) {
            Ok([b]) => b,
            // 网络上大量 GIF 缺少末尾 0x3b 结束字节但前面帧完整；已解析多帧时视为正常结束。
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && table.count() > 1 => {
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        match marker {
            0x3b => return Ok(()),
            0x21 => {
                if read::<1>(input)?[0] == 0xf9 {
                    let [size, _, lo, hi, _, end] = read(input)?;
                    ensure!(size == 4 && end == 0, "GIF 控制块损坏");
                    delay = u64::from(u16::from_le_bytes([lo, hi])) * 10_000;
                    continue;
                }
            }
            0x2c => {
                let flags = read::<9>(input)?[8];
                palette(input, flags)?;
                input.seek_relative(1)?; // LZW 最小码长
                table.push(delay)?;
                delay = 0;
            }
            0 => continue, // 兼容填充字节
            _ => anyhow::bail!("GIF 块标记损坏"),
        }
        while let n @ 1..=255 = read::<1>(input)?[0] {
            input.seek_relative(i64::from(n))?;
        }
    }
}

fn png(input: &mut (impl Read + Seek), table: &mut Timeline) -> Result<()> {
    input.seek_relative(8)?;
    let mut animated = false;
    loop {
        let n = i64::from(u32::from_be_bytes(read(input)?));
        let kind = read::<4>(input)?;
        match &kind {
            b"acTL" => animated = true,
            b"IDAT" if !animated => break, // 普通 PNG，不扫描压缩图像
            b"IEND" => break,
            b"fcTL" if animated => {
                ensure!(n == 26, "APNG 帧控制块损坏");
                // 普通 PNG 封面可能不是动画的第一帧；只数有 fcTL 的帧。
                input.seek_relative(20)?;
                let num = u64::from(u16::from_be_bytes(read(input)?));
                let den = u64::from(u16::from_be_bytes(read(input)?));
                table.push(num * 1_000_000 / if den == 0 { 100 } else { den })?;
                input.seek_relative(6)?; // dispose、blend 和 CRC
                continue;
            }
            _ => {}
        }
        input.seek_relative(n + 4)?;
    }
    Ok(())
}

fn webp(input: &mut (impl Read + Seek), table: &mut Timeline) -> Result<()> {
    input.seek_relative(4)?;
    let mut remaining = i64::from(u32::from_le_bytes(read(input)?)) - 4;
    input.seek_relative(4)?;
    while remaining >= 8 {
        let kind = read::<4>(input)?;
        let n = i64::from(u32::from_le_bytes(read(input)?));
        let padded = n + n % 2;
        ensure!(padded + 8 <= remaining, "WebP 块超出 RIFF 范围");
        remaining -= padded + 8;
        match &kind {
            b"VP8 " | b"VP8L" => break,
            b"ANMF" => {
                ensure!(n >= 16, "WebP 动画帧头损坏");
                input.seek_relative(12)?;
                let [lo, mid, hi] = read(input)?;
                table.push(u64::from(u32::from_le_bytes([lo, mid, hi, 0])) * 1000)?;
                input.seek_relative(padded - 15)?;
            }
            _ => input.seek_relative(padded)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn apng_skips_poster_and_obeys_fractional_delays() -> Result<()> {
        let mut chunks = vec![0; 8];
        let mut write = |kind: &[u8], data: &[u8]| {
            chunks.extend((data.len() as u32).to_be_bytes());
            chunks.extend(kind);
            chunks.extend(data);
            chunks.extend([0; 4]);
        };
        write(b"acTL", &[0; 8]);
        write(b"IDAT", &[0; 10]);
        for (num, den) in [(3u16, 0u16), (1, 8)] {
            let mut data = [0; 26];
            data[20..22].copy_from_slice(&num.to_be_bytes());
            data[22..24].copy_from_slice(&den.to_be_bytes());
            write(b"fcTL", &data);
            write(b"fdAT", &[1, 2, 3]);
        }
        write(b"IEND", &[]);
        let mut table = Timeline { ends: vec![] };
        png(&mut Cursor::new(chunks), &mut table)?;
        assert_eq!(table.ends, [30_000, 155_000]);
        Ok(())
    }

    #[test]
    fn webp_skips_odd_chunks_and_uses_all_three_delay_bytes() -> Result<()> {
        let mut bytes = b"RIFF\0\0\0\0WEBP".to_vec();
        bytes.extend(b"EXIF\x01\0\0\0x\0");
        for ms in [0u32, 100_001] {
            bytes.extend(b"ANMF\x10\0\0\0");
            bytes.extend([0; 12]);
            bytes.extend(ms.to_le_bytes());
        }
        let size = (bytes.len() as u32 - 8).to_le_bytes();
        bytes[4..8].copy_from_slice(&size);
        let mut table = Timeline { ends: vec![] };
        webp(&mut Cursor::new(bytes), &mut table)?;
        assert_eq!(table.ends, [10_000, 100_011_000]);
        Ok(())
    }
}
