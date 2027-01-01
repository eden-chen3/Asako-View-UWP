//! 解码只做一次；编辑期间只保留 UTF-8 和 LF。行尾换行就是正文最后的 '\n'，
//! 不在保存时 trim 或额外补行，这样用户删掉/添加末行也能精确写回。
use anyhow::{Result, ensure};
use encoding_rs::{BIG5, EUC_KR, GB18030, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use std::{
    fs,
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum TextEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gb18030,
    Big5,
    ShiftJis,
    EucKr,
    Windows1252,
}
impl TextEncoding {
    pub const ALL: [Self; 9] = [
        Self::Utf8,
        Self::Utf8Bom,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Gb18030,
        Self::Big5,
        Self::ShiftJis,
        Self::EucKr,
        Self::Windows1252,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Gb18030 => "GB18030 / GBK",
            Self::Big5 => "Big5 · 繁体中文",
            Self::ShiftJis => "Shift-JIS · 日文",
            Self::EucKr => "EUC-KR · 韩文",
            Self::Windows1252 => "Windows-1252 · 西欧",
            _ => self.short_label(),
        }
    }
    pub fn short_label(self) -> &'static str {
        use TextEncoding::*;
        match self {
            Utf8 => "UTF-8",
            Utf8Bom => "UTF-8 BOM",
            Utf16Le => "UTF-16 LE",
            Utf16Be => "UTF-16 BE",
            Gb18030 => "GB18030",
            Big5 => "Big5",
            ShiftJis => "Shift-JIS",
            EucKr => "EUC-KR",
            Windows1252 => "Windows-1252",
        }
    }
    pub fn codec(self) -> &'static encoding_rs::Encoding {
        use TextEncoding::*;
        match self {
            Utf8 | Utf8Bom => UTF_8,
            Utf16Le => UTF_16LE,
            Utf16Be => UTF_16BE,
            Gb18030 => GB18030,
            Big5 => BIG5,
            ShiftJis => SHIFT_JIS,
            EucKr => EUC_KR,
            Windows1252 => WINDOWS_1252,
        }
    }
}
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
    Cr,
}
impl LineEnding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
            Self::Cr => "CR",
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}
// 编辑器与当前格式共享同一份行尾表。保存时 Clone 只取当前版本的快照，
// 此后第一次换行编辑才复制表；普通字符输入、统一换行文件均无需加锁。
type Endings = Arc<Vec<LineEnding>>;
#[derive(Debug, Default)]
pub struct MixedEndings(Option<Arc<Mutex<Endings>>>);

impl From<Vec<LineEnding>> for MixedEndings {
    fn from(rows: Vec<LineEnding>) -> Self {
        Self((!rows.is_empty()).then(|| Arc::new(Mutex::new(Arc::new(rows)))))
    }
}
impl MixedEndings {
    pub(crate) fn snapshot(&self) -> Option<Endings> {
        self.0.as_ref().map(|rows| rows.lock().unwrap().clone())
    }
    pub fn is_empty(&self) -> bool {
        self.0
            .as_ref()
            .is_none_or(|rows| rows.lock().unwrap().is_empty())
    }
    pub fn clear(&mut self) {
        self.0 = None;
    }
    pub(crate) fn splice(
        &self,
        range: std::ops::Range<usize>,
        inserted: impl Iterator<Item = LineEnding>,
    ) -> Vec<LineEnding> {
        let mut rows = self.0.as_ref().unwrap().lock().unwrap();
        Arc::make_mut(&mut rows).splice(range, inserted).collect()
    }
}
impl Clone for MixedEndings {
    fn clone(&self) -> Self {
        Self(self.snapshot().map(|rows| Arc::new(Mutex::new(rows))))
    }
}
impl PartialEq for MixedEndings {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot() == other.snapshot()
    }
}
impl Eq for MixedEndings {}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FileFormat {
    pub encoding: TextEncoding,
    pub line_ending: LineEnding,
    /// 有损文档允许预览，但必须由用户显式选择新格式另存。
    pub lossy: bool,
    /// 只有混合换行文件需要存逐行映射，新增行沿用首行格式。
    pub mixed_endings: MixedEndings,
}
#[derive(Debug)]
pub struct DecodedText {
    pub text: String,
    pub format: FileFormat,
}

impl DecodedText {
    /// 解码结果直接移入缓冲，保留混合行尾等保存信息；手工构造时仍接受 CR。
    pub fn into_buffer(self) -> (crate::TextBuffer, FileFormat) {
        let mut buf = if self.text.contains('\r') {
            crate::TextBuffer::new(&self.text)
        } else {
            crate::TextBuffer::from_normalized(self.text)
        };
        if let Some(rows) = &self.format.mixed_endings.0 {
            buf.mixed = Some((self.format.line_ending, MixedEndings(Some(rows.clone()))));
        }
        (buf, self.format)
    }
}

pub fn load(path: &Path) -> Result<DecodedText> {
    decode(&fs::read(path)?)
}

pub(crate) fn normalize(s: &str) -> String {
    if s.contains('\r') {
        s.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        s.to_owned()
    }
}

pub fn decode(bytes: &[u8]) -> Result<DecodedText> {
    use TextEncoding::*;
    // 先处理 BOM 再查 NUL：UTF-16 的 ASCII 字符本身就含有大量零字节。
    let encoding = if bytes.starts_with(b"\xef\xbb\xbf") {
        Utf8Bom
    } else if bytes.starts_with(b"\xff\xfe") {
        Utf16Le
    } else if bytes.starts_with(b"\xfe\xff") {
        Utf16Be
    } else if std::str::from_utf8(bytes).is_ok() {
        Utf8
    } else {
        Gb18030
    };
    decode_with(bytes, encoding)
}

/// 用户明确指定编码时不再猜测。只剥离匹配的签名，不允许库根据 BOM 偷换解码器。
pub fn decode_with(bytes: &[u8], encoding: TextEncoding) -> Result<DecodedText> {
    decode_chunk_with(bytes, encoding, true)
}

/// 解码已按字符和换行边界切好的块。仅当块从文件偏移 0 开始时传 true；
/// 后续块即便恰好以同一串字节开头，也是正文里的 U+FEFF，而非文件签名。
pub fn decode_chunk_with(
    bytes: &[u8],
    encoding: TextEncoding,
    strip_bom: bool,
) -> Result<DecodedText> {
    use TextEncoding::*;
    let bom: &[u8] = match encoding {
        Utf8 | Utf8Bom => b"\xef\xbb\xbf",
        Utf16Le => b"\xff\xfe",
        Utf16Be => b"\xfe\xff",
        _ => b"",
    };
    let payload = if strip_bom {
        bytes.strip_prefix(bom).unwrap_or(bytes)
    } else {
        bytes
    };
    let (raw, lossy) = encoding.codec().decode_without_bom_handling(payload);
    let controls = raw
        .bytes()
        .filter(|b| matches!(b,0..=8 | 14..=31 | 127))
        .count();
    ensure!(
        !raw.contains('\0') && controls <= raw.len() / 20,
        "这似乎是二进制文件，无法作为文本读取"
    );
    let mut endings = vec![];
    let mut iter = raw.bytes().peekable();
    while let Some(b) = iter.next() {
        match b {
            b'\r' if iter.next_if_eq(&b'\n').is_some() => endings.push(LineEnding::CrLf),
            b'\r' => endings.push(LineEnding::Cr),
            b'\n' => endings.push(LineEnding::Lf),
            _ => {}
        }
    }
    let line_ending = endings.first().copied().unwrap_or_default();
    if endings.iter().all(|&e| e == line_ending) {
        endings = Vec::new();
    }
    let text = if raw.contains('\r') {
        normalize(&raw)
    } else {
        raw.into_owned()
    };
    Ok(DecodedText {
        text,
        format: FileFormat {
            encoding,
            line_ending,
            lossy,
            mixed_endings: endings.into(),
        },
    })
}

pub fn encode(text: &str, format: &FileFormat) -> Result<Vec<u8>> {
    use TextEncoding::*;
    ensure!(
        !format.lossy,
        "解码时存在无效字符，请选用新编码另存，避免覆盖原文"
    );
    ensure!(!text.contains('\r'), "编辑缓冲应仅使用 LF 换行");
    let mut raw = String::with_capacity(text.len());
    let endings = format.mixed_endings.snapshot();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            raw.push_str(
                endings
                    .as_ref()
                    .and_then(|rows| rows.get(i - 1))
                    .unwrap_or(&format.line_ending)
                    .as_str(),
            );
        }
        raw.push_str(line);
    }
    Ok(match format.encoding {
        Utf8 => raw.into_bytes(),
        Utf8Bom => [b"\xef\xbb\xbf".as_slice(), raw.as_bytes()].concat(),
        Utf16Le | Utf16Be => {
            // encoding_rs 的 UTF-16 编码器实际输出 UTF-8。显式写 BOM 和代理对的两个码元。
            let little = format.encoding == Utf16Le;
            let mut out = Vec::with_capacity(2 + raw.len().saturating_mul(2));
            for unit in std::iter::once(0xfeff).chain(raw.encode_utf16()) {
                out.extend(if little {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            out
        }
        legacy => {
            let (encoded, _, errors) = legacy.codec().encode(&raw);
            ensure!(
                !errors,
                "正文含有 {} 无法表示的字符，请选择 UTF-8 或 UTF-16",
                legacy.short_label()
            );
            encoded.into_owned()
        }
    })
}

/// 与打开时或上次写入的版本比较；文件消失也不能当作新建。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceStamp(u64, std::time::SystemTime);

impl SourceStamp {
    pub fn read(path: &Path) -> Result<Self> {
        let meta = fs::metadata(path)?;
        Ok(Self(meta.len(), meta.modified()?))
    }

    pub fn version(self) -> asakoview_core::storage::Version {
        (self.0, self.1)
    }
}

/// 编码及刷盘成功后才替换目标。保存失败时调用方不要更新 saved_revision。
pub fn save_atomic(path: &Path, text: &str, format: &FileFormat) -> Result<()> {
    save_checked(path, text, format, None).map(|_| ())
}

/// 首次保存和另存到新路径没有旧版本。原地写回在编码前和原子替换前各校验一次。
pub fn save_checked(
    path: &Path,
    text: &str,
    format: &FileFormat,
    expected: Option<SourceStamp>,
) -> Result<SourceStamp> {
    let baseline = match expected {
        Some(s) => Some(s.version()),
        None => asakoview_core::storage::version(path)?,
    };
    save_version(path, text, format, baseline)
}

pub fn save_version(
    path: &Path,
    text: &str,
    format: &FileFormat,
    baseline: Option<asakoview_core::storage::Version>,
) -> Result<SourceStamp> {
    let bytes = encode(text, format)?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.write_all(&bytes)?;
    if let Ok(metadata) = fs::metadata(path) {
        ensure!(
            !metadata.permissions().readonly(),
            asakoview_core::FileIssue::ReadOnly
        );
        f.as_file().set_permissions(metadata.permissions())?;
    }
    f.as_file().sync_all()?;
    // Windows 关闭写句柄后修改时间才稳定。取临时文件的版本，避免把替换后的外部编辑误记为自己的。
    let (len, mtime) =
        asakoview_core::storage::commit_checked(f.into_temp_path(), path, baseline, || true)?;
    Ok(SourceStamp(len, mtime))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_first_chunk_consumes_a_signature() -> Result<()> {
        use TextEncoding::*;
        for encoding in [Utf8, Utf8Bom, Utf16Le, Utf16Be] {
            let format = FileFormat {
                encoding,
                line_ending: LineEnding::CrLf,
                ..Default::default()
            };
            let bytes = encode("甲\n\u{feff}乙", &format)?;
            let split = encode("甲\n", &format)?.len();
            let first = decode_chunk_with(&bytes[..split], encoding, true)?;
            let next = decode_chunk_with(&bytes[split..], encoding, false)?;
            assert_eq!(first.format, format);
            assert_eq!(next.text, "\u{feff}乙");
            assert!(!next.format.lossy);
            assert_eq!(first.text + &next.text, decode_with(&bytes, encoding)?.text);
            assert_eq!(decode_with(&bytes[split..], encoding)?.text, "乙");
        }
        Ok(())
    }

    #[test]
    fn checked_save_tracks_new_version_and_preserves_external_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("稿件.md");
        let fmt = FileFormat::default();
        let first = save_checked(&path, "初稿", &fmt, None)?;
        let saved = save_checked(&path, "修改后的正文", &fmt, Some(first))?;
        assert_eq!(SourceStamp::read(&path)?, saved);
        fs::write(&path, "外部修改")?;
        let err = save_checked(&path, "编辑中", &fmt, Some(saved)).unwrap_err();
        assert!(err.to_string().contains("Ctrl+Shift+S"));
        assert_eq!(fs::read_to_string(&path)?, "外部修改");
        fs::remove_file(&path)?;
        assert!(save_checked(&path, "编辑中", &fmt, Some(saved)).is_err());
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn checked_save_rejects_same_length_with_different_mtime() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("script.rs");
        fs::write(&path, "foo")?;
        let original = SourceStamp::read(&path)?;
        fs::File::options()
            .write(true)
            .open(&path)?
            .set_modified(original.1 - std::time::Duration::from_secs(10))?;
        assert!(save_checked(&path, "bar", &FileFormat::default(), Some(original)).is_err());
        assert_eq!(fs::read_to_string(&path)?, "foo");
        Ok(())
    }

    #[test]
    fn encodings_and_final_newline_roundtrip() -> Result<()> {
        use TextEncoding::*;
        for encoding in [Utf8, Utf8Bom, Utf16Le, Utf16Be, Gb18030] {
            for text in ["开头😀\n末尾", "开头😀\n末尾\n\n"] {
                let format = FileFormat {
                    encoding,
                    line_ending: LineEnding::CrLf,
                    ..Default::default()
                };
                let bytes = encode(text, &format)?;
                let doc = decode(&bytes)?;
                assert_eq!(doc.text, text);
                assert_eq!(doc.format.encoding, encoding);
                assert_eq!(doc.format.line_ending, LineEnding::CrLf);
                assert_eq!(encode(&doc.text, &doc.format)?, bytes);
            }
        }
        let bytes = b"a\r\nb\nc\rd";
        let doc = decode(bytes)?;
        assert_eq!(encode(&doc.text, &doc.format)?, bytes);
        assert_eq!(decode(b"\xfe\xff\x4e\x2d")?.text, "中");
        assert_eq!(decode(b"\xff\xfe\x2d\x4e")?.text, "中");
        assert_eq!(decode(b"\xd6\xd0\xce\xc4")?.text, "中文");
        Ok(())
    }
    #[test]
    fn mixed_endings_follow_edits_and_save_snapshots() -> Result<()> {
        let original = b"a\r\nb\nc\rd";
        let (mut buf, mut fmt) = decode(original)?.into_buffer();
        buf.replace(2..2, "x\n");
        let snapshot = fmt.clone();
        let text = buf.text().to_owned();
        buf.replace(5..6, "");
        assert_eq!(encode(buf.text(), &fmt)?, b"a\r\nx\r\nbc\rd");
        assert_eq!(encode(&text, &snapshot)?, b"a\r\nx\r\nb\nc\rd");
        assert!(buf.undo() && buf.undo());
        assert_eq!(encode(buf.text(), &fmt)?, original);
        assert!(buf.redo() && buf.redo());
        assert_eq!(encode(buf.text(), &fmt)?, b"a\r\nx\r\nbc\rd");
        fmt.mixed_endings.clear();
        assert_eq!(encode(buf.text(), &fmt)?, b"a\r\nx\r\nbc\r\nd");
        Ok(())
    }
    #[test]
    fn explicit_codecs_and_atomic_copies() -> Result<()> {
        use TextEncoding::*;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("副本.txt");
        for encoding in TextEncoding::ALL {
            let text = match encoding {
                Windows1252 => "café €",
                EucKr => "한글",
                ShiftJis => "かな",
                Big5 => "國語",
                _ => "汉字😀",
            };
            for line_ending in [LineEnding::Lf, LineEnding::CrLf] {
                let format = FileFormat {
                    encoding,
                    line_ending,
                    ..Default::default()
                };
                let value = format!("{text}\n");
                save_atomic(&path, &value, &format)?;
                let decoded = decode_with(&fs::read(&path)?, encoding)?;
                assert_eq!(decoded.text, value);
                assert_eq!(decoded.format, format);
                if matches!(encoding, Big5 | EucKr | ShiftJis | Windows1252) {
                    let error = save_atomic(&path, "😀", &format).unwrap_err();
                    assert!(error.to_string().contains(encoding.short_label()));
                    assert_eq!(fs::read(&path)?, encode(&value, &format)?);
                }
            }
        }
        assert_eq!(decode_with(b"\x2d\x4e", Utf16Le)?.text, "中");
        assert_eq!(decode_with(b"\xc3\xa9", Windows1252)?.text, "Ã©");
        assert!(decode_with(b"\xff", Utf8)?.format.lossy);
        Ok(())
    }
    #[test]
    fn no_silent_loss() -> Result<()> {
        assert!(decode(b"binary\x00").is_err());
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("test");
        fs::write(&file, b"\xef\xbb\xbf\xff")?;
        let doc = load(&file)?;
        assert!(doc.format.lossy);
        assert!(save_atomic(&file, &doc.text, &doc.format).is_err());
        assert_eq!(fs::read(&file)?, b"\xef\xbb\xbf\xff");
        save_atomic(&file, "新内容", &FileFormat::default())?;
        assert_eq!(fs::read_to_string(file)?, "新内容");
        Ok(())
    }
}
