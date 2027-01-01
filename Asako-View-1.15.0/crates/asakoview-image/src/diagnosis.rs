//! 诊断分两路：anyhow 保留底层错误供本机排查；diagnostic 只拼受控字段，
//! 不引用路径、XML、ICC 内容或第三方解码器返回的任意字符串。
use super::*;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeStage {
    Open,
    Probe,
    Header,
    Orientation,
    Pixels,
    Convert,
    Cache,
}

impl fmt::Display for DecodeStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Open => "open",
            Self::Probe => "probe",
            Self::Header => "header",
            Self::Orientation => "orientation",
            Self::Pixels => "pixels",
            Self::Convert => "convert",
            Self::Cache => "cache",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeKind {
    Empty,
    Html,
    Io,
    Unsupported,
    InvalidData,
    Limit,
    MissingCodec,
    BackendFailure,
    UnknownFormat,
    UnsupportedPixelFormat,
    MissingComposite,
    UnsafeSvg,
    Conversion,
    Cache,
}

#[derive(Debug, Clone)]
pub struct DecodeIssue {
    pub probe: ImageProbe,
    pub stage: DecodeStage,
    pub kind: DecodeKind,
    pub os_code: Option<i32>,
    pub hresult: Option<u32>,
    pub message: String,
    /// 只有内置解码失败且 WIC 也失败时才有值；两次失败各保留自己的阶段和来源。
    pub first_attempt: Option<Box<DecodeIssue>>,
}
impl DecodeIssue {
    pub fn missing_extension(&self) -> bool {
        self.kind == DecodeKind::MissingCodec
    }
    pub fn over_limit(&self) -> bool {
        self.kind == DecodeKind::Limit
    }

    pub fn diagnostic(&self) -> String {
        let p = &self.probe;
        let ext = p
            .extension
            .as_deref()
            .filter(|s| s.len() <= 12 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or("-");
        let mut line = format!(
            "stage={} kind={:?} format={:?} confidence={:?} ext={} decoder={:?} size={:?} color={} animation={}",
            self.stage,
            self.kind,
            p.format,
            p.confidence,
            ext,
            p.decoder,
            p.dimensions,
            p.color_type.as_deref().unwrap_or("-"),
            p.may_animate
        );
        if let Some(code) = self.os_code {
            line.push_str(&format!(" OS={code}"))
        }
        if let Some(code) = self.hresult {
            line.push_str(&format!(" HRESULT=0x{code:08X}"))
        }
        if let Some(first) = &self.first_attempt {
            return format!("{} -> {line}", first.diagnostic());
        }
        line
    }

    pub(super) fn from_error(e: &anyhow::Error, p: &ImageProbe, stage: DecodeStage) -> Self {
        use DecodeKind::*;
        let stage = e.downcast_ref::<DecodeStage>().copied().unwrap_or(stage);
        let image = e.downcast_ref::<image::ImageError>();
        let io = match image {
            Some(image::ImageError::IoError(io)) => Some(io),
            _ => e.chain().find_map(|e| e.downcast_ref::<io::Error>()),
        };
        let os_code = io.and_then(io::Error::raw_os_error);
        #[cfg(windows)]
        let hresult = e
            .downcast_ref::<windows::core::Error>()
            .map(|e| e.code().0 as u32);
        #[cfg(not(windows))]
        let hresult: Option<u32> = None;
        let (kind, message) = if let Some(code) = hresult {
            wic_reason(code, stage)
        } else if let Some(marker) = e.downcast_ref::<Failure>() {
            (marker.0, marker.1)
        } else if stage == DecodeStage::Cache {
            (Cache, "大图缓存读写失败，请检查临时目录权限和剩余空间")
        } else if stage == DecodeStage::Convert {
            (Conversion, "图片色彩或像素格式转换失败")
        } else if let Some(io) = io {
            match io.kind() {
                io::ErrorKind::NotFound => (Io, "图片不存在，可能已移动或改名"),
                io::ErrorKind::PermissionDenied => (Io, "无权读取图片，请检查访问权限"),
                io::ErrorKind::OutOfMemory => (Limit, "没有足够内存读取图片"),
                io::ErrorKind::UnexpectedEof => {
                    (InvalidData, "图片数据提前结束，请检查原件是否完整")
                }
                _ if matches!(os_code, Some(32 | 33)) => (Io, "图片正被其他程序独占，请稍后重试"),
                _ => (Io, "无法读取图片，请检查文件和存储设备"),
            }
        } else {
            match image {
                Some(image::ImageError::Unsupported(_)) => {
                    (Unsupported, "解码器不支持此图片容器或编码方式")
                }
                Some(image::ImageError::Limits(_)) => (Limit, "图片尺寸或解码内存超过安全上限"),
                Some(image::ImageError::Decoding(_)) if stage == DecodeStage::Header => {
                    (InvalidData, "无法解析图片头，请检查文件是否完整")
                }
                _ if stage == DecodeStage::Orientation => (InvalidData, "无法读取图片方向信息"),
                _ if p.decoder == DecoderSource::Svg => {
                    (InvalidData, "SVG 解析失败，请检查 XML 和根元素")
                }
                _ if p.decoder == DecoderSource::Photoshop => (
                    InvalidData,
                    "无法读取 Photoshop 文件，请检查格式及兼容合成图",
                ),
                _ => (InvalidData, "图片像素解码失败，请检查数据是否完整"),
            }
        };
        Self {
            stage,
            kind,
            os_code,
            hresult,
            message: message.into(),
            probe: p.clone(),
            first_attempt: None,
        }
    }
}

impl fmt::Display for DecodeIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(first) = &self.first_attempt {
            write!(f, "内置解码：{first}；Windows 回退：")?
        }
        write!(f, "{}", self.message)?;
        if let Some(code) = self.hresult {
            write!(f, " (0x{code:08X})")?
        }
        Ok(())
    }
}
impl std::error::Error for DecodeIssue {}

/// 专用解码器及分配前检查直接给出类别，不依赖本地化错误文本做匹配。
#[derive(Debug)]
pub(super) struct Failure(pub DecodeKind, pub &'static str);
impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Failure {}

pub(super) fn annotate(e: anyhow::Error, p: &ImageProbe, stage: DecodeStage) -> anyhow::Error {
    if e.is::<DecodeIssue>() || e.is::<Deferred>() {
        return e;
    }
    let issue = DecodeIssue::from_error(&e, p, stage);
    // 旧宿主仍按 FileIssue 翻译真正的头部/像素损坏；权限、超限、缺组件
    // 和伪装网页等不能再被笼统的 ImageHeader 掩盖。
    let e = match (p.decoder, issue.kind, issue.stage) {
        (DecoderSource::Builtin, DecodeKind::InvalidData, DecodeStage::Header) => {
            e.context(asakoview_core::FileIssue::ImageHeader)
        }
        (DecoderSource::Builtin, DecodeKind::InvalidData, DecodeStage::Pixels) => {
            e.context(asakoview_core::FileIssue::ImagePixels)
        }
        _ => e,
    };
    e.context(issue)
}

#[cfg(windows)]
pub(super) fn can_retry(e: &anyhow::Error, p: &ImageProbe, stage: DecodeStage) -> bool {
    use DetectedFormat::*;
    if p.confidence != Confidence::Signature
        || !matches!(stage, DecodeStage::Header | DecodeStage::Pixels)
        || e.chain().any(|e| e.is::<io::Error>())
    {
        return false;
    }
    // heifer 的 Unsupported 只表示确实缺少某种能力。严禁把截断、取消、
    // 超限和普通容器错误当作后备入口；序列仅允许系统读取封面。
    if matches!(
        (p.decoder, p.format),
        (DecoderSource::Heifer, Heic | Heif | Avif) | (DecoderSource::JxlOxide, Jxl)
    ) {
        return e
            .downcast_ref::<Failure>()
            .is_some_and(|f| f.0 == DecodeKind::Unsupported);
    }
    if p.decoder != DecoderSource::Builtin
        || p.may_animate
        || !matches!(p.format, Jpeg | Png | Tiff | WebP | Bmp | Ico)
    {
        return false;
    }
    // TIFF 的分平面、调色板、YCbCr 和部分压缩变体也会被上游归到 Decoding。
    // 其余容器只接管明确的 Unsupported，不对任意损坏数据尝试第二套解析器。
    match e.downcast_ref::<image::ImageError>() {
        Some(image::ImageError::Unsupported(_)) => true,
        Some(image::ImageError::Decoding(_)) => p.format == Tiff,
        _ => false,
    }
}

fn wic_reason(code: u32, stage: DecodeStage) -> (DecodeKind, &'static str) {
    use DecodeKind::*;
    match code {
        0x88982f50 | 0xc00d5212 if matches!(stage, DecodeStage::Header | DecodeStage::Pixels) => (
            MissingCodec,
            "Windows 未找到对应解码器，请安装该格式的图像扩展",
        ),
        0x88982f07 => (UnknownFormat, "Windows 无法识别此图片的容器或编码"),
        0x88982f61 | 0x88982f63 => (InvalidData, "Windows 无法读取图片头或元数据"),
        0x88982f60 | 0x88982f62 | 0x88982f70 => (InvalidData, "图片数据损坏或缺少图像帧"),
        0x88982f80 => (UnsupportedPixelFormat, "Windows 不支持此像素格式转换"),
        0x88982f81 | 0x88982f0b => (Unsupported, "Windows 不支持此编码版本或操作"),
        0x88982f51 | 0x88982f52 | 0x8007000e | 0x80030008 => {
            (Limit, "图片尺寸、元数据或解码内存超限")
        }
        0x80070005 | 0x80030005 => (Io, "Windows 拒绝读取图片"),
        0x80070020 | 0x80030020 => (Io, "图片正被其他程序独占"),
        0x88982f72 | 0x8003001e => (Io, "Windows 读取图片流失败"),
        _ if stage == DecodeStage::Convert => (Conversion, "Windows 无法转换图片像素格式"),
        _ if stage == DecodeStage::Pixels => (BackendFailure, "Windows 未能解码这张图片"),
        _ => (InvalidData, "Windows 图片解码失败"),
    }
}

#[test]
fn only_absent_codecs_suggest_installation() {
    use DecodeKind::*;
    for (code, kind) in [
        (0x88982f50, MissingCodec),
        (0x88982f07, UnknownFormat),
        (0x88982f61, InvalidData),
        (0x88982f60, InvalidData),
        (0x88982f80, UnsupportedPixelFormat),
        (0x88982f51, Limit),
        (0x80070005, Io),
    ] {
        let (got, reason) = wic_reason(code, DecodeStage::Header);
        assert_eq!(got, kind);
        assert_eq!(reason.contains("安装"), kind == MissingCodec);
    }
    assert_eq!(wic_reason(0x88982f50, DecodeStage::Convert).0, Conversion);
    for (code, expected) in [
        (0x88982f50, MissingCodec),
        (0xc00d5212, MissingCodec),
        (0x88982f8b, BackendFailure),
        (0x80004001, BackendFailure),
        (0x8000ffff, BackendFailure),
        (0x88982f60, InvalidData),
        (0x88982f62, InvalidData),
        (0x88982f70, InvalidData),
    ] {
        assert_eq!(
            wic_reason(code, DecodeStage::Pixels).0,
            expected,
            "{code:#x}"
        );
    }
}

#[cfg(windows)]
#[test]
fn fallback_is_limited_to_static_recognized_builtin_errors() {
    use image::error::{LimitError, LimitErrorKind, UnsupportedError, UnsupportedErrorKind};
    let mut p = ImageProbe::new(Path::new("test.jpg"));
    p.inspect(b"II*\0");
    let unsupported = anyhow::Error::new(image::ImageError::Unsupported(
        UnsupportedError::from_format_and_kind(
            ImageFormat::Tiff.into(),
            UnsupportedErrorKind::GenericFeature("test".into()),
        ),
    ));
    assert!(can_retry(&unsupported, &p, DecodeStage::Header));
    assert!(!can_retry(&unsupported, &p, DecodeStage::Cache));
    for error in [
        image::ImageError::IoError(io::ErrorKind::PermissionDenied.into()),
        image::ImageError::Limits(LimitError::from_kind(LimitErrorKind::InsufficientMemory)),
    ] {
        assert!(!can_retry(&error.into(), &p, DecodeStage::Pixels));
    }
    p.decoder = DecoderSource::Wic;
    assert!(!can_retry(&unsupported, &p, DecodeStage::Pixels));
    p.inspect(b"\x89PNG\r\n\x1a\n\0\0\0\x08acTL");
    assert!(!can_retry(&unsupported, &p, DecodeStage::Pixels));
    p.inspect(b"broken");
    assert!(!can_retry(&unsupported, &p, DecodeStage::Header));
}
