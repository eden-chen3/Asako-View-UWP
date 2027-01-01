//! 与窗口无关的文本引擎。编辑、样式与目录统一使用规范化 UTF-8 的字节坐标。
pub mod buffer;
pub mod css_doc;
pub mod delimited;
pub mod encoding;
pub mod format;
pub mod highlight;
pub mod markdown;
pub mod outline;
pub mod pdf_source;
pub mod render_svg;
pub mod tree_doc;
pub use buffer::{TextBuffer, TextMatch};
pub use encoding::{
    DecodedText, FileFormat, LineEnding, TextEncoding, decode, decode_chunk_with, decode_with,
    encode, load, save_atomic,
};
pub use highlight::{HighlightState, SyntaxLang, Token, TokenKind, highlight_line};
pub use markdown::{Block, BlockKind, MarkdownDoc};
pub use outline::{TextOutlineItem, TextStats, extract_outline, statistics};
pub use pdf_source::{PdfSourceLine, PdfSourcePage};
