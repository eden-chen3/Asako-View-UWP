//! 统一文档协议与纯数学模型。这里不持有任何窗口、GPU 或 PDFium 句柄。
pub mod annotation;
pub mod config;
pub mod document;
pub mod flow;
pub mod pdf_edit;
pub mod storage;
pub mod tile;
pub mod toc;
pub mod viewport;

pub use document::*;

/// 跨文本、Office、PDF 和图片管线传递的失败类型。后端只提供稳定类别与原始参数，
/// 不在工作线程拼 UI 文案；附加到 anyhow 上时仍能展开底层 I/O 或解码器诊断。
#[derive(Debug)]
pub enum FileIssue {
    ReadOnly,
    WriteDenied,
    PdfChanged,
    PdfBusy,
    ImageHeader,
    ImagePixels,
    ImageExists(std::path::PathBuf),
    BackupSize,
    BackupEntries,
    BackupManifest,
    WorkspaceExtension,
    WorkspaceSize,
    WorkspaceFormat,
}

impl std::fmt::Display for FileIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReadOnly => f.write_str("File is read-only"),
            Self::WriteDenied => f.write_str("File in use or write access denied"),
            Self::PdfChanged => f.write_str("PDF source changed"),
            Self::PdfBusy => f.write_str("Cannot replace PDF"),
            Self::ImageHeader => f.write_str("Invalid or unsupported image header"),
            Self::ImagePixels => f.write_str("Cannot decode image pixels"),
            Self::ImageExists(path) => write!(f, "Output file already exists: {}", path.display()),
            Self::BackupSize => f.write_str("Backup exceeds 512 MiB"),
            Self::BackupEntries => f.write_str("Backup exceeds 32768 entries"),
            Self::BackupManifest => f.write_str("Missing, invalid or inconsistent backup manifest"),
            Self::WorkspaceExtension => f.write_str("Expected .asakoworkspace"),
            Self::WorkspaceSize => f.write_str("Workspace exceeds 8 MiB"),
            Self::WorkspaceFormat => f.write_str("Invalid AsakoView workspace"),
        }
    }
}
impl std::error::Error for FileIssue {}
