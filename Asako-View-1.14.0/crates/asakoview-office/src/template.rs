//! 新建和旧格式导入都得到一份私有的 OOXML 底稿。它的生命周期跟随共享文件，
//! 不进入最近文件、书签和会话；首次保存成功后使用真正的目标文件作为底稿。
use super::*;
#[cfg(windows)]
use std::path::PathBuf;

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const TYPES: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
fn relationships(kind: &str, target: &str) -> String {
    format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL}/{kind}" Target="{target}"/></Relationships>"#
    )
}

impl OfficeFile {
    /// 最小的标准 OPC 部件集，不携带作者信息、宏、外部链接和用户的 Office 模板。
    pub fn blank(workbook: bool) -> Result<(Self, String)> {
        Self::blank_named(workbook, "工作表1")
    }

    /// 允许调用方按当前界面语言指定空白工作簿的默认工作表名。
    pub fn blank_named(workbook: bool, sheet_name: &str) -> Result<(Self, String)> {
        let dir = tempfile::tempdir()?;
        let (name, main, kind) = if workbook {
            ("blank.xlsx", "xl/workbook.xml", "spreadsheetml.sheet")
        } else {
            (
                "blank.docx",
                "word/document.xml",
                "wordprocessingml.document",
            )
        };
        let path = dir.path().join(name);
        let mut zip = ZipWriter::new(File::create(&path)?);
        let mut add = |name: &str, body: &str| -> Result<()> {
            zip.start_file(
                name,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )?;
            zip.write_all(body.as_bytes())?;
            Ok(())
        };
        let extra = if workbook {
            r#"<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#
        } else {
            ""
        };
        add(
            "[Content_Types].xml",
            &format!(
                r#"<Types xmlns="{TYPES}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/{main}" ContentType="application/vnd.openxmlformats-officedocument.{kind}.main+xml"/>{extra}</Types>"#
            ),
        )?;
        add("_rels/.rels", &relationships("officeDocument", main))?;
        if workbook {
            let safe_name = escape(if sheet_name.is_empty() {
                "Sheet1"
            } else {
                sheet_name
            })
            .replace('"', "&quot;");
            add(
                main,
                &format!(
                    r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="{safe_name}" sheetId="1" r:id="rId1"/></sheets><calcPr fullCalcOnLoad="1"/></workbook>"#
                ),
            )?;
            add(
                "xl/_rels/workbook.xml.rels",
                &relationships("worksheet", "worksheets/sheet1.xml"),
            )?;
            add(
                "xl/worksheets/sheet1.xml",
                &format!(r#"<worksheet xmlns="{MAIN}"><sheetData/></worksheet>"#),
            )?;
        } else {
            add(
                main,
                r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p/><w:sectPr/></w:body></w:document>"#,
            )?;
        }
        zip.finish()?;
        Self::load(&path)
    }

    pub fn legacy(path: &Path) -> bool {
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("doc") || s.eq_ignore_ascii_case("xls"))
    }

    #[cfg(windows)]
    pub(super) fn import(path: &Path) -> Result<(Self, String)> {
        use std::{
            env,
            os::windows::process::CommandExt,
            process::Command,
            time::{Duration, Instant},
        };
        let excel = path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("xls"));
        let name = if excel {
            "excelcnv.exe"
        } else {
            "Wordconv.exe"
        };
        let converter = ["ProgramFiles", "ProgramFiles(x86)"]
            .iter()
            .filter_map(env::var_os)
            .flat_map(|root| {
                [
                    "Microsoft Office/root/Office16",
                    "Microsoft Office/Office16",
                ]
                .map(|d| PathBuf::from(&root).join(d).join(name))
            })
            .find(|p| p.is_absolute() && p.is_file())
            .context(MissingConverter)?;
        let dir = tempfile::tempdir()?;
        let output = dir
            .path()
            .join(if excel { "import.xlsx" } else { "import.docx" });
        // 仅接受本地复合二进制文档。禁止将 URL、命令行选项或伪装的网页传给转换器。
        let mut header = [0; 8];
        File::open(path)?.read_exact(&mut header)?;
        ensure!(
            header == [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1],
            "不是标准的二进制 Word 或 Excel 文档"
        );
        let mut cmd = Command::new(converter);
        cmd.creation_flags(0x08000000)
            .current_dir(dir.path())
            .arg("-oice");
        if !excel {
            cmd.arg("-nme");
        }
        let mut task = cmd.arg(std::path::absolute(path)?).arg(&output).spawn()?;
        let start = Instant::now();
        loop {
            if let Some(result) = task.try_wait()? {
                ensure!(
                    result.success() && output.exists(),
                    "旧文档转换失败，请在 Office 中另存为新版格式"
                );
                return Self::load(&output);
            }
            if start.elapsed() > Duration::from_secs(90) {
                let _ = task.kill();
                let _ = task.wait();
                anyhow::bail!("旧格式转换超时，原文件未改动");
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}
