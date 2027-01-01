//! On-demand PDFium component for the UWP build.
//!
//! The app ships without pdfium.dll. The user installs it from
//! Settings -> Components; this module downloads the upstream bblanchon
//! release archive, verifies both the archive and the extracted DLL against
//! pinned SHA-256 digests, extracts only the binary and licence notices, and
//! swaps the component directory in LocalState.

use anyhow::{Context as _, Result, bail, ensure};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read},
    path::Path,
    sync::Mutex,
    time::Duration,
};

pub const COMPONENT_VERSION: &str = "161.0.8218.0";
const TARBALL_URL: &str =
    "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/8218/pdfium-win-x64.tgz";
const TARBALL_BYTES: usize = 4_178_921;
const TARBALL_SHA256: &str = "b2618ee0062c49b784d42457f8ec9a7fa600f2068f3a3da29abed81966eae6ec";
const DLL_BYTES: u64 = 7_904_768;
const DLL_SHA256: &str = "11d98455fb929224ae006ee7ff4166acd8e251a76bd258938e8baf8a4458d710";
const MAX_ARCHIVE_BYTES: usize = 8 * 1024 * 1024;
const MAX_LICENSE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LICENSE_FILES: usize = 128;
static COMPONENT_LOCK: Mutex<()> = Mutex::new(());

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn mirror_urls(raw: &str) -> Vec<String> {
    // The archive is verified by pinned SHA-256, so trying public GitHub
    // mirrors first is safe and helps networks where github.com is slow.
    vec![
        format!("https://gh-proxy.org/{raw}"),
        format!("https://ghfast.top/{raw}"),
        raw.to_string(),
    ]
}

fn download_archive() -> Result<Vec<u8>> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent("AsakoView-UWP/0.2")
        .proxy(ureq::Proxy::try_from_env())
        .https_only(true)
        .max_redirects(8)
        .timeout_global(Some(Duration::from_secs(90)))
        .http_status_as_error(false)
        .tls_config(tls)
        .build()
        .into();
    let mut errors = Vec::new();
    for candidate in mirror_urls(TARBALL_URL) {
        let attempt = (|| -> Result<Vec<u8>> {
            let mut response = agent
                .get(&candidate)
                .call()
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if !response.status().is_success() {
                bail!("HTTP {}", response.status().as_u16());
            }
            let mut body = Vec::with_capacity(TARBALL_BYTES);
            response
                .body_mut()
                .as_reader()
                .take((MAX_ARCHIVE_BYTES + 1) as u64)
                .read_to_end(&mut body)
                .context("读取下载内容失败")?;
            ensure!(body.len() <= MAX_ARCHIVE_BYTES, "下载内容超过大小限制");
            ensure!(
                body.len() == TARBALL_BYTES,
                "下载大小与清单不符（{} 字节）",
                body.len()
            );
            ensure!(
                sha256_hex(&body) == TARBALL_SHA256,
                "PDFium 压缩包 SHA-256 校验失败"
            );
            Ok(body)
        })();
        match attempt {
            Ok(body) => return Ok(body),
            Err(error) => errors.push(format!("{candidate}: {error}")),
        }
    }
    bail!("全部下载线路失败：{}", errors.join(" | "))
}

fn extract_archive(archive_bytes: &[u8], stage: &Path) -> Result<()> {
    let decoder = GzDecoder::new(Cursor::new(archive_bytes));
    let mut archive = tar::Archive::new(decoder);
    fs::create_dir_all(stage.join("licenses"))?;
    let mut found_dll = false;
    let mut found_main_license = false;
    let mut license_files = 0usize;
    for entry in archive.entries().context("PDFium 压缩包无效")? {
        let mut entry = entry.context("PDFium 压缩包条目无效")?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let raw_path = entry.path().context("PDFium 压缩包路径无效")?;
        let normalized = raw_path.to_string_lossy().replace('\\', "/");
        let path = normalized.strip_prefix("./").unwrap_or(&normalized);
        let size = entry.size();
        if path == "bin/pdfium.dll" {
            ensure!(size == DLL_BYTES, "PDFium DLL 大小与清单不符");
            entry
                .unpack(stage.join("pdfium.dll"))
                .context("解压 PDFium DLL 失败")?;
            found_dll = true;
        } else if path == "LICENSE" {
            ensure!(size <= MAX_LICENSE_BYTES, "PDFium 许可证文件过大");
            entry
                .unpack(stage.join("LICENSE"))
                .context("解压 PDFium LICENSE 失败")?;
            found_main_license = true;
        } else if let Some(name) = path.strip_prefix("licenses/") {
            let safe_name = !name.is_empty()
                && name.len() <= 128
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\'])
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
            if safe_name {
                ensure!(
                    license_files < MAX_LICENSE_FILES,
                    "PDFium 许可证文件数量异常"
                );
                ensure!(size <= MAX_LICENSE_BYTES, "PDFium 许可证文件过大");
                entry
                    .unpack(stage.join("licenses").join(name))
                    .context("解压 PDFium 许可证失败")?;
                license_files += 1;
            }
        }
    }
    ensure!(found_dll, "PDFium 压缩包缺少 bin/pdfium.dll");
    ensure!(
        found_main_license && license_files > 0,
        "PDFium 压缩包缺少许可证声明"
    );
    Ok(())
}

pub fn install(components_root: &str) -> Result<String> {
    let _guard = COMPONENT_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("PDFium 组件安装锁异常"))?;
    ensure!(!components_root.is_empty(), "PDFium 组件目录无效");
    let root = Path::new(components_root);
    if root.exists() {
        ensure!(root.is_dir(), "PDFium 组件目录不是文件夹");
    } else {
        fs::create_dir_all(root).context("无法创建 PDFium 组件目录")?;
    }

    // A previous process may have been terminated mid-download.
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".pdfium-install-")
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    let stage = root.join(format!(".pdfium-install-{}", std::process::id()));
    if stage.exists() {
        let _ = fs::remove_dir_all(&stage);
    }
    let result = (|| -> Result<String> {
        fs::create_dir_all(&stage)?;
        let archive = download_archive()?;
        extract_archive(&archive, &stage)?;
        let dll = fs::read(stage.join("pdfium.dll")).context("读取已解压 PDFium DLL 失败")?;
        ensure!(dll.len() as u64 == DLL_BYTES, "PDFium DLL 大小校验失败");
        ensure!(
            sha256_hex(&dll) == DLL_SHA256,
            "PDFium DLL SHA-256 校验失败"
        );
        fs::write(
            stage.join("component.txt"),
            format!(
                "version={COMPONENT_VERSION}\nsha256={DLL_SHA256}\nsize={DLL_BYTES}\nsource=https://github.com/bblanchon/pdfium-binaries/releases/tag/chromium%2F8218\n"
            ),
        )
        .context("写入 PDFium 组件标记失败")?;

        let target = root.join("pdfium");
        if target.exists() {
            let backup = root.join(".pdfium-previous");
            if backup.exists() {
                let _ = fs::remove_dir_all(&backup);
            }
            fs::rename(&target, &backup)
                .context("无法替换旧 PDFium 组件（文件可能仍在使用）")?;
            if let Err(error) = fs::rename(&stage, &target) {
                let _ = fs::rename(&backup, &target);
                return Err(error).context("无法放置 PDFium 组件");
            }
            let _ = fs::remove_dir_all(&backup);
        } else {
            fs::rename(&stage, &target).context("无法放置 PDFium 组件")?;
        }
        Ok(format!(
            "PDFium {COMPONENT_VERSION} 已安装（{} 字节）",
            DLL_BYTES
        ))
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

pub fn uninstall(components_root: &str) -> Result<String> {
    let _guard = COMPONENT_LOCK
        .lock()
        .map_err(|_| anyhow::anyhow!("PDFium 组件安装锁异常"))?;
    ensure!(!components_root.is_empty(), "PDFium 组件目录无效");
    let root = Path::new(components_root);
    let target = root.join("pdfium");
    if target.exists() {
        fs::remove_dir_all(&target).context("无法卸载 PDFium 组件（文件可能仍在使用）")?;
    }
    let backup = root.join(".pdfium-previous");
    if backup.exists() {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok("PDFium 组件已卸载".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads and installs the PDFium component from GitHub"]
    fn install_and_uninstall_real_component() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("components");
        let root_text = root.to_string_lossy().to_string();
        let message = install(&root_text).unwrap();
        assert!(message.contains(COMPONENT_VERSION));
        let dll = root.join("pdfium").join("pdfium.dll");
        let bytes = fs::read(&dll).unwrap();
        assert_eq!(bytes.len() as u64, DLL_BYTES);
        assert_eq!(sha256_hex(&bytes), DLL_SHA256);
        assert!(root.join("pdfium").join("LICENSE").is_file());
        assert!(root.join("pdfium").join("licenses").is_dir());
        uninstall(&root_text).unwrap();
        assert!(!root.join("pdfium").exists());
    }
}
