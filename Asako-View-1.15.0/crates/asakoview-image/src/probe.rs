//! 一个有界的签名入口。这里不创建解码器，尤其不能为辨认 JPEG 让解码器
//! 先吞掉整份压缩流。猜不出尺寸或颜色时留空，实际解码后再以解码器为准。
use super::*;

pub(super) const PREFIX: usize = 64 << 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedFormat {
    Unknown,
    Empty,
    Html,
    Jpeg,
    Png,
    Gif,
    WebP,
    Tiff,
    Bmp,
    Ico,
    Exr,
    Psd,
    Psb,
    Svg,
    Svgz,
    Avif,
    Heic,
    Heif,
    Jp2,
    J2k,
    Jxl,
    /// 系统专用后缀，例如没有独立魔数的相机 RAW。
    System,
    Other(ImageFormat),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    Unknown,
    Extension,
    Signature,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderSource {
    Builtin,
    Heifer,
    JxlOxide,
    Wic,
    Photoshop,
    Svg,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageProbe {
    pub format: DetectedFormat,
    pub confidence: Confidence,
    pub extension: Option<String>,
    pub decoder: DecoderSource,
    /// 未应用 EXIF 的尺寸。HEIF 的容器裁剪和转向由解码器处理，记录的是显示尺寸。
    pub dimensions: Option<(u32, u32)>,
    pub color_type: Option<String>,
    /// 表示值得再查时间轴，不承诺一定有第二帧。长 PNG 元数据遮住
    /// acTL 时也返回 true，避免把动图当成可覆盖写入的静态图。
    pub may_animate: bool,
}

impl ImageProbe {
    pub(super) fn new(path: &Path) -> Self {
        Self {
            format: DetectedFormat::Unknown,
            confidence: Confidence::Unknown,
            extension: path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase),
            decoder: DecoderSource::Unknown,
            dimensions: None,
            color_type: None,
            may_animate: false,
        }
    }

    pub(super) fn inspect(&mut self, head: &[u8]) {
        use DetectedFormat::*;
        let ext = self.extension.as_deref().unwrap_or("");
        let (mut format, mut animated) = signature(head);
        self.confidence = Confidence::Signature;
        let system_ext = asakoview_core::DocumentKind::SYSTEM_IMAGES.contains(&ext);
        // 相机 RAW 常使用 TIFF 外壳。保留实际容器，用系统解码器取原图而非内嵌缩略图。
        let camera = system_ext && !matches!(ext, "jp2" | "j2k" | "jxr" | "wdp" | "hdp");
        // 明确是其他 BMFF（视频、损坏的 ftyp）时，后缀不能把它改判为图片。
        // CR3 等以 BMFF 封装的相机文件依然保留原有的系统解码入口。
        if format == Unknown && head.get(4..8) == Some(b"ftyp") && !camera {
            self.confidence = Confidence::Unknown;
        } else if format == Unknown {
            self.confidence = Confidence::Extension;
            format = match ext {
                "svg" => Svg,
                "svgz" => Svgz,
                "heic" => Heic,
                "heif" | "hif" => Heif,
                "avif" => Avif,
                "jxl" => Jxl,
                _ if system_ext => System,
                _ => ImageFormat::from_extension(ext)
                    .map(builtin)
                    .unwrap_or(Unknown),
            };
            if format == Unknown {
                self.confidence = Confidence::Unknown;
            }
        }
        self.decoder = match format {
            Empty | Html | Unknown => DecoderSource::Unknown,
            Svg | Svgz => DecoderSource::Svg,
            Psd | Psb => DecoderSource::Photoshop,
            Avif | Heif | Heic => DecoderSource::Heifer,
            Jxl => DecoderSource::JxlOxide,
            Jp2 | J2k | System => DecoderSource::Wic,
            Tiff if camera => DecoderSource::Wic,
            _ => DecoderSource::Builtin,
        };
        self.format = format;
        if self.confidence == Confidence::Signature {
            self.dimensions = dimensions(format, head);
            self.color_type = color(format, head);
            animated |= match format {
                Gif => true,
                Png => png_animation(head),
                WebP => {
                    head.get(12..16) == Some(b"VP8X") && head.get(20).is_some_and(|v| v & 2 != 0)
                }
                _ => false,
            };
        }
        self.may_animate = animated;
    }
}

fn builtin(f: ImageFormat) -> DetectedFormat {
    use DetectedFormat::*;
    match f {
        ImageFormat::Gif => Gif,
        ImageFormat::Png => Png,
        ImageFormat::WebP => WebP,
        ImageFormat::Jpeg => Jpeg,
        ImageFormat::Bmp => Bmp,
        ImageFormat::Tiff => Tiff,
        ImageFormat::Ico => Ico,
        ImageFormat::OpenExr => Exr,
        ImageFormat::Avif => Avif,
        other => Other(other),
    }
}

/// 不把扩展名当实锤。网页和空文件也返回探测结果，方便信息面板独立显示；
/// 只有打不开或不能读取才返回带 DecodeIssue 的错误。
pub fn probe_file(path: &Path) -> Result<ImageProbe> {
    let mut p = ImageProbe::new(path);
    let file =
        File::open(path).map_err(|e| diagnosis::annotate(e.into(), &p, DecodeStage::Open))?;
    let mut input = BufReader::with_capacity(PREFIX, file);
    let head = input
        .fill_buf()
        .map_err(|e| diagnosis::annotate(e.into(), &p, DecodeStage::Probe))?;
    p.inspect(head);
    Ok(p)
}

pub fn is_picture_header(head: &[u8]) -> bool {
    use DetectedFormat::*;
    !matches!(signature(head).0, Unknown | Empty | Html)
}

fn signature(head: &[u8]) -> (DetectedFormat, bool) {
    use DetectedFormat::*;
    let h = &head[..head.len().min(PREFIX)];
    if h.get(4..8) == Some(b"ftyp") {
        // 不再交给仅比对固定偏移的 magic 表，否则非法 box 会被二次认成 AVIF。
        return bmff(h).unwrap_or((Unknown, false));
    }
    let format = if h.is_empty() {
        Empty
    } else if h.starts_with(b"8BPS") {
        if h.get(4..6) == Some(&[0, 2]) {
            Psb
        } else {
            Psd
        }
    } else if h.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n") {
        Jp2
    } else if h.starts_with(b"\xff\x4f\xff\x51") {
        J2k
    } else if h.starts_with(b"\xff\x0a") || h.starts_with(b"\0\0\0\x0cJXL ") {
        Jxl
    } else if h.starts_with(&[0x1f, 0x8b]) {
        // 同时限制压缩输入和试解压输出。头部不完整时可使用已读前缀，
        // 真正解析仍走 svg::parse 的完整校验、禁脚本和解压上限。
        let mut xml = Vec::new();
        let _ = flate2::read::GzDecoder::new(h)
            .take(PREFIX as u64)
            .read_to_end(&mut xml);
        match markup(&xml) {
            Svg => Svgz,
            Html => Html,
            _ => Unknown,
        }
    } else {
        match image::guess_format(h) {
            Ok(ImageFormat::Bmp) if h.get(6..10) != Some(&[0, 0, 0, 0]) => Unknown,
            Ok(ImageFormat::Pnm) if !h.get(2).is_some_and(u8::is_ascii_whitespace) => Unknown,
            Ok(ImageFormat::Avif) => Unknown,
            Ok(f) => builtin(f),
            Err(_) => markup(h),
        }
    };
    (format, false)
}

/// 正常及扩展长度的 ftyp。跳过 minor_version，绝不在后面的 mdat 视频帧里搜品牌。
/// mif1 是通用 HEIF 品牌；同一个盒里的具体编码（常位于兼容列表）优先。
fn bmff(h: &[u8]) -> Option<(DetectedFormat, bool)> {
    use DetectedFormat::*;
    let (start, end) = match u32::from_be_bytes(h.get(..4)?.try_into().ok()?) {
        0 => return None,
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(h.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        n => (8, n as usize),
    };
    let payload = h.get(start..end)?;
    let (words, tail) = payload.as_chunks::<4>();
    if words.len() < 2 || !tail.is_empty() {
        return None;
    }
    let mut format = Unknown;
    let mut sequence = false;
    for brand in std::iter::once(&words[0]).chain(&words[2..]) {
        sequence |= matches!(brand, b"avis" | b"msf1" | b"hevc" | b"hevx");
        match brand {
            b"avif" | b"avis" => format = Avif,
            b"heic" | b"heix" | b"hevc" | b"hevx" if format != Avif => format = Heic,
            b"mif1" | b"msf1" | b"heif" if format == Unknown => format = Heif,
            _ => {}
        }
    }
    (format != Unknown).then_some((format, sequence))
}

/// 跳过 XML 声明、注释和常见的外部 DOCTYPE，不解析实体或访问 URL。
/// 根元素必须完整匹配；HTML 里的图标和注释里的 <svg> 不算。
fn markup(h: &[u8]) -> DetectedFormat {
    use DetectedFormat::*;
    let mut s = h
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(h)
        .trim_ascii_start();
    while s.starts_with(b"<") {
        let ending: &[u8] = if s.starts_with(b"<!--") {
            b"-->"
        } else if s.starts_with(b"<?") {
            b"?>"
        } else if s
            .get(..9)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"<!doctype"))
        {
            if s[9..]
                .trim_ascii_start()
                .get(..4)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"html"))
            {
                return Html;
            }
            b">"
        } else {
            let Some(end) = s
                .iter()
                .position(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'))
            else {
                break;
            };
            let tag = &s[1..end];
            if tag == b"svg" {
                return Svg;
            }
            if [
                "html", "head", "body", "title", "meta", "form", "script", "h1",
            ]
            .iter()
            .any(|name| tag.eq_ignore_ascii_case(name.as_bytes()))
            {
                return Html;
            }
            break;
        };
        let Some(pos) = s.windows(ending.len()).position(|p| p == ending) else {
            break;
        };
        s = s[pos + ending.len()..].trim_ascii_start();
    }
    Unknown
}

fn png_animation(h: &[u8]) -> bool {
    let mut pos = 8usize;
    while let Some(chunk) = h.get(pos..).and_then(|tail| tail.get(..8)) {
        match &chunk[4..] {
            b"acTL" => return true,
            b"IDAT" | b"IEND" => return false,
            _ => {
                pos = pos
                    .saturating_add(12)
                    .saturating_add(u32::from_be_bytes(chunk[..4].try_into().unwrap()) as usize)
            }
        }
    }
    h.len() == PREFIX
}

fn dimensions(f: DetectedFormat, h: &[u8]) -> Option<(u32, u32)> {
    use DetectedFormat::*;
    let be32 = |i: usize| Some(u32::from_be_bytes(h.get(i..i + 4)?.try_into().ok()?));
    let le16 = |i: usize| Some(u16::from_le_bytes(h.get(i..i + 2)?.try_into().ok()?) as u32);
    let le24 = |i: usize| Some(le16(i)? + (u32::from(*h.get(i + 2)?) << 16));
    match f {
        Psd | Psb => Some((be32(18)?, be32(14)?)),
        Png => Some((be32(16)?, be32(20)?)),
        Gif => Some((le16(6)?, le16(8)?)),
        WebP => match h.get(12..16)? {
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => Some(((le16(21)? & 0x3fff) + 1, ((le24(22)? >> 6) & 0x3fff) + 1)),
            _ => None,
        },
        Jpeg => {
            let mut rest = h.get(2..)?;
            while rest.first() == Some(&0xff) {
                rest = &rest[1..];
                let (&tag, data) = rest.split_first()?;
                match tag {
                    0xff => continue,
                    0xda | 0xd9 => break,
                    0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                        let [_, _, _, a, b, c, d, ..] = data else {
                            return None;
                        };
                        return Some((
                            u16::from_be_bytes([*c, *d]).into(),
                            u16::from_be_bytes([*a, *b]).into(),
                        ));
                    }
                    _ => {
                        rest = data
                            .get(u16::from_be_bytes(data.get(..2)?.try_into().ok()?) as usize..)?
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn color(f: DetectedFormat, h: &[u8]) -> Option<String> {
    use DetectedFormat::*;
    let (name, bits) = match f {
        Psd | Psb => (
            match h.get(24..26)? {
                [0, 1] => "Gray",
                [0, 3] => "RGB",
                [0, 4] => "CMYK",
                _ => return None,
            },
            h.get(23)?,
        ),
        Png => (
            match h.get(25)? {
                0 => "Gray",
                2 => "RGB",
                3 => "Indexed",
                4 => "GrayA",
                6 => "RGBA",
                _ => return None,
            },
            h.get(24)?,
        ),
        _ => return None,
    };
    Some(format!("{name}{bits}"))
}
