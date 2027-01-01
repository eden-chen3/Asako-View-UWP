//! 大图浏览：解码一次，按原始行顺序建立可随机读取的无损像素块。
//! 不依赖编解码器支持随机定位；滚轮和拖动都不再从文件头重解 JPEG / PNG。
//! 只有当前条带及整图概览必须是连续位图。原尺寸与中间层的块超过驻留预算后
//! 溢写到匿名临时文件，随最后一个读者释放；不在用户的图片目录建立缓存。
use super::{DisplayPlan, DisplaySource, mip, orient};
use anyhow::{Context, Result, ensure};
use image::{DynamicImage, RgbaImage, metadata::Orientation};
use rayon::prelude::*;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    sync::{Arc, Mutex},
};

const BLOCK: u32 = 256;
const OVERVIEW: u64 = 20_000_000;

enum Chunk {
    Ram(Box<[u8]>),
    Disk(u64, usize),
}

#[derive(Default)]
struct Store {
    file: Option<Mutex<File>>,
    used: usize,
    end: u64,
}

impl Store {
    fn insert(&mut self, bytes: Vec<u8>, budget: usize) -> Result<Chunk> {
        if self.used + bytes.len() <= budget {
            self.used += bytes.len();
            return Ok(Chunk::Ram(bytes.into_boxed_slice()));
        }
        if self.file.is_none() {
            self.file = Some(Mutex::new(
                tempfile::tempfile().context("无法创建大图临时缓存")?,
            ));
        }
        let file = self
            .file
            .as_mut()
            .unwrap()
            .get_mut()
            .unwrap_or_else(|e| e.into_inner());
        file.write_all(&bytes)
            .context("大图临时缓存写入失败，请检查剩余磁盘空间")?;
        let pos = self.end;
        self.end += bytes.len() as u64;
        Ok(Chunk::Disk(pos, bytes.len()))
    }
    fn read(
        &self,
        chunk: &Chunk,
        input: &mut Vec<u8>,
        output: &mut [u8],
        active: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let bytes = match chunk {
            Chunk::Ram(v) => &v[..],
            Chunk::Disk(offset, len) => {
                // 锁只保护文件游标，解压和色彩变换可并行。
                input.resize(*len, 0);
                let mut file = self
                    .file
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                // 排队等待游标期间可能已经换页，拿到锁也不要再发起过时的磁盘读取。
                if !active() {
                    return Ok(false);
                }
                file.seek(SeekFrom::Start(*offset))?;
                file.read_exact(input)?;
                input.as_slice()
            }
        };
        if !active() {
            return Ok(false);
        }
        ensure!(
            lz4_flex::block::decompress_into(bytes, output)? == output.len(),
            "大图缓存长度不符"
        );
        Ok(true)
    }
}

/// WebP、QOI、TGA 等没有通用的 WIC 分段读取支持。内置解码器需要连续
/// 输出区，使用可失败的匿名映射，不同时分配原格式和 RGBA 两张完整画布。
/// 此上限只针对必须一次输出所有样本的编解码器，不限制分条带读取的格式。
pub(super) fn contiguous(
    decoder: impl image::ImageDecoder,
    display: &mut DisplaySource,
    orientation: Orientation,
    active: &dyn Fn() -> bool,
) -> Result<RgbaImage> {
    let (w, h) = decoder.dimensions();
    let kind = decoder.color_type();
    let len = decoder.total_bytes();
    ensure!(
        len > 0 && len <= 2u64 << 30,
        super::Failure(
            super::DecodeKind::Limit,
            "此编码需要一次解码超过 2 GiB 的像素，暂不支持"
        )
    );
    ensure!(active(), "已切换图片");
    let mut data =
        memmap2::MmapMut::map_anon(usize::try_from(len)?).context("无法分配连续解码区")?;
    decoder
        .read_image(&mut data)
        .context(super::DecodeStage::Pixels)?;
    let stride = w as usize * kind.bytes_per_pixel() as usize;
    Pyramid::build(display, (w, h), orientation, active, |top, strip| {
        ensure!(active(), "已切换图片");
        let h = strip.height();
        let rows = &data[top as usize * stride..][..h as usize * stride];
        // 每 64K 像素检查一次，单条极宽的扫描线也能中途放弃。按像素而非字节
        // 切开，保证 16 位和浮点输入的通道对齐，且不用为整条带再分配转换副本。
        let step = 65536 * kind.bytes_per_pixel() as usize;
        for (src, dst) in rows.chunks(step).zip(strip.as_mut().chunks_mut(256 << 10)) {
            ensure!(active(), "已切换图片");
            convert_block(kind, src, dst).context(super::DecodeStage::Convert)?;
        }
        Ok(())
    })
}

/// 已有一份受预算约束的连续 RGBA8 时，按行借用同一份源，不重解压缩流。
pub(super) fn rgba_strips(
    display: &mut DisplaySource,
    pixels: &RgbaImage,
    active: &dyn Fn() -> bool,
) -> Result<RgbaImage> {
    let pitch = pixels.width() as usize * 4;
    Pyramid::build(
        display,
        pixels.dimensions(),
        Orientation::NoTransforms,
        active,
        |top, strip| {
            let offset = top as usize * pitch;
            let end = offset + strip.len();
            strip
                .as_mut()
                .copy_from_slice(&pixels.as_raw()[offset..end]);
            Ok(())
        },
    )
}

fn convert_block(kind: image::ColorType, src: &[u8], dst: &mut [u8]) -> Result<()> {
    use image::{ColorType, ImageBuffer, Luma, LumaA, Rgb, Rgba, buffer::ConvertBuffer};
    // 高位深按普通解码器的精度和舍入规则转为 RGBA8。直接截断高八位会让
    // 同一文件在单页（整图）和双页（软分块）切换时部分通道相差一个色阶。
    macro_rules! rgba {
        ($ty:ty) => {{
            let samples = bytemuck::try_cast_slice(src).ok().context("像素行未对齐")?;
            let pixels: RgbaImage =
                ImageBuffer::<$ty, _>::from_raw((dst.len() / 4) as u32, 1, samples)
                    .context("像素行长度不符")?
                    .convert();
            dst.copy_from_slice(pixels.as_raw());
        }};
    }
    // 高频格式直接写入复用的条带，不申请临时画布。
    match kind {
        ColorType::Rgba8 => dst.copy_from_slice(src),
        ColorType::Rgb8 => {
            for (&[r, g, b], out) in src
                .as_chunks::<3>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                *out = [r, g, b, 255];
            }
        }
        ColorType::L8 => {
            for (&g, out) in src.iter().zip(dst.as_chunks_mut::<4>().0) {
                *out = [g, g, g, 255];
            }
        }
        ColorType::La8 => {
            for (&[g, a], out) in src
                .as_chunks::<2>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                *out = [g, g, g, a];
            }
        }
        ColorType::Rgba16 => rgba!(Rgba<u16>),
        ColorType::Rgb16 => rgba!(Rgb<u16>),
        ColorType::L16 => rgba!(Luma<u16>),
        ColorType::La16 => rgba!(LumaA<u16>),
        ColorType::Rgb32F => rgba!(Rgb<f32>),
        ColorType::Rgba32F => rgba!(Rgba<f32>),
        _ => anyhow::bail!("暂不支持此像素格式"),
    }
    Ok(())
}

/// 块按行优先连续编号。层数和步长都是 2 的幂，末尾的奇数行列不丢弃。
pub struct Pyramid {
    probe: Option<super::ImageProbe>,
    plan: DisplayPlan,
    width: u32,
    height: u32,
    band: u32,
    orientation: Orientation,
    levels: Vec<Vec<Chunk>>,
    store: Store,
}

type Region = (u32, u32, u32, u32);

/// 输入为已经摆正的矩形，输出为旋转/镜像前的源矩形。只变换整数边界，
/// 不靠浮点反推坐标；这样右下角的残块和 100% 显示也不会偏一行。
fn inverse((w, h): (u32, u32), (x, y, b, d): Region, orientation: Orientation) -> Region {
    use Orientation::*;
    match orientation {
        NoTransforms => (x, y, b, d),
        Rotate90 => (y, h - x - b, d, b),
        Rotate180 => (w - x - b, h - y - d, b, d),
        Rotate270 => (w - y - d, x, d, b),
        FlipHorizontal => (w - x - b, y, b, d),
        FlipVertical => (x, h - y - d, b, d),
        Rotate90FlipH => (y, x, d, b),
        Rotate270FlipH => (w - y - d, h - x - b, d, b),
    }
}

fn dimensions(w: u32, h: u32, o: Orientation) -> (u32, u32) {
    if matches!(
        o,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    ) {
        (h, w)
    } else {
        (w, h)
    }
}

/// 将屏幕方向的块（含采样外沿）映回该级原始坐标。内存概览与压缩块
/// 共用同一套边界检查和整数反变换，先检查再做无符号减法。
pub fn source_region(base: (u32, u32), area: Region, view: Orientation) -> Result<Region> {
    let size = dimensions(base.0, base.1, view);
    let (x, y, b, d) = area;
    ensure!(
        b > 0
            && d > 0
            && x < size.0
            && y < size.1
            && b <= size.0 - x
            && d <= size.1 - y
            && u64::from(b) * u64::from(d) <= super::MAX_BYTES / 4,
        "大图区域越界"
    );
    Ok(inverse(base, area, view))
}

impl Pyramid {
    /// 只描述此次分块原因。即使文件版本没变，双页与单页也可能选到不同方案。
    pub fn display_plan(&self) -> DisplayPlan {
        self.plan
    }

    /// 标签缓存只计入常驻的压缩块，不按整幅原图展开后的大小估算。
    pub fn resident_bytes(&self) -> usize {
        self.store.used
    }

    pub fn dimensions(&self) -> (u32, u32) {
        dimensions(self.width, self.height, self.orientation)
    }
    /// 从这一级起，使用已在内存中的概览及更小的整图；更细的每级都有无损块。
    pub fn overview_scale(&self) -> u32 {
        1 << self.levels.len()
    }

    /// 在解码线程内调用。每次读一条连续横带，向下归并到概览；条带高度
    /// 是最大降采样倍数的整数倍，最后一带之外没有独立舍入或重复边缘。
    /// read 必须覆盖整带：下一次调用得到的缓冲可能仍有上一条带的像素。
    pub(super) fn build(
        display: &mut DisplaySource,
        size: (u32, u32),
        orientation: Orientation,
        active: &dyn Fn() -> bool,
        read: impl FnMut(u32, &mut RgbaImage) -> Result<()>,
    ) -> Result<RgbaImage> {
        // SVG、WIC 等专用解码器也走这道门，在分配概览或读取首条带前退出。
        display.require_tiles()?;
        let (w, h) = size;
        ensure!(
            w > 0 && h > 0 && w.max(h) <= 300_000,
            super::Failure(super::DecodeKind::Limit, "大图尺寸无效或超限")
        );
        // 概览不挤占整份额度，给条带、减半层与转向留余量。不能为了小预算
        // 把首张快览也降清：至少容纳 2300²，额外细节照常由无损块提供。
        let max_pixels = display.budget.working_bytes.map_or(OVERVIEW, |n| {
            (n as u64 / 8).clamp(u64::from(mip::PREVIEW_EDGE).pow(2), OVERVIEW)
        });
        let mut scale = 2u32;
        while u64::from(w.div_ceil(scale)) * u64::from(h.div_ceil(scale)) > max_pixels
            || w.max(h).div_ceil(scale) > 16384
        {
            scale *= 2;
        }
        Self::build_at(display, size, orientation, scale, active, read)
    }

    fn build_at(
        display: &mut DisplaySource,
        (w, h): (u32, u32),
        orientation: Orientation,
        scale: u32,
        active: &dyn Fn() -> bool,
        mut read: impl FnMut(u32, &mut RgbaImage) -> Result<()>,
    ) -> Result<RgbaImage> {
        ensure!(active(), "已切换图片");
        let memory = display.budget.pyramid_bytes;
        let band_bytes = display
            .budget
            .working_bytes
            .map_or(32 << 20, |n| (n / 6).min(32 << 20));
        let mut band = BLOCK;
        while band > scale && u64::from(w) * u64::from(band) * 4 > band_bytes as u64 {
            band /= 2;
        }
        let mut data = Self {
            probe: display.probe.clone(),
            plan: display.plan,
            width: w,
            height: h,
            band,
            orientation,
            levels: (0..scale.ilog2()).map(|_| Vec::new()).collect(),
            store: Store::default(),
        };
        let mut overview = RgbaImage::new(w.div_ceil(scale), h.div_ceil(scale));
        let pitch = overview.width() as usize * 4;
        // 绝大多数条带尺寸一致，整张图只申请一组逐级减半的工作缓冲。
        // 最后一带单独缩短，不能用上一带的尾行填充奇数边。
        let mut work: Vec<RgbaImage> = Vec::new();
        for top in (0..h).step_by(band as usize) {
            ensure!(active(), "已切换图片");
            let rows = band.min(h - top);
            if work.is_empty() || rows != band {
                work.clear();
                for level in 0..=data.levels.len() {
                    let step = 1 << level;
                    work.push(RgbaImage::new(w.div_ceil(step), rows.div_ceil(step)));
                }
            }
            read(top, &mut work[0])?;
            for (level, layer) in data.levels.iter_mut().enumerate() {
                ensure!(active(), "已切换图片");
                let (larger, smaller) = work.split_at_mut(level + 1);
                let src = &larger[level];
                // 两个只读任务共享同一条带与既有的 Rayon 线程池，不复制像素。
                let (chunks, ()) = rayon::join(
                    || compress_strip(src),
                    || mip::half_into(src, &mut smaller[0]),
                );
                for bytes in chunks {
                    ensure!(active(), "已切换图片");
                    layer.push(
                        data.store
                            .insert(bytes, memory)
                            .context(super::DecodeStage::Cache)?,
                    );
                }
            }
            let pos = (top / scale) as usize * pitch;
            let row = work[data.levels.len()].as_raw();
            overview.as_mut()[pos..pos + row.len()].copy_from_slice(row);
        }
        drop(work);
        ensure!(active(), "已切换图片");
        display.pyramid = Some(Arc::new(data));
        Ok(orient::apply(
            DynamicImage::ImageRgba8(overview),
            orientation,
        ))
    }

    /// 只解出与请求矩形相交的块，包括调用方需要的插值外沿。
    /// EXIF 先于用户的转向生效，反查时按相反顺序映射。没有额外缩放或编码损失。
    pub fn read_region(&self, scale: u32, area: Region, view: Orientation) -> Result<RgbaImage> {
        self.read_region_while(scale, area, view, || true)?
            .context("大图读取已取消")
    }

    /// 与 read_region 使用同样的护边和方向。取消返回 Ok(None)，不把未完成的区域
    /// 当成坏图交给画布；后续 ICC 转换和上传前也应检查同一个任务令牌。
    pub fn read_region_while(
        &self,
        scale: u32,
        area: Region,
        view: Orientation,
        active: impl Fn() -> bool,
    ) -> Result<Option<RgbaImage>> {
        if !active() {
            return Ok(None);
        }
        ensure!(
            scale.is_power_of_two() && scale < self.overview_scale(),
            "大图倍率无效"
        );
        let (w, h) = (self.width.div_ceil(scale), self.height.div_ceil(scale));
        let base = dimensions(w, h, self.orientation);
        let (x, y, b, d) = inverse((w, h), source_region(base, area, view)?, self.orientation);
        let chunks = &self.levels[scale.ilog2() as usize];
        let rows = self.band / scale;
        let mut out = RgbaImage::new(b, d);
        let mut input = Vec::new();
        let mut buf = vec![0; (BLOCK * rows * 4) as usize];
        for j in y / rows..(y + d).div_ceil(rows) {
            let top = j * rows;
            let height = rows.min(h - top);
            for i in x / BLOCK..(x + b).div_ceil(BLOCK) {
                if !active() {
                    return Ok(None);
                }
                let left = i * BLOCK;
                let width = BLOCK.min(w - left);
                let index = (j * w.div_ceil(BLOCK) + i) as usize;
                if !self
                    .store
                    .read(
                        &chunks[index],
                        &mut input,
                        &mut buf[..(width * height * 4) as usize],
                        &active,
                    )
                    .map_err(|e| match &self.probe {
                        Some(p) => super::diagnosis::annotate(e, p, super::DecodeStage::Cache),
                        None => e.context(super::DecodeStage::Cache),
                    })?
                {
                    return Ok(None);
                }
                let start = left.max(x);
                let n = ((left + width).min(x + b) - start) as usize * 4;
                for sy in top.max(y)..(top + height).min(y + d) {
                    let from = ((sy - top) * width + start - left) as usize * 4;
                    let to = ((sy - y) * b + start - x) as usize * 4;
                    out.as_mut()[to..to + n].copy_from_slice(&buf[from..from + n]);
                }
            }
        }
        if !active() {
            return Ok(None);
        }
        let combined = orient::compose(self.orientation, view);
        let pixels = orient::apply(DynamicImage::ImageRgba8(out), combined);
        Ok(active().then_some(pixels))
    }
}

fn compress_strip(strip: &RgbaImage) -> Vec<Vec<u8>> {
    let (w, h) = strip.dimensions();
    (0..w.div_ceil(BLOCK))
        .into_par_iter()
        .map_init(Vec::new, |raw, i| {
            let x = i * BLOCK;
            let span = BLOCK.min(w - x) as usize * 4;
            raw.clear();
            raw.reserve(span * h as usize);
            for row in strip.as_raw().chunks_exact(w as usize * 4) {
                raw.extend_from_slice(&row[x as usize * 4..][..span]);
            }
            lz4_flex::block::compress(raw)
        })
        .collect()
}

// 小样强制进入多层和落盘路径，逐像素与不切块的参考图比较。
// 覆盖奇数尺寸、末尾残块、跨条带、透明底色及两次正交变换的所有组合。
#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, imageops};
    #[test]
    fn cancelled_strip_does_not_compress_or_publish_a_partial_source() {
        let mut info = DisplaySource::default();
        let current = std::cell::Cell::new(true);
        let mut reads = 0;
        let result = Pyramid::build(
            &mut info,
            (537, 521),
            Orientation::NoTransforms,
            &|| current.get(),
            |_, _| {
                reads += 1;
                current.set(false);
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(reads, 1);
        assert!(info.pyramid.is_none());
    }
    #[test]
    fn compare_regions_with_whole_canvas() -> Result<()> {
        let original = RgbaImage::from_fn(537, 521, |x, y| {
            Rgba([x as u8, y as u8, (x * y) as u8, (x ^ y) as u8])
        });
        let half = mip::half(&original);
        let mut info = DisplaySource::default();
        info.budget.pyramid_bytes = 256 * 256 * 4;
        let overview = Pyramid::build_at(
            &mut info,
            original.dimensions(),
            Orientation::NoTransforms,
            4,
            &|| true,
            |top, strip| {
                let start = top as usize * original.width() as usize * 4;
                let len = strip.as_raw().len();
                strip
                    .as_mut()
                    .copy_from_slice(&original.as_raw()[start..start + len]);
                Ok(())
            },
        )?;
        assert_eq!(overview, mip::half(&half));
        let p = Arc::get_mut(info.pyramid.as_mut().unwrap()).unwrap();
        assert!(p.store.file.is_some() && p.store.used > 0);
        let directions = || (1..=8).map(|i| Orientation::from_exif(i).unwrap());
        for first in directions() {
            p.orientation = first;
            for (s, raw) in [(1, &original), (2, &half)] {
                let base = orient::apply(DynamicImage::ImageRgba8(raw.clone()), first);
                for second in directions() {
                    let expected = orient::apply(DynamicImage::ImageRgba8(base.clone()), second);
                    let (w, h) = expected.dimensions();
                    for (x, y, b, d) in [(240, 231, 19, 28), (w - 11, h - 39, 11, 39), (0, 0, 9, 5)]
                    {
                        let crop = p.read_region(s, (x, y, b, d), second)?;
                        assert_eq!(
                            crop,
                            imageops::crop_imm(&expected, x, y, b, d).to_image(),
                            "{s} {first:?} {second:?}"
                        );
                    }
                }
            }
        }
        for (scale, rect) in [
            (0, (0, 0, 1, 1)),
            (4, (0, 0, 1, 1)),
            (1, (520, 0, u32::MAX, 1)),
        ] {
            assert!(
                p.read_region(scale, rect, Orientation::NoTransforms)
                    .is_err()
            );
        }
        Ok(())
    }
}
